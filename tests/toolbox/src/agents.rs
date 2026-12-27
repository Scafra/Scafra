//! What an AI agent can call.

use scafra::prelude::*;
use scafra_mcp::{tool, Nothing};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Validate, Schema)]
pub struct Shelf {
    /// The number on the shelf.
    #[validate(range(min = 1, max = 9))]
    pub number: i64,
}

#[derive(Debug, Serialize, Deserialize, Schema)]
pub struct Contents {
    pub number: i64,
    pub cakes: Vec<String>,
}

#[derive(Debug, Problem)]
pub enum ShelfError {
    #[problem(status = 404, code = "no_shelf", detail = "There is no such shelf.")]
    Missing,
    #[problem(status = 500)]
    Broken,
}

#[service]
pub struct Shelves;

impl Shelves {
    fn cakes(&self, number: i64) -> Result<Vec<String>, ShelfError> {
        match number {
            1 => Ok(vec!["carrot".to_owned()]),
            2 => Err(ShelfError::Broken),
            _ => Err(ShelfError::Missing),
        }
    }
}

/// Lists the cakes on a shelf.
///
/// Shelves are counted from the door.
#[tool(read_only)]
async fn look(shelf: &Shelf, shelves: Arc<Shelves>) -> Result<Json<Contents>, ShelfError> {
    let cakes = shelves.cakes(shelf.number)?;
    Ok(Json(Contents {
        number: shelf.number,
        cakes,
    }))
}

/// Says who the caller is.
#[tool(name = "who_am_i", read_only)]
async fn caller(_: &Nothing) -> String {
    CurrentUser::current()
        .and_then(|user| user.name().map(str::to_owned))
        .unwrap_or_default()
}

/// Throws every cake away.
#[tool(destructive, roles("baker"))]
async fn clear(_: &Nothing) {}

/// Orders flour.
#[tool(idempotent, scopes("flour:order"))]
async fn order_flour(_: &Nothing) -> Json<Vec<i64>> {
    Json(vec![1, 2])
}

/// Only when the configuration says so.
#[tool(when = "bakery.open")]
async fn open_the_door(_: &Nothing) {}

#[cfg(test)]
mod tests {
    use scafra::test::{TestApp, TestResponse};
    use serde_json::{json, Value};

    const VERSION: &str = "2026-07-28";

    fn body(method: &str, mut params: Value) -> Value {
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": VERSION,
            "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1" },
        });
        json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params })
    }

    async fn send(app: &TestApp, method: &str, params: Value) -> TestResponse {
        let mut request = app
            .post("/mcp")
            .header("MCP-Protocol-Version", VERSION)
            .header("Mcp-Method", method);
        if let Some(name) = params["name"].as_str() {
            request = request.header("Mcp-Name", name);
        }
        request.json(&body(method, params)).await
    }

    async fn call(app: &TestApp, name: &str, arguments: Value) -> Value {
        let params = json!({ "name": name, "arguments": arguments });
        send(app, "tools/call", params)
            .await
            .assert_status(200)
            .json()
    }

    fn names(answer: &Value) -> Vec<&str> {
        let tools = answer["result"]["tools"].as_array().unwrap();
        tools
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect()
    }

    #[scafra::test]
    async fn an_agent_sees_what_the_user_may_call(app: TestApp) {
        app.post("/mcp").json(&json!({})).await.assert_status(401);

        let ada = app.as_user("ada");
        let answer: Value = send(&ada, "tools/list", json!({}))
            .await
            .assert_status(200)
            .json();
        assert_eq!(names(&answer), ["look", "who_am_i"]);
        assert_eq!(answer["result"]["resultType"], "complete");
        assert_eq!(answer["result"]["cacheScope"], "private");
        let look = &answer["result"]["tools"][0];
        assert_eq!(
            look["description"],
            "Lists the cakes on a shelf.\n\nShelves are counted from the door."
        );
        assert_eq!(look["annotations"]["readOnlyHint"], true);
        assert_eq!(look["inputSchema"]["type"], "object");
        let number = &look["inputSchema"]["properties"]["number"];
        assert_eq!(number["description"], "The number on the shelf.");
        assert_eq!(number["maximum"], 9);
        assert_eq!(look["outputSchema"]["required"], json!(["number", "cakes"]));

        let baker = ada
            .clone()
            .with_roles(["baker"])
            .with_scopes(["flour:order"]);
        let answer: Value = send(&baker, "tools/list", json!({})).await.json();
        assert_eq!(names(&answer), ["clear", "look", "order_flour", "who_am_i"]);

        // Not listed is also not callable.
        let refused = call(&ada, "clear", json!({})).await;
        assert_eq!(refused["error"]["code"], -32602);
        let unknown = call(&ada, "nothing", json!({})).await;
        assert_eq!(unknown["error"]["message"], "unknown tool: nothing");
        assert_eq!(refused["error"]["message"], "unknown tool: clear");
        let allowed = call(&baker, "clear", json!({})).await;
        assert_eq!(allowed["result"]["isError"], false);
    }

    #[scafra::test]
    async fn a_call_runs_as_the_user_and_is_checked(app: TestApp) {
        let ada = app.as_user("ada");
        let answer = call(&ada, "look", json!({ "number": 1 })).await;
        let result = &answer["result"];
        assert_eq!(
            result["structuredContent"],
            json!({ "number": 1, "cakes": ["carrot"] })
        );
        assert_eq!(result["isError"], false);
        assert_eq!(result["content"][0]["type"], "text");

        let who = call(&ada, "who_am_i", json!({})).await;
        assert_eq!(who["result"]["content"][0]["text"], "ada");

        let text = |answer: &Value| {
            assert_eq!(answer["result"]["isError"], true, "{answer}");
            answer["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let outside = call(&ada, "look", json!({ "number": 10 })).await;
        assert!(text(&outside).starts_with("number: "), "{outside}");
        let wrong = call(&ada, "look", json!({ "number": "one" })).await;
        assert!(text(&wrong).contains("invalid type"), "{wrong}");
        let extra = call(&ada, "who_am_i", json!({ "name": "bo" })).await;
        assert!(text(&extra).contains("unknown field"), "{extra}");
        let missing = call(&ada, "look", json!({ "number": 3 })).await;
        assert!(
            text(&missing).contains("There is no such shelf."),
            "{missing}"
        );
        assert!(text(&missing).contains("no_shelf"));
        let broken = text(&call(&ada, "look", json!({ "number": 2 })).await);
        assert!(!broken.contains("Broken"), "{broken}");

        // A list has no object for the structured part.
        let buyer = ada.with_scopes(["flour:order"]);
        let list = call(&buyer, "order_flour", json!({})).await;
        assert_eq!(list["result"]["content"][0]["text"], "[1,2]");
        assert!(list["result"].get("structuredContent").is_none());
    }

    #[scafra::test]
    async fn the_current_protocol_needs_headers_that_match(app: TestApp) {
        let ada = app.as_user("ada");
        let answer: Value = send(&ada, "server/discover", json!({}))
            .await
            .assert_status(200)
            .json();
        let result = &answer["result"];
        assert_eq!(result["supportedVersions"][0], VERSION);
        assert!(result["capabilities"]["tools"].is_object());
        assert_eq!(
            result["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
            "toolbox"
        );

        let without = ada.post("/mcp").json(&body("tools/list", json!({}))).await;
        assert_eq!(
            without.assert_status(400).json::<Value>()["error"]["code"],
            -32020
        );
        let other = ada
            .post("/mcp")
            .header("MCP-Protocol-Version", VERSION)
            .header("Mcp-Method", "tools/call")
            .header("Mcp-Name", "look")
            .json(&body("tools/call", json!({ "name": "who_am_i" })))
            .await;
        assert_eq!(
            other.assert_status(400).json::<Value>()["error"]["code"],
            -32020
        );

        let mut future = body("tools/list", json!({}));
        future["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"] = json!("2030-01-01");
        let future = ada
            .post("/mcp")
            .header("MCP-Protocol-Version", "2030-01-01")
            .header("Mcp-Method", "tools/list")
            .json(&future)
            .await;
        let error = &future.assert_status(400).json::<Value>()["error"];
        assert_eq!(error["code"], -32022);
        assert_eq!(error["data"]["requested"], "2030-01-01");

        let unknown = send(&ada, "prompts/list", json!({}))
            .await
            .assert_status(404);
        assert_eq!(unknown.json::<Value>()["error"]["code"], -32601);
        ada.get("/mcp").await.assert_status(405);
        let several = ada
            .post("/mcp")
            .json(&json!([body("tools/list", json!({}))]))
            .await;
        several.assert_status(400);
        let foreign = ada.post("/mcp").header("Origin", "https://evil.example");
        foreign
            .json(&body("tools/list", json!({})))
            .await
            .assert_status(403);
    }

    #[scafra::test]
    async fn earlier_versions_begin_with_a_greeting(app: TestApp) {
        let ada = app.as_user("ada");
        let hello = |version: &str| {
            json!({
                "jsonrpc": "2.0", "id": "a", "method": "initialize",
                "params": {
                    "protocolVersion": version, "capabilities": {},
                    "clientInfo": { "name": "test", "version": "1" },
                },
            })
        };
        for (asked, given) in [("2025-06-18", "2025-06-18"), ("2024-11-05", "2025-11-25")] {
            let answer = ada
                .post("/mcp")
                .json(&hello(asked))
                .await
                .assert_status(200);
            let answer = answer.json::<Value>();
            assert_eq!(answer["id"], "a");
            assert_eq!(answer["result"]["protocolVersion"], given);
            assert_eq!(answer["result"]["serverInfo"]["name"], "toolbox");
        }
        let ready = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        ada.post("/mcp").json(&ready).await.assert_status(202);
        let ask = |method: &str, params: Value| {
            let body = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
            ada.post("/mcp")
                .header("MCP-Protocol-Version", "2025-06-18")
                .json(&body)
        };
        let list: Value = ask("tools/list", json!({})).await.assert_status(200).json();
        assert_eq!(names(&list), ["look", "who_am_i"]);
        assert!(list["result"].get("resultType").is_none());
        let params = json!({ "name": "look", "arguments": { "number": 1 } });
        let call: Value = ask("tools/call", params).await.json();
        assert_eq!(call["result"]["structuredContent"]["number"], 1);
        ask("ping", json!({})).await.assert_status(200);
    }

    #[scafra::test(config(
        "mcp.address" = "https://bakery.example.com/",
        "mcp.authorization_server" = "https://login.example.com",
        "bakery.open" = "true"
    ))]
    async fn an_agent_finds_out_where_to_sign_in(app: TestApp) {
        let answer = app.get("/.well-known/oauth-protected-resource/mcp").await;
        let answer: Value = answer.assert_status(200).json();
        assert_eq!(answer["resource"], "https://bakery.example.com/mcp");
        assert_eq!(
            answer["authorization_servers"][0],
            "https://login.example.com"
        );

        let ada = app.as_user("ada");
        let list: Value = send(&ada, "tools/list", json!({})).await.json();
        assert!(names(&list).contains(&"open_the_door"));
        let own = ada
            .post("/mcp")
            .header("Origin", "https://bakery.example.com");
        own.json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
            .await
            .assert_status(200);
    }
}
