use laravel::{
    console::Console,
    db::{self, values},
    stream::TryStreamExt,
};
use regex::Regex;

use crate::{http::handlers::topics, models::Post};

/// Fill missing external URLs on tweet posts from their embedded Twitter permalink.
#[laravel::console::command("blog:update-external-urls-with-tweet-permalinks")]
pub async fn update_tweet_permalinks(console: &mut Console) -> laravel::Result<()> {
    crate::preview::copy_preview::require_writable()?;
    let permalink = Regex::new(r#"https://twitter\.com/[^\"]+"#)?;
    let mut chunks = Post::query().chunk_by_id(100);
    while let Some(posts) = chunks.try_next().await? {
        let tags = topics::for_posts(&posts.iter().map(|post| post.id).collect::<Vec<_>>()).await?;
        for post in posts {
            if post
                .external_url
                .as_deref()
                .is_some_and(|url| !url.is_empty())
                || !(post
                    .shared_tweet_url
                    .as_deref()
                    .is_some_and(|url| !url.is_empty())
                    || tags
                        .get(&post.id)
                        .is_some_and(|tags| tags.iter().any(|tag| tag.name == "tweet")))
            {
                continue;
            }
            let Some(url) = post.text.as_deref().and_then(|text| permalink.find(text)) else {
                console.warn(format!(
                    "#{}: no embedded Twitter permalink, skipped",
                    post.id
                ));
                continue;
            };
            db::table("posts")
                .filter(db::col("id").eq(post.id))
                .update(values! { external_url: url.as_str() })
                .await?;
        }
    }
    console.info("All done!");
    Ok(())
}
