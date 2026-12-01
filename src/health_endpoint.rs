use std::sync::Arc;

use laravel::{
    config::cache::StoreConfig,
    foundation::ApplicationBuilder,
    http::{Request, Response},
};
use spatie_health::{
    Check, Health,
    checks::{DatabaseCheck, DebugModeCheck, EnvironmentCheck, LaravelDatabase},
    integration::{Cache, SystemClock},
    web::{self, Endpoint, EndpointOptions},
};

pub fn install(builder: ApplicationBuilder) -> ApplicationBuilder {
    builder
        .with_config(|config, env| {
            config
                .cache
                .add_store("oh-dear-health", StoreConfig::Memory);
            config.set(EndpointOptions {
                oh_dear_secret: env.get("OH_DEAR_HEALTH_CHECK_SECRET"),
                always_send_fresh_results: true,
                ..Default::default()
            });
        })
        .with_routing(|routing, _| {
            routing.routes(|route| {
                route.get("/oh-dear-health-check-results", results);
            });
        })
}

async fn results(request: Request) -> laravel::Result<Response> {
    let input = web::Request {
        headers: request
            .header("oh-dear-health-check-secret")
            .map(|secret| ("oh-dear-health-check-secret".into(), secret.into()))
            .into_iter()
            .collect(),
        fresh: true,
    };
    let response = spatie_health::integration::blocking(move || {
        let config = laravel::config();
        // The runner uses cache for pause/grace bookkeeping even without a result store.
        // Isolate that in memory so a missing/down database cache cannot hide its DB result.
        let cache = Cache::new(laravel::cache::store("oh-dear-health")?)?;
        let mut health = Health::new();
        health.checks([
            DatabaseCheck::new(Arc::new(LaravelDatabase)).registered(),
            DebugModeCheck::new().registered(),
            EnvironmentCheck::new().registered(),
        ])?;
        web::handle(
            Endpoint::OhDear,
            &input,
            config.section::<EndpointOptions>(),
            &mut health,
            &spatie_health::Context {
                config: &config,
                cache: &cache,
                clock: &SystemClock,
            },
        )
    })
    .await?;
    let mut output = Response::new(response.body).with_status(response.status);
    for (key, value) in response.headers {
        output = output.with_header(key, value);
    }
    Ok(output)
}
