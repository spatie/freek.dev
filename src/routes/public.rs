use laravel::{config::Config, routing::Routing};

use crate::{
    http::{
        handlers::{feeds, newsletter, pages, post_images, posts, search, topics},
        middleware::{post_image_metadata::PostImageMetadata, response_cache},
    },
    preview::copy_preview,
};

pub fn register(routing: &mut Routing, config: &Config) {
    let namespace = if config.section::<copy_preview::CopyPreview>().enabled {
        "blog-readonly-copy"
    } else {
        "blog"
    };
    let cache = spatie_responsecache::ResponseCache::new(&config.cache.default, namespace)
        .profile(response_cache::PublicBlog {
            read_only: config.section::<copy_preview::CopyPreview>().enabled,
        })
        .hasher(response_cache::AllHeaders)
        .lifetime(std::time::Duration::from_secs(604800));
    routing.routes(move |route| {
        route
            .get("/", posts::index)
            .middleware(cache.clone())
            .middleware(PostImageMetadata);
        route
            .get("/originals", posts::index)
            .middleware(cache.clone())
            .middleware(PostImageMetadata);
        route
            .get("/search", search::show)
            .middleware(PostImageMetadata);
        route
            .get("/about", pages::static_page)
            .middleware(PostImageMetadata);
        route
            .get("/advertising", pages::static_page)
            .middleware(PostImageMetadata);
        route
            .get("/legal", pages::static_page)
            .middleware(PostImageMetadata);
        route
            .get("/music", pages::music)
            .middleware(PostImageMetadata);
        route
            .get("/speaking", pages::speaking)
            .middleware(PostImageMetadata);
        route
            .get("/uses", posts::uses)
            .middleware(PostImageMetadata);
        route.get("/og-image/{filename}", post_images::image);
        route.get("/demo", posts::index);
        route
            .get("/archive", pages::archive)
            .middleware(PostImageMetadata);
        route
            .get("/archive/{year}", pages::archive)
            .middleware(PostImageMetadata);
        route
            .get("/topics", topics::index)
            .middleware(PostImageMetadata);
        route
            .get("/topics/{slug}", topics::show)
            .middleware(PostImageMetadata);
        route
            .get("/tags/{slug}", topics::show)
            .middleware(PostImageMetadata);
        route.get("/feed", feeds::show).middleware(cache.clone());
        route
            .get("/feed/php", feeds::show)
            .middleware(cache.clone());
        route
            .get("/feed/originals", feeds::show)
            .middleware(cache.clone());
        route.get("/links", || async {
            laravel::http::Redirect::to("/community")
        });
        route.get("/me", || async { laravel::http::Redirect::to("/about") });
        route.get("/php-version", || async {
            laravel::http::Redirect::to("/1598-how-to-check-which-version-of-php-you-are-running")
        });
        route
            .get("/newsletter", newsletter::index)
            .middleware(PostImageMetadata);
        for path in [
            "/newsletter/confirm",
            "/newsletter/confirmed",
            "/newsletter/already-subscribed",
            "/newsletter/dislike",
            "/newsletter/like",
            "/newsletter/recommend",
            "/newsletter/recommend/thanks",
        ] {
            route
                .get(path, newsletter::status)
                .middleware(PostImageMetadata);
        }
        route
            .get("/newsletter/archive", newsletter::archive)
            .middleware(PostImageMetadata);
        route
            .get("/newsletter/archive/{slug}", newsletter::campaign)
            .middleware(PostImageMetadata);
        route
            .get("/{post}", posts::show)
            .middleware(PostImageMetadata);
    });
}
