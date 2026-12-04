use laravel::console::Console;

#[laravel::console::command("edge-cache:purge")]
pub async fn purge(console: &mut Console) -> laravel::Result<()> {
    crate::jobs::edge_cache::request().await?;
    console.info("Requested edge cache invalidation");
    Ok(())
}
