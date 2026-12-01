use laravel::queue::{Queueable, job};

use crate::{jobs::edge_cache::PurgeEdgeCache, services::popular::refresh};

#[derive(Queueable)]
pub struct FetchPopularPosts;

#[job(name = "freek_dev::popular::FetchPopularPosts")]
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
