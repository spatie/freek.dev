use laravel::{Application, foundation::ApplicationBuilder};
use tracing_subscriber::Layer;

#[cfg(feature = "fixtures")]
use crate::{copy_index, fixture_index, fixture_reopen, fixtures};
use crate::{
    copy_preview, health_endpoint, models, newsletter, newsletter_draft, pages, popular,
    post_images, publication, redirects, schedules, search,
};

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
        .with_config(crate::config::configure)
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
            middleware.prepend(crate::response_cache::CacheForCloudflare);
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
        .with_routing(crate::routes::register);
    schedules::install(health_endpoint::install(builder))
}
