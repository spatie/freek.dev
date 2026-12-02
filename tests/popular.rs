#![cfg(feature = "fixtures")]

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use laravel::{config::database::ConnectionConfig, testing::prelude::*, time::ToSpan};
use serde_json::json;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

fn analytics(server: &MockServer) -> spatie_analytics::Analytics {
    spatie_analytics::Analytics::from_service_account_json(
        spatie_analytics::Config::new("123456")
            .unwrap()
            .endpoint(&server.uri())
            .unwrap(),
        &json!({
            "type": "service_account", "client_email": "analytics-fixture@example.invalid",
            "private_key": include_str!("fixtures/analytics-test.pem"),
            "token_uri": format!("{}/token", server.uri()), "project_id": "synthetic-project"
        })
        .to_string(),
    )
    .unwrap()
}

fn application(url: &str, analytics: spatie_analytics::Analytics, instant: &str) -> Application {
    let url = url.to_owned();
    let app = app::testing::configure()
        .unwrap()
        .with_services(move |services| {
            services.instance(analytics.clone());
        })
        .with_config(move |config, _| {
            config.app.url = "http://localhost".into();
            config.cache.default = "memory".into();
            let mut connection = ConnectionConfig::new(&url);
            connection.max_connections = 1;
            config.database.default = "test".into();
            config.database.add_connection("test", connection);
            config
                .section_mut::<app::config::services::AnalyticsConfig>()
                .property_id = "123456".into();
            config.set(app::config::services::EdgeCacheConfig {
                cloud_environment: "fixture-environment".into(),
                cloud_token: "fixture-token".into(),
                ..Default::default()
            });
        })
        .create();
    app.travel_to(instant.parse::<laravel::time::Timestamp>().unwrap())
        .freeze_time();
    app
}

async fn provider() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "synthetic-bearer", "expires_in": 3600, "token_type": "Bearer"
        })))
        .mount(&server)
        .await;
    server
}

fn report() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "dimensionHeaders": [{"name": "pageTitle"}, {"name": "fullPageUrl"}],
        "metricHeaders": [{"name": "screenPageViews", "type": "TYPE_INTEGER"}],
        "rowCount": 1,
        "rows": [{"dimensionValues": [{"value": "Ranked post"}, {"value": "freek.dev/1-ranked"}],
            "metricValues": [{"value": "42"}]}]
    }))
}

async fn seed(app: &Application) {
    app.scope(async || {
        app::preview::fixtures::schema().await?;
        // No queue storage is needed by either executor.
        laravel::db::default_connection()?
            .schema()
            .drop_if_exists("rust_jobs")
            .await?;
        laravel::model::create!(app::models::Post {
            id: 1_i64,
            title: "Ranked post",
            slug: "ranked",
            published: true,
            archived: false,
            original_content: true,
            preview_secret: "fixture-preview"
        })
        .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn ticks_catch_up_and_share_rankings_page_invalidation_and_brussels_slots_after_restart() {
    let server = provider().await;
    let reports = Arc::new(AtomicUsize::new(0));
    let count = reports.clone();
    Mock::given(method("POST"))
        .and(path("/v1beta/properties/123456:runReport"))
        .respond_with(move |_: &wiremock::Request| {
            count.fetch_add(1, Ordering::SeqCst);
            report()
        })
        .expect(4)
        .mount(&server)
        .await;
    let path = std::env::temp_dir().join(format!("popular-{}.sqlite", laravel::str::uuid()));
    let url = format!("sqlite:{}?mode=rwc", path.display());
    // Winter: 03:59 Brussels. Startup catches up the previous day's 16:00 slot.
    let app = application(&url, analytics(&server), "2026-12-02T02:59:00Z");
    seed(&app).await;
    let web = application(&url, analytics(&server), "2026-12-02T02:59:00Z");
    web.get("/")
        .await
        .assert_ok()
        .assert_dont_see("Popular articles");
    let (first, second) = tokio::join!(
        app.tick("popular-posts:refresh"),
        web.tick("popular-posts:refresh")
    );
    first.unwrap();
    second.unwrap();
    web.get("/")
        .await
        .assert_ok()
        .assert_see("Popular articles");
    assert_eq!(reports.load(Ordering::SeqCst), 1);
    drop(app);
    let app = application(&url, analytics(&server), "2026-12-02T02:59:00Z");
    app.tick("popular-posts:refresh").await.unwrap();
    assert_eq!(reports.load(Ordering::SeqCst), 1);
    // A just-completed catch-up may defer the boundary by at most the five-minute attempt gate.
    for (instant, expected) in [
        ("2026-12-02T03:04:00Z", 1), // Same day's report is cached for one hour.
        ("2026-12-02T14:59:00Z", 1),
        ("2026-12-02T15:00:00Z", 2),
        ("2027-07-07T01:59:00Z", 3), // Summer: previous day's 16:00 catch-up.
        ("2027-07-07T02:04:00Z", 3),
        ("2027-07-07T13:59:00Z", 3),
        ("2027-07-07T14:00:00Z", 4),
    ] {
        app.travel_to(instant.parse::<laravel::time::Timestamp>().unwrap());
        app.tick("popular-posts:refresh").await.unwrap();
        app.tick("popular-posts:refresh").await.unwrap();
        assert_eq!(reports.load(Ordering::SeqCst), expected, "{instant}");
    }
    app.scope(async || {
        assert_eq!(
            laravel::db::table("rust_edge_invalidations")
                .value::<i64>("generation")
                .await?,
            Some(6)
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    drop(web);
    drop(app);
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn shared_leases_expire_and_failed_refreshes_retry_without_losing_the_last_good_rank() {
    let server = provider().await;
    let reports = Arc::new(AtomicUsize::new(0));
    let count = reports.clone();
    Mock::given(method("POST")).and(path("/v1beta/properties/123456:runReport"))
        .respond_with(move |_: &wiremock::Request| {
            if count.fetch_add(1, Ordering::SeqCst) == 1 {
                ResponseTemplate::new(503).set_body_json(json!({"error": {"code": 503, "status": "UNAVAILABLE", "message": "Fixture outage"}}))
            } else { report() }
        }).expect(3).mount(&server).await;
    let path = std::env::temp_dir().join(format!("popular-{}.sqlite", laravel::str::uuid()));
    let url = format!("sqlite:{}?mode=rwc", path.display());
    let app = application(&url, analytics(&server), "2026-12-02T04:00:00Z");
    seed(&app).await;
    // Simulate a process dying while holding the same lease as commands and ticks.
    app.scope(async || {
        assert!(
            laravel::cache::store("database")?
                .lock("freekdev.popular-posts.refresh", 3.minutes())
                .acquire()
                .await?
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    drop(app);
    let app = application(&url, analytics(&server), "2026-12-02T04:00:00Z");
    app.command("analytics:refresh-popular")
        .await
        .assert_successful()
        .assert_error_output_contains("already in progress");
    assert_eq!(reports.load(Ordering::SeqCst), 0);
    app.travel(3.minutes());
    app.command("analytics:refresh-popular")
        .await
        .assert_successful();
    assert_eq!(reports.load(Ordering::SeqCst), 1);
    app.travel_to(
        "2026-12-02T15:00:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    );
    assert!(app.tick("popular-posts:refresh").await.is_err());
    app.scope(async || {
        assert_eq!(app::services::popular::posts(8).await?[0].id, 1);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    drop(app);
    let app = application(&url, analytics(&server), "2026-12-02T15:04:59Z");
    app.tick("popular-posts:refresh").await.unwrap();
    assert_eq!(reports.load(Ordering::SeqCst), 2);
    app.travel(1.second());
    app.tick("popular-posts:refresh").await.unwrap();
    app.tick("popular-posts:refresh").await.unwrap();
    assert_eq!(reports.load(Ordering::SeqCst), 3);
    app.get("/")
        .await
        .assert_ok()
        .assert_see("Popular articles");
    drop(app);
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn popular_ticks_do_not_access_providers_or_storage_in_read_only_or_unconfigured_apps() {
    for copy in [false, true] {
        let app = app::testing::configure()
            .unwrap()
            .with_env("BLOG_READONLY_COPY", if copy { "true" } else { "false" })
            .with_config(move |config, _| {
                config.app.url = "http://localhost".into();
                config.database.default = "test".into();
                config
                    .database
                    .add_connection("test", ConnectionConfig::new("sqlite::memory:"));
                config
                    .section_mut::<app::config::services::AnalyticsConfig>()
                    .property_id = if copy { "123456".into() } else { String::new() };
            })
            .create();
        app.tick("popular-posts:refresh").await.unwrap();
    }
}
