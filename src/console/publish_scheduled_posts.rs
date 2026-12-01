use laravel::{console::Console, db};

use crate::{models::Post, services::publication::publish_post};

#[laravel::console::command("blog:publish-scheduled-posts")]
pub async fn publish_scheduled(console: &mut Console) -> laravel::Result<()> {
    crate::preview::copy_preview::require_writable()?;
    let mut count = 0;
    for candidate in Post::query()
        .filter(Post::published.eq(false))
        .filter(Post::publish_date.is_not_null())
        .order_by(Post::id.asc())
        .get()
        .await?
    {
        let published = db::transaction(async move |_| {
            let Some(post) = Post::query()
                .filter(Post::id.eq(candidate.id))
                .lock_for_update()
                .first()
                .await?
            else {
                return Ok(false);
            };
            if post.published
                || post
                    .publication_time()?
                    .is_none_or(|date| date.timestamp() > laravel::now().timestamp())
            {
                return Ok(false);
            }
            publish_post(post.id).await?;
            Ok(true)
        })
        .await?;
        count += usize::from(published);
    }
    console.info(format!("Published {count} scheduled posts"));
    Ok(())
}
