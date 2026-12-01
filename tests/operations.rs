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
        .unwrap()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("MAILCOACH_EMAIL_LIST_UUID", "fixture-list")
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

#[tokio::test]
async fn newsletter_generation_creates_only_a_draft_with_source_sections_and_brussels_boundaries() {
    use freek_dev::models::Post;
    use laravel::{
        db::{self, values},
        model::create,
    };
    use spatie_tags::{HasTags, Tags};

    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/api/campaigns"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data":[{"uuid":"other","name":"Other newsletter","status":"sent"},
                {"uuid":"latest","name":"freek.dev newsletter #112 | fixture","status":"draft","created_at":"2026-03-27T23:30:00Z"},
                {"uuid":"older","name":"freek.dev newsletter #111","status":"sent","created_at":"2026-03-20T12:00:00Z"}],
            "links":{"next":null},"meta":{"current_page":1,"total":3}
        }))).expect(1).mount(&server).await;
    Mock::given(method("POST")).and(path("/api/campaigns"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"data":{"uuid":"new-draft","name":"freek.dev newsletter #113","status":"draft"}})))
        .expect(1).mount(&server).await;
    let (app, _) = app(server.uri()).await;
    app.travel_to(
        "2026-03-29T22:15:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    )
    .freeze_time();
    app.scope(async || {
        for (id, title, date) in [
            (1, "Original &amp; article", "2026-03-28T00:00:00"),
            (2, "Original PHP article", "2026-03-30T12:00:00"),
            (3, "External article", "2026-03-30T23:59:59"),
            (4, "External PHP article", "2026-03-30T13:00:00"),
            (5, "Shared tweet title", "2026-03-29T15:00:00"),
            (6, "Legacy tweet", "2026-03-29T15:00:00"),
            (7, "Unpublished fixture", "2026-03-29T12:00:00"),
            (8, "Archived fixture", "2026-03-29T12:00:00"),
            (9, "Before recent boundary", "2026-03-27T23:59:59"),
            (10, "After recent boundary", "2026-03-31T00:00:00"),
            (11, "Old lower boundary", "2025-03-16T00:00:00"),
            (12, "Old upper boundary", "2025-03-30T23:59:59"),
            (13, "Before old boundary", "2025-03-15T23:59:59"),
            (14, "After old boundary", "2025-03-31T00:00:00"),
        ] {
            let post = create!(Post {
                id: i64::from(id), title, slug: format!("fixture-{id}"),
                text: "Manual excerpt<!--more-->hidden", html: "<p>Editorial &amp; detail</p><blockquote>Hidden quote</blockquote>",
                publish_date: date.parse::<laravel::time::civil::DateTime>()?,
                original_content: id <= 2, published: id != 7, archived: id == 8,
                preview_secret: "fixture-only",
            }).await?;
            let tags: &[&str] = match id { 2 | 4 => &["php"], 6 => &["tweet"], _ => &[] };
            post.taggable().sync_names(&Tags::new("en")?, tags, None).await?;
        }
        Post::query().filter(Post::id.eq(3)).update().external_url("https://ohdear.app/blog/fixture?sort=new#details").await?;
        Post::query().filter(Post::id.eq(4)).update().external_url("https://elsewhere.example.test/article").await?;
        Post::query().filter(Post::id.eq(5)).update()
            .shared_tweet_url("https://x.com/fixture/status/123")
            .shared_tweet_author("Fixture <author>")
            .shared_tweet_text("Safe & useful\n<script>not executable</script>").await?;
        db::table("users").insert(values! {id:1_i64,name:"Reader & <team>",email:"reader@example.test",password:"unused-fixture"}).await?;
        for (id, title, status, url) in [
            (1_i64,"Community fixture","approved","https://community.example.test/article"),
            (2,"Pending community fixture","pending","https://community.example.test/pending"),
            (3,"Already a post","approved","https://elsewhere.example.test/article"),
        ] {
            db::table("links").insert(values! {id:id,user_id:1_i64,title:title,slug:format!("link-{id}"),url:url,status:status,publish_date:"2026-03-29 12:00:00"}).await?;
        }
        Ok::<_,laravel::Error>(())
    }).await.unwrap();
    app.command("newsletter:generate")
        .await
        .assert_successful()
        .assert_error_output_contains(
            "#113 has been created with posts from 2026-03-28 until 2026-03-30",
        )
        .assert_error_output_contains("/campaigns/new-draft");
    let requests = server.received_requests().await.unwrap();
    assert_eq!(
        requests.len(),
        2,
        "draft creation must not send or schedule a campaign"
    );
    let request = requests
        .iter()
        .find(|request| request.method == "POST")
        .unwrap();
    assert_eq!(request.headers["authorization"], "Bearer fixture-token");
    let body: serde_json::Value = request.body_json().unwrap();
    assert_eq!(body["name"], "freek.dev newsletter #113");
    assert_eq!(body["subject"], "freek.dev newsletter #113");
    assert_eq!(body["email_list_uuid"], "fixture-list");
    assert_eq!(
        body["template_uuid"],
        "86232043-4924-40a1-a0c6-6c9568c4e540"
    );
    assert_eq!(body["from_email"], "freek@spatie.be");
    let markdown = body["fields"]["content"].as_str().unwrap();
    assert!(markdown.contains("Welcome to the 113th freek.dev newsletter!"));
    for included in [
        "Original & article",
        "Original PHP article",
        "External article",
        "External PHP article",
        "# Noteworthy tweets",
        "[Legacy tweet]",
        "Fixture &lt;author&gt;",
        "Safe &amp; useful<br />",
        "&lt;script&gt;not executable&lt;/script&gt;",
        "<strong>My take:</strong> Editorial &amp; detail",
        "# Community links",
        "[Community fixture]",
        "Reader &amp; &lt;team&gt;",
        "# Old posts",
        "Old lower boundary",
        "Old upper boundary",
        "::unsubscribeUrl::",
    ] {
        assert!(
            markdown.contains(included),
            "missing {included}: {markdown}"
        );
    }
    for excluded in [
        "Unpublished fixture",
        "Archived fixture",
        "Before recent boundary",
        "After recent boundary",
        "Before old boundary",
        "After old boundary",
        "[Shared tweet title]",
        "Pending community fixture",
        "Already a post",
        "Manual excerpt",
        "Hidden quote",
        "<script>",
    ] {
        assert!(
            !markdown.contains(excluded),
            "unexpected {excluded}: {markdown}"
        );
    }
    assert!(
        markdown.find("[Original & article]").unwrap()
            < markdown.find("[Original PHP article]").unwrap()
    );
    assert!(
        markdown.find("[Original PHP article]").unwrap()
            < markdown.find("[External article]").unwrap()
    );
    assert!(
        markdown.find("[External article]").unwrap()
            < markdown.find("[External PHP article]").unwrap()
    );
    assert!(markdown.contains("https://ohdear.app/blog/fixture?sort=new&utm_source=newsletter&utm_medium=email&utm_campaign=freek-dev-issue-113#details"));
    assert!(markdown.contains("[Mailcoach](https://mailcoach.app)"));
    let html = spatie_markdown::MarkdownRenderer::new()
        .raw_html(spatie_markdown::RawHtml::Allow)
        .to_html(markdown)
        .unwrap();
    let document = scraper::Html::parse_document(&html);
    assert_eq!(
        document
            .select(&scraper::Selector::parse("table").unwrap())
            .count(),
        1
    );
    assert_eq!(
        document
            .select(&scraper::Selector::parse("script").unwrap())
            .count(),
        0
    );
    assert!(!html.contains("&amp;amp;"));
    app.scope(async || {
        assert_eq!(
            db::table("newsletter_campaigns").count().await?,
            0,
            "drafts must not enter the public archive"
        );
        assert_eq!(db::table("rust_jobs").count().await?, 0);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn newsletter_generation_reports_missing_predecessor_and_rejected_draft_without_sending() {
    for has_predecessor in [false, true] {
        let server = MockServer::start().await;
        let campaigns = if has_predecessor {
            json!([{"uuid":"previous","name":"freek.dev newsletter #20","status":"sent","created_at":"2026-03-28T00:30:00+02:00"}])
        } else {
            json!([])
        };
        Mock::given(method("GET")).and(path("/api/campaigns"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data":campaigns,"links":{"next":null},"meta":{"current_page":1,"total":u64::from(has_predecessor)}
            }))).expect(1).mount(&server).await;
        Mock::given(method("POST"))
            .and(path("/api/campaigns"))
            .respond_with(
                ResponseTemplate::new(422)
                    .set_body_json(json!({"message":"Fixture rejects draft"})),
            )
            .expect(u64::from(has_predecessor))
            .mount(&server)
            .await;
        let (app, _) = app(server.uri()).await;
        app.command("newsletter:generate").await.assert_failed();
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), if has_predecessor { 2 } else { 1 });
        if has_predecessor {
            let body: serde_json::Value = requests
                .iter()
                .find(|request| request.method == "POST")
                .unwrap()
                .body_json()
                .unwrap();
            let markdown = body["fields"]["content"].as_str().unwrap();
            assert!(markdown.contains("Welcome to the 21st freek.dev newsletter!"));
            for heading in ["Noteworthy tweets", "# Community links", "# Old posts"] {
                assert!(!markdown.contains(heading), "empty section: {heading}");
            }
        }
        app.scope(async || {
            assert_eq!(laravel::db::table("newsletter_campaigns").count().await?, 0);
            assert_eq!(laravel::db::table("rust_jobs").count().await?, 0);
            Ok::<_, laravel::Error>(())
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn newsletter_generation_keeps_carbon_leap_year_overflow_in_old_post_window() {
    use laravel::model::create;

    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/api/campaigns"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data":[{"uuid":"previous","name":"freek.dev newsletter #21","status":"draft","created_at":"2028-02-28T12:00:00Z"}],
            "links":{"next":null},"meta":{"current_page":1,"total":1}
        }))).expect(1).mount(&server).await;
    Mock::given(method("POST"))
        .and(path("/api/campaigns"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "data":{"uuid":"new","name":"freek.dev newsletter #22","status":"draft"}
        })))
        .expect(1)
        .mount(&server)
        .await;
    let (app, _) = app(server.uri()).await;
    app.travel_to(
        "2028-02-29T12:00:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    )
    .freeze_time();
    app.scope(async || {
        for (id, title, date) in [
            (1_i64, "Before Carbon window", "2027-02-14T23:59:59"),
            (2, "Carbon lower boundary", "2027-02-15T00:00:00"),
            (3, "Carbon leap overflow", "2027-03-01T23:59:59"),
            (4, "After Carbon window", "2027-03-02T00:00:00"),
        ] {
            create!(freek_dev::models::Post {
                id,
                title,
                slug: format!("leap-{id}"),
                original_content: true,
                published: true,
                archived: false,
                publish_date: date.parse::<laravel::time::civil::DateTime>()?,
                preview_secret: "fixture",
            })
            .await?;
        }
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.command("newsletter:generate").await.assert_successful();
    let requests = server.received_requests().await.unwrap();
    let payload: serde_json::Value = requests
        .iter()
        .find(|request| request.method == "POST")
        .unwrap()
        .body_json()
        .unwrap();
    let markdown = payload["fields"]["content"].as_str().unwrap();
    assert!(markdown.contains("Carbon lower boundary"));
    assert!(markdown.contains("Carbon leap overflow"));
    assert!(!markdown.contains("Before Carbon window"));
    assert!(!markdown.contains("After Carbon window"));
}

#[tokio::test]
async fn mailcoach_provider_keeps_sdk_and_transport_credentials_separate_and_log_default_safe() {
    let sdk = MockServer::start().await;
    let transport = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/campaigns"))
        .and(wiremock::matchers::bearer_token("sdk-only-fixture-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({"data":[],"links":{"next":null},"meta":{"current_page":1,"total":0}}),
        ))
        .expect(1)
        .mount(&sdk)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/transactional-mails/send"))
        .and(wiremock::matchers::bearer_token(
            "transport-only-fixture-token",
        ))
        .respond_with(ResponseTemplate::new(200))
        .expect(2)
        .mount(&transport)
        .await;
    let app = freek_dev::application()
        .unwrap()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("MAIL_MAILER", "log")
        .with_env("MAILCOACH_API_TOKEN", "sdk-only-fixture-token")
        .with_env("MAILCOACH_API_ENDPOINT", sdk.uri())
        .with_env("MAILCOACH_DOMAIN", transport.uri())
        .with_env("MAILCOACH_TOKEN", "transport-only-fixture-token")
        .with_env("MAIL_FROM_ADDRESS", "sender@example.test")
        .with_config(|config, _| {
            let mut connection = ConnectionConfig::new("sqlite::memory:");
            connection.max_connections = 1;
            config.database.default = "test".into();
            config.database.add_connection("test", connection);
            let typed = config
                .section::<spatie_mailcoach_mailer::Mailcoach>()
                .clone();
            config.mail.add_mailer("typed-app-transport", typed);
        })
        .create();
    app.scope(freek_dev::fixtures::schema).await.unwrap();
    app.command("mailcoach-mailer:send-test --to reader@example.test")
        .await
        .assert_failed();
    assert!(transport.received_requests().await.unwrap().is_empty());
    app.command("newsletter:sync-campaigns")
        .await
        .assert_successful();
    for mailer in ["mailcoach", "typed-app-transport"] {
        app.command(&format!(
            "mailcoach-mailer:send-test --to reader@example.test --mailer {mailer}"
        ))
        .await
        .assert_successful();
    }
    assert_eq!(sdk.received_requests().await.unwrap().len(), 1);
    assert_eq!(transport.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn copy_mode_forces_named_mail_to_log_and_registers_no_native_schedule() {
    let transport = MockServer::start().await;
    let endpoint = transport.uri();
    let app = freek_dev::application()
        .unwrap()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_env("BLOG_READONLY_COPY", "1")
        .with_env("SUSPICIOUS_LOGIN_GEOLOCATION", "ipinfo")
        .with_env("MAIL_MAILER", "mailcoach")
        .with_env("MAILCOACH_DOMAIN", endpoint)
        .with_env("MAILCOACH_TOKEN", "unused-copy-fixture-token")
        .with_config(|config, _| {
            config.database.default = "test".into();
            config
                .database
                .add_connection("test", ConnectionConfig::new("sqlite::memory:"));
        })
        .create();
    app.scope(async || {
        assert!(matches!(
            laravel::config()
                .section::<spatie_suspicious_login::Config>()
                .geolocation
                .driver,
            spatie_suspicious_login::drivers::LocationDriver::Null
        ));
        laravel::mail::mailer("mailcoach")
            .to("reader@example.test")
            .send(
                laravel::mail::Message::new()
                    .subject("Copy preview fixture")
                    .text("Never deliver externally"),
            )
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.command("schedule:list --json")
        .await
        .assert_successful()
        .assert_output_missing("site-search:crawl")
        .assert_output_missing("newsletter:sync-campaigns")
        .assert_output_missing("popular-posts")
        .assert_output_missing("responsecache:clear");
    assert!(transport.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn password_reset_mail_uses_configured_mailcoach_and_worker_failure_policy() {
    use laravel::db::{self, values};

    for status in [200_u16, 403, 503] {
        let server = MockServer::start().await;
        let expected_attempts = if status == 503 { 3 } else { 1 };
        Mock::given(method("POST"))
            .and(path("/api/transactional-mails/send"))
            .respond_with(ResponseTemplate::new(status).set_body_string("Fixture mail response"))
            .expect(expected_attempts)
            .mount(&server)
            .await;
        let app = freek_dev::application()
            .unwrap()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_env("MAIL_MAILER", "mailcoach")
            .with_env("MAILCOACH_DOMAIN", server.uri())
            .with_env("MAILCOACH_TOKEN", "transactional-fixture-token")
            .with_env("MAIL_FROM_ADDRESS", "sender@example.test")
            .with_env("MAIL_FROM_NAME", "Fixture Blog")
            .with_config(|config, _| {
                config.app.url = "http://localhost".into();
                config.app.key = Some("base64:eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHg=".into());
                config.queue.default = "database".into();
                let mut connection = ConnectionConfig::new("sqlite::memory:");
                connection.max_connections = 1;
                config.database.default = "test".into();
                config.database.add_connection("test", connection);
            })
            .create();
        app.scope(async || {
            freek_dev::fixtures::schema().await?;
            db::table("users")
                .insert(values! {
                    id:1_i64,name:"Fixture Reader",email:"reader@example.test",password:"unused",
                })
                .await?;
            Ok::<_, laravel::Error>(())
        })
        .await
        .unwrap();
        app.post("/password/email")
            .form(json!({"email":"reader@example.test"}))
            .await
            .assert_redirect_to("/password/reset");
        assert!(
            server.received_requests().await.unwrap().is_empty(),
            "request handler must queue rather than send"
        );
        for attempt in 1..=expected_attempts {
            app.command("queue:work database --stop-when-empty --max-jobs=1 --max-time=10")
                .await
                .assert_successful();
            app.scope(async || {
                let retrying = status == 503 && attempt < expected_attempts;
                assert_eq!(db::table("rust_jobs").count().await?, u64::from(retrying));
                assert_eq!(db::table("rust_failed_jobs").count().await?, u64::from(status != 200 && !retrying));
                if retrying {
                    db::table("rust_jobs").update(values! {
                        available_at: laravel::now().timestamp().checked_sub(std::time::Duration::from_secs(1))?,
                    }).await?;
                }
                Ok::<_, laravel::Error>(())
            }).await.unwrap();
        }
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), expected_attempts as usize);
        for request in requests {
            assert_eq!(
                request.headers["authorization"],
                "Bearer transactional-fixture-token"
            );
            let payload: serde_json::Value = request.body_json().unwrap();
            assert_eq!(payload["from"], "Fixture Blog <sender@example.test>");
            assert_eq!(payload["to"], "reader@example.test");
            assert_eq!(payload["subject"], "Reset Password Notification");
            assert!(
                payload["html"]
                    .as_str()
                    .unwrap()
                    .contains("/password/reset/")
            );
            assert!(!payload["html"].as_str().unwrap().contains("unused"));
        }
    }
}

#[tokio::test]
async fn popular_posts_aggregate_url_variants_and_keep_last_good_rank_until_expiry() {
    use laravel::model::create;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({"access_token":"synthetic-bearer","expires_in":3600,"token_type":"Bearer"}),
        ))
        .expect(1)
        .mount(&server)
        .await;
    let reports = Arc::new(AtomicUsize::new(0));
    let count = reports.clone();
    Mock::given(method("POST")).and(path("/v1beta/properties/123456:runReport"))
        .respond_with(move |request: &wiremock::Request| {
            assert_eq!(request.headers["authorization"], "Bearer synthetic-bearer");
            let payload: serde_json::Value = request.body_json().unwrap();
            assert_eq!(payload["limit"], "200");
            assert_eq!(payload["dateRanges"][0]["startDate"], "2026-10-31");
            assert_eq!(payload["dateRanges"][0]["endDate"], "2026-11-30");
            let rows = match count.fetch_add(1, Ordering::SeqCst) {
                0 => vec![
                    ("freek.dev/2-other", "90"),
                    ("https://freek.dev/1-old-name?ref=old", "60"),
                    ("https://freek.dev/1-current-name?ref=new", "50"),
                    ("https://freek.dev/3-draft", "999"),
                    ("https://freek.dev/4-archived", "888"),
                    ("https://freek.dev/999-missing", "777"),
                    ("https://freek.dev/topics/123-not-a-post", "666"),
                ],
                1 => Vec::new(),
                _ => return ResponseTemplate::new(503).set_body_json(json!({"error":{"code":503,"status":"UNAVAILABLE","message":"Fixture report unavailable"}})),
            };
            ResponseTemplate::new(200).set_body_json(json!({
                "dimensionHeaders":[{"name":"pageTitle"},{"name":"fullPageUrl"}],
                "metricHeaders":[{"name":"screenPageViews","type":"TYPE_INTEGER"}],
                "rowCount":rows.len(),
                "rows":rows.iter().map(|(url,views)| json!({"dimensionValues":[{"value":"Fixture GA title"},{"value":url}],"metricValues":[{"value":views}]})).collect::<Vec<_>>()
            }))
        }).expect(3).mount(&server).await;
    let credentials = json!({
        "type":"service_account", "client_email":"analytics-fixture@example.invalid",
        "private_key":include_str!("fixtures/analytics-test.pem"),"private_key_id":"synthetic-test-key",
        "token_uri":format!("{}/token",server.uri()),"project_id":"synthetic-project"
    });
    let client = spatie_analytics::Analytics::from_service_account_json(
        spatie_analytics::Config::new("123456")
            .unwrap()
            .endpoint(&server.uri())
            .unwrap(),
        &credentials.to_string(),
    )
    .unwrap();
    let errors = Arc::new(Mutex::new(Vec::new()));
    let captured = errors.clone();
    let app = freek_dev::application()
        .unwrap()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_services(move |services| {
            services.instance(client.clone());
        })
        .with_errors(move |errors, _| {
            errors.report_all(move |error| captured.lock().unwrap().push(error.to_string()));
        })
        .with_config(|config, _| {
            config.app.url = "http://localhost".into();
            config.queue.default = "database".into();
            config.cache.default = "database".into();
            let mut connection = ConnectionConfig::new("sqlite::memory:");
            connection.max_connections = 1;
            config.database.default = "test".into();
            config.database.add_connection("test", connection);
            config.set(freek_dev::edge_cache::EdgeCacheConfig::default());
        })
        .create();
    // Brussels is already on November 30 while UTC is still on November 29.
    app.travel_to(
        "2026-11-29T23:30:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    )
    .freeze_time();
    app.scope(async || {
        freek_dev::fixtures::schema().await?;
        for (id, title) in [
            (1_i64, "Combined winner"),
            (2, "Single runner-up"),
            (3, "Private fixture"),
            (4, "Archived fixture"),
        ] {
            create!(freek_dev::models::Post {
                id,
                title,
                slug: format!("rank-{id}"),
                published: id != 3,
                archived: id == 4,
                original_content: true,
                preview_secret: "fixture",
                publish_date: "2026-11-20T12:00:00".parse::<laravel::time::civil::DateTime>()?,
            })
            .await?;
        }
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.get("/")
        .await
        .assert_ok()
        .assert_dont_see("Popular articles");
    app.command("analytics:refresh-popular")
        .await
        .assert_successful();
    assert_eq!(reports.load(Ordering::SeqCst), 1);
    let response = app.get("/").await;
    response.assert_ok().assert_see("Popular articles");
    let document = scraper::Html::parse_document(&response.text());
    let titles: Vec<_> = document
        .select(
            &scraper::Selector::parse("section[aria-labelledby=popular-articles-heading] li a")
                .unwrap(),
        )
        .map(|a| a.text().collect::<String>())
        .collect();
    assert_eq!(titles, ["Combined winner", "Single runner-up"]);
    app.get("/?page=2")
        .await
        .assert_ok()
        .assert_dont_see("Popular articles");
    app.get("/originals")
        .await
        .assert_ok()
        .assert_dont_see("Popular articles");
    // A warm report is reused. An empty report and later provider failure must not replace IDs.
    app.command("analytics:refresh-popular")
        .await
        .assert_successful();
    assert_eq!(reports.load(Ordering::SeqCst), 1);
    for _ in 0..2 {
        app.travel(std::time::Duration::from_secs(3601));
        app.scope(async || freek_dev::popular::FetchPopularPosts.dispatch().await)
            .await
            .unwrap();
        app.command("queue:work database --stop-when-empty --max-time=10")
            .await
            .assert_successful();
        app.scope(async || {
            assert_eq!(
                freek_dev::popular::posts(1)
                    .await?
                    .iter()
                    .map(|post| post.id)
                    .collect::<Vec<_>>(),
                [1]
            );
            assert_eq!(laravel::db::table("rust_failed_jobs").count().await?, 0);
            Ok::<_, laravel::Error>(())
        })
        .await
        .unwrap();
    }
    assert!(
        errors
            .lock()
            .unwrap()
            .iter()
            .any(|error| error.contains("503"))
    );
    app.travel(std::time::Duration::from_secs(23 * 3600));
    app.scope(async || {
        assert!(freek_dev::popular::posts(8).await?.is_empty());
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn scheduled_cache_newsletter_and_popular_jobs_use_brussels_time() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/campaigns"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [], "links": {"next": null}, "meta": {"current_page": 1, "total": 0}
        })))
        .mount(&server)
        .await;
    let (app, reports) = app(server.uri()).await;
    app.travel_to(
        "2026-01-06T02:58:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    );
    app.command("schedule-monitor:sync")
        .await
        .assert_successful();
    app.scope(async || {
        let monitor =
            laravel::container::resolve::<spatie_schedule_monitor::ScheduleMonitor>().await?;
        let tasks = monitor.tasks().await?;
        assert_eq!(tasks.len(), 4);
        assert!(tasks.iter().all(|task| task.timezone == "Europe/Brussels"));
        for (name, cron, grace) in [
            ("site-search:crawl", "0 2 * * 1", 10),
            ("responsecache:clear", "0 0 * * *", 5),
            ("popular-posts", "0 4,16 * * *", 5),
            ("newsletter:sync-campaigns", "0 * * * *", 10),
        ] {
            let task = tasks.iter().find(|task| task.name == name).unwrap();
            assert_eq!(task.cron_expression, cron);
            assert_eq!(task.grace_minutes, grace);
        }
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    for (instant, queued) in [
        ("2026-01-06T02:59:00Z", 0),
        ("2026-01-06T03:00:00Z", 1),
        ("2026-01-06T04:00:00Z", 1),
        ("2026-07-07T02:00:00Z", 2),
        ("2026-07-07T03:00:00Z", 2),
        ("2026-01-06T15:00:00Z", 3),
        ("2026-07-07T14:00:00Z", 4),
    ] {
        app.travel_to(instant.parse::<laravel::time::Timestamp>().unwrap());
        let result = app.command("schedule:run").await;
        assert_eq!(
            result.exit_code(),
            0,
            "{instant}: {:?}",
            reports.lock().unwrap()
        );
        app.scope(async || {
            assert_eq!(
                laravel::db::table("rust_jobs").count().await?,
                queued,
                "{instant}"
            );
            Ok::<_, laravel::Error>(())
        })
        .await
        .unwrap();
    }
    app.get("/")
        .await
        .assert_ok()
        .assert_dont_see("Scheduled cache fixture");
    app.scope(async || {
        laravel::model::create!(freek_dev::models::Post {
            title: "Scheduled cache fixture",
            slug: "scheduled-cache",
            published: true,
            archived: false,
            original_content: true,
            preview_secret: "fixture-preview",
        })
        .await?;
        laravel::cache::put(
            "scheduler-fixture-unrelated",
            "keep",
            laravel::time::Span::new().hours(24),
        )
        .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.get("/")
        .await
        .assert_ok()
        .assert_dont_see("Scheduled cache fixture");
    app.travel_to(
        "2026-07-07T22:00:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    );
    app.command("schedule:run").await.assert_successful();
    app.get("/")
        .await
        .assert_ok()
        .assert_see("Scheduled cache fixture");
    app.scope(async || {
        assert_eq!(
            laravel::cache::get::<String>("scheduler-fixture-unrelated").await?,
            Some("keep".into())
        );
        assert_eq!(laravel::db::table("rust_jobs").count().await?, 5);
        let monitor =
            laravel::container::resolve::<spatie_schedule_monitor::ScheduleMonitor>().await?;
        assert_eq!(
            monitor
                .logs("popular-posts")
                .await?
                .iter()
                .filter(|log| log.kind == "finished")
                .count(),
            4
        );
        assert_eq!(
            monitor
                .logs("newsletter:sync-campaigns")
                .await?
                .iter()
                .filter(|log| log.kind == "finished")
                .count(),
            7
        );
        let clear = monitor.logs("responsecache:clear").await?;
        assert_eq!(
            clear
                .iter()
                .map(|log| log.kind.as_str())
                .collect::<Vec<_>>(),
            ["starting", "finished"]
        );
        assert_eq!(clear[1].exit_code, Some(0));
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn scheduled_crawl_is_inline_on_cloud_and_queued_elsewhere() {
    for (cloud, production) in [(false, false), (true, false), (true, true)] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/robots.txt"))
            .respond_with(ResponseTemplate::new(200).set_body_string("User-agent: *\nAllow: /\n"))
            .mount(&server)
            .await;
        Mock::given(method("GET")).and(path("/"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                "<title>Excluded root</title><a href='/1-crawl-fixture'>article</a><a href='/2-private'>private</a>rootonlyword", "text/html"
            ))
            .expect(u64::from(!production)).mount(&server).await;
        Mock::given(method("GET")).and(path("/1-crawl-fixture"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                "<title>Crawled title - Freek Van der Herten's blog on Laravel, PHP and AI</title><nav>navonlyword</nav><main>crawledneedle</main><div data-no-index>hiddenonlyword</div>", "text/html"
            ))
            .expect(u64::from(!production)).mount(&server).await;
        Mock::given(method("GET"))
            .and(path("/2-private"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_raw("<title>Private</title>privateneedle", "text/html")
                    .insert_header("site-search-do-not-index", "1"),
            )
            .expect(u64::from(!production))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/campaigns"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [], "links": {"next": null}, "meta": {"current_page": 1, "total": 0}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let origin = server.uri();
        let app = freek_dev::application()
            .unwrap()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_env("LARAVEL_CLOUD", if cloud { "1" } else { "0" })
            .with_env("SITE_SEARCH_ALLOW_PRIVATE_NETWORKS", "true")
            .with_config(move |config, _| {
                if production {
                    config.app.env = laravel::config::app::Environment::Production;
                }
                config.app.url = origin.clone();
                config.queue.default = "database".into();
                let mut connection = ConnectionConfig::new("sqlite::memory:");
                connection.max_connections = 1;
                config.database.default = "test".into();
                config.database.add_connection("test", connection);
                config.set(spatie_mailcoach_sdk::MailcoachConfig {
                    endpoint: origin,
                    api_token: "fixture-token".into(),
                });
            })
            .create();
        app.scope(async || {
            freek_dev::fixtures::schema().await?;
            laravel::model::create!(freek_dev::models::Post {
                title: "Crawl fixture",
                slug: "crawl-fixture",
                preview_secret: "crawl-fixture-preview",
                published: true,
                archived: false,
                original_content: true,
            })
            .await?;
            Ok::<_, laravel::Error>(())
        })
        .await
        .unwrap();
        app.travel_to(
            "2026-01-05T00:59:00Z"
                .parse::<laravel::time::Timestamp>()
                .unwrap(),
        );
        app.command("schedule-monitor:sync")
            .await
            .assert_successful();
        app.travel_to(
            "2026-01-05T01:00:00Z"
                .parse::<laravel::time::Timestamp>()
                .unwrap(),
        );
        if cloud {
            app.command("schedule:list --json")
                .await
                .assert_successful()
                .assert_output_contains("--sync");
        }
        app.command("schedule:run").await.assert_successful();
        app.scope(async || {
            assert_eq!(
                laravel::db::table("rust_jobs").count().await?,
                if cloud { 0 } else { 1 },
                "cloud={cloud}: {:?}",
                laravel::db::table("rust_jobs")
                    .value::<String>("payload")
                    .await?
            );
            assert_eq!(
                laravel::db::table("site_search_pages").count().await?,
                u64::from(cloud && !production)
            );
            let monitor =
                laravel::container::resolve::<spatie_schedule_monitor::ScheduleMonitor>().await?;
            let tasks = monitor.tasks().await?;
            assert_eq!(
                tasks
                    .iter()
                    .find(|task| task.name == "site-search:crawl")
                    .unwrap()
                    .grace_minutes,
                if cloud { 45 } else { 10 }
            );
            let logs = monitor.logs("site-search:crawl").await?;
            assert_eq!(
                logs.iter().map(|log| log.kind.as_str()).collect::<Vec<_>>(),
                ["starting", "finished"]
            );
            Ok::<_, laravel::Error>(())
        })
        .await
        .unwrap();
        if !cloud {
            app.command("queue:work database --stop-when-empty --max-time=10")
                .await
                .assert_successful();
        }
        if production {
            server.verify().await;
            continue;
        }
        app.scope(async || {
            assert_eq!(laravel::db::table("rust_jobs").count().await?, 0);
            assert_eq!(
                laravel::db::table("rust_failed_jobs").count().await?,
                0,
                "{:?}",
                laravel::db::table("rust_failed_jobs")
                    .value::<String>("exception")
                    .await?
            );
            assert_eq!(
                laravel::db::table("site_search_pages").count().await?,
                1,
                "requests: {:?}",
                server
                    .received_requests()
                    .await
                    .unwrap()
                    .iter()
                    .map(|request| request.url.path().to_string())
                    .collect::<Vec<_>>()
            );
            Ok::<_, laravel::Error>(())
        })
        .await
        .unwrap();
        app.get("/search?query=crawledneedle")
            .await
            .assert_ok()
            .assert_see("Crawl fixture");
        app.scope(async || {
            let search =
                spatie_site_search::SiteSearch::new(laravel::db::default_connection()?, "freek")?;
            assert_eq!(
                search.query("crawledneedle", 10).await?[0].title,
                "Crawled title"
            );
            for excluded in [
                "rootonlyword",
                "navonlyword",
                "hiddenonlyword",
                "privateneedle",
            ] {
                assert!(search.query(excluded, 10).await?.is_empty(), "{excluded}");
            }
            assert_eq!(laravel::db::table("rust_jobs").count().await?, 0);
            assert_eq!(laravel::db::table("rust_failed_jobs").count().await?, 0);
            Ok::<_, laravel::Error>(())
        })
        .await
        .unwrap();
    }
}
