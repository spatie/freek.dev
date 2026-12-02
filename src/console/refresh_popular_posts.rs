use laravel::console::Console;

use crate::services::popular::refresh;

#[laravel::console::command("analytics:refresh-popular")]
pub async fn refresh_command(console: &mut Console) -> laravel::Result<()> {
    if refresh().await? {
        console.info("Refreshed popular-post cache and requested edge invalidation");
    } else {
        console.info("Popular-post refresh is already in progress");
    }
    Ok(())
}
