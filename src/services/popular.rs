use std::{collections::HashMap, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use laravel::{
    console::Console,
    queue::{Queueable, job},
    time::ToSpan,
};
use spatie_analytics::{Analytics, Config, Period};

use crate::{edge_cache::PurgeEdgeCache, models::Post};

const CACHE_KEY: &str = "freekdev.popular-posts.v1";

#[derive(Clone)]
pub struct AnalyticsConfig {
    pub property_id: String,
    pub credentials: Option<String>,
    pub credentials_path: String,
}

pub fn client(settings: &AnalyticsConfig) -> laravel::Result<Analytics> {
    let config =
        Config::new(&settings.property_id).map_err(|error| laravel::Error::new(500, error))?;
    let client = if let Some(encoded) = &settings.credentials {
        let bytes = STANDARD.decode(encoded)?;
        Analytics::from_service_account_json(config, std::str::from_utf8(&bytes)?)
    } else {
        Analytics::from_service_account_file(config, &settings.credentials_path)
    };
    client.map_err(|error| laravel::Error::new(500, error))
}

pub async fn posts(limit: usize) -> laravel::Result<Vec<Post>> {
    let ids = laravel::cache::get::<Vec<i64>>(CACHE_KEY)
        .await?
        .unwrap_or_default();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut posts = Post::query()
        .filter(Post::id.is_in(&ids))
        .filter(Post::published.eq(true))
        .filter(Post::archived.eq(false))
        .get()
        .await?;
    posts.sort_by_key(|post| ids.iter().position(|id| *id == post.id));
    posts.truncate(limit);
    Ok(posts)
}

async fn refresh() -> laravel::Result<()> {
    crate::copy_preview::require_writable()?;
    let client = laravel::container::resolve::<Analytics>().await?;
    let client = (*client).clone().with_cache(
        laravel::cache::store(&laravel::config().cache.default)?,
        Duration::from_secs(3600),
    );
    let today = laravel::now()
        .with_time_zone(laravel::time::tz::TimeZone::get("Europe/Brussels")?)
        .date();
    let pages = client
        .fetch_most_visited_pages(
            Period::days(30, today).map_err(|error| laravel::Error::new(500, error))?,
            200,
            0,
        )
        .await
        .map_err(|error| laravel::Error::new(502, error))?;
    let mut counts = HashMap::<i64, u64>::new();
    let mut order = Vec::new();
    for page in pages {
        let absolute = if page.full_page_url.contains("://") {
            page.full_page_url
        } else {
            format!("https://{}", page.full_page_url)
        };
        let id = url::Url::parse(&absolute).ok().and_then(|url| {
            let (id, _) = url.path().trim_start_matches('/').split_once('-')?;
            if !id.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            id.parse::<i64>().ok()
        });
        if let Some(id) = id {
            if !counts.contains_key(&id) {
                order.push(id);
            }
            let count = counts.entry(id).or_default();
            *count = count
                .checked_add(page.screen_page_views)
                .ok_or_else(|| laravel::Error::msg("Popular-post view count overflow"))?;
        }
    }
    // Analytics includes archived published posts; public rendering filters them independently.
    let published: std::collections::HashSet<_> = Post::query()
        .filter(Post::id.is_in(&order))
        .filter(Post::published.eq(true))
        .get()
        .await?
        .into_iter()
        .map(|post| post.id)
        .collect();
    order.retain(|id| published.contains(id));
    order.sort_by_key(|id| std::cmp::Reverse(counts[id]));
    order.truncate(50);
    if !order.is_empty() {
        laravel::cache::put(CACHE_KEY, order, 1.day()).await?;
        spatie_responsecache::ResponseCache::new(&laravel::config().cache.default, "blog")
            .clear()
            .await?;
    }
    Ok(())
}

#[derive(Queueable)]
pub struct FetchPopularPosts;

#[job]
impl FetchPopularPosts {
    async fn handle(self) -> laravel::Result<()> {
        // Like the source job, keep the last good IDs until their TTL and report provider failures.
        if let Err(error) = refresh().await {
            laravel::report(error);
        }
        PurgeEdgeCache.dispatch_sync().await?;
        Ok(())
    }
}

#[laravel::console::command("analytics:refresh-popular")]
pub async fn refresh_command(console: &mut Console) -> laravel::Result<()> {
    refresh().await?;
    PurgeEdgeCache.dispatch_sync().await?;
    console.info("Refreshed popular-post cache and purged the edge");
    Ok(())
}
