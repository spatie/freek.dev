use laravel::{config::Config, routing::Routing};

use crate::{
    admin, auth, community, copy_preview, feeds, mcp, newsletter, pages, passwords, post_images,
    posts, registration, response_cache, search, topics,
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
    routing.health("/up");
    routing.web(|route| {
        admin::routes(route);
        route
            .get("/community", community::index)
            .middleware(post_images::PostImageMetadata);
        route.get("/community/thanks", community::thanks);
        route
            .get("/community/link/create", community::form)
            .middleware(laravel::auth::Authenticate)
            .middleware(laravel::auth::RequireVerifiedEmail);
        route
            .post("/community/link/create", community::submit)
            .middleware(laravel::auth::Authenticate)
            .middleware(laravel::auth::RequireVerifiedEmail);
        route
            .get("/links/{link}/approve", community::approve)
            .middleware(laravel::http::middleware::ValidateSignature);
        route
            .get(
                "/links/{link}/approve-and-create-post",
                community::approve_and_create_post,
            )
            .middleware(laravel::http::middleware::ValidateSignature);
        route
            .get("/links/{link}/reject", community::reject)
            .middleware(laravel::http::middleware::ValidateSignature);
        route
            .middleware(laravel::auth::RedirectIfAuthenticated)
            .group(|route| {
                route.get("/register", registration::form);
                route
                    .post("/register", registration::register)
                    .middleware(
                        laravel::http::middleware::Throttle::per_minute(5).bucket("register"),
                    )
                    .middleware(registration::protect);
                route.get("/login", auth::form);
                route
                    .post("/login", auth::login)
                    .middleware(laravel::http::middleware::Throttle::per_minute(5));
                route.get("/password/reset", passwords::request_form);
                route.get("/password/reset/{token}", passwords::reset_form);
                route
                    .post("/password/email", passwords::send_link)
                    .middleware(
                        laravel::http::middleware::Throttle::per_minute(6).bucket("password-email"),
                    );
                route.post("/password/reset", passwords::reset).middleware(
                    laravel::http::middleware::Throttle::per_minute(6).bucket("password-reset"),
                );
            });
        route.post("/logout", auth::logout);
        route
            .get("/email/verify", auth::verification_notice)
            .middleware(laravel::auth::Authenticate);
        route
            .post("/email/verify/send-link-again", auth::resend_verification)
            .middleware(laravel::auth::Authenticate)
            .middleware(
                laravel::http::middleware::Throttle::per_minute(6).bucket("verification-resend"),
            );
        route
            .get("/email/verify/{id}/{hash}", auth::verify_email)
            .middleware(laravel::auth::Authenticate)
            .middleware(laravel::http::middleware::ValidateSignature);
    });
    routing.routes(move |route| {
        mcp::routes(route);
        route
            .get("/", posts::index)
            .middleware(cache.clone())
            .middleware(post_images::PostImageMetadata);
        route
            .get("/originals", posts::index)
            .middleware(cache.clone())
            .middleware(post_images::PostImageMetadata);
        route
            .get("/search", search::show)
            .middleware(post_images::PostImageMetadata);
        route
            .get("/about", pages::static_page)
            .middleware(post_images::PostImageMetadata);
        route
            .get("/advertising", pages::static_page)
            .middleware(post_images::PostImageMetadata);
        route
            .get("/legal", pages::static_page)
            .middleware(post_images::PostImageMetadata);
        route
            .get("/music", pages::music)
            .middleware(post_images::PostImageMetadata);
        route
            .get("/speaking", pages::speaking)
            .middleware(post_images::PostImageMetadata);
        route
            .get("/uses", posts::uses)
            .middleware(post_images::PostImageMetadata);
        route.get("/og-image/{filename}", post_images::image);
        route.get("/demo", posts::index);
        route
            .get("/archive", pages::archive)
            .middleware(post_images::PostImageMetadata);
        route
            .get("/archive/{year}", pages::archive)
            .middleware(post_images::PostImageMetadata);
        route
            .get("/topics", topics::index)
            .middleware(post_images::PostImageMetadata);
        route
            .get("/topics/{slug}", topics::show)
            .middleware(post_images::PostImageMetadata);
        route
            .get("/tags/{slug}", topics::show)
            .middleware(post_images::PostImageMetadata);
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
            .middleware(post_images::PostImageMetadata);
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
                .middleware(post_images::PostImageMetadata);
        }
        route
            .get("/newsletter/archive", newsletter::archive)
            .middleware(post_images::PostImageMetadata);
        route
            .get("/newsletter/archive/{slug}", newsletter::campaign)
            .middleware(post_images::PostImageMetadata);
        route
            .get("/{post}", posts::show)
            .middleware(post_images::PostImageMetadata);
    });
}
