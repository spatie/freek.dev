use laravel::{Application, foundation::ApplicationBuilder};

mod auth;
mod community;
mod content;
mod feeds;
#[cfg(feature = "fixtures")]
pub mod fixtures;
pub mod models;
mod newsletter;
mod pages;
mod posts;
mod redirects;
mod search;
mod topics;

pub fn application() -> ApplicationBuilder {
    Application::configure()
        .with_providers(|providers| {
            providers.add(spatie_suspicious_login::SuspiciousLogin::default());
        })
        .with_middleware(|middleware, _| {
            middleware.append(redirects::LegacyRedirects);
            middleware.web(|web| {
                web.append(spatie_suspicious_login::DeviceCookie);
            });
        })
        .with_commands(|commands, _| {
            #[cfg(feature = "fixtures")]
            commands.add::<fixtures::fixture_command>();
            commands.add::<search::crawl>();
        })
        .with_views(|views, _| {
            views.namespace("blog", laravel::embed!("resources/views"));
        })
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<models::User>>()
                .discover(env!("CARGO_CRATE_NAME"));
        })
        .with_routing(|routing, config| {
            let cache = spatie_responsecache::ResponseCache::new(&config.cache.default, "blog")
                .lifetime(std::time::Duration::from_secs(604800));
            routing.health("/up");
            routing.web(|route| {
                route.get("/community", community::index);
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
                    .get("/links/{link}/reject", community::reject)
                    .middleware(laravel::http::middleware::ValidateSignature);
                route.get("/login", auth::form);
                route
                    .post("/login", auth::login)
                    .middleware(laravel::http::middleware::Throttle::per_minute(5));
                route.post("/logout", auth::logout);
                route
                    .get("/email/verify", auth::verification_notice)
                    .middleware(laravel::auth::Authenticate);
                route
                    .get("/email/verify/{id}/{hash}", auth::verify_email)
                    .middleware(laravel::auth::Authenticate)
                    .middleware(laravel::http::middleware::ValidateSignature);
            });
            routing.routes(move |route| {
                route.get("/", posts::index).middleware(cache.clone());
                route
                    .get("/originals", posts::index)
                    .middleware(cache.clone());
                route.get("/search", search::show);
                route.get("/about", pages::static_page);
                route.get("/advertising", pages::static_page);
                route.get("/legal", pages::static_page);
                route.get("/topics", topics::index);
                route.get("/topics/{slug}", topics::show);
                route.get("/tags/{slug}", topics::show);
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
                    laravel::http::Redirect::to(
                        "/1598-how-to-check-which-version-of-php-you-are-running",
                    )
                });
                route.get("/newsletter/archive", newsletter::archive);
                route.get("/newsletter/archive/{slug}", newsletter::campaign);
                route.get("/{post}", posts::show);
            });
        })
}
