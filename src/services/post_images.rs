use laravel::view::{data, view};
use spatie_og_image::{CloudflareCapture, OgImage, Template};

use crate::{config::services::ImageConfig, jobs::post_images::GenerateCachedImage, models::Post};

pub(crate) const STATIC_PATHS: [&str; 11] = [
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

pub fn enabled() -> bool {
    !crate::preview::copy_preview::enabled() && laravel::config().section::<ImageConfig>().enabled
}

pub fn command_allowed(config: &laravel::config::Config, arguments: &[String]) -> bool {
    !arguments.first().is_some_and(|command| {
        command.starts_with("og-image:") || command == "app:preheat-og-images"
    }) || (!config
        .section::<crate::preview::copy_preview::CopyPreview>()
        .enabled
        && config.section::<ImageConfig>().enabled)
}

pub(crate) fn service(config: &laravel::config::Config) -> laravel::Result<OgImage> {
    let settings = config.section::<ImageConfig>();
    let capture = if settings.enabled
        && !config
            .section::<crate::preview::copy_preview::CopyPreview>()
            .enabled
    {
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
            if STATIC_PATHS.contains(&path) || matches!(path, "/archive" | "/topics")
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
            crate::preview::copy_preview::require_writable()?;
            if !enabled() { return Err(laravel::Error::msg("OG capture is disabled")); }
            GenerateCachedImage { filename: job.filename, owner: job.owner }.dispatch().await?;
            Ok(())
        }))
}

pub(crate) fn template(
    post: &Post,
    tags: &[crate::http::handlers::topics::Topic],
) -> laravel::Result<String> {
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
