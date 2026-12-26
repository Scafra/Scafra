//! Asks a language model, which finds its answers in the application.

use scafra::prelude::*;
use scafra_ai::{Ai, Documents};
use scafra_mcp::{tool, Nothing, Tools};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Deserialize, Schema)]
pub struct Item {
    /// The number of the item.
    pub number: i64,
}

/// Says how many of an item there are.
#[tool(read_only)]
async fn count_items(item: &Item) -> Result<Json<Value>> {
    let user = CurrentUser::current().and_then(|user| user.name().map(str::to_owned));
    Ok(Json(
        json!({"item": item.number, "count": 3, "seenBy": user}),
    ))
}

/// Throws every item away.
#[tool(destructive, roles("chief"))]
async fn empty_the_store(_input: &Nothing) -> Result<&'static str> {
    Ok("the store is empty")
}

// [read]
/// What a customer thinks.
#[derive(Debug, PartialEq, Serialize, Deserialize, Schema, Validate)]
pub struct Opinion {
    /// 1 is angry and 5 is happy.
    #[validate(range(min = 1, max = 5))]
    pub mood: u8,
    /// Their name, if they say it.
    pub name: Option<String>,
}
// [/read]

#[derive(Deserialize, Schema, Validate)]
pub struct Question {
    #[validate(length(min = 1, max = 2000))]
    pub text: String,
}

// [ask]
/// Answers from the handbook and with the tools of the user.
#[post("/questions")]
async fn ask(
    ai: Ai,
    documents: Documents,
    tools: Tools,
    Json(question): Json<Question>,
) -> Result<String> {
    let found = documents.search("handbook", &question.text, 2).await?;
    let answer = ai
        .prompt(question.text)
        .system("Answer briefly, and only from the documents and the tools.")
        .documents(&found)
        .tools(&tools)
        .send()
        .await?;
    Ok(answer.text)
}
// [/ask]

/// The same while it is written.
#[post("/questions/live")]
async fn ask_live(
    ai: Ai,
    tools: Tools,
    live: LiveEvents<String>,
    Json(question): Json<Question>,
) -> Response {
    let mut stream = ai.prompt(question.text).tools(&tools).stream();
    live.run(|sender| async move {
        while let Some(text) = stream.next().await? {
            sender.send_json("text", &text).await?;
        }
        Ok(())
    })
}

#[post("/opinions")]
async fn opinion(ai: Ai, Json(review): Json<Question>) -> Result<Json<Opinion>> {
    Ok(Json(ai.prompt(review.text).read().await?))
}

#[cfg(test)]
mod tests {
    use scafra::{data::Tenant, test::TestApp};
    use scafra_ai::{model::Turn, AiError, FakeAi, File, Stop};
    use scafra_client::{FakeHttp, Reply};

    use super::*;

    fn question(text: &str) -> Value {
        json!({"text": text})
    }

    #[scafra::test]
    async fn a_model_answers_with_documents_and_the_tools_of_the_user(
        app: TestApp,
        documents: Documents,
    ) {
        let text = "Items are counted every night.";
        assert!(documents
            .put("handbook", "counting", text)
            .await
            .expect("kept"));
        let ai = app.shared::<FakeAi>();
        ai.call("count_items", json!({"number": 7}));
        ai.call("empty_the_store", json!({}));
        ai.call("count_items", json!({"number": "many"}));
        ai.answer("There are 3.");
        let ada = app.as_user("ada").with_roles(["chief"]);
        let answer = ada
            .post("/questions")
            .json(&question("How are items counted?"))
            .await;
        assert_eq!(answer.assert_status(200).text(), "There are 3.");

        let asked = ai.asked();
        assert_eq!(asked.len(), 4);
        let Turn::User { text, .. } = &asked[0].turns[0] else {
            panic!("the user begins")
        };
        assert!(
            text.contains("<document name=\"counting\">\nItems are counted"),
            "{text}"
        );
        assert!(text.ends_with("How are items counted?"));
        // What changes something is not offered, also not to a chief.
        let offered = asked[0].tools.iter().map(|tool| tool.name.as_str());
        assert_eq!(offered.collect::<Vec<_>>(), ["count_items"]);
        let result = |turn: usize| match &asked[3].turns[turn] {
            Turn::Tools { results } => (results[0].text.clone(), results[0].is_error),
            other => panic!("not a result: {other:?}"),
        };
        assert_eq!(result(2).0, r#"{"count":3,"item":7,"seenBy":"ada"}"#);
        assert_eq!(
            result(4),
            ("there is no tool `empty_the_store`".to_owned(), true)
        );
        assert!(
            result(6).1 && result(6).0.contains("invalid type"),
            "{:?}",
            result(6)
        );
    }

    #[scafra::test]
    async fn a_dangerous_tool_must_be_allowed_and_fit_the_user(app: TestApp, ai: Ai, tools: Tools) {
        let fake = app.shared::<FakeAi>();
        let ask = |fake: &FakeAi| {
            fake.call("empty_the_store", json!({}));
            fake.answer("done");
            ai.prompt("Empty it")
                .tools(&tools)
                .allow("empty_the_store")
                .send()
        };
        let chief = CurrentUser::new("eve").with_roles(["chief"]);
        let answer = chief.run(ask(&fake)).await.expect("an answer");
        assert!(format!("{:?}", answer.conversation).contains("the store is empty"));
        let answer = CurrentUser::new("bob")
            .run(ask(&fake))
            .await
            .expect("an answer");
        assert!(format!("{:?}", answer.conversation).contains("there is no tool"));
    }

    #[scafra::test]
    async fn an_answer_is_sent_while_it_is_written_and_tools_know_the_user(app: TestApp) {
        let ai = app.shared::<FakeAi>();
        ai.call("count_items", json!({"number": 1}));
        ai.answer("There are three");
        let ada = app.as_user("ada");
        let events = ada
            .post("/questions/live")
            .json(&question("How many?"))
            .await;
        let text = events.assert_status(200).text();
        for part in ["There ", "are ", "three"] {
            assert!(
                text.contains(&format!("event: text\ndata: \"{part}\"")),
                "{text}"
            );
        }
        let last = format!("{:?}", ai.asked()[1].turns);
        assert!(last.contains(r#"\"seenBy\":\"ada\""#), "{last}");
    }

    #[scafra::test]
    async fn a_value_is_checked_and_gets_another_try(app: TestApp) {
        let ai = app.shared::<FakeAi>();
        let ada = app.as_user("ada");
        let good = Opinion {
            mood: 5,
            name: Some("Bo".to_owned()),
        };
        ai.answer_json(&json!({"mood": 9, "name": null}));
        ai.answer_json(&good);
        let read = || ada.post("/opinions").json(&question("Wonderful! Bo"));
        assert_eq!(read().await.assert_status(200).json::<Opinion>(), good);
        let asked = ai.asked();
        let schema = asked[0].schema.as_ref().expect("a schema");
        assert_eq!(schema["required"], json!(["mood", "name"]));
        assert!(
            format!("{:?}", asked[1].turns[2]).contains("mood: "),
            "{:?}",
            asked[1].turns
        );

        ai.stop(Stop::Length);
        read().await.assert_status(502);
        ai.stop(Stop::Refused(Some("cyber".to_owned())));
        assert_eq!(
            read().await.assert_status(422).json::<Value>()["code"],
            "ai_declined"
        );
        // Nobody said what comes now, so the test finds out.
        read().await.assert_status(500);
    }

    #[scafra::test]
    async fn a_conversation_goes_on(app: TestApp, ai: Ai) {
        let fake = app.shared::<FakeAi>();
        fake.answer("Paris");
        fake.answer("Rainy");
        let first = ai
            .prompt("The capital of France?")
            .system("Be brief")
            .send()
            .await;
        let saved = serde_json::to_string(&first.expect("an answer").conversation).expect("JSON");
        let conversation = serde_json::from_str(&saved).expect("a conversation");
        let second = ai
            .prompt("And its weather?")
            .after(conversation)
            .send()
            .await;
        assert_eq!(second.expect("an answer").conversation.turns().len(), 4);
        assert_eq!(fake.asked()[1].system.as_deref(), Some("Be brief"));
    }

    #[scafra::test]
    async fn documents_are_found_by_their_meaning(documents: Documents) {
        let long = "Bread is baked at four. ".repeat(200);
        documents
            .put("handbook", "bread", &long)
            .await
            .expect("kept");
        documents
            .put(
                "handbook",
                "holidays",
                "Everybody has six weeks of holidays.",
            )
            .await
            .expect("kept");
        documents
            .put("secrets", "holidays", "The boss has ten weeks of holidays.")
            .await
            .expect("kept");
        let search = |question: &'static str| documents.search("handbook", question, 2);
        let found = search("weeks of holidays").await.expect("found");
        assert_eq!(found[0].id, "holidays");
        assert!(found[0].score > 0.6 && found[1].score < 0.2, "{found:?}");
        assert!(found[1].text.chars().count() <= 1500);

        let again = documents
            .put(
                "handbook",
                "holidays",
                "Everybody has six weeks of holidays.",
            )
            .await;
        assert!(!again.expect("the same"));
        let other = documents
            .put("handbook", "holidays", "Nobody works on Sundays.")
            .await;
        assert!(other.expect("changed"));
        assert!(search("weeks of holidays").await.expect("found")[0].score < 0.2);
        assert!(documents
            .remove("handbook", "bread")
            .await
            .expect("removed"));
        assert!(!documents
            .remove("handbook", "bread")
            .await
            .expect("removed"));
        assert_eq!(search("bread").await.expect("found").len(), 1);

        // Customers have their own.
        let tenant = Tenant::new("acme").expect("a name");
        let theirs = tenant
            .scope(documents.search("handbook", "Sundays", 2))
            .await;
        assert!(theirs.expect("found").is_empty());
    }

    fn events(events: &[Value]) -> Reply {
        let line = |event: &Value| format!("event: x\ndata: {event}\n\n");
        Reply::text(events.iter().map(line).collect::<String>())
    }

    #[scafra::test(config(
        "ai.provider" = "anthropic",
        "ai.model" = "claude-opus-5-6",
        "ai.effort" = "low",
        "ai.api_key" = "secret",
        "ai.refusal_fallback" = "true",
    ))]
    async fn claude_is_asked_in_its_own_words(app: TestApp, ai: Ai, tools: Tools) {
        app.shared::<FakeAi>().use_provider();
        let http = app.shared::<FakeHttp>();
        let place = "POST /v1/messages";
        http.answer("ai", place, Reply::status(529));
        let start = json!({"type": "message_start", "message": {"usage": {
            "input_tokens": 5, "cache_read_input_tokens": 90, "output_tokens": 1}}});
        let block = |index: u8, block: Value| json!({"type": "content_block_start", "index": index, "content_block": block});
        let delta = |index: u8, delta: Value| json!({"type": "content_block_delta", "index": index, "delta": delta});
        let stop = |index: u8| json!({"type": "content_block_stop", "index": index});
        let end = |reason: &str| {
            json!({"type": "message_delta", "delta": {"stop_reason": reason},
                "usage": {"output_tokens": 20}})
        };
        let last = json!({"type": "message_stop"});
        http.answer(
            "ai",
            place,
            events(&[
                start.clone(),
                block(
                    0,
                    json!({"type": "thinking", "thinking": "", "signature": ""}),
                ),
                delta(0, json!({"type": "signature_delta", "signature": "abc"})),
                stop(0),
                json!({"type": "ping"}),
                block(
                    1,
                    json!({"type": "tool_use", "id": "t1", "name": "count_items", "input": {}}),
                ),
                delta(
                    1,
                    json!({"type": "input_json_delta", "partial_json": "{\"num"}),
                ),
                delta(
                    1,
                    json!({"type": "input_json_delta", "partial_json": "ber\": 7}"}),
                ),
                stop(1),
                end("tool_use"),
                last.clone(),
            ]),
        );
        http.answer(
            "ai",
            place,
            events(&[
                start,
                block(0, json!({"type": "text", "text": ""})),
                delta(0, json!({"type": "text_delta", "text": "Thr\u{e6}"})),
                delta(0, json!({"type": "text_delta", "text": "ee"})),
                stop(0),
                end("end_turn"),
                last,
            ]),
        );
        let picture = File::new("image/png", b"png");
        let prompt = ai
            .prompt("How many?")
            .system("Be brief")
            .file(picture)
            .tools(&tools);
        let answer = prompt.send().await.expect("an answer");
        assert_eq!(answer.text, "Thr\u{e6}ee");
        assert_eq!(
            (answer.usage.input, answer.usage.cached, answer.usage.output),
            (10, 180, 40)
        );

        let sent = http.sent("ai");
        assert_eq!(sent.len(), 3, "one was tried again");
        assert_eq!(sent[0].header("x-api-key"), Some("secret"));
        assert_eq!(sent[0].header("anthropic-version"), Some("2026-10-21"));
        assert_eq!(
            sent[0].header("anthropic-beta"),
            Some("server-side-fallback-2026-07-01")
        );
        let body = sent[2].json::<Value>();
        assert_eq!(body["fallbacks"], "default");
        assert_eq!(body["system"], "Be brief");
        assert_eq!(body["output_config"], json!({"effort": "low"}));
        assert_eq!(body["tools"][0]["name"], "count_items");
        assert_eq!(body["messages"][0]["content"][0]["source"]["data"], "cG5n");
        // The thoughts come back as they were.
        assert_eq!(
            body["messages"][1]["content"],
            json!([
                {"type": "thinking", "thinking": "", "signature": "abc"},
                {"type": "tool_use", "id": "t1", "name": "count_items", "input": {"number": 7}},
            ])
        );
        let result = &body["messages"][2]["content"][0];
        assert_eq!(
            (&result["tool_use_id"], &result["is_error"]),
            (&json!("t1"), &json!(false))
        );
        // Another system text makes them invalid, so they are left out.
        let next = ai
            .prompt("Sure?")
            .system("Be long")
            .after(answer.conversation);
        let _ = next.send().await;
        let body = http.sent("ai").pop().expect("sent").json::<Value>();
        assert_eq!(body["messages"][1]["content"][0]["type"], "tool_use");
    }

    #[scafra::test(config(
        "ai.provider" = "compatible",
        "ai.model" = "qwen3",
        "ai.url" = "http://localhost:11434/v1",
        "ai.embeddings.url" = "http://localhost:11434/v1",
        "ai.embeddings.model" = "e5",
        "ai.embeddings.dimensions" = "2",
    ))]
    async fn servers_like_openai_are_asked_in_their_words(app: TestApp, ai: Ai, tools: Tools) {
        app.shared::<FakeAi>().use_provider();
        let http = app.shared::<FakeHttp>();
        let place = "POST /v1/chat/completions";
        let part = |delta: Value, reason: Option<&str>| json!({"choices": [{"index": 0, "delta": delta, "finish_reason": reason}]});
        let call = |id: Option<&str>, name: Option<&str>, input: &str| {
            let function = json!({"name": name, "arguments": input});
            json!({"tool_calls": [{"index": 0, "id": id, "function": function}]})
        };
        http.answer(
            "ai",
            place,
            events(&[
                part(call(Some("c1"), Some("count_items"), "{\"number\""), None),
                part(call(None, None, ": 2}"), None),
                part(json!({}), Some("tool_calls")),
            ]),
        );
        http.answer(
            "ai",
            place,
            events(&[
                part(json!({"role": "assistant", "content": ""}), None),
                part(json!({"content": "{\"mood\": 4, \"name\": null}"}), None),
                part(json!({}), Some("stop")),
                json!({"choices": [], "usage": {"prompt_tokens": 9, "completion_tokens": 3}}),
            ]),
        );
        let opinion: Opinion = ai
            .prompt("Good")
            .tools(&tools)
            .read()
            .await
            .expect("a value");
        assert_eq!(
            opinion,
            Opinion {
                mood: 4,
                name: None
            }
        );
        let body = http.sent("ai")[1].json::<Value>();
        assert_eq!(body["max_tokens"], 16_000);
        assert_eq!(body["response_format"]["json_schema"]["strict"], true);
        let call = &body["messages"][1]["tool_calls"][0];
        assert_eq!(call["function"]["arguments"], r#"{"number":2}"#);
        assert_eq!(body["messages"][2]["tool_call_id"], "c1");

        let place = "POST /v1/embeddings";
        let row = |index: u8, numbers: [f32; 2]| json!({"index": index, "embedding": numbers});
        let rows = json!({"data": [row(1, [0.0, 1.0]), row(0, [1.0, 0.0])]});
        http.answer("ai_embeddings", place, Reply::json(&rows));
        let vectors = ai.embed(["a", "b"]).await.expect("vectors");
        assert_eq!(vectors, [[1.0, 0.0], [0.0, 1.0]]);
        assert!(matches!(ai.embed_one("a").await, Err(AiError::Invalid(_))));
    }
}
