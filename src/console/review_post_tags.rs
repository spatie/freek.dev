use laravel::{console::Console, stream::TryStreamExt};
use spatie_tags::{HasTags, Tags};

use crate::{config::services::TaggingConfig, http::handlers::topics, jobs::tagging, models::Post};

/// Review and update published post tags using AI, synchronously.
#[laravel::console::command("app:review-post-tags")]
pub async fn review(
    #[arg(long)] dry_run: bool,
    #[arg(long)] post: Option<i64>,
    console: &mut Console,
) -> laravel::Result<()> {
    crate::preview::copy_preview::require_writable()?;
    let config = laravel::config();
    let mut query = Post::query().filter(Post::published.eq(true) & Post::archived.eq(false));
    if let Some(id) = post {
        query = query.filter(Post::id.eq(id));
    }
    let mut chunks = query.chunk_by_id(100);
    let mut changed = 0;
    while let Some(posts) = chunks.try_next().await? {
        for post in posts {
            let result: laravel::Result<()> = async {
                let mut current: Vec<_> = topics::for_posts(&[post.id])
                    .await?
                    .remove(&post.id)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|tag| tag.name)
                    .collect();
                current.sort();
                let mut suggested =
                    suggest_with_retry(&post, config.section::<TaggingConfig>(), console).await?;
                suggested.truncate(5);
                suggested.sort();
                if current == suggested {
                    return Ok(());
                }
                console.warn(format!("#{}: {}", post.id, post.title));
                console.line(format!("  Current:   {}", current.join(", ")));
                console.line(format!("  Suggested: {}", suggested.join(", ")));
                if !dry_run {
                    let names: Vec<_> = suggested.iter().map(String::as_str).collect();
                    post.taggable()
                        .sync_names(&Tags::new("en")?, &names, None)
                        .await?;
                }
                changed += 1;
                Ok(())
            }
            .await;
            if let Err(error) = result {
                console.error(format!("#{}: {} — skipped ({error})", post.id, post.title));
            }
        }
    }
    console.info(format!(
        "Done. {changed} post(s) {}",
        if dry_run {
            "would be updated."
        } else {
            "updated."
        }
    ));
    Ok(())
}

async fn suggest_with_retry(
    post: &Post,
    config: &TaggingConfig,
    console: &mut Console,
) -> laravel::Result<Vec<String>> {
    let mut attempt = 1;
    loop {
        match tagging::suggest(post, config).await {
            Ok(tags) => return Ok(tags),
            Err(error) => {
                let response = error
                    .downcast_ref::<laravel::http::client::Error>()
                    .and_then(|error| error.response());
                let Some(response) =
                    response.filter(|response| response.status() == 429 && attempt < 3)
                else {
                    return Err(error);
                };
                let seconds = response
                    .header("retry-after")
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(60);
                console.warn(format!("Rate limited — waiting {seconds}s..."));
                tokio::time::sleep(std::time::Duration::from_secs(seconds)).await;
                attempt += 1;
            }
        }
    }
}
