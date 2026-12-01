use laravel::container::Inject;
use spatie_og_image::OgImage;

use crate::{
    models::Post,
    services::post_images::{STATIC_PATHS, enabled, template},
};

#[laravel::console::command("app:preheat-og-images")]
pub async fn preheat(
    console: &mut laravel::console::Console,
    service: Inject<OgImage>,
) -> laravel::Result<()> {
    crate::preview::copy_preview::require_writable()?;
    if !enabled() {
        return Err(laravel::Error::msg(
            "OG preheating requires explicit capture opt-in",
        ));
    }
    let posts = Post::query()
        .filter(Post::published.eq(true))
        .filter(Post::archived.eq(false))
        .order_by(Post::publish_date.desc())
        .order_by(Post::id.desc())
        .get()
        .await?;
    let tags = crate::http::handlers::topics::for_posts(
        &posts.iter().map(|post| post.id).collect::<Vec<_>>(),
    )
    .await?;
    let mut paths = Vec::new();
    for post in posts {
        if template(&post, tags.get(&post.id).map_or(&[], Vec::as_slice))?.is_empty() {
            continue;
        }
        paths.push(post.path());
    }
    paths.extend(STATIC_PATHS.iter().map(|path| (*path).to_owned()));
    console.info(format!("Preparing OG images for {} URLs...", paths.len()));
    let mut failures = 0;
    for path in &paths {
        let url = format!("{}{path}", laravel::config().app.url.trim_end_matches('/'));
        console.info(format!("Preparing: {url}"));
        let result: laravel::Result<()> = async {
            let response = laravel::http::client::get(&url)
                .timeout(std::time::Duration::from_secs(60))
                .ensure_successful()
                .await?;
            let page = service.prepare(&url, &response.text(), None).await?;
            let image = page
                .image
                .ok_or_else(|| laravel::Error::msg("Page has no OG template"))?;
            // Captures run through the same unique, rate-limited worker as on-demand images.
            service.enqueue(&image.filename).await?;
            Ok(())
        }
        .await;
        if let Err(error) = result {
            failures += 1;
            console.error(format!("Failed: {url} - {error}"));
        }
    }
    console.info(format!(
        "Done! {} prepared, {failures} failed. Captures use the og-images queue.",
        paths.len() - failures
    ));
    Ok(())
}
