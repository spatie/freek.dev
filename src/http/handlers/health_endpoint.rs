use std::sync::Arc;

use laravel::{
    config::cache::StoreConfig,
    foundation::ApplicationBuilder,
    http::{Request, Response},
};
use spatie_health::{
    Check, Health, RunOptions,
    checks::{
        DatabaseCheck, DebugModeCheck, EnvironmentCheck, LaravelDatabase, UsedDiskSpaceCheck,
    },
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
        let mut health = checks()?;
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

fn checks() -> spatie_health::Result<Health> {
    let mut health = Health::new();
    health.checks([
        DatabaseCheck::new(Arc::new(LaravelDatabase)).registered(),
        DebugModeCheck::new().registered(),
        EnvironmentCheck::new().registered(),
    ])?;
    if !laravel::config().app.laravel_cloud {
        health.checks([UsedDiskSpaceCheck::new()
            .warn_when_used_space_is_above_percentage(90)
            .fail_when_used_space_is_above_percentage(95)
            .registered()])?;
    }
    Ok(health)
}

/// Run the same checks as the authenticated Oh Dear endpoint without a queue worker.
#[laravel::console::command("health:check")]
pub async fn check(console: &mut laravel::console::Console) -> laravel::Result<u8> {
    let snapshot = spatie_health::integration::blocking(move || {
        let config = laravel::config();
        let cache = Cache::new(laravel::cache::store("oh-dear-health")?)?;
        checks()?.run(
            &spatie_health::Context {
                config: &config,
                cache: &cache,
                clock: &SystemClock,
            },
            RunOptions::default(),
        )
    })
    .await?;
    if let Some(snapshot) = snapshot {
        console.line(serde_json::to_string(&snapshot)?);
        return Ok(u8::from(snapshot.command_failed()));
    }
    Ok(0)
}
