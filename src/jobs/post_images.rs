use laravel::{
    container::Inject,
    queue::{Attempt, Queueable, job},
};
use spatie_og_image::{GenerateOgImageJob, OgImage};

use crate::{
    models::Post,
    services::post_images::{enabled, template},
};

#[derive(Queueable)]
pub struct GenerateCachedImage {
    pub filename: String,
    pub owner: String,
}

#[job(name = "blog.generate-og-image", queue = "og-images", retry_for = 7.days(), max_errors = 3, backoff = [60.seconds(), 10.minutes(), 1.hours()], timeout = 2.minutes())]
impl GenerateCachedImage {
    async fn handle(self, service: Inject<OgImage>, attempt: &Attempt) -> laravel::Result<()> {
        crate::preview::copy_preview::require_writable()?;
        if !enabled() {
            return GenerateOgImageJob {
                filename: self.filename,
                owner: self.owner,
            }
            .release_pending()
            .await;
        }
        GenerateOgImageJob {
            filename: self.filename,
            owner: self.owner,
        }
        .run(&service, attempt)
        .await
    }
    async fn failed(self) -> laravel::Result<()> {
        GenerateOgImageJob {
            filename: self.filename,
            owner: self.owner,
        }
        .release_pending()
        .await
    }
}

#[derive(Queueable)]
pub struct GeneratePostImage {
    pub id: i64,
}

#[job(name = "blog.generate-post-image", queue = "og-images", retry_for = 1.days(), max_errors = 3, backoff = [60.seconds(), 10.minutes(), 1.hours()], timeout = 2.minutes())]
impl GeneratePostImage {
    async fn handle(self, service: Inject<OgImage>, attempt: &Attempt) -> laravel::Result<()> {
        crate::preview::copy_preview::require_writable()?;
        if !enabled() {
            return Ok(());
        }
        let Some(post) = Post::query().find(self.id).await? else {
            return Ok(());
        };
        let tags = crate::http::handlers::topics::for_posts(&[post.id])
            .await?
            .remove(&post.id)
            .unwrap_or_default();
        let template = template(&post, &tags)?;
        if template.is_empty() {
            if !post.published {
                crate::services::publication::invalidate().await?;
            }
            return Ok(());
        }
        let page_url = format!(
            "{}{}{}",
            laravel::config().app.url.trim_end_matches('/'),
            post.path(),
            if post.published {
                String::new()
            } else {
                format!("?preview_secret={}", post.preview_secret)
            }
        );
        // Prepare the same trusted card locally: workers need not fetch private draft URLs.
        let html = format!(
            "<!doctype html><html><head></head><body>{}</body></html>",
            template
        );
        let page = service.prepare(&page_url, &html, None).await?;
        let image = page
            .image
            .ok_or_else(|| laravel::Error::msg("Post has no OG template"))?;
        match service.generate(&image.filename).await {
            Err(spatie_og_image::Error::RetryAfter(delay)) => {
                attempt.release(delay);
                return Ok(());
            }
            result => result?,
        }
        if !post.published {
            crate::services::publication::invalidate().await?;
        }
        Ok(())
    }
}
