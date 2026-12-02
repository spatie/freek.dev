use laravel::http::{Middleware, Next, Request, Response};
use sha2::{Digest, Sha256};
use spatie_responsecache::extensions::{CacheProfile, DefaultHasher, RequestHasher};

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
            response.headers_mut().insert(
                "cache-control",
                "max-age=60, public, s-maxage=86400".parse()?,
            );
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

#[derive(Debug)]
pub(crate) struct PublicBlog {
    pub read_only: bool,
}

impl CacheProfile for PublicBlog {
    fn enabled(&self, _request: &Request) -> bool {
        !self.read_only
    }

    fn should_cache_request(&self, request: &Request) -> bool {
        request.method().as_str() == "GET"
            && request.extension::<laravel::session::Session>().is_none()
            && ![
                "cookie",
                "authorization",
                "range",
                "if-range",
                "if-match",
                "if-none-match",
                "if-modified-since",
                "if-unmodified-since",
                "x-requested-with",
                "cache-control",
                "pragma",
            ]
            .iter()
            .any(|name| request.headers().contains_key(*name))
            && !url::form_urlencoded::parse(request.uri().query().unwrap_or_default().as_bytes())
                .any(|(key, _)| matches!(key.as_ref(), "preview" | "preview_secret"))
    }

    fn should_cache_response(&self, response: &Response) -> bool {
        let headers = response.headers();
        let content_type = headers
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .unwrap_or_default()
            .trim();
        response.status().as_u16() == 200
            && !headers.contains_key("set-cookie")
            && !headers.get_all("cache-control").iter().any(|value| {
                value.to_str().map_or(true, |value| {
                    value.split(',').any(|directive| {
                        matches!(
                            directive
                                .split('=')
                                .next()
                                .unwrap_or_default()
                                .trim()
                                .to_ascii_lowercase()
                                .as_str(),
                            "private" | "no-store" | "no-cache"
                        )
                    })
                })
            })
            && !headers.get_all("vary").iter().any(|value| {
                value.to_str().map_or(true, |value| {
                    value.split(',').any(|name| name.trim() == "*")
                })
            })
            && [
                "text/html",
                "text/plain",
                "application/json",
                "application/xml",
                "application/atom+xml",
                "application/rss+xml",
            ]
            .iter()
            .any(|kind| content_type.eq_ignore_ascii_case(kind))
    }
}

#[derive(Debug)]
pub(crate) struct AllHeaders;

impl RequestHasher for AllHeaders {
    fn hash(&self, request: &Request, url: &str, suffix: &str) -> String {
        let mut hash = Sha256::new();
        hash.update(DefaultHasher.hash(request, url, suffix));
        // Delivery and trace IDs change per request, not per representation.
        let mut names: Vec<_> = request
            .headers()
            .keys()
            .filter(|name| {
                !matches!(
                    name.as_str(),
                    "cf-ray" | "x-request-id" | "x-amzn-trace-id" | "traceparent" | "tracestate"
                )
            })
            .collect();
        names.sort_by(|left, right| left.as_str().cmp(right.as_str()));
        for name in names {
            for value in request.headers().get_all(name) {
                for field in [name.as_str().as_bytes(), value.as_bytes()] {
                    hash.update((field.len() as u64).to_be_bytes());
                    hash.update(field);
                }
            }
        }
        hex::encode(hash.finalize())
    }
}
