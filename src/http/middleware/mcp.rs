use laravel::db::{self, col, values};
use laravel::http::{IntoResponse, Json, Next, Request, Response};
use laravel::time::civil::DateTime;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{http::handlers::mcp::rpc_error, models::User, services::mcp};

#[laravel::http::middleware]
pub(crate) async fn origin(request: Request, next: Next) -> laravel::Result<Response> {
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
pub(crate) async fn authorize(request: Request, next: Next) -> laravel::Result<Response> {
    // These are PHP Sanctum's existing hashes, not a new token store or OAuth registration.
    if crate::preview::copy_preview::enabled() {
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
        .map(mcp::stored_timestamp)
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
