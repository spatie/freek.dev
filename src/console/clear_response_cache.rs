use laravel::console::Console;

#[laravel::console::command("responsecache:clear")]
pub async fn clear(console: &mut Console) -> laravel::Result<()> {
    spatie_responsecache::ResponseCache::new(&laravel::config().cache.default, "blog")
        .clear()
        .await?;
    console.info("Cleared blog response cache");
    Ok(())
}
