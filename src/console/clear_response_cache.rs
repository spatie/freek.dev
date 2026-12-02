use laravel::console::Console;

#[laravel::console::command("responsecache:clear")]
pub async fn clear(console: &mut Console) -> laravel::Result<()> {
    spatie_responsecache::ResponseCache::new("database", "blog")
        .clear()
        .await?;
    console.info("Cleared blog response cache");
    Ok(())
}
