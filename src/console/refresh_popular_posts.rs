use laravel::console::Console;

use crate::{jobs::edge_cache::PurgeEdgeCache, services::popular::refresh};

#[laravel::console::command("analytics:refresh-popular")]
pub async fn refresh_command(console: &mut Console) -> laravel::Result<()> {
    refresh().await?;
    PurgeEdgeCache.dispatch_sync().await?;
    console.info("Refreshed popular-post cache and purged the edge");
    Ok(())
}
