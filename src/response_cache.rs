use laravel::http::{Request, Response};
use sha2::{Digest, Sha256};
use spatie_responsecache::extensions::{CacheProfile, DefaultHasher, RequestHasher};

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
        let mut names: Vec<_> = request.headers().keys().collect();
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
