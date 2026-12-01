use std::collections::HashSet;
use std::time::Duration;

use laravel::console::{Console, clap};
use laravel::db;
use laravel::prelude::*;
use laravel::queue::{Queueable, job};
use laravel::view::View;
use spatie_site_search::{SearchConfig, SiteSearch, drivers::DatabaseDriver};

use crate::{models::Post, posts};

#[derive(Clone, Default)]
pub(crate) struct CrawlConfig {
    pub allow_private_networks: bool,
}

#[laravel::query]
pub struct SearchQuery {
    #[default]
    query: String,
}

pub async fn show(Query(query): Query<SearchQuery>) -> laravel::Result<View> {
    let search = SiteSearch::with_driver(
        DatabaseDriver::new(db::default_connection()?).full_text(),
        "freek",
    )?;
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
        data! { query => query.query, posts, path => "/search", hide_bio => true },
    ))
}

#[derive(clap::Parser)]
#[command(name = "site-search:crawl")]
pub struct Crawl {
    /// Crawl in this process instead of dispatching to the queue.
    #[arg(long)]
    sync: bool,
}

#[laravel::console::command]
impl Crawl {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        crate::copy_preview::require_writable()?;
        if self.sync {
            laravel::queue::dispatch_sync(CrawlSiteSearch).await?;
            console.info("Site search index refreshed.");
        } else {
            CrawlSiteSearch.dispatch().await?;
            console.info("Site search crawl queued.");
        }
        Ok(())
    }
}

#[derive(Queueable)]
struct CrawlSiteSearch;

#[job(timeout = 30.minutes())]
impl CrawlSiteSearch {
    async fn handle(self) -> laravel::Result<()> {
        crate::copy_preview::require_writable()?;
        let app = laravel::config();
        let fetcher = spatie_crawler::HttpFetcher::builder()
            .allow_private_networks(
                matches!(
                    app.app.env,
                    laravel::config::app::Environment::Local
                        | laravel::config::app::Environment::Testing
                ) && app.section::<CrawlConfig>().allow_private_networks,
            )
            .build()?;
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
                    .fetcher(fetcher)
                    .user_agent("freek.dev site search crawler")
                    .concurrency(1)
                    .delay(Duration::from_millis(100))
            })
            .await?;
        Ok(())
    }
}
