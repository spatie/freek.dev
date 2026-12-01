use laravel::{
    console::Console,
    db::{self, values},
    prelude::OrAbort,
    time::ToSpan,
};

use crate::{content, edge_cache::PurgeEdgeCache, models::Post};

/// Application saves call this after persisting attributes and tags. Imports deliberately do not.
pub async fn post_saved(id: i64) -> laravel::Result<()> {
    crate::copy_preview::require_writable()?;
    db::transaction(async move |_| {
        let post = Post::query().find(id).await?.or_abort(404)?;
        render_post(&post).await?;
        if let Some(series) = post.series_slug.as_deref().filter(|s| !s.is_empty()) {
            for sibling in Post::query()
                .filter(Post::series_slug.eq(series))
                .filter(Post::archived.eq(false))
                .get()
                .await?
            {
                if sibling.id != id {
                    render_post(&sibling).await?;
                }
            }
        }
        if post.published {
            publish_record(id).await?;
        } else {
            db::after_commit(async move || {
                if crate::post_images::enabled() {
                    crate::post_images::GeneratePostImage { id }
                        .dispatch()
                        .await?;
                } else {
                    invalidate().await?;
                }
                Ok(())
            })
            .await?;
        }
        Ok(())
    })
    .await
}

/// Publish immediately, setting the publication date to Brussels wall time.
pub async fn publish_post(id: i64) -> laravel::Result<()> {
    crate::copy_preview::require_writable()?;
    db::transaction(async move |_| {
        db::table("posts")
            .filter(db::col("id").eq(id))
            .update(values! {
                published: true,
                publish_date: laravel::now().in_tz("Europe/Brussels")?.datetime(),
            })
            .await?;
        post_saved(id).await
    })
    .await
}

async fn publish_record(id: i64) -> laravel::Result<()> {
    db::table("posts")
        .filter(db::col("id").eq(id))
        .filter(db::col("publish_date").is_null())
        .update(values! {
            publish_date: laravel::now().in_tz("Europe/Brussels")?.datetime(),
        })
        .await?;
    db::after_commit(async move || {
        invalidate().await?;
        if crate::post_images::enabled() {
            crate::post_images::GeneratePostImage { id }
                .dispatch()
                .await?;
        }
        if crate::social::enabled() {
            crate::social::TweetPost { id }
                .dispatch()
                .delay(20.seconds())
                .await?;
            crate::social::TootPost { id }
                .dispatch()
                .delay(20.seconds())
                .await?;
        }
        if laravel::config()
            .section::<crate::tagging::TaggingConfig>()
            .enabled
            && crate::topics::for_posts(&[id])
                .await?
                .remove(&id)
                .unwrap_or_default()
                .is_empty()
        {
            crate::tagging::GeneratePostTags { id }.dispatch().await?;
        }
        Ok(())
    })
    .await?;
    Ok(())
}

pub(crate) async fn invalidate() -> laravel::Result<()> {
    spatie_responsecache::ResponseCache::new(&laravel::config().cache.default, "blog")
        .clear()
        .await?;
    PurgeEdgeCache.dispatch().await?;
    Ok(())
}

async fn render_post(post: &Post) -> laravel::Result<()> {
    let mut text = post.text.clone().unwrap_or_default();
    if let Some(series) = post.series_slug.as_deref().filter(|s| !s.is_empty()) {
        let siblings = Post::query()
            .filter(Post::series_slug.eq(series))
            .filter(Post::archived.eq(false))
            .order_by(Post::id.asc())
            .get()
            .await?;
        let toc = laravel::view::view(
            "blog::series-toc",
            laravel::view::data! {
                current_id => post.id,
                posts => siblings.iter().map(|p| serde_json::json!({
                    "id": p.id, "path": p.path(), "title": series_title(&p.title),
                })).collect::<Vec<_>>(),
            },
        )
        .render()?;
        let next = siblings.iter().find(|p| p.id > post.id);
        let next = laravel::view::view("blog::series-next", laravel::view::data! {
            next => next.map(|p| serde_json::json!({"path": post.path(), "title": series_title(&p.title).replacen("Part", "part", 1)})),
        }).render()?;
        text = text
            .replace("[series-toc]", &format!("{toc}\n"))
            .replace("[series-next-post]", &next.to_string());
    }
    let html = if post.submitted_by_user_id.is_some() {
        spatie_markdown::MarkdownRenderer::new().to_html(&text)?
    } else {
        content::editorial(&text)?
    };
    db::table("posts")
        .filter(db::col("id").eq(post.id))
        .update(values! {html: html})
        .await?;
    Ok(())
}

fn series_title(title: &str) -> String {
    format!(
        "Part{}",
        title.split_once("part").map_or(title, |(_, after)| after)
    )
}

#[laravel::console::command("blog:publish-scheduled-posts")]
pub async fn publish_scheduled(console: &mut Console) -> laravel::Result<()> {
    crate::copy_preview::require_writable()?;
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
