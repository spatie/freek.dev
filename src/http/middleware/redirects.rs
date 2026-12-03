use laravel::db;
use laravel::http::{Middleware, Next, Request, Response};
use spatie_missing_page_redirector::{
    RedirectRequest, RedirectRule, RedirectRules, Redirector, RedirectsMissingPages,
};

use crate::models::Post;

#[derive(Clone, Default)]
pub(crate) struct LegacyAssets {
    pub origin: Option<String>,
    pub enabled: bool,
    pub bucket_configured: bool,
}

impl Middleware for LegacyAssets {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if !self.enabled {
            return Ok(next.run(request).await);
        }
        let path = request.path();
        if ![
            "/uploads/",
            "/admin-uploads/",
            "/avatars/",
            "/storage/",
            "/fonts/",
        ]
        .iter()
        .any(|prefix| path.starts_with(prefix))
        {
            return Ok(next.run(request).await);
        }
        if !matches!(request.method().as_str(), "GET" | "HEAD") {
            return Err(laravel::abort(405));
        }
        let lower = path.to_ascii_lowercase();
        if ["..", "\\", "%2e", "%2f", "%5c", "%25"]
            .iter()
            .any(|part| lower.contains(part))
        {
            return Err(laravel::abort(404));
        }
        if self.bucket_configured && (self.origin.is_none() || path.starts_with("/fonts/")) {
            let (segment, path) = path
                .trim_start_matches('/')
                .split_once('/')
                .unwrap_or_default();
            let disk = crate::services::assets::DISKS
                .iter()
                .find_map(|(disk, prefix)| (*prefix == segment).then_some(*disk))
                .ok_or_else(|| laravel::abort(404))?;
            let path = percent_encoding::percent_decode_str(path).decode_utf8()?;
            return crate::services::assets::disk(disk)?.response(&path);
        }
        let Some(origin) = &self.origin else {
            return Err(laravel::Error::msg(
                "Object storage needs a bucket or public URL",
            ));
        };
        let base = url::Url::parse(origin)?;
        if base.scheme() != "https" && !matches!(base.host_str(), Some("127.0.0.1" | "localhost"))
            || !base.username().is_empty()
            || base.password().is_some()
            || base.path() != "/"
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(laravel::Error::msg(
                "OBJECT_STORAGE_URL must be an HTTPS origin",
            ));
        }
        let url = format!("{}{path}", origin.trim_end_matches('/'));
        if path.starts_with("/fonts/") {
            // Hoefler redirects its stylesheet here; keep font URLs same-origin as in PHP.
            let upstream = laravel::http::client::get(url)
                .timeout(std::time::Duration::from_secs(15))
                .await?;
            if upstream.status() == 404 {
                return Err(laravel::abort(404));
            }
            let upstream = upstream.ensure_successful()?;
            return Ok(Response::new(upstream.bytes().clone())
                .with_header(
                    "content-type",
                    upstream
                        .header("content-type")
                        .unwrap_or("application/octet-stream"),
                )
                .with_header("cache-control", "public, max-age=2592000")
                .with_header("x-content-type-options", "nosniff"));
        }
        let query = request
            .uri()
            .query()
            .map(|query| format!("?{query}"))
            .unwrap_or_default();
        Ok(Response::new("")
            .with_status(301)
            .with_header("location", format!("{url}{query}"))
            .with_header("cache-control", "public, max-age=2592000"))
    }
}

pub struct LegacyRedirects;

impl Middleware for LegacyRedirects {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        RedirectsMissingPages::new(LegacyUrls, &laravel::config().app.url)?
            .handle(request, next)
            .await
    }
}

struct LegacyUrls;

impl Redirector for LegacyUrls {
    async fn redirects(&self, request: &RedirectRequest) -> laravel::Result<RedirectRules> {
        let slug = request.path().trim_start_matches('/');
        if !slug.contains('/')
            && let Some(post) = Post::query().filter(Post::slug.eq(slug)).first().await?
        {
            return Ok(RedirectRules::new([RedirectRule::new(
                request.path(),
                &post.path(),
            )?]));
        }
        let rows = db::table("redirects")
            .select(["old_url", "new_url"])
            .get::<(String, String)>()
            .await?;
        let rules = rows
            .into_iter()
            .map(|(old, new)| RedirectRule::new(&old, &new))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(RedirectRules::new(rules))
    }
}
