use laravel::routing::Routing;

use crate::http::{
    handlers::{feeds, newsletter, pages, post_images, posts, search, topics},
    middleware::post_image_metadata::PostImageMetadata,
};

pub fn register(routing: &mut Routing) {
    routing.routes(move |route| {
        route.get("/", posts::index).middleware(PostImageMetadata);
        route
            .get("/originals", posts::index)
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
        route.get("/feed", feeds::show);
        route.get("/feed/php", feeds::show);
        route.get("/feed/originals", feeds::show);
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
