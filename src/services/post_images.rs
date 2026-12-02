use laravel::view::{data, view};
use laravel::{
    container::Inject,
    db::{self, col, values},
    time::ToSpan,
};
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

pub fn reconciler_enabled() -> bool {
    !crate::preview::copy_preview::enabled() && laravel::config().section::<ImageConfig>().reconcile
}

pub(crate) async fn request(id: i64) -> laravel::Result<()> {
    let now = laravel::now().timestamp().as_second();
    db::table("rust_post_image_requests")
        .upsert(
            values! { post_id: id, generation: 1_i64, completed_generation: 0_i64, available_at: now },
            ["post_id"],
            values! { generation: col("rust_post_image_requests.generation") + 1_i64 },
        )
        .await?;
    Ok(())
}

pub(crate) async fn reconcile_pending(service: Inject<OgImage>) -> laravel::Result<()> {
    if !enabled() || !reconciler_enabled() {
        return Ok(());
    }
    let now = laravel::now().timestamp().as_second();
    let pending = db::table("rust_post_image_requests")
        .use_write_connection()
        .filter(col("post_id").gt(0_i64))
        .filter(col("generation").gt(col("completed_generation")))
        .filter(col("available_at").le(now));
    let Some((id, generation)) = pending
        .order_by(col("available_at").asc())
        .order_by(col("post_id").asc())
        .select(["post_id", "generation"])
        .first::<(i64, i64)>()
        .await?
    else {
        return Ok(());
    };

    // Row zero is a shared capture lease and cooldown, independent of the cache driver.
    db::table("rust_post_image_requests")
        .upsert(
            values! { post_id: 0_i64, generation: 0_i64, completed_generation: 0_i64, available_at: now },
            ["post_id"],
            values! { post_id: 0_i64 },
        )
        .await?;
    let owner = laravel::str::uuid().to_string();
    let lease = db::table("rust_post_image_requests").filter(col("post_id").eq(0_i64));
    if lease
        .clone()
        .filter(col("available_at").le(now))
        .update(values! { available_at: now + 140, owner: &owner })
        .await?
        == 0
    {
        return Ok(());
    }

    let result = laravel::task::timeout(120.seconds(), generate_post(&service, id)).await;
    let result = match result {
        Ok(result) => result,
        Err(error) => Err(spatie_og_image::Error::Framework(error)),
    };
    let now = laravel::now().timestamp().as_second();
    let delay = match &result {
        Err(spatie_og_image::Error::RetryAfter(delay)) => delay.as_secs().max(20) as i64,
        _ => 20,
    };
    let retry_at = if matches!(&result, Err(spatie_og_image::Error::RetryAfter(_))) {
        now + delay
    } else {
        now + 300
    };
    let mut updates = values! { available_at: retry_at };
    if result.is_ok() {
        updates = values! { completed_generation: generation, available_at: now };
    }
    db::transaction(async move |_| {
        if lease
            .filter(col("owner").eq(owner))
            .update(values! { available_at: now + delay, owner: None::<String> })
            .await?
            == 0
        {
            return Ok(());
        }
        db::table("rust_post_image_requests")
            .filter(col("post_id").eq(id))
            .update(updates)
            .await?;
        Ok(())
    })
    .await?;
    match result {
        Ok(()) | Err(spatie_og_image::Error::RetryAfter(_)) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

async fn generate_post(service: &OgImage, id: i64) -> Result<(), spatie_og_image::Error> {
    let Some(post) = Post::query().use_write_connection().find(id).await? else {
        return Ok(());
    };
    if post.archived {
        return Ok(());
    }
    let tags = crate::http::handlers::topics::for_posts(&[id])
        .await?
        .remove(&id)
        .unwrap_or_default();
    let template = template(&post, &tags)?;
    if template.is_empty() {
        return Ok(());
    }
    let url = format!(
        "{}{}",
        laravel::config().app.url.trim_end_matches('/'),
        post.path()
    );
    let html = format!("<!doctype html><html><head></head><body>{template}</body></html>");
    let image = service
        .prepare(&url, &html, None)
        .await?
        .image
        .ok_or_else(|| spatie_og_image::Error::Invalid("Post has no OG template".into()))?;
    service.generate(&image.filename).await?;
    crate::services::publication::invalidate().await?;
    Ok(())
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
