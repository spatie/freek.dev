use laravel::http::{Middleware, Next, Request, Response};

pub(crate) struct CacheForCloudflare;

impl Middleware for CacheForCloudflare {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let config = laravel::config();
        let path = request.path();
        let excluded = [
            "/admin",
            "/login",
            "/logout",
            "/register",
            "/password",
            "/email",
            "/search",
            "/community",
            "/links",
            "/testimonials",
            "/newsletter/recommend",
            "/mcp",
            "/up",
            "/oh-dear-health-check-results",
            "/og-image",
        ]
        .iter()
        .any(|prefix| path == *prefix || path.starts_with(&format!("{prefix}/")));
        let session = request.extension::<laravel::session::Session>().is_some()
            || request.headers().get_all("cookie").iter().any(|value| {
                value.to_str().map_or(true, |value| {
                    value.split(';').any(|cookie| {
                        let name = cookie.trim().split('=').next().unwrap_or_default();
                        name == config.session.cookie || name.ends_with("_session")
                    })
                })
            });
        let preview = url::form_urlencoded::parse(
            request.uri().query().unwrap_or_default().as_bytes(),
        )
        .any(|(key, _)| {
            matches!(
                key.as_ref(),
                "preview" | "preview_secret" | "signature" | "token"
            )
        });
        let eligible = config.app.env.is_production()
            && !crate::preview::copy_preview::enabled()
            && request.method().as_str() == "GET"
            && !excluded
            && !session
            && !preview
            && !request.headers().contains_key("authorization")
            && !request.headers().contains_key("range");
        let mut response = next.run(request).await;
        let no_store = response
            .headers()
            .get_all("cache-control")
            .iter()
            .any(|value| {
                value.to_str().map_or(true, |value| {
                    value
                        .split(',')
                        .any(|part| part.trim().eq_ignore_ascii_case("no-store"))
                })
            });
        if eligible && response.status().is_success() && !no_store {
            response.headers_mut().remove("set-cookie");
            response
                .headers_mut()
                .insert("cache-control", "max-age=60, public, s-maxage=300".parse()?);
        } else if !no_store
            && (excluded || session || preview || !eligible && config.app.env.is_production())
        {
            response
                .headers_mut()
                .insert("cache-control", "private, no-store".parse()?);
        }
        Ok(response)
    }
}
