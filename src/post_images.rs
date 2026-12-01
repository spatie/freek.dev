use laravel::{
    container::Inject,
    http::{IntoResponse, Middleware, Next, Request, Response, StatusCode},
    queue::{Attempt, Queueable, job},
    routing::Params,
    view::{data, view},
};
use spatie_og_image::{CloudflareCapture, GenerateOgImageJob, OgImage, Template};

use crate::models::Post;

const STATIC_PATHS: [&str; 11] = [
    "/",
    "/about",
    "/advertising",
    "/legal",
    "/search",
    "/music",
    "/originals",
    "/speaking",
    "/uses",
    "/newsletter",
    "/community",
];

#[derive(Clone, Default)]
pub struct ImageConfig {
    pub enabled: bool,
    pub cloudflare_account: String,
    pub cloudflare_token: String,
}

pub fn enabled() -> bool {
    !crate::copy_preview::enabled() && laravel::config().section::<ImageConfig>().enabled
}

pub fn command_allowed(config: &laravel::config::Config, arguments: &[String]) -> bool {
    !arguments.first().is_some_and(|command| {
        command.starts_with("og-image:") || command == "app:preheat-og-images"
    }) || (!config.section::<crate::copy_preview::CopyPreview>().enabled
        && config.section::<ImageConfig>().enabled)
}

pub(crate) fn service(config: &laravel::config::Config) -> laravel::Result<OgImage> {
    let settings = config.section::<ImageConfig>();
    let capture =
        if settings.enabled && !config.section::<crate::copy_preview::CopyPreview>().enabled {
            CloudflareCapture::new(&settings.cloudflare_account, &settings.cloudflare_token)?
        } else {
            // No browser and no live provider can be reached with the default configuration.
            CloudflareCapture::at_endpoint("http://127.0.0.1:9/disabled", "disabled")?
        };
    let mut og = config.section::<spatie_og_image::Config>().clone();
    og.base_url = config.app.url.parse()?;
    og.fallback_url = Some(og.base_url.join("/images/og-image.jpg")?);
    Ok(OgImage::new(og, capture)?
        .fallback_using(|url| {
            let path = url.path();
            if STATIC_PATHS.contains(&path)
                || matches!(path, "/archive" | "/topics")
                || ["/archive/", "/topics/", "/tags/", "/newsletter/"].iter().any(|prefix| path.starts_with(prefix))
            {
                return Ok(Some(Template::view(view("blog::og-default", data! {}))?));
            }
            Ok(None)
        })
        .render_using(|url, _head, content, _options| Ok(format!(
            "<!doctype html><html><head><meta charset=\"utf-8\"><base href=\"{}\"></head><body style=\"margin:0\">{content}</body></html>",
            html_escape::encode_quoted_attribute(&format!("{}/", url.origin().ascii_serialization())),
        )))
        .dispatch_using(|job| async move {
            crate::copy_preview::require_writable()?;
            if !enabled() { return Err(laravel::Error::msg("OG capture is disabled")); }
            GenerateCachedImage { filename: job.filename, owner: job.owner }.dispatch().await?;
            Ok(())
        }))
}

pub(crate) fn template(post: &Post, tags: &[crate::topics::Topic]) -> laravel::Result<String> {
    if post
        .shared_tweet_url
        .as_deref()
        .is_some_and(|url| !url.is_empty())
        || tags.iter().any(|tag| tag.name == "tweet")
    {
        return Ok(String::new());
    }
    Ok(Template::new(view("blog::og-post", data! {title => &post.title}).render()?).render()?)
}

#[laravel::console::command("app:preheat-og-images")]
pub async fn preheat(
    console: &mut laravel::console::Console,
    service: Inject<OgImage>,
) -> laravel::Result<()> {
    crate::copy_preview::require_writable()?;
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
    let tags =
        crate::topics::for_posts(&posts.iter().map(|post| post.id).collect::<Vec<_>>()).await?;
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

#[derive(Clone, Copy)]
pub struct PostImageMetadata;

impl Middleware for PostImageMetadata {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if crate::copy_preview::enabled() {
            return Ok(next.run(request).await);
        }
        spatie_og_image::RenderOgImage.handle(request, next).await
    }
}

pub async fn image(
    Params(filename): Params<String>,
    service: Inject<OgImage>,
) -> laravel::Result<Response> {
    if crate::copy_preview::enabled() {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    if !enabled() {
        let metadata = match service.metadata(&filename).await {
            Ok(metadata) => metadata,
            Err(spatie_og_image::Error::Invalid(_) | spatie_og_image::Error::NotFound) => {
                return Ok(StatusCode::NOT_FOUND.into_response());
            }
            Err(error) => return Err(error.into()),
        };
        let config = laravel::config();
        let og = config.section::<spatie_og_image::Config>();
        let path = format!("{}/{}", og.path.trim_end_matches('/'), filename);
        if laravel::storage::disk(&og.disk)?.exists(&path).await? {
            return Ok(Response::from_http(
                service.default_response(&filename).await?,
            ));
        }
        if metadata.is_none() {
            return Ok(StatusCode::NOT_FOUND.into_response());
        }
        // Keep provider-free previews useful without queueing any capture.
        return Ok(laravel::http::Redirect::to("/images/og-image.jpg")
            .into_response()
            .with_header("cache-control", "no-store"));
    }
    Ok(Response::from_http(service.response(&filename).await?))
}

#[derive(Queueable)]
pub struct GenerateCachedImage {
    pub filename: String,
    pub owner: String,
}

#[job(name = "blog.generate-og-image", queue = "og-images", retry_for = 7.days(), max_errors = 3, backoff = [60.seconds(), 10.minutes(), 1.hours()], timeout = 2.minutes())]
impl GenerateCachedImage {
    async fn handle(self, service: Inject<OgImage>, attempt: &Attempt) -> laravel::Result<()> {
        crate::copy_preview::require_writable()?;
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
        crate::copy_preview::require_writable()?;
        if !enabled() {
            return Ok(());
        }
        let Some(post) = Post::query().find(self.id).await? else {
            return Ok(());
        };
        let tags = crate::topics::for_posts(&[post.id])
            .await?
            .remove(&post.id)
            .unwrap_or_default();
        let template = template(&post, &tags)?;
        if template.is_empty() {
            if !post.published {
                crate::publication::invalidate().await?;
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
            crate::publication::invalidate().await?;
        }
        Ok(())
    }
}
