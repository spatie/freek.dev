use laravel::{Application, foundation::ApplicationBuilder};
use tracing_subscriber::Layer;

#[path = "http/controllers/admin/mod.rs"]
mod admin;
#[path = "http/controllers/auth.rs"]
mod auth;
#[path = "services/community.rs"]
pub mod community;
#[path = "services/content.rs"]
mod content;
#[cfg(feature = "fixtures")]
#[path = "preview/copy_index.rs"]
mod copy_index;
#[path = "preview/copy_preview.rs"]
pub mod copy_preview;
#[path = "jobs/edge_cache.rs"]
pub mod edge_cache;
#[path = "http/controllers/feeds.rs"]
mod feeds;
#[cfg(feature = "fixtures")]
#[path = "preview/fixture_index.rs"]
mod fixture_index;
#[cfg(feature = "fixtures")]
#[path = "preview/fixture_reopen.rs"]
mod fixture_reopen;
#[cfg(feature = "fixtures")]
#[path = "preview/fixtures.rs"]
pub mod fixtures;
#[path = "http/controllers/health_endpoint.rs"]
mod health_endpoint;
pub mod models;
#[path = "services/newsletter.rs"]
mod newsletter;
#[path = "services/newsletter_draft.rs"]
mod newsletter_draft;
#[path = "services/pages.rs"]
mod pages;
#[path = "http/controllers/passwords.rs"]
mod passwords;
#[path = "services/popular.rs"]
pub mod popular;
#[path = "services/post_images.rs"]
pub mod post_images;
#[path = "services/posts.rs"]
mod posts;
#[path = "services/publication.rs"]
pub mod publication;
#[path = "http/middleware/redirects.rs"]
mod redirects;
#[path = "services/registration.rs"]
mod registration;
#[path = "http/middleware/response_cache.rs"]
mod response_cache;
#[path = "console/schedule.rs"]
mod schedules;
#[path = "services/search.rs"]
mod search;
#[path = "jobs/social.rs"]
pub mod social;
#[path = "jobs/tagging.rs"]
pub mod tagging;
#[path = "http/controllers/topics.rs"]
mod topics;

#[cfg_attr(
    feature = "fixtures",
    expect(
        clippy::duplicate_mod,
        reason = "Disposable fixtures reuse the registered migration files"
    )
)]
pub fn application() -> laravel::Result<ApplicationBuilder> {
    let og_defaults = spatie_og_image::Config::new("http://localhost")?;
    let disabled_capture =
        spatie_og_image::CloudflareCapture::at_endpoint("http://127.0.0.1:9/disabled", "disabled")?;
    let builder = Application::configure()
        .with_config(|config, env| {
            // PHP sessions are intentionally not imported; keep both payloads and cookies separate.
            config.session.cookie = "freekdev_rust_session".into();
            config.session.files = "storage/framework/rust-sessions".into();
            config.session.table = "rust_sessions".into();
            // Native cache values and expiration timestamps are not PHP cache records.
            for store in config.cache.stores.values_mut() {
                if let laravel::config::cache::StoreConfig::Database(store) = store {
                    store.table = "rust_cache".into();
                    store.lock_table = "rust_cache_locks".into();
                }
            }
            // PHP job payloads and integer dates are not native queue records.
            for connection in config.queue.connections.values_mut() {
                if let laravel::config::queue::ConnectionConfig::Database(connection) = connection {
                    connection.table = "rust_jobs".into();
                }
            }
            if let laravel::config::queue::FailedJobs::Database(failed) = &mut config.queue.failed {
                failed.table = "rust_failed_jobs".into();
            }
            config.queue.batches.table = "rust_job_batches".into();
            config.queue.batches.jobs_table = "rust_job_batch_jobs".into();
            config.set(search::CrawlConfig {
                allow_private_networks: env
                    .get("SITE_SEARCH_ALLOW_PRIVATE_NETWORKS")
                    .unwrap_or(false),
                use_php_index: env.get("SITE_SEARCH_USE_PHP_INDEX").unwrap_or(false),
            });
            config.set(redirects::LegacyAssets {
                origin: env
                    .get::<String>("OBJECT_STORAGE_URL")
                    .filter(|value| !value.is_empty()),
            });
            config.set(spatie_site_search::Config {
                register_crawl_command: false,
                ..Default::default()
            });
            config.set(newsletter::NewsletterConfig {
                email_list_uuid: env.get("MAILCOACH_EMAIL_LIST_UUID").unwrap_or_default(),
            });
            let domain = env.get::<String>("MAILCOACH_DOMAIN").unwrap_or_default();
            let mut mailcoach = spatie_mailcoach_mailer::Mailcoach::new(
                &domain,
                env.get::<String>("MAILCOACH_TOKEN").unwrap_or_default(),
            );
            // The PHP app's domain setting accepts an origin, not only a hostname.
            if domain.starts_with("https://") || domain.starts_with("http://") {
                mailcoach = mailcoach.api_base_url(domain);
            }
            config.set(mailcoach.clone());
            config.mail.add_mailer("mailcoach", mailcoach);
            config.set(popular::AnalyticsConfig {
                property_id: env.get("ANALYTICS_PROPERTY_ID").unwrap_or_default(),
                credentials: env
                    .get::<String>("ANALYTICS_SERVICE_ACCOUNT_CREDENTIALS")
                    .filter(|value| !value.is_empty()),
                credentials_path: env
                    .get("ANALYTICS_SERVICE_ACCOUNT_PATH")
                    .unwrap_or_else(|| {
                        "storage/app/analytics/service-account-credentials.json".into()
                    }),
            });
            config.set(edge_cache::EdgeCacheConfig {
                cloud_token: env.get("LARAVEL_CLOUD_PURGE_TOKEN").unwrap_or_default(),
                cloud_environment: env
                    .get("LARAVEL_CLOUD_ENVIRONMENT_ID")
                    .or_else(|| env.get("LARAVEL_CLOUD_ENV_UUID"))
                    .unwrap_or_default(),
                cloudflare_token: env.get("CLOUDFLARE_API_TOKEN").unwrap_or_default(),
                cloudflare_zone: env.get("CLOUDFLARE_ZONE_ID").unwrap_or_default(),
            });
            config.set(post_images::ImageConfig {
                enabled: env.get("BLOG_OG_CAPTURE_ENABLED").unwrap_or(false),
                cloudflare_account: env.get("CLOUDFLARE_ACCOUNT_ID").unwrap_or_default(),
                cloudflare_token: env.get("CLOUDFLARE_API_TOKEN").unwrap_or_default(),
            });
            config.set(social::SocialConfig {
                enabled: env.get("BLOG_SOCIAL_ENABLED").unwrap_or(false),
                twitter_consumer_key: env.get("TWITTER_CONSUMER_KEY").unwrap_or_default(),
                twitter_consumer_secret: env.get("TWITTER_CONSUMER_SECRET").unwrap_or_default(),
                twitter_access_token: env.get("TWITTER_ACCESS_TOKEN").unwrap_or_default(),
                twitter_access_token_secret: env
                    .get("TWITTER_ACCESS_TOKEN_SECRET")
                    .unwrap_or_default(),
                mastodon_token: env.get("MASTODON_TOKEN").unwrap_or_default(),
            });
            config.set(tagging::TaggingConfig {
                enabled: env.get("BLOG_AI_TAGGING_ENABLED").unwrap_or(false),
                anthropic_key: env.get("ANTHROPIC_API_KEY").unwrap_or_default(),
            });
            let mut og = config.section::<spatie_og_image::Config>().clone();
            og.register_routes = false;
            // A full-blog preheat can take several days under the shared capture limit.
            og.metadata_ttl = std::time::Duration::from_secs(7 * 86400);
            og.rate_limit = Some((
                "screenshots:cloudflare".into(),
                laravel::rate_limit::Limit::per(1, std::time::Duration::from_secs(20)),
            ));
            config.set(og);
            let mut monitoring = config.section::<spatie_suspicious_login::Config>().clone();
            if env.get::<String>("SUSPICIOUS_LOGIN_GEOLOCATION").is_none() {
                monitoring.geolocation = spatie_suspicious_login::drivers::Geolocation::disabled();
            }
            monitoring.queue_connection = Some("database".into());
            config.set(monitoring);
            copy_preview::configure(config, env);
        })
        .booted(|app| async move { copy_preview::validate(app.config()) })
        .with_logging(|logging, _| {
            // No log breadcrumbs, SQL events, request bodies or user scopes are collected.
            logging.layer(
                flareapp::tracing::layer()
                    .breadcrumbs(None)
                    .span_events(None)
                    .with_filter(tracing_subscriber::filter::filter_fn(|metadata| {
                        metadata.is_span()
                    })),
            );
        })
        .with_migrations(laravel::db::migrations!("database/migrations"))
        .with_providers(move |providers| {
            providers.add(spatie_translatable::service_provider());
            providers.add(spatie_suspicious_login::service_provider());
            providers.add(spatie_mailcoach_sdk::service_provider());
            providers.add(spatie_mailcoach_mailer::service_provider());
            providers.add(spatie_og_image::service_provider(
                og_defaults,
                disabled_capture,
            ));
        })
        .with_events(|events, _| {
            spatie_tags::listen::<models::Post>(events);
        })
        .with_services(|services| {
            services.singleton(|app| async move { post_images::service(app.config()) });
            services.singleton(|app| async move {
                popular::client(app.config().section::<popular::AnalyticsConfig>())
            });
        })
        .with_middleware(|middleware, config| {
            if config.section::<copy_preview::CopyPreview>().enabled {
                middleware.append(copy_preview::ReadOnlyCopy);
            }
            middleware.append(config.section::<redirects::LegacyAssets>().clone());
            middleware.append(redirects::LegacyRedirects);
            middleware.append(pages::PublicPresentation);
            middleware.web(|web| {
                web.append(spatie_suspicious_login::DeviceCookie);
            });
        })
        .with_commands(|commands, _| {
            #[cfg(feature = "fixtures")]
            {
                commands.add::<fixtures::fixture_command>();
                commands.add::<fixtures::cloud_command>();
                commands.add::<fixture_reopen::reopen>();
                commands.add::<fixture_reopen::reset>();
                commands.add::<fixture_index::run>();
                commands.add::<copy_index::run>();
                commands.add::<fixtures::flare_test>();
            }
            commands.add::<search::Crawl>();
            commands.add::<newsletter::sync_campaigns>();
            commands.add::<newsletter_draft::generate>();
            commands.add::<popular::refresh_command>();
            commands.add::<schedules::clear>();
            commands.add::<publication::publish_scheduled>();
            commands.add::<post_images::preheat>();
        })
        .with_views(|views, _| {
            views.namespace("blog", laravel::embed!("resources/views"));
        })
        .with_errors(|errors, _| {
            // Laravel catches panics too; a second SDK panic hook would report them twice.
            errors.report_all(|error| {
                let boxed: Box<dyn std::error::Error + Send + Sync> = error.clone().into();
                flareapp::report_error_with(boxed.as_ref(), |report| {
                    report.set_exception_class(error.type_name());
                    report.set_handled(false);
                });
            });
            errors.respond(|response, _, request| {
                let code = response.status().as_u16();
                if request.expects_json() || !matches!(code, 404 | 500 | 503) {
                    return response;
                }
                match laravel::view::view("blog::error", laravel::view::data! { code }).render() {
                    Ok(html) => laravel::http::Response::new(html).with_status(code),
                    Err(_) => response,
                }
            });
        })
        .with_auth(|auth, _| {
            auth.session::<laravel::model::Users<models::User>>()
                .discover(env!("CARGO_CRATE_NAME"));
        })
        .with_routing(|routing, config| {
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
                                laravel::http::middleware::Throttle::per_minute(5)
                                    .bucket("register"),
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
                                laravel::http::middleware::Throttle::per_minute(6)
                                    .bucket("password-email"),
                            );
                        route.post("/password/reset", passwords::reset).middleware(
                            laravel::http::middleware::Throttle::per_minute(6)
                                .bucket("password-reset"),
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
                        laravel::http::middleware::Throttle::per_minute(6)
                            .bucket("verification-resend"),
                    );
                route
                    .get("/email/verify/{id}/{hash}", auth::verify_email)
                    .middleware(laravel::auth::Authenticate)
                    .middleware(laravel::http::middleware::ValidateSignature);
            });
            routing.routes(move |route| {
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
                    laravel::http::Redirect::to(
                        "/1598-how-to-check-which-version-of-php-you-are-running",
                    )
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
        });
    schedules::install(health_endpoint::install(builder))
}
