use std::{collections::HashMap, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use laravel::time::ToSpan;
use spatie_analytics::{Analytics, Config, Period};

use crate::{config::services::AnalyticsConfig, models::Post};

const CACHE_KEY: &str = "freekdev.popular-posts.v1";
const REFRESHED_SLOT: &str = "freekdev.popular-posts.refreshed-slot";

pub(crate) async fn refresh_if_due() -> laravel::Result<()> {
    if crate::preview::copy_preview::enabled()
        || laravel::config()
            .section::<AnalyticsConfig>()
            .property_id
            .is_empty()
    {
        return Ok(());
    }
    let cache = laravel::cache::store("database")?;
    if cache.get::<String>(REFRESHED_SLOT).await? == Some(refresh_slot()?)
        || !cache
            .add("freekdev.popular-posts.attempt", true, 5.minutes())
            .await?
    {
        return Ok(());
    }
    refresh().await?;
    Ok(())
}

fn refresh_slot() -> laravel::Result<String> {
    let now = laravel::now().with_time_zone(laravel::time::tz::TimeZone::get("Europe/Brussels")?);
    Ok(if now.hour() < 4 {
        format!("{}-16", now.date().checked_sub(1.day())?)
    } else {
        format!("{}-{}", now.date(), if now.hour() < 16 { 4 } else { 16 })
    })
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
    let ids = laravel::cache::store("database")?
        .get::<Vec<i64>>(CACHE_KEY)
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

pub(crate) async fn refresh() -> laravel::Result<bool> {
    crate::preview::copy_preview::require_writable()?;
    let refreshed = laravel::cache::store("database")?
        .lock("freekdev.popular-posts.refresh", 3.minutes())
        .get(async || {
            // Finish or cancel before the shared lease can be claimed by another process.
            laravel::task::timeout(2.minutes(), refresh_ranking()).await??;
            Ok(())
        })
        .await?;
    Ok(refreshed.is_some())
}

async fn refresh_ranking() -> laravel::Result<()> {
    let slot = refresh_slot()?;
    let client = laravel::container::resolve::<Analytics>().await?;
    let client = (*client).clone().with_cache(
        laravel::cache::store("database")?,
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
        laravel::cache::store("database")?
            .put(CACHE_KEY, order, 1.day())
            .await?;
        spatie_responsecache::ResponseCache::new("database", "blog")
            .clear()
            .await?;
    }
    crate::jobs::edge_cache::request().await?;
    laravel::cache::store("database")?
        .put(REFRESHED_SLOT, slot, 2.days())
        .await?;
    Ok(())
}
