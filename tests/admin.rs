#![cfg(feature = "fixtures")]

use app::models::{Post, User};
use laravel::config::database::ConnectionConfig;
use laravel::db::{self, Values, col};
use laravel::model::create;
use laravel::testing::prelude::*;
use serde_json::json;
use spatie_tags::HasTags;

async fn app() -> Application {
    configured_app(|builder| builder).await
}

async fn configured_app(
    configure: impl FnOnce(
        laravel::foundation::ApplicationBuilder,
    ) -> laravel::foundation::ApplicationBuilder,
) -> Application {
    let app = app::testing::configure().unwrap().with_config(|config, _| {
        config.app.url = "http://localhost".into();
        config.app.key = Some("base64:eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHg=".into());
        config.session.driver = laravel::config::session::Driver::Memory;
        config.queue.default = "database".into();
        let mut connection = ConnectionConfig::new("sqlite::memory:");
        connection.max_connections = 1;
        config.database.default = "test".into();
        config.database.add_connection("test", connection);
    });
    let app = configure(app).create();
    app.scope(async || {
        app::preview::fixtures::schema().await?;
        create!(User {
            name: "Admin fixture",
            email: "freek@spatie.be",
            password: laravel::hash::PasswordHash::from("unusable-fixture-password"),
            admin: false,
        })
        .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app
}

async fn admin(app: &Application) -> User {
    app.scope(async || User::query().find(1).await)
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn admin_requires_the_php_authorized_email_not_the_admin_flag() {
    let app = app().await;
    app.get("/admin/posts")
        .await
        .assert_status(302)
        .assert_header("location", "/login");
    let outsider = app
        .scope(async || {
            create!(User {
                name: "Not authorized",
                email: "outsider@example.test",
                password: laravel::hash::PasswordHash::from("unusable"),
                admin: true,
            })
            .await
        })
        .await
        .unwrap();
    app.get("/admin/posts")
        .acting_as(&outsider)
        .await
        .assert_status(403);
    app.post("/admin/posts")
        .acting_as(&outsider)
        .form(json!({"title":"Forbidden","text":"No"}))
        .await
        .assert_status(403);
    app.get("/admin/posts")
        .acting_as(&admin(&app).await)
        .await
        .assert_ok()
        .assert_header("cache-control", "private, no-store");
}

#[tokio::test]
async fn admin_content_changes_purge_without_a_queue_or_worker() {
    use laravel::http::client;
    use laravel::time::ToSpan;
    let app = configured_app(|builder| {
        builder.with_config(|config, _| {
            config.set(app::config::services::EdgeCacheConfig {
                cloud_token: "fixture-purge-token".into(),
                cloud_environment: "fixture-environment".into(),
                ..Default::default()
            });
        })
    })
    .await;
    app.freeze_time();
    app.scope(async || db::default_connection()?.schema().drop("rust_jobs").await)
        .await
        .unwrap();
    let http = app
        .scope(async || {
            client::fake().prevent_stray_requests().with(
                "https://cloud.laravel.com/api/environments/fixture-environment/purge-edge-cache",
                client::response().status(200),
            )
        })
        .await;
    let user = admin(&app).await;
    app.post("/admin/posts")
        .acting_as(&user)
        .form(json!({
            "title":"Live cache fixture","text":"Body","original_content":"true","published":"true"
        }))
        .await
        .assert_status(302);
    app.get("/").await.assert_see("Live cache fixture");
    app.tick("edge-cache:retry").await.unwrap();
    http.assert_nothing_sent();
    app.travel(30.seconds());
    app.post("/admin/posts/1")
        .acting_as(&user)
        .form(json!({
            "title":"Edited cache fixture","text":"New body","original_content":"true"
        }))
        .await
        .assert_status(302);
    app.get("/").await.assert_dont_see("Live cache fixture");
    app.travel(34.seconds());
    app.tick("edge-cache:retry").await.unwrap();
    http.assert_nothing_sent();
    app.travel(1.seconds());
    app.tick("edge-cache:retry").await.unwrap();
    http.assert_sent_count(1);
    app.post("/admin/posts/1/delete")
        .acting_as(&user)
        .await
        .assert_status(302);
    app.post("/admin/newsletter-testimonials").acting_as(&user).form(json!({
        "author_name":"Cache fixture","text":"Public page change","sort_order":"1","is_active":"true"
    })).await.assert_status(302);
    app.travel(64.seconds());
    app.tick("edge-cache:retry").await.unwrap();
    http.assert_sent_count(1);
    app.travel(1.seconds());
    app.tick("edge-cache:retry").await.unwrap();
    app.tick("edge-cache:retry").await.unwrap();
    http.assert_sent_count(2);
}

#[tokio::test]
async fn every_resource_lists_creates_edits_and_deletes_through_the_shared_components() {
    let app = app().await;
    let user = admin(&app).await;
    for (slug, input, expected) in [
        (
            "posts",
            json!({"title":"An original fixture","text":"## Good content","original_content":"true","tags":"rust, php"}),
            "An original fixture",
        ),
        (
            "links",
            json!({"title":"Community fixture","url":"https://example.test/link"}),
            "Community fixture",
        ),
        (
            "ads",
            json!({"text":"Sponsor fixture","starts_at":"2026-12-01","ends_at":"2026-12-31"}),
            "Sponsor fixture",
        ),
        ("tags", json!({"name":"Testing fixture"}), "Testing fixture"),
        (
            "talks",
            json!({"title":"Talk fixture","location":"Antwerp","presented_at":"2026-11-23"}),
            "Talk fixture",
        ),
        (
            "videos",
            json!({"title":"Video fixture","text":"Video description","embed":"<iframe src=\"https://example.test/video\"></iframe>"}),
            "Video fixture",
        ),
        (
            "newsletter-testimonials",
            json!({"author_name":"Reader fixture","text":"Very useful","sort_order":"7","is_active":"true"}),
            "Reader fixture",
        ),
        (
            "users",
            json!({"name":"New reader fixture","email":"new-reader@example.test"}),
            "New reader fixture",
        ),
    ] {
        app.get(format!("/admin/{slug}"))
            .acting_as(&user)
            .await
            .assert_ok();
        app.get(format!("/admin/{slug}/create"))
            .acting_as(&user)
            .await
            .assert_ok()
            .assert_see("Create");
        let response = app
            .post(format!("/admin/{slug}"))
            .acting_as(&user)
            .form(input.clone())
            .await;
        response.assert_status(302);
        let location = response.header("location").unwrap().to_owned();
        app.get(&location)
            .acting_as(&user)
            .await
            .assert_ok()
            .assert_see(expected);
        app.get(format!("/admin/{slug}"))
            .acting_as(&user)
            .await
            .assert_ok()
            .assert_see(expected);
        let update = location.trim_end_matches("/edit");
        app.post(update)
            .acting_as(&user)
            .form(input)
            .await
            .assert_status(302);
        app.post(format!("{update}/delete"))
            .acting_as(&user)
            .await
            .assert_status(302);
        app.get(&location).acting_as(&user).await.assert_status(404);
    }
}

#[tokio::test]
async fn post_listing_puts_unscheduled_first_formats_dates_and_allows_search_and_sort() {
    let app = app().await;
    let user = admin(&app).await;
    app.scope(async || {
        for (title, date) in [
            ("Scheduled fixture", Some("2026-03-14T09:26:53")),
            ("Unscheduled fixture", None),
        ] {
            create!(Post {
                title,
                slug: title.to_lowercase(),
                text: "fixture",
                publish_date: date
                    .map(|date| date.parse::<laravel::time::civil::DateTime>().unwrap()),
                published: false,
                archived: false,
                original_content: false,
                preview_secret: "synthetic-preview-secret"
            })
            .await?;
        }
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    let response = app.get("/admin/posts").acting_as(&user).await;
    response
        .assert_ok()
        .assert_see("Mar 14, 2026 09:26")
        .assert_dont_see("09:26:53")
        .assert_see("Not scheduled");
    assert!(
        response.text().find("Unscheduled fixture").unwrap()
            < response.text().find("Scheduled fixture").unwrap()
    );
    app.get("/admin/posts?q=Scheduled%20fixture&sort=title&direction=asc&per_page=10")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_see("Scheduled fixture");
    app.get("/admin/search?q=Unscheduled")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_see("Unscheduled fixture");
}

#[tokio::test]
async fn invalid_forms_preserve_input_and_do_not_write_partial_records() {
    let app = app().await;
    let user = admin(&app).await;
    app.post("/admin/posts")
        .acting_as(&user)
        .form(json!({"title":"Keep this title","text":"","shared_tweet_url":""}))
        .await
        .assert_status(422)
        .assert_see("Keep this title")
        .assert_see("Text is required");
    app.post("/admin/talks")
        .acting_as(&user)
        .form(json!({"title":"Missing location","presented_at":"bad date"}))
        .await
        .assert_status(422)
        .assert_see("Location is required")
        .assert_see("Enter a valid date");
    app.post("/admin/newsletter-testimonials").acting_as(&user).form(json!({"author_name":"Reader","text":"Useful","sort_order":"-1","author_url":"javascript:alert(1)"})).await.assert_status(422).assert_see("Use zero or a positive number").assert_see("Use an HTTP or HTTPS URL");
    app.scope(async || {
        assert_eq!(Post::query().count().await?, 0);
        assert_eq!(db::table("talks").count().await?, 0);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn tweet_forms_save_snapshots_and_cannot_publish_stale_metadata() {
    let app = app().await;
    let user = admin(&app).await;
    app.post("/admin/posts").acting_as(&user).form(json!({"title":"Tweet fixture","shared_tweet_url":"https://x.com/freekmurze/status/123","shared_tweet_author":"Freek","shared_tweet_text":"Use the full tweet text","original_content":"true"})).await.assert_status(302);
    app.scope(async || {
        let post = Post::query().find(1).await?.unwrap();
        assert!(!post.original_content);
        assert_eq!(
            post.shared_tweet_text.as_deref(),
            Some("Use the full tweet text")
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.post("/admin/posts/1").acting_as(&user).form(json!({"title":"Tweet fixture","shared_tweet_url":"https://x.com/freekmurze/status/456","shared_tweet_author":"Freek","shared_tweet_text":"Use the full tweet text"})).await.assert_status(422).assert_see("The URL changed");
    app.post("/admin/load-tweet")
        .acting_as(&user)
        .form(json!({"shared_tweet_url":"https://evil.test/status/123"}))
        .await
        .assert_status(302);
}

#[tokio::test]
async fn schedule_actions_are_idempotent_and_create_and_schedule_keeps_a_draft() {
    let app = app().await;
    let user = admin(&app).await;
    app.post("/admin/posts")
        .acting_as(&user)
        .form(json!({"title":"Scheduled draft","text":"Useful text","intent":"schedule"}))
        .await
        .assert_status(302);
    let date = app
        .scope(async || Post::query().find(1).await)
        .await
        .unwrap()
        .unwrap()
        .publish_date;
    assert!(date.is_some());
    app.get("/admin/posts/1/edit")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_see(&format!(
            "value=\"{}\"",
            date.unwrap().strftime("%Y-%m-%dT%H:%M:%S")
        ));
    app.post("/admin/posts/1/schedule")
        .acting_as(&user)
        .await
        .assert_status(302);
    app.scope(async || {
        let post = Post::query().find(1).await?.unwrap();
        assert_eq!(post.publish_date, date);
        assert!(!post.published);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.post("/admin/posts")
        .acting_as(&user)
        .form(json!({"title":"Unscheduled draft","text":"**Schedule me**"}))
        .await
        .assert_status(302);
    app.post("/admin/posts/2/schedule")
        .acting_as(&user)
        .await
        .assert_status(302);
    app.scope(async || {
        let post = Post::query().find(2).await?.unwrap();
        assert!(post.publish_date.is_some());
        assert_ne!(post.publish_date, date);
        assert!(!post.published);
        assert!(
            post.html
                .as_deref()
                .unwrap()
                .contains("<strong>Schedule me</strong>")
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn post_save_regenerates_editorial_html_and_bulk_delete_cleans_tag_pivots() {
    let app = app().await;
    app.travel_to(
        "2026-03-29T22:15:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    )
    .freeze_time();
    let user = admin(&app).await;
    app.get("/")
        .await
        .assert_ok()
        .assert_dont_see("Markdown fixture");
    app.post("/admin/posts")
        .acting_as(&user)
        .form(json!({"title":"Markdown fixture","text":"**Important**","tags":"rust, php","published":"true"}))
        .await
        .assert_status(302);
    app.scope(async || {
        let post = Post::query().find(1).await?.unwrap();
        assert!(
            post.html
                .as_deref()
                .unwrap()
                .contains("<strong>Important</strong>")
        );
        assert_eq!(post.taggable().tags().get().await?.len(), 2);
        assert!(post.published);
        assert_eq!(
            post.publish_date.unwrap().to_string(),
            "2026-03-30T00:15:00"
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.get("/")
        .await
        .assert_ok()
        .assert_see("Markdown fixture");
    app.travel_to(
        "2026-03-30T10:23:41Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    )
    .freeze_time();
    app.post("/admin/posts/1")
        .acting_as(&user)
        .form(json!({"title":"Updated fixture","text":"**Revised**","tags":"rust","published":"true","publish_date":"2026-03-30T00:15:00"}))
        .await
        .assert_status(302);
    app.scope(async || {
        let post = Post::query().find(1).await?.unwrap();
        assert_eq!(
            post.publish_date.unwrap().to_string(),
            "2026-03-30T00:15:00"
        );
        assert!(
            post.html
                .as_deref()
                .unwrap()
                .contains("<strong>Revised</strong>")
        );
        assert_eq!(post.taggable().tags().get().await?.len(), 1);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.post("/admin/posts/1")
        .acting_as(&user)
        .form(json!({"title":"Updated fixture","text":"**Revised**","tags":"rust","published":"true","publish_date":"2025-11-07T09:13:42"}))
        .await
        .assert_status(302);
    assert_eq!(
        app.scope(async || Post::query().find(1).await)
            .await
            .unwrap()
            .unwrap()
            .publish_date
            .unwrap()
            .to_string(),
        "2025-11-07T09:13:42"
    );
    app.post("/admin/posts/bulk-delete")
        .acting_as(&user)
        .form([("ids[]", "1")])
        .await
        .assert_status(302);
    app.scope(async || {
        assert_eq!(Post::query().count().await?, 0);
        assert_eq!(db::table("taggables").count().await?, 0);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn pending_links_offer_moderation_and_rejection_uses_the_shared_action() {
    let app = app().await;
    let user = admin(&app).await;
    app.scope(async || {
        db::table("links")
            .insert(
                Values::new()
                    .set("id", 1)
                    .set("user_id", user.id)
                    .set("title", "Review fixture")
                    .set("slug", "review-fixture")
                    .set("url", "https://example.test")
                    .set("status", "pending"),
            )
            .await
    })
    .await
    .unwrap();
    app.get("/admin/links/1/edit")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_see("Approve and create post")
        .assert_see("Reject");
    app.post("/admin/links/1/reject")
        .acting_as(&user)
        .await
        .assert_status(302);
    app.get("/admin/links/1/edit")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_dont_see("Moderate submission");
    app.scope(async || {
        let status: Option<String> = db::table("links")
            .filter(col("id").eq(1))
            .value("status")
            .await?;
        assert_eq!(status.as_deref(), Some("rejected"));
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn analytics_and_newsletter_show_explicit_unavailable_states() {
    let app = app().await;
    let user = admin(&app).await;
    app.get("/admin/analytics?chart_days=180&post_days=365")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_see("Analytics")
        .assert_see("unavailable");
    app.get("/admin/dashboard")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_see("Dashboard");
    app.get("/admin/generate-newsletter")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_see("Generate newsletter");
    app.post("/admin/generate-newsletter")
        .acting_as(&user)
        .await
        .assert_status(502)
        .assert_see("could not be created");
}

#[tokio::test]
async fn read_only_copy_denies_authenticated_admin_reads_and_writes() {
    let app = configured_app(|builder| {
        builder.with_config(|config, _| {
            config.set(app::preview::copy_preview::CopyPreview {
                enabled: true,
                asset_origin: None,
            });
        })
    })
    .await;
    let user = admin(&app).await;
    for path in [
        "/admin/posts",
        "/admin/posts/1/edit",
        "/admin/analytics",
        "/admin/generate-newsletter",
    ] {
        app.get(path).acting_as(&user).await.assert_status(403);
    }
    for path in [
        "/admin/posts",
        "/admin/posts/1/schedule",
        "/admin/links/1/approve",
        "/admin/attachments",
        "/admin/generate-newsletter",
    ] {
        app.post(path).acting_as(&user).await.assert_status(403);
    }
    app.scope(async || {
        assert_eq!(Post::query().count().await?, 0);
        assert_eq!(db::table("rust_jobs").count().await?, 0);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn tweet_loader_extracts_plain_text_without_running_provider_html() {
    let app = app().await;
    let user = admin(&app).await;
    let _http = app.scope(async || laravel::http::client::fake().prevent_stray_requests().with(
        "https://publish.x.com/oembed*",
        laravel::http::client::response().json(json!({"author_name":"Fixture Author","html":"<blockquote><p>A &amp; B<br>Second line</p><script>bad()</script></blockquote>"})),
    )).await;
    app.post("/admin/load-tweet")
        .acting_as(&user)
        .form(json!({"shared_tweet_url":"https://x.com/fixture/status/123"}))
        .await
        .assert_ok()
        .assert_json_path("shared_tweet_author", "Fixture Author")
        .assert_json_path("shared_tweet_text", "A & B\nSecond line");
}

#[tokio::test]
async fn editor_uploads_store_allowed_content_and_reject_disguised_scripts() {
    use base64::Engine;
    use laravel::http::client::Attachment;

    let app = app().await;
    let user = admin(&app).await;
    let disk = app
        .scope(async || laravel::storage::fake("admin-uploads"))
        .await
        .unwrap();
    let png = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aWQAAAABJRU5ErkJggg==")
        .unwrap();
    let response = app
        .post("/admin/attachments")
        .acting_as(&user)
        .header("accept", "application/json")
        .attach("file", Attachment::from_data(png.clone(), "fixture.png"))
        .await;
    response.assert_ok().assert_json_path("image", true);
    let url = response.json()["url"].as_str().unwrap().to_owned();
    let path = url.strip_prefix("http://localhost/admin-uploads/").unwrap();
    app.scope(async || disk.assert_contents(path, png).await)
        .await;
    app.post("/admin/attachments")
        .acting_as(&user)
        .header("accept", "application/json")
        .attach(
            "file",
            Attachment::from_data("<?php echo 'unsafe';", "not-an-image.png").mime("image/png"),
        )
        .await
        .assert_status(422);
}

#[tokio::test]
async fn editor_uploads_use_the_attached_assets_bucket_not_the_default_or_og_disk() {
    use base64::Engine;
    use laravel::http::client::Attachment;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_bytes, headers, method, path_regex},
    };

    let bucket = MockServer::start().await;
    let png = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aWQAAAABJRU5ErkJggg==")
        .unwrap();
    Mock::given(method("PUT"))
        .and(path_regex(r"^/assets/admin-uploads/[a-zA-Z0-9]{40}\.png$"))
        .and(headers(
            "cache-control",
            vec!["public", "max-age=31536000", "immutable"],
        ))
        .and(body_bytes(png.clone()))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&bucket)
        .await;
    let disks = json!([
        {"disk":"object-storage", "bucket":"assets", "endpoint":bucket.uri(),
         "access_key_id":"assets-key", "access_key_secret":"assets-secret"},
        {"disk":"og-images", "bucket":"unchanged-og", "endpoint":bucket.uri(),
         "access_key_id":"og-key", "access_key_secret":"og-secret", "is_default":true}
    ])
    .to_string();
    let app = configured_app(|builder| {
        builder
            .with_env("LARAVEL_CLOUD_DISK_CONFIG", disks)
            .with_env("ASSETS_ON_OBJECT_STORAGE", "true")
            .with_env("OBJECT_STORAGE_URL", "https://cdn.test")
    })
    .await;
    let response = app
        .post("/admin/attachments")
        .acting_as(&admin(&app).await)
        .attach("file", Attachment::from_data(png, "fixture.png"))
        .await;
    response.assert_ok().assert_json_path("image", true);
    assert!(
        response.json()["url"]
            .as_str()
            .unwrap()
            .starts_with("https://cdn.test/admin-uploads/")
    );
}

#[tokio::test]
async fn newsletter_action_creates_a_draft_and_shows_the_result_without_sending() {
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };
    let server = MockServer::start().await;
    Mock::given(method("GET")).and(path("/api/campaigns")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data":[{"uuid":"previous","name":"freek.dev newsletter #100","status":"draft","created_at":"2026-11-25T12:00:00Z"}],"links":{"next":null},"meta":{"current_page":1,"total":1}}))).expect(1).mount(&server).await;
    Mock::given(method("POST")).and(path("/api/campaigns")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"data":{"uuid":"new-draft","name":"freek.dev newsletter #101","status":"draft"}}))).expect(1).mount(&server).await;
    let endpoint = server.uri();
    let app = configured_app(|builder| {
        builder.with_config(move |config, _| {
            config.set(spatie_mailcoach_sdk::MailcoachConfig {
                api_token: "fixture-token".into(),
                endpoint,
            });
        })
    })
    .await;
    let user = admin(&app).await;
    app.post("/admin/generate-newsletter")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_see("Newsletter #101 created")
        .assert_see("/campaigns/new-draft");
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    let payload: serde_json::Value = requests
        .iter()
        .find(|request| request.method == "POST")
        .unwrap()
        .body_json()
        .unwrap();
    assert_eq!(payload["name"], "freek.dev newsletter #101");
    assert!(payload.get("scheduled_at").is_none());
}

#[tokio::test]
async fn analytics_aggregates_url_variants_filters_drafts_and_preserves_periods() {
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({"access_token":"synthetic-token","expires_in":3600,"token_type":"Bearer"}),
        ))
        .mount(&server)
        .await;
    Mock::given(method("POST")).and(path("/v1beta/properties/123456:runReport")).respond_with(|request: &wiremock::Request| {
        let payload: serde_json::Value = request.body_json().unwrap();
        let (dimensions, metrics, rows) = match payload["dimensions"][0]["name"].as_str().unwrap() {
            "date" => (vec!["date"], vec!["activeUsers", "screenPageViews"], vec![(vec!["20261128"], vec!["19", "41"]), (vec!["20261129"], vec!["7", "59"])]),
            "pageTitle" => (vec!["pageTitle","fullPageUrl"], vec!["screenPageViews"], vec![(vec!["GA title","freek.dev/1-old?ref=one"],vec!["61"]),(vec!["GA title","https://freek.dev/1-new?ref=two"],vec!["43"]),(vec!["GA title","freek.dev/2-runner-up"],vec!["90"]),(vec!["GA draft","freek.dev/3-draft"],vec!["999"])]),
            "pageReferrer" => (vec!["pageReferrer"],vec!["screenPageViews"],vec![(vec!["https://example.test/referrer"],vec!["23"])]),
            "country" => (vec!["country"],vec!["screenPageViews"],vec![(vec!["Belgium"],vec!["39"])]),
            other => panic!("Unexpected dimension {other}"),
        };
        ResponseTemplate::new(200).set_body_json(json!({"dimensionHeaders":dimensions.iter().map(|name|json!({"name":name})).collect::<Vec<_>>(),"metricHeaders":metrics.iter().map(|name|json!({"name":name,"type":"TYPE_INTEGER"})).collect::<Vec<_>>(),"rowCount":rows.len(),"rows":rows.iter().map(|(dimensions,metrics)|json!({"dimensionValues":dimensions.iter().map(|value|json!({"value":value})).collect::<Vec<_>>(),"metricValues":metrics.iter().map(|value|json!({"value":value})).collect::<Vec<_>>()})).collect::<Vec<_>>()}))
    }).mount(&server).await;
    let credentials = json!({"type":"service_account","client_email":"analytics-fixture@example.invalid","private_key":include_str!("fixtures/analytics-test.pem"),"private_key_id":"synthetic-test-key","token_uri":format!("{}/token",server.uri()),"project_id":"synthetic-project"});
    let client = spatie_analytics::Analytics::from_service_account_json(
        spatie_analytics::Config::new("123456")
            .unwrap()
            .endpoint(&server.uri())
            .unwrap(),
        &credentials.to_string(),
    )
    .unwrap();
    let app = configured_app(|builder| {
        builder.with_services(move |services| {
            services.instance(client);
        })
    })
    .await;
    app.scope(async || {
        for (id, title, published) in [
            (1, "Current canonical title", true),
            (2, "Runner-up title", true),
            (3, "Draft must stay hidden", false),
        ] {
            create!(Post {
                id,
                title,
                slug: format!("post-{id}"),
                published,
                archived: false,
                original_content: false,
                preview_secret: "synthetic-preview-secret"
            })
            .await?;
        }
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    let response = app
        .get("/admin/analytics?chart_days=180&post_days=365&per_page=25")
        .acting_as(&admin(&app).await)
        .await;
    response
        .assert_ok()
        .assert_dont_see("unavailable")
        .assert_see("Current canonical title")
        .assert_see("104")
        .assert_see("Belgium")
        .assert_see("100")
        .assert_dont_see("Draft must stay hidden");
    assert!(
        response.text().find("Current canonical title").unwrap()
            < response.text().find("Runner-up title").unwrap()
    );
    let ascending = app
        .get("/admin/analytics?chart_days=180&post_days=365&per_page=25&direction=asc")
        .acting_as(&admin(&app).await)
        .await;
    ascending.assert_ok().assert_see("value=\"asc\" selected");
    assert!(
        ascending.text().find("Runner-up title").unwrap()
            < ascending.text().find("Current canonical title").unwrap()
    );
    let reports: Vec<_> = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|request| request.url.path().contains("runReport"))
        .map(|request| request.body_json::<serde_json::Value>().unwrap())
        .collect();
    assert!(reports.iter().any(|report| report["limit"] == "181"));
    assert!(reports.iter().any(|report| report["limit"] == "200"));
}
