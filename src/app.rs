use laravel::{Application, foundation::ApplicationBuilder};

#[cfg(feature = "fixtures")]
use crate::preview::{copy_index, fixture_index, fixture_reopen, fixtures};
use crate::{
    config::services::AnalyticsConfig,
    console,
    http::{
        handlers::health_endpoint,
        middleware::{public_presentation::PublicPresentation, redirects},
    },
    models,
    preview::copy_preview,
    routes,
    services::{popular, post_images},
};

#[cfg_attr(
    feature = "fixtures",
    expect(
        clippy::duplicate_mod,
        reason = "Disposable fixtures reuse the registered migration files"
    )
)]
pub fn configure() -> laravel::Result<ApplicationBuilder> {
    let og_defaults = spatie_og_image::Config::new("http://localhost")?;
    let disabled_capture =
        spatie_og_image::CloudflareCapture::at_endpoint("http://127.0.0.1:9/disabled", "disabled")?;
    let builder = Application::configure()
        .with_config(crate::config::configure)
        .booted(|app| async move { copy_preview::validate(app.config()) })
        .with_migrations(laravel::db::migrations!("database/migrations"))
        .with_ticks(|ticks, _| {
            use laravel::time::ToSpan;
            ticks
                .every(5.seconds(), crate::jobs::edge_cache::retry_pending)
                .name("edge-cache:retry")
                .when(|host| host.is_server())
                .immediately();
            ticks
                .every(1.minute(), popular::refresh_if_due)
                .name("popular-posts:refresh")
                .when(|host| host.is_server())
                .immediately();
            ticks
                .every(5.seconds(), post_images::reconcile_pending)
                .name("post-images:reconcile")
                .when(|host| host.is_server())
                .immediately();
        })
        .with_providers(move |providers| {
            providers.add(flareapp::laravel::provider(
                flareapp::config!()
                    .service_name("freek-dev-rust")
                    .censor_client_ips(true),
            ));
            providers.add(spatie_translatable::service_provider());
            providers.add(spatie_suspicious_login::service_provider());
            providers.add(spatie_mailcoach_sdk::service_provider());
            providers.add(spatie_mailcoach_mailer::service_provider());
            providers.add(spatie_backup::service_provider());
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
                popular::client(app.config().section::<AnalyticsConfig>())
            });
        })
        .with_middleware(|middleware, config| {
            middleware.prepend(crate::http::middleware::response_cache::CacheForCloudflare);
            middleware.prepend(config.section::<redirects::LegacyAssets>().clone());
            if config.section::<copy_preview::CopyPreview>().enabled {
                middleware.prepend(copy_preview::ReadOnlyCopy);
            }
            middleware.append(redirects::LegacyRedirects);
            middleware.append(PublicPresentation);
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
            commands.add::<console::crawl_site_search::Crawl>();
            commands.add::<console::sync_newsletter_campaigns::sync_campaigns>();
            commands.add::<console::generate_newsletter::generate>();
            commands.add::<console::refresh_popular_posts::refresh_command>();
            commands.add::<console::clear_response_cache::clear>();
            commands.add::<console::publish_scheduled_posts::publish_scheduled>();
            commands.add::<console::preheat_og_images::preheat>();
            commands.add::<console::migrate_post_images::migrate>();
            commands.add::<console::embeddings::generate>();
            commands.add::<console::embeddings::compute>();
            commands.add::<console::backup_assets::backup_assets>();
            commands.add::<console::prune::prune>();
            commands.add::<console::repair_oh_dear_seo::repair>();
            commands.add::<console::review_post_tags::review>();
            commands.add::<console::rewrite_asset_urls::rewrite>();
            commands.add::<console::update_tweet_permalinks::update_tweet_permalinks>();
            commands.add::<health_endpoint::check>();
        })
        .with_views(|views, _| {
            views.namespace("blog", laravel::embed!("resources/views"));
        })
        .with_errors(|errors, _| {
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
            routing.health("/up");
            routing.web(routes::web::routes);
            routing.routes(routes::mcp::routes);
            routes::public::register(routing, config);
        });
    console::install(health_endpoint::install(builder))
}
