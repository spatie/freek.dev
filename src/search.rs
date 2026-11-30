use std::collections::HashSet;
use std::time::Duration;

use laravel::console::Console;
use laravel::db;
use laravel::prelude::*;
use laravel::view::View;
use spatie_site_search::{SearchConfig, SiteSearch};

use crate::{models::Post, posts};

#[laravel::query]
pub struct SearchQuery {
    #[default]
    query: String,
}

pub async fn show(Query(query): Query<SearchQuery>) -> laravel::Result<View> {
    let search = SiteSearch::new(db::default_connection()?, "freek")?;
    let mut seen = HashSet::new();
    let mut results = Vec::new();
    if !query.query.is_empty() {
        for hit in search.query(&query.query, 40).await? {
            let url = url::Url::parse(&hit.url)?;
            let Some((id, _)) = url.path().trim_start_matches('/').split_once('-') else {
                continue;
            };
            let Ok(id) = id.parse::<i64>() else { continue };
            if !seen.insert(id) {
                continue;
            }
            if let Some(post) = Post::query()
                .filter(Post::published.eq(true))
                .filter(Post::archived.eq(false))
                .find(id)
                .await?
            {
                results.push(post);
            }
        }
    }
    let posts = posts::articles(results).await?;
    Ok(view(
        "blog::search",
        data! { query => query.query, posts, path => "/search" },
    ))
}

#[laravel::console::command("site-search:crawl")]
pub async fn crawl(console: &mut Console) -> laravel::Result<()> {
    let search = SiteSearch::new(db::default_connection()?, "freek")?;
    let config = SearchConfig::new(&laravel::config().app.url)?
        .ignore_urls([
            "/",
            "/rss",
            "/search",
            "/originals*",
            "/community*",
            "/newsletter",
            "/archive*",
            "/tags*",
        ])?
        .strip_title_suffixes([
            " - Freek Van der Herten's blog on Laravel, PHP and AI",
            " - Freek Van der Herten's blog on PHP, Laravel and JavaScript",
        ]);
    search
        .crawl(config, |crawler| {
            crawler
                .user_agent("freek.dev site search crawler")
                .concurrency(1)
                .delay(Duration::from_millis(100))
        })
        .await?;
    console.info("Site search index refreshed.");
    Ok(())
}
