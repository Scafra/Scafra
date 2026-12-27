//! The messages of the protocol, without the network.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use scafra::{web::axum::http::HeaderMap, CurrentUser};
use serde_json::{json, Map, Value};

use crate::{McpSettings, Tools};

/// Each request says everything about itself.
pub const CURRENT: &str = "2026-07-28";
/// These begin with `initialize`. The newest is offered to a client that asks
/// for one that is not known.
pub const EARLIER: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26"];

const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const SERVER: &str = "io.modelcontextprotocol/serverInfo";

const INVALID_REQUEST: i64 = -32600;
const UNKNOWN_METHOD: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const NOT_JSON: i64 = -32700;
const HEADER_MISMATCH: i64 = -32020;
const UNSUPPORTED_VERSION: i64 = -32022;

/// Name and version of the application.
#[derive(Debug, Clone, Copy)]
pub struct Server<'a> {
    /// The name in `Cargo.toml`.
    pub name: &'a str,
    /// The version in `Cargo.toml`.
    pub version: &'a str,
}

/// The status, and the body unless there is nothing to say.
pub type Reply = (u16, Option<Value>);

fn failure(status: u16, id: &Value, code: i64, message: &str) -> Reply {
    let error = json!({ "code": code, "message": message });
    (
        status,
        Some(json!({ "jsonrpc": "2.0", "id": id, "error": error })),
    )
}

fn success(id: &Value, result: Value) -> Reply {
    (
        200,
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result })),
    )
}

/// Answers one message.
pub async fn answer(
    server: Server<'_>,
    settings: &McpSettings,
    tools: &Tools,
    headers: &HeaderMap,
    body: &[u8],
) -> Reply {
    let Ok(message) = serde_json::from_slice::<Value>(body) else {
        return failure(400, &Value::Null, NOT_JSON, "the body is not JSON");
    };
    let method = message["method"].as_str();
    let (Some(method), Some("2.0")) = (method, message["jsonrpc"].as_str()) else {
        return failure(
            400,
            &Value::Null,
            INVALID_REQUEST,
            "send one JSON-RPC request",
        );
    };
    let id = match message.get("id") {
        // Nothing that a client reports is of interest.
        None => return (202, None),
        Some(id @ (Value::String(_) | Value::Number(_))) => id,
        Some(_) => return failure(400, &Value::Null, INVALID_REQUEST, "`id` is not valid"),
    };
    let params = &message["params"];
    let named = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let version = params["_meta"][VERSION].as_str();
    let header = named("mcp-protocol-version");

    if version.is_none() && header != Some(CURRENT) {
        if let Some(header) = header.filter(|header| !EARLIER.contains(header)) {
            return unsupported(id, header);
        }
        return earlier(server, settings, tools, id, method, params).await;
    }

    // Something on the way may have decided by the headers.
    let wanted = match method {
        "tools/call" => Some(params["name"].as_str().unwrap_or_default()),
        _ => None,
    };
    for (header, value) in [
        ("MCP-Protocol-Version", version),
        ("Mcp-Method", Some(method)),
        ("Mcp-Name", wanted),
    ] {
        let sent = named(header).and_then(decoded);
        if (value.is_some() || header == "MCP-Protocol-Version") && sent.as_deref() != value {
            let text = format!("`{header}` is missing, or says something else than the body");
            return failure(400, id, HEADER_MISMATCH, &text);
        }
    }
    if let Some(version) = version.filter(|version| *version != CURRENT) {
        return unsupported(id, version);
    }

    let mut result = match method {
        "server/discover" => {
            let mut result = about(settings);
            let versions = std::iter::once(&CURRENT).chain(EARLIER);
            result["supportedVersions"] = json!(versions.collect::<Vec<_>>());
            remember(&mut result);
            result
        }
        "tools/list" => {
            let mut result = json!({ "tools": tools.list(CurrentUser::current().as_ref()) });
            remember(&mut result);
            result
        }
        "tools/call" => match call(tools, params).await {
            Ok(result) => result,
            Err(message) => return failure(200, id, INVALID_PARAMS, &message),
        },
        _ => return failure(404, id, UNKNOWN_METHOD, "this server has no such method"),
    };
    result["resultType"] = json!("complete");
    result["_meta"] = json!({ SERVER: { "name": server.name, "version": server.version } });
    success(id, result)
}

/// The versions with a greeting. It is not remembered: nothing depends on it.
async fn earlier(
    server: Server<'_>,
    settings: &McpSettings,
    tools: &Tools,
    id: &Value,
    method: &str,
    params: &Value,
) -> Reply {
    let result = match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str();
            let version = EARLIER.iter().find(|version| Some(**version) == asked);
            let mut result = about(settings);
            result["protocolVersion"] = json!(version.unwrap_or(&EARLIER[0]));
            result["serverInfo"] = json!({ "name": server.name, "version": server.version });
            result
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools.list(CurrentUser::current().as_ref()) }),
        "tools/call" => match call(tools, params).await {
            Ok(result) => result,
            Err(message) => return failure(200, id, INVALID_PARAMS, &message),
        },
        _ => return failure(200, id, UNKNOWN_METHOD, "this server has no such method"),
    };
    success(id, result)
}

fn unsupported(id: &Value, asked: &str) -> Reply {
    let versions = std::iter::once(&CURRENT).chain(EARLIER).collect::<Vec<_>>();
    let error = json!({
        "code": UNSUPPORTED_VERSION,
        "message": "this version of the protocol is not supported",
        "data": { "supported": versions, "requested": asked },
    });
    (
        400,
        Some(json!({ "jsonrpc": "2.0", "id": id, "error": error })),
    )
}

fn about(settings: &McpSettings) -> Value {
    let mut about = json!({ "capabilities": { "tools": {} } });
    if let Some(instructions) = &settings.instructions {
        about["instructions"] = json!(instructions);
    }
    about
}

/// The tools depend on who asks, so nobody else may get the answer.
fn remember(result: &mut Value) {
    result["ttlMs"] = json!(60_000);
    result["cacheScope"] = json!("private");
}

async fn call(tools: &Tools, params: &Value) -> Result<Value, String> {
    let name = params["name"].as_str().unwrap_or_default();
    let input = match params.get("arguments") {
        None | Some(Value::Null) => Value::Object(Map::new()),
        Some(input @ Value::Object(_)) => input.clone(),
        Some(_) => return Err("`arguments` is not an object".to_owned()),
    };
    tools
        .call(name, input)
        .await
        .ok_or_else(|| format!("unknown tool: {name}"))
}

/// A header with other characters than ASCII is `=?base64?...?=`.
fn decoded(value: &str) -> Option<String> {
    let inside = value
        .strip_prefix("=?base64?")
        .and_then(|value| value.strip_suffix("?="));
    match inside {
        None => Some(value.to_owned()),
        Some(inside) => String::from_utf8(STANDARD.decode(inside).ok()?).ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_in_headers_are_decoded() {
        assert_eq!(decoded("find_order").as_deref(), Some("find_order"));
        assert_eq!(decoded("=?base64?ZsO4?=").as_deref(), Some("fø"));
        assert_eq!(decoded("=?base64?*?="), None);
    }
}
