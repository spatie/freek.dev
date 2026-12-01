use laravel::console::Console;

use crate::{jobs::edge_cache::PurgeEdgeCache, services::popular::refresh};

#[laravel::console::command("analytics:refresh-popular")]
pub async fn refresh_command(console: &mut Console) -> laravel::Result<()> {
    refresh().await?;
    PurgeEdgeCache.dispatch().await?;
    console.info("Refreshed popular-post cache; queued edge purge");
    Ok(())
}
