use laravel::db::{self, col, values};
use laravel::http::client;
use laravel::queue::{Queueable, job};
use laravel::time::ToSpan;

use crate::config::services::EdgeCacheConfig;

// Cloud silently ignores identical purges inside one minute, including successful HTTP responses.
const COOLDOWN_SECONDS: i64 = 65;
const REQUEST_SECONDS: i64 = 10;

#[derive(Queueable)]
pub struct PurgeEdgeCache;

#[job(name = "freek_dev::edge_cache::PurgeEdgeCache")]
impl PurgeEdgeCache {
    async fn handle(self) -> laravel::Result<()> {
        request().await
    }
}

pub(crate) async fn request() -> laravel::Result<()> {
    crate::preview::copy_preview::require_writable()?;
    let config = laravel::config();
    let available_at = laravel::now().timestamp().as_second() + COOLDOWN_SECONDS;
    for (url, _, _) in targets(config.section::<EdgeCacheConfig>()) {
        db::table("rust_edge_invalidations")
            .upsert(
                values! { target: url, generation: 1_i64, purged_generation: 0_i64, available_at: available_at },
                ["target"],
                values! {
                    available_at: db::raw!("CASE WHEN rust_edge_invalidations.generation = rust_edge_invalidations.purged_generation THEN {available_at} ELSE rust_edge_invalidations.available_at END"),
                    generation: col("rust_edge_invalidations.generation") + 1_i64,
                },
            )
            .await?;
    }
    Ok(())
}

pub(crate) async fn retry_pending() -> laravel::Result<()> {
    if crate::preview::copy_preview::enabled() {
        return Ok(());
    }
    let config = laravel::config();
    for (url, token, body) in targets(config.section::<EdgeCacheConfig>()) {
        if let Err(error) = purge(&url, token, body).await {
            laravel::report(error);
        }
    }
    Ok(())
}

async fn purge(url: &str, token: &str, body: serde_json::Value) -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    let pending = db::table("rust_edge_invalidations")
        .use_write_connection()
        .filter(col("target").eq(url))
        .filter(col("generation").gt(col("purged_generation")))
        .filter(col("available_at").le(now));
    let Some((generation, available_at)) = pending
        .clone()
        .select(["generation", "available_at"])
        .first::<(i64, i64)>()
        .await?
    else {
        return Ok(());
    };
    let owner = laravel::str::uuid().to_string();
    // A crashed claimant leaves enough time for its HTTP deadline and the provider cooldown.
    let reserved_until = now + REQUEST_SECONDS + COOLDOWN_SECONDS;
    if pending
        .filter(col("generation").eq(generation))
        .filter(col("available_at").eq(available_at))
        .update(values! { available_at: reserved_until, owner: &owner })
        .await?
        == 0
    {
        return Ok(());
    }

    let result = client::post(url)
        .token(token)
        .accept_json()
        .json(body)
        .timeout(REQUEST_SECONDS.seconds())
        .ensure_successful()
        .send()
        .await;
    let available_at = laravel::now().timestamp().as_second() + COOLDOWN_SECONDS;
    let mut updates = values! { available_at: available_at, owner: None::<String> };
    if result.is_ok() {
        // Never acknowledge an edit committed while the external request was in flight.
        updates = updates.set("purged_generation", generation);
    }
    db::table("rust_edge_invalidations")
        .filter(col("target").eq(url))
        .filter(col("owner").eq(owner))
        .update(updates)
        .await?;
    result?;
    Ok(())
}

fn targets(settings: &EdgeCacheConfig) -> Vec<(String, &str, serde_json::Value)> {
    let mut targets = Vec::new();
    if !settings.cloud_token.is_empty() && !settings.cloud_environment.is_empty() {
        targets.push((
            format!(
                "https://cloud.laravel.com/api/environments/{}/purge-edge-cache",
                settings.cloud_environment
            ),
            settings.cloud_token.as_str(),
            serde_json::json!({}),
        ));
    }
    if !settings.cloudflare_token.is_empty() && !settings.cloudflare_zone.is_empty() {
        targets.push((
            format!(
                "https://api.cloudflare.com/client/v4/zones/{}/purge_cache",
                settings.cloudflare_zone
            ),
            settings.cloudflare_token.as_str(),
            serde_json::json!({"purge_everything": true}),
        ));
    }
    targets
}
