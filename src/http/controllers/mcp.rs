use base64::{Engine, engine::general_purpose::STANDARD};
use laravel::db::{self, col, values};
use laravel::http::{HeaderMap, IntoResponse, Json, Next, Request, Response};
use laravel::routing::Router;
use laravel::time::civil::DateTime;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{mcp_tools, models::User};

const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const LEGACY_VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];

pub fn routes(route: &mut Router) {
    route.get("/mcp/posts", unsupported).middleware(origin);
    route.delete("/mcp/posts", unsupported).middleware(origin);
    route
        .post("/mcp/posts", handle)
        .middleware(origin)
        .middleware(authorize);
}

async fn unsupported() -> Response {
    Response::new("")
        .with_status(405)
        .with_header("allow", "POST")
}

#[laravel::http::middleware]
async fn origin(request: Request, next: Next) -> laravel::Result<Response> {
    if let Some(origin) = request.header("origin") {
        let allowed = url::Url::parse(origin).ok().is_some_and(|origin| {
            matches!(origin.scheme(), "http" | "https")
                && (matches!(origin.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
                    || url::Url::parse(&laravel::config().app.url)
                        .is_ok_and(|app| app.origin() == origin.origin()))
        });
        if !allowed {
            return Ok(rpc_error(
                Value::Null,
                -32600,
                "Forbidden: The request origin is not allowed.",
            )
            .with_status(403));
        }
    }
    Ok(next
        .run(request)
        .await
        .with_header("cache-control", "private, no-store"))
}

#[laravel::http::middleware]
async fn authorize(request: Request, next: Next) -> laravel::Result<Response> {
    // These are PHP Sanctum's existing hashes, not a new token store or OAuth registration.
    if crate::copy_preview::enabled() {
        return Ok(Json(json!({"message":"Forbidden"}))
            .into_response()
            .with_status(403));
    }
    let Some(bearer) = request.bearer_token().filter(|value| !value.is_empty()) else {
        return Ok(unauthorized());
    };
    let (id, secret) = match bearer.split_once('|') {
        Some((id, secret)) => match id.parse::<i64>() {
            Ok(id) if id > 0 => (Some(id), secret),
            _ => return Ok(unauthorized()),
        },
        None => (None, bearer),
    };
    let mut query = db::table("personal_access_tokens")
        .filter(col("token").eq(hex::encode(Sha256::digest(secret))))
        .filter(col("tokenable_type").eq("App\\Models\\User"));
    if let Some(id) = id {
        query = query.filter(col("id").eq(id));
    }
    let Some(token) = query.into_query().select().await?.into_iter().next() else {
        return Ok(unauthorized());
    };
    if token
        .try_get::<Option<DateTime>>("expires_at")?
        .map(mcp_tools::stored_timestamp)
        .transpose()?
        .is_some_and(|expires| expires <= laravel::now().timestamp())
    {
        return Ok(unauthorized());
    }
    let Some(user) = User::query()
        .find(token.try_get::<i64>("tokenable_id")?)
        .await?
    else {
        return Ok(unauthorized());
    };
    db::table("personal_access_tokens")
        .filter(col("id").eq(token.try_get::<i64>("id")?))
        .update(values! {last_used_at: laravel::now().in_tz("Europe/Brussels")?.datetime()})
        .await?;
    if !user.admin {
        return Ok(Json(json!({"message":"Forbidden"}))
            .into_response()
            .with_status(403));
    }
    laravel::http::middleware::Throttle::per_minute(60)
        .bucket("mcp-posts")
        .by(format!("user:{}", user.id))
        .handle(request, next)
        .await
}

fn unauthorized() -> Response {
    Json(json!({"message":"Unauthenticated."}))
        .into_response()
        .with_status(401)
        .with_header(
            "www-authenticate",
            "Bearer realm=\"mcp\", error=\"invalid_token\"",
        )
}

async fn handle(headers: HeaderMap, body: String) -> laravel::Result<Response> {
    let Ok(message) = serde_json::from_str::<Value>(&body) else {
        return Ok(rpc_error(
            Value::Null,
            -32700,
            "Parse error: Invalid JSON was received by the server.",
        ));
    };
    let id = message.get("id").cloned().unwrap_or_default();
    if !message.is_object() || message["jsonrpc"] != "2.0" || !message["method"].is_string() {
        return Ok(rpc_error(
            id,
            -32600,
            "Invalid Request: Expected a JSON-RPC 2.0 object with a method.",
        ));
    }
    if message.get("id").is_none() {
        return Ok(Response::new("").with_status(202));
    }
    if !id.is_string() && !id.is_i64() {
        return Ok(rpc_error(
            id,
            -32600,
            "Invalid Request: The [id] member must be a string, number.",
        ));
    }
    let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
    if !params.is_object() && params != json!([]) {
        return Ok(rpc_error(
            id,
            -32602,
            "Invalid params: The [params] member must be an object.",
        ));
    }
    let method = message["method"].as_str().unwrap_or_default();
    let meta = &params["_meta"];
    let current = meta.get(VERSION).is_some() || meta.get(CAPABILITIES).is_some();
    let header = |name| headers.get(name).and_then(|value| value.to_str().ok());
    if current {
        for (name, expected, required) in [
            ("mcp-protocol-version", meta[VERSION].as_str(), true),
            ("mcp-method", Some(method), true),
            (
                "mcp-name",
                params["name"].as_str(),
                matches!(method, "tools/call" | "prompts/get"),
            ),
        ] {
            if (required && header(name).is_none_or(str::is_empty))
                || header(name).zip(expected).is_some_and(|(a, b)| a != b)
            {
                return Ok(rpc_error(
                    id,
                    -32020,
                    &format!("Header mismatch: The [{name}] header must match the request body."),
                ));
            }
        }
        if !meta[VERSION].is_string()
            || (!meta[CAPABILITIES].is_object() && meta[CAPABILITIES] != json!([]))
        {
            return Ok(rpc_error(
                id,
                -32602,
                "Invalid params: The request [_meta] must include protocolVersion and clientCapabilities.",
            ));
        }
        if meta[VERSION] != "2026-07-28" {
            return Ok(rpc_error(id, -32022, "Unsupported protocol version"));
        }
    } else if header("mcp-protocol-version")
        .is_some_and(|v| !v.is_empty() && !LEGACY_VERSIONS.contains(&v))
    {
        return Ok(rpc_error(id, -32022, "Unsupported protocol version"));
    }
    let capabilities = json!({"tools":{"listChanged":false},"resources":{"listChanged":false},"prompts":{"listChanged":false}});
    let info = json!({"name":"freek.dev posts","version":"1.0.0"});
    let instructions = include_str!("../../../resources/mcp-instructions.txt").trim_end();
    let mut result = match method {
        "initialize" => json!({
            "protocolVersion": params["protocolVersion"].as_str().filter(|v| LEGACY_VERSIONS.contains(v)).unwrap_or(LEGACY_VERSIONS[0]),
            "capabilities":capabilities,"serverInfo":info,"instructions":instructions,
        }),
        "server/discover" => {
            json!({"supportedVersions":["2026-07-28"],"capabilities":capabilities,"instructions":instructions})
        }
        "ping" => json!({}),
        "tools/list" => {
            if params.get("per_page").is_some_and(|value| {
                !value.is_null() && value.as_u64().is_none_or(|value| value == 0)
            }) || params
                .get("cursor")
                .is_some_and(|value| !value.is_null() && !value.is_string())
            {
                return Ok(rpc_error(id, -32602, "Invalid pagination parameters."));
            }
            let tools = mcp_tools::catalog()?;
            let offset = params["cursor"]
                .as_str()
                .and_then(|cursor| STANDARD.decode(cursor).ok())
                .and_then(|cursor| serde_json::from_slice::<Value>(&cursor).ok())
                .and_then(|cursor| cursor["offset"].as_u64())
                .and_then(|offset| usize::try_from(offset).ok())
                .unwrap_or_default()
                .min(tools.len());
            let end = (offset + params["per_page"].as_u64().unwrap_or(15).min(50) as usize)
                .min(tools.len());
            let mut page = json!({"tools":tools[offset..end]});
            if end < tools.len() {
                page["nextCursor"] =
                    json!(STANDARD.encode(serde_json::to_vec(&json!({"offset":end}))?));
            }
            page
        }
        "resources/list" => json!({"resources":[]}),
        "resources/templates/list" => json!({"resourceTemplates":[]}),
        "prompts/list" => json!({"prompts":[]}),
        "tools/call" => {
            let Some(name) = params["name"].as_str() else {
                return Ok(rpc_error(id, -32602, "Missing [name] parameter."));
            };
            let Some(tool) = mcp_tools::catalog()?
                .into_iter()
                .find(|tool| tool["name"] == name)
            else {
                return Ok(rpc_error(id, -32602, &format!("Tool [{name}] not found.")));
            };
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if !arguments.is_object() && arguments != json!([]) {
                return Ok(rpc_error(
                    id,
                    -32602,
                    "Invalid params: The [arguments] member must be an object.",
                ));
            }
            match mcp_tools::call(name, &arguments, &tool["inputSchema"]).await {
                Ok(data) => {
                    json!({"content":[{"type":"text","text":serde_json::to_string(&data)?}],"isError":false,"structuredContent":data})
                }
                Err(error) if error.status().is_client_error() => {
                    json!({"content":[{"type":"text","text":error.to_string()}],"isError":true})
                }
                Err(error) => {
                    laravel::report(error);
                    json!({"content":[{"type":"text","text":"An internal server error occurred."}],"isError":true})
                }
            }
        }
        _ => {
            return Ok(rpc_error(
                id,
                -32601,
                &format!("The method [{method}] was not found."),
            ));
        }
    };
    result["resultType"] = json!("complete");
    result["_meta"] = json!({"io.modelcontextprotocol/serverInfo":info});
    Ok(Json(json!({"jsonrpc":"2.0","id":id,"result":result})).into_response())
}

fn rpc_error(id: Value, code: i32, message: &str) -> Response {
    Json(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}))
        .into_response()
        .with_status(if code == -32601 { 404 } else { 400 })
}
