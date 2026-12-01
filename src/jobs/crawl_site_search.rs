use std::time::Duration;

use laravel::db;
use laravel::queue::{Queueable, job};
use spatie_site_search::{SearchConfig, SiteSearch};

use crate::config::services::CrawlConfig;

#[derive(Queueable)]
pub struct CrawlSiteSearch;

#[job(name = "freek_dev::search::CrawlSiteSearch", timeout = 30.minutes())]
impl CrawlSiteSearch {
    async fn handle(self) -> laravel::Result<()> {
        crate::preview::copy_preview::require_writable()?;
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
