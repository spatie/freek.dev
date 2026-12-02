use laravel::console::Console;

/// Generate published post embeddings inline using OpenAI (paid, explicit opt-in).
#[laravel::console::command("app:generate-embeddings")]
pub async fn generate(
    /// Regenerate existing embeddings as well as missing ones.
    #[arg(long)]
    force: bool,
    /// Process at most this many posts.
    #[arg(long)]
    limit: Option<u64>,
    /// Count selected posts without API calls or writes.
    #[arg(long)]
    dry_run: bool,
    console: &mut Console,
) -> laravel::Result<()> {
    let (count, input_tokens) =
        crate::services::embeddings::generate(force, limit, dry_run).await?;
    if dry_run {
        console.info(format!(
            "Would generate embeddings for {count} posts; no API calls or writes"
        ));
    } else {
        console.info(format!(
            "Generated embeddings for {count} posts; {input_tokens} input tokens reported by OpenAI"
        ));
    }
    Ok(())
}

/// Compute five related posts by cosine similarity, inline without paid API calls.
#[laravel::console::command("app:compute-related-posts")]
pub async fn compute(console: &mut Console) -> laravel::Result<()> {
    let count = crate::services::embeddings::compute_related().await?;
    console.info(format!("Computed related posts for {count} posts"));
    Ok(())
}
