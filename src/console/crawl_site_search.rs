use laravel::console::{Console, clap};

use crate::jobs::crawl_site_search::CrawlSiteSearch;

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
        crate::preview::copy_preview::require_writable()?;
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
