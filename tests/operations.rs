#![cfg(feature = "fixtures")]

use std::sync::{Arc, Mutex};

use laravel::config::database::ConnectionConfig;
use laravel::http::client;
use laravel::testing::prelude::*;
use serde_json::json;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path, query_param},
};

async fn app(endpoint: String) -> (Application, Arc<Mutex<Vec<String>>>) {
    let reports = Arc::new(Mutex::new(Vec::new()));
    let captured = reports.clone();
    let app = freek_dev::application()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_errors(move |errors, _| {
            errors.report_all(move |error| captured.lock().unwrap().push(error.to_string()));
        })
        .with_config(move |config, _| {
            config.app.url = "http://localhost".into();
            config.queue.default = "database".into();
            let mut connection = ConnectionConfig::new("sqlite::memory:");
            connection.max_connections = 1;
            config.database.default = "test".into();
            config.database.add_connection("test", connection);
            config.set(spatie_mailcoach_sdk::MailcoachConfig {
                api_token: "fixture-token".into(),
                endpoint,
            });
            config.set(freek_dev::edge_cache::EdgeCacheConfig {
                cloud_token: "fixture-cloud-token".into(),
                cloud_environment: "fixture-environment".into(),
                cloudflare_token: "fixture-edge-token".into(),
                cloudflare_zone: "fixture-zone".into(),
            });
        })
        .create();
    app.scope(freek_dev::fixtures::schema).await.unwrap();
    (app, reports)
}

#[tokio::test]
async fn newsletter_sync_follows_pages_skips_drafts_and_repeats_and_workers_purge_both_edges() {
    let server = MockServer::start().await;
    let campaign = |uuid, name, status| json!({"uuid":uuid,"name":name,"status":status,"sent_at":"2026-02-01T12:00:00Z"});
    Mock::given(method("GET")).and(path("/api/campaigns")).and(|request: &wiremock::Request| request.url.query().is_none_or(str::is_empty))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data":[campaign("one","freek.dev newsletter #123","sent"),campaign("draft","freek.dev newsletter #125","draft"),campaign("other","Another newsletter","sent")],
            "links":{"next":format!("{}/api/campaigns?page=2",server.uri())},"meta":{"current_page":1,"total":5}
        }))).expect(2).mount(&server).await;
    Mock::given(method("GET")).and(path("/api/campaigns")).and(query_param("page","2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data":[campaign("one","freek.dev newsletter #123","sent"),campaign("two","freek.dev newsletter #124","sent")],
            "links":{"next":null},"meta":{"current_page":2,"total":5}
        }))).expect(2).mount(&server).await;
    for (uuid, edition) in [("one", 123), ("two", 124)] {
        Mock::given(method("GET")).and(path(format!("/api/campaigns/{uuid}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data":{
                "uuid":uuid,"name":format!("freek.dev newsletter #{edition}"),"status":"sent","webview_html":format!("<p>Edition {edition} fixture</p>")
            }}))).expect(1).mount(&server).await;
    }
    let (app, reports) = app(server.uri()).await;
    let edge = app.scope(async || client::fake().prevent_stray_requests()
        .with("https://cloud.laravel.com/api/environments/fixture-environment/purge-edge-cache",client::response().status(503))
        .with("https://api.cloudflare.com/client/v4/zones/fixture-zone/purge_cache",client::response().status(403))).await;
    app.command("newsletter:sync-campaigns")
        .await
        .assert_successful()
        .assert_error_output_contains("Imported 2 campaigns");
    app.scope(async || {
        let campaign = freek_dev::models::NewsletterCampaign::query()
            .filter(freek_dev::models::NewsletterCampaign::mailcoach_uuid.eq("one"))
            .first()
            .await?
            .unwrap();
        assert_eq!(campaign.slug, "freekdev-newsletter-123");
        assert_eq!(campaign.edition_number, 123);
        assert_eq!(campaign.sent_at.to_string(), "2026-02-01T12:00:00Z");
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.get("/newsletter/archive/freekdev-newsletter-123")
        .await
        .assert_ok()
        .assert_see("Edition 123 fixture");
    app.get("/newsletter/archive")
        .await
        .assert_ok()
        .assert_see("#124")
        .assert_dont_see("#125");
    app.command("queue:work database --stop-when-empty --max-time=10")
        .await
        .assert_successful();
    {
        let reports = reports.lock().unwrap();
        assert_eq!(
            reports.len(),
            2,
            "both edge failures must reach the error reporter"
        );
        assert!(
            reports.iter().any(|error| error.contains("503")),
            "{reports:?}"
        );
        assert!(
            reports.iter().any(|error| error.contains("403")),
            "{reports:?}"
        );
    }
    edge.assert_sent_count(3);
    edge.assert_sent(|request| {
        request.url().contains("/purge-edge-cache")
            && request.has_header("authorization", "Bearer fixture-cloud-token")
            && request.json::<serde_json::Value>().unwrap() == json!({})
    });
    edge.assert_sent(|request| {
        request.url().contains("/purge_cache")
            && request.has_header("authorization", "Bearer fixture-edge-token")
            && request.json::<serde_json::Value>().unwrap() == json!({"purge_everything":true})
    });
    app.scope(async || {
        assert_eq!(laravel::db::table("rust_jobs").count().await?, 0);
        assert_eq!(laravel::db::table("rust_failed_jobs").count().await?, 0);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.command("newsletter:sync-campaigns")
        .await
        .assert_successful()
        .assert_error_output_contains("Imported 0 campaigns");
    app.scope(async || {
        assert_eq!(laravel::db::table("newsletter_campaigns").count().await?, 2);
        assert_eq!(laravel::db::table("rust_jobs").count().await?, 0);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn newsletter_partial_upstream_failure_preserves_imports_and_invalidates_public_cache() {
    use freek_dev::models::Post;
    use laravel::model::create;
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/api/campaigns")).and(|request: &wiremock::Request| request.url.query().is_none_or(str::is_empty))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data":[{"uuid":"one","name":"freek.dev newsletter #123","status":"sent","sent_at":"2026-02-01T12:00:00Z"}],
            "links":{"next":format!("{}/api/campaigns?page=2",server.uri())},"meta":{"current_page":1,"total":2}
        }))).mount(&server).await;
    Mock::given(method("GET"))
        .and(path("/api/campaigns"))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    Mock::given(method("GET")).and(path("/api/campaigns/one"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data":{
            "uuid":"one","name":"freek.dev newsletter #123","status":"sent","webview_html":"<p>Committed fixture</p>"
        }}))).expect(1).mount(&server).await;
    let (app, _) = app(server.uri()).await;
    app.scope(async || {
        create!(Post {
            id: 1_i64,
            title: "Cached title",
            slug: "fixture",
            published: true,
            archived: false,
            original_content: true,
            preview_secret: "fixture-only"
        })
        .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.get("/").await.assert_ok().assert_see("Cached title");
    app.scope(async || {
        Post::query()
            .filter(Post::id.eq(1))
            .update()
            .title("Changed title")
            .await
    })
    .await
    .unwrap();
    app.get("/").await.assert_see("Cached title");
    app.command("newsletter:sync-campaigns")
        .await
        .assert_failed();
    app.get("/newsletter/archive/freekdev-newsletter-123")
        .await
        .assert_ok()
        .assert_see("Committed fixture");
    app.get("/")
        .await
        .assert_ok()
        .assert_see("Changed title")
        .assert_dont_see("Cached title");
    app.scope(async || {
        assert_eq!(laravel::db::table("rust_jobs").count().await?, 1);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.command("newsletter:sync-campaigns")
        .await
        .assert_failed();
    app.scope(async || {
        assert_eq!(laravel::db::table("newsletter_campaigns").count().await?, 1);
        assert_eq!(laravel::db::table("rust_jobs").count().await?, 1);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}
