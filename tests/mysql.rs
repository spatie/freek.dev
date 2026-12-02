#![cfg(feature = "fixtures")]

use app::models::Post;
use laravel::config::database::ConnectionConfig;
use laravel::model::create;
use laravel::testing::prelude::*;
use spatie_tags::{HasTags, Tags};

#[path = "../database/migrations/2026_11_30_000000_create_rust_sessions.rs"]
mod native_sessions;

#[path = "../database/migrations/2026_11_30_000001_create_rust_queues.rs"]
mod native_queue;

#[tokio::test]
#[ignore = "requires BLOG_TEST_MYSQL_URL pointing at an empty disposable local database"]
async fn original_mysql_schema_supports_http_routes_and_php_brussels_dates() {
    let url = std::env::var("BLOG_TEST_MYSQL_URL").expect("set the disposable database URL");
    let parsed = url::Url::parse(&url).unwrap();
    assert_eq!(parsed.host_str(), Some("127.0.0.1"));
    assert!(parsed.path().starts_with("/freek_migration_test"));
    let mailcoach = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .and(wiremock::matchers::path("/api/transactional-mails/send"))
        .respond_with(wiremock::ResponseTemplate::new(204))
        .expect(5)
        .mount(&mailcoach)
        .await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .and(wiremock::matchers::path("/token"))
        .respond_with(
            wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token":"synthetic-bearer", "expires_in":3600, "token_type":"Bearer"
            })),
        )
        .expect(1)
        .mount(&mailcoach)
        .await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .and(wiremock::matchers::path("/v1beta/properties/123456:runReport"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "dimensionHeaders":[{"name":"pageTitle"},{"name":"fullPageUrl"}],
            "metricHeaders":[{"name":"screenPageViews","type":"TYPE_INTEGER"}],
            "rowCount":1,
            "rows":[{"dimensionValues":[{"value":"MySQL fixture"},{"value":"freek.dev/1-mysql-fixture"}],"metricValues":[{"value":"42"}]}]
        })))
        .expect(1)
        .mount(&mailcoach)
        .await;
    let credentials = serde_json::json!({
        "type":"service_account", "client_email":"analytics-fixture@example.invalid",
        "private_key":include_str!("fixtures/analytics-test.pem"), "private_key_id":"synthetic-test-key",
        "token_uri":format!("{}/token", mailcoach.uri()), "project_id":"synthetic-project"
    });
    let analytics = spatie_analytics::Analytics::from_service_account_json(
        spatie_analytics::Config::new("123456")
            .unwrap()
            .endpoint(&mailcoach.uri())
            .unwrap(),
        &credentials.to_string(),
    )
    .unwrap();
    let web_database_url = url.clone();
    let copy_database_url = url.clone();
    let php_database_url = url.clone();
    let endpoint = mailcoach.uri();
    let app = app::testing::configure()
        .unwrap()
        .with_env("MAILCOACH_EMAIL_LIST_UUID", "fixture-list")
        .with_env("MAIL_MAILER", "mailcoach")
        .with_env("MAILCOACH_DOMAIN", mailcoach.uri())
        .with_env("MAILCOACH_TOKEN", "transactional-fixture-token")
        .with_services(move |services| {
            services.instance(analytics.clone());
        })
        .with_config(move |config, _| {
            config.app.url = "http://localhost".into();
            config.app.key = Some("base64:eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHg=".into());
            config.session.driver = laravel::config::session::Driver::Database;
            config.queue.default = "database".into();
            config.cache.default = "database".into();
            config.set(spatie_mailcoach_sdk::MailcoachConfig {
                api_token: "fixture-token".into(),
                endpoint,
            });
            config.set(app::config::services::EdgeCacheConfig::default());
            config.database.default = "test".into();
            config
                .database
                .add_connection("test", ConnectionConfig::new(&url));
        })
        .create();
    app.scope(async || {
        let connection = laravel::db::default_connection()?;
        let tables: Option<i64> = connection
            .query("SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = DATABASE()")
            .scalar()
            .await?;
        assert_eq!(
            tables,
            Some(0),
            "source-schema import requires an empty disposable database"
        );
        connection
            .query(include_str!("../database/source/mysql-schema.sql"))
            .unprepared()
            .await?;
        connection
            .query(include_str!("fixtures/mysql-source-additions.sql"))
            .unprepared()
            .await?;
        connection.query("INSERT INTO monitored_scheduled_tasks (id,name,cron_expression,grace_time_in_minutes,timezone,last_started_at) VALUES (9001,'PHP sentinel','0 3 * * *',17,'Europe/Brussels','2026-01-01 03:00:00'); INSERT INTO monitored_scheduled_task_log_items (id,monitored_scheduled_task_id,type,meta) VALUES (9001,9001,'starting','{\"source\":\"PHP sentinel\"}');").unprepared().await?;
        let mut transaction = connection.begin().await?;
        native_sessions::migrate(&mut transaction).await?;
        native_queue::migrate(&mut transaction).await?;
        transaction.commit().await?;
        let post = create!(Post {
            title: "MySQL fixture",
            slug: "mysql-fixture",
            html: "<p>Persisted editorial HTML</p>",
            published: true,
            archived: false,
            original_content: true,
            publish_date: "2026-02-10T12:00:00".parse::<laravel::time::civil::DateTime>()?,
            preview_secret: "disposable-test-only",
        })
        .await?;
        post.taggable()
            .sync_names(&Tags::new("en")?, &["php"], None)
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.command("app:migrate-og-requests")
        .await
        .assert_successful();
    app.command("app:migrate-og-requests")
        .await
        .assert_successful();
    app.scope(async || {
        use laravel::db::{self, col};
        assert!(
            db::default_connection()?
                .schema()
                .has_table("rust_post_image_requests")
                .await?
        );
        assert!(
            !db::default_connection()?
                .schema()
                .has_table("rust_cache")
                .await?
        );
        assert_eq!(
            db::table("migrations")
                .filter(col("migration").like("2026_%"))
                .count()
                .await?,
            1
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    // Upgrade the first Cloud checkpoint's unrecorded native tables without resetting data.
    app.command("migrate --force").await.assert_successful();
    app.scope(async || {
        // Recreate the already-migrated monitor schema from the previous package revision.
        laravel::db::default_connection()?.query("ALTER TABLE rust_monitored_scheduled_tasks DROP COLUMN registered_on_oh_dear_at, DROP COLUMN last_pinged_at; ALTER TABLE rust_monitored_scheduled_task_log_items DROP COLUMN output; DELETE FROM migrations WHERE migration = '2026_11_30_000005_upgrade_rust_schedule_monitor';").unprepared().await?;
        let connection = laravel::db::default_connection()?;
        connection.query("DROP TABLE suspicious_login_attempts; CREATE TABLE suspicious_login_attempts (id VARCHAR(255) PRIMARY KEY, user_type VARCHAR(255) NOT NULL, user_id VARCHAR(255) NULL, identifier VARCHAR(255) NULL, successful BOOLEAN NOT NULL, trusted BOOLEAN NOT NULL, created_at BIGINT NOT NULL, data TEXT NOT NULL); INSERT INTO suspicious_login_attempts VALUES ('old-history-sentinel','fixture-user','1',NULL,TRUE,TRUE,1767225600,'{\"old_reason_enum\":\"NewDevice\"}'); DELETE FROM migrations WHERE migration = '2026_12_01_000006_upgrade_native_login_history';").unprepared().await?;
        connection.query("DROP TABLE site_search_metadata; DROP TABLE site_search_fulltext; DELETE FROM migrations WHERE migration = '2026_12_01_000008_upgrade_native_search';").unprepared().await?;
        Ok::<_, laravel::Error>(())
    }).await.unwrap();
    app.command("migrate --force").await.assert_successful();
    app.command("migrate --force").await.assert_successful();
    for (path, html) in [
        ("/", "<a href='/1-mysql-fixture'>Fixture</a>"),
        (
            "/1-mysql-fixture",
            "<title>Laravel migration fixture</title><main>Only disposable content</main>",
        ),
    ] {
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(path))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_raw(html, "text/html"))
            .expect(1)
            .mount(&mailcoach)
            .await;
    }
    app.scope(async || {
        let search =
            spatie_site_search::SiteSearch::new(laravel::db::default_connection()?, "freek")?;
        assert_eq!(
            search
                .crawl(
                    spatie_site_search::SearchConfig::new(&mailcoach.uri())?.ignore_urls(["/"])?,
                    |crawler| crawler.fetcher(
                        spatie_crawler::HttpFetcher::builder()
                            .allow_private_networks(true)
                            .build()
                            .unwrap()
                    )
                )
                .await?,
            1
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.scope(async || {
        assert_eq!(
            laravel::db::table("suspicious_login_attempts_v1")
                .value::<String>("data")
                .await?,
            Some(r#"{"old_reason_enum":"NewDevice"}"#.into())
        );
        assert_eq!(
            laravel::db::table("suspicious_login_attempts")
                .count()
                .await?,
            0
        );
        assert!(
            laravel::db::default_connection()?
                .schema()
                .has_column("suspicious_login_attempts", "observed_at")
                .await?
        );
        assert!(
            laravel::db::default_connection()?
                .schema()
                .has_table("login_attempts")
                .await?
        );
        laravel::db::table("cache")
            .insert(laravel::db::values! {
                key: "php-cache-sentinel", value: "PHP-only payload", expiration: 2000000000_i64,
            })
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    let web = app::testing::configure()
        .unwrap()
        .with_config(move |config, _| {
            config.app.url = "http://localhost".into();
            config.cache.default = "database".into();
            config.database.default = "test".into();
            config
                .database
                .add_connection("test", ConnectionConfig::new(&web_database_url));
        })
        .create();
    web.get("/")
        .await
        .assert_ok()
        .assert_dont_see("Popular articles");
    app.command("analytics:refresh-popular")
        .await
        .assert_successful();
    web.get("/")
        .await
        .assert_ok()
        .assert_see("Popular articles")
        .assert_see("MySQL fixture");
    web.scope(async || {
        assert_eq!(
            app::services::popular::posts(8)
                .await?
                .iter()
                .map(|post| post.id)
                .collect::<Vec<_>>(),
            [1]
        );
        let lock = laravel::cache::lock("analytics-fixture", std::time::Duration::from_secs(10))?;
        assert!(lock.acquire().await?);
        assert!(lock.release().await?);
        let binary: Vec<u8> = (0..=255).collect();
        laravel::cache::store("database")?
            .put(
                "binary-value",
                binary.clone(),
                std::time::Duration::from_secs(60),
            )
            .await?;
        assert_eq!(
            laravel::cache::store("database")?
                .get::<Vec<u8>>("binary-value")
                .await?,
            Some(binary)
        );
        assert_eq!(
            laravel::db::table("cache")
                .filter(laravel::db::col("key").eq("php-cache-sentinel"))
                .value::<Vec<u8>>("value")
                .await?,
            Some(b"PHP-only payload".to_vec())
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.get("/").await.assert_ok().assert_see("MySQL fixture");
    app.get("/topics")
        .await
        .assert_ok()
        .assert_dont_see_html("href=\"/topics/php\"");
    app.get("/topics/php")
        .await
        .assert_ok()
        .assert_see("1 article and 0 curated links")
        .assert_see("MySQL fixture");
    app.get("/tags/php")
        .await
        .assert_ok()
        .assert_see("MySQL fixture");
    app.get("/1-old-slug")
        .await
        .assert_ok()
        .assert_see("Persisted editorial HTML");
    app.get("/feed/php")
        .await
        .assert_ok()
        .assert_see("MySQL fixture");
    app.get("/search?query=Laravel")
        .await
        .assert_ok()
        .assert_see("MySQL fixture");
    app.get("/archive")
        .await
        .assert_ok()
        .assert_see("MySQL fixture");
    app.get("/newsletter")
        .await
        .assert_ok()
        .assert_see("Newsletter");
    app.scope(async || {
        create!(app::models::Talk {
            title: "MySQL talk", location: "Antwerp",
            presented_at: "2026-03-01T12:00:00Z".parse::<laravel::time::Timestamp>()?,
        }).await?;
        create!(app::models::Video {
            title: "MySQL video", text: "Synthetic source-schema fixture", html: "<p>Recorded talk</p>",
            embed: "<iframe title=\"Fixture video\" src=\"https://video.example.test/embed\"></iframe>",
        }).await?;
        Ok::<_, laravel::Error>(())
    }).await.unwrap();
    app.get("/speaking")
        .await
        .assert_ok()
        .assert_see("MySQL talk")
        .assert_see("MySQL video")
        .assert_see("Mar 1st 2026");
    app.get("/uses")
        .await
        .assert_ok()
        .assert_see("The uses post doesn't exist in this environment.");
    app.get("/demo")
        .await
        .assert_ok()
        .assert_see("MySQL fixture");
    app.get("/music")
        .await
        .assert_ok()
        .assert_see("Beach Architecture");

    for path in ["/", "/feed", "/feed/php", "/feed/originals"] {
        app.get(path).await.assert_ok().assert_see("MySQL fixture");
    }
    for title in ["MySQL changed title", "MySQL latest title"] {
        app.scope(async || {
            Post::query()
                .filter(Post::id.eq(1))
                .update()
                .title(title)
                .await
        })
        .await
        .unwrap();
        for path in ["/", "/feed", "/feed/php", "/feed/originals"] {
            app.get(path)
                .await
                .assert_see("MySQL fixture")
                .assert_dont_see(title);
        }
        for (name, value) in [
            ("cookie", "fixture=synthetic"),
            ("authorization", "Bearer synthetic-invalid"),
            ("cache-control", "no-store"),
            ("x-livewire", "true"),
            ("x-inertia", "true"),
        ] {
            app.get("/").header(name, value).await.assert_see(title);
        }
        app.get("/?preview_secret=synthetic")
            .await
            .assert_see(title);
        if title == "MySQL changed title" {
            app.get("/")
                .header("accept", "application/json")
                .await
                .assert_see(title);
        }
    }
    app.get("/")
        .header("accept", "application/json")
        .await
        .assert_see("MySQL changed title")
        .assert_dont_see("MySQL latest title");
    app.scope(async || {
        spatie_responsecache::ResponseCache::new(&laravel::config().cache.default, "blog")
            .clear()
            .await
    })
    .await
    .unwrap();
    for path in ["/", "/feed", "/feed/php", "/feed/originals"] {
        app.get(path)
            .await
            .assert_ok()
            .assert_see("MySQL latest title");
    }
    app.scope(async || {
        Post::query()
            .filter(Post::id.eq(1))
            .update()
            .title("MySQL fixture")
            .await?;
        spatie_responsecache::ResponseCache::new(&laravel::config().cache.default, "blog")
            .clear()
            .await
    })
    .await
    .unwrap();

    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/php-auth-dates.json")).unwrap();
    for (index, case) in fixture["dates"].as_array().unwrap().iter().enumerate() {
        let id = index as i64 + 10;
        let title = format!("Date case {index}");
        let date = case["stored"].as_str().unwrap();
        app.scope(async || {
            laravel::db::query!("INSERT INTO posts (id,title,slug,publish_date,published,original_content,preview_secret) VALUES ({id},{title},{title},{date},1,1,'fixture-only')").insert().await?;
            Ok::<_,laravel::Error>(())
        }).await.unwrap();
    }
    app.scope(async || {
        spatie_responsecache::ResponseCache::new(&laravel::config().cache.default, "blog")
            .clear()
            .await
    })
    .await
    .unwrap();
    let feed = app.get("/feed").await;
    feed.assert_ok();
    let xml = feed.text();
    for (index, case) in fixture["dates"].as_array().unwrap().iter().enumerate() {
        let title = format!("Date case {index}");
        let entry = xml
            .split("<entry>")
            .find(|entry| entry.contains(&title))
            .unwrap();
        assert!(
            entry.contains(&format!(
                "<updated>{}</updated>",
                case["atom"].as_str().unwrap()
            )),
            "{entry}"
        );
    }
    app.scope(async || {
        use laravel::db::{self, values};
        let hash = fixture["password_hash"].as_str().unwrap();
        db::table("users")
            .insert(values! {
                id: 1_i64, name: "Imported reader", email: "reader@example.test", password: hash,
            })
            .await?;
        db::table("password_reset_tokens")
            .insert(values! {
                email: "reader@example.test", token: hash, created_at: laravel::now().timestamp(),
            })
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    // The independently PHP-generated bcrypt hash is also a valid imported reset-token hash.
    let form = serde_json::json!({"email":"reader@example.test", "token":"fixture-password",
        "password":"changed-password", "password_confirmation":"changed-password"});
    let reset = app.post("/password/reset").form(&form).await;
    reset.assert_status(302).assert_authenticated();
    assert!(reset.headers().get_all("set-cookie").iter().any(|value| {
        value
            .to_str()
            .unwrap()
            .starts_with("freekdev_rust_session=")
    }));
    app.get("/email/verify")
        .with_cookies_from(&reset)
        .await
        .assert_ok()
        .assert_authenticated();
    app.post("/password/reset")
        .header("accept", "application/json")
        .form(&form)
        .await
        .assert_status(422);
    app.scope(async || {
        let legacy_count = laravel::db::table("sessions").count().await?;
        assert_eq!(
            legacy_count, 0,
            "native auth must never write legacy PHP sessions"
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.post("/password/email")
        .form(serde_json::json!({"email":"reader@example.test"}))
        .await
        .assert_status(302);
    app.scope(async || {
        assert_eq!(laravel::db::table("rust_jobs").count().await?, 1);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.command("queue:work database --stop-when-empty --max-time=10")
        .await
        .assert_successful();
    app.scope(async || {
        assert_eq!(laravel::db::table("rust_jobs").count().await?, 0);
        assert_eq!(laravel::db::table("rust_failed_jobs").count().await?, 0);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();

    let page = app.get("/register").await;
    page.assert_ok();
    let document = scraper::Html::parse_document(&page.text());
    let fields: Vec<_> = document
        .select(&scraper::Selector::parse("form input[name]:not([type=checkbox])").unwrap())
        .map(|input| {
            let name = input.value().attr("name").unwrap();
            let value = match name {
                "name" => "MySQL reader",
                "email" => "new-reader@example.test",
                "password" | "password_confirmation" => "new-reader-password",
                _ => input.value().attr("value").unwrap_or_default(),
            };
            (name.to_owned(), value.to_owned())
        })
        .collect();
    app.travel(std::time::Duration::from_secs(2));
    let registered = app
        .post("/register")
        .with_cookies_from(&page)
        .form(fields)
        .await;
    registered.assert_status(302).assert_authenticated();
    app.get("/email/verify")
        .with_cookies_from(&registered)
        .await
        .assert_ok()
        .assert_authenticated();
    app.post("/logout")
        .with_cookies_from(&registered)
        .await
        .assert_status(302)
        .assert_guest();
    app.post("/login")
        .form(serde_json::json!({"email":"new-reader@example.test", "password":"new-reader-password"}))
        .await
        .assert_status(302)
        .assert_authenticated();
    app.scope(async || {
        assert_eq!(
            laravel::db::table("suspicious_login_attempts")
                .count()
                .await?,
            3,
            "password reset, registration and password login must each be monitored"
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.command("queue:work database --stop-when-empty --max-time=10")
        .await
        .assert_successful();
    app.scope(async || {
        assert_eq!(laravel::db::table("rust_jobs").count().await?, 0);
        assert_eq!(laravel::db::table("rust_failed_jobs").count().await?, 0);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();

    use wiremock::{
        Mock, ResponseTemplate,
        matchers::{method, path},
    };
    Mock::given(method("GET"))
        .and(path("/api/campaigns"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data":[{"uuid":"mysql-newsletter","name":"freek.dev newsletter #123","status":"sent","sent_at":"2026-02-01T12:00:00Z","created_at":"2026-01-31T12:00:00Z"}],
            "links":{"next":null},"meta":{"current_page":1,"total":1}
        })))
        .expect(3).mount(&mailcoach).await;
    Mock::given(method("GET"))
        .and(path("/api/campaigns/mysql-newsletter"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data":{"uuid":"mysql-newsletter","name":"freek.dev newsletter #123","status":"sent","webview_html":"<p>MySQL newsletter fixture</p>"}
        })))
        .expect(1).mount(&mailcoach).await;
    app.command("newsletter:sync-campaigns")
        .await
        .assert_successful();
    app.get("/newsletter/archive/freekdev-newsletter-123")
        .await
        .assert_ok()
        .assert_see("MySQL newsletter fixture")
        .assert_see("Sun, Feb 1, 2026 at 12:00 PM");
    app.command("newsletter:sync-campaigns")
        .await
        .assert_successful();
    app.command("queue:work database --stop-when-empty --max-time=10")
        .await
        .assert_successful();
    Mock::given(method("POST"))
        .and(path("/api/campaigns"))
        .respond_with(
            ResponseTemplate::new(201).set_body_json(serde_json::json!({"data":{
                "uuid":"mysql-draft","name":"freek.dev newsletter #124","status":"draft"
            }})),
        )
        .expect(1)
        .mount(&mailcoach)
        .await;
    app.scope(async || {
        laravel::db::query!("INSERT INTO links (user_id,title,slug,url,status,publish_date,created_at,updated_at) VALUES (1,'Source schema community link','schema-link','https://community.example.test/source','approved','2026-02-10 12:00:00','2026-02-10 12:00:00','2026-02-10 12:00:00')").insert().await?;
        Ok::<_,laravel::Error>(())
    }).await.unwrap();
    app.travel_to(
        "2026-02-11T12:00:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    )
    .freeze_time();
    app.command("newsletter:generate").await.assert_successful();
    let requests = mailcoach.received_requests().await.unwrap();
    let messages: Vec<serde_json::Value> = requests
        .iter()
        .filter(|request| request.url.path() == "/api/transactional-mails/send")
        .map(|request| {
            assert_eq!(
                request.headers["authorization"],
                "Bearer transactional-fixture-token"
            );
            request.body_json().unwrap()
        })
        .collect();
    assert_eq!(messages.len(), 3);
    assert!(messages.iter().any(|message| message["subject"]
        == format!("Suspicious login to your {} account", app.config().app.name)));
    assert!(messages.iter().any(|message| {
        message["subject"] == "Reset Password Notification"
            && message["html"]
                .as_str()
                .unwrap()
                .contains("/password/reset/")
    }));
    assert!(messages.iter().any(|message| {
        message["html"]
            .as_str()
            .unwrap_or_default()
            .contains("/email/verify/")
    }));
    let draft: serde_json::Value = requests
        .iter()
        .find(|request| request.method == "POST" && request.url.path() == "/api/campaigns")
        .unwrap()
        .body_json()
        .unwrap();
    assert_eq!(draft["name"], "freek.dev newsletter #124");
    assert_eq!(draft["email_list_uuid"], "fixture-list");
    let markdown = draft["fields"]["content"].as_str().unwrap();
    assert!(markdown.contains("MySQL fixture"));
    assert!(markdown.contains("Source schema community link"));
    assert!(markdown.contains("Persisted editorial HTML"));
    app.scope(async || {
        assert_eq!(laravel::db::table("newsletter_campaigns").count().await?, 1);
        assert_eq!(laravel::db::table("rust_jobs").count().await?, 0);
        assert_eq!(laravel::db::table("rust_failed_jobs").count().await?, 0);
        let related = create!(Post {
            title: "MySQL related article",
            slug: "mysql-related",
            text: "word ".repeat(201),
            html: "<p>Related HTML</p>",
            published: true,
            archived: false,
            original_content: true,
            preview_secret: "mysql-related-fixture",
        })
        .await?;
        Post::query()
            .find(1)
            .await?
            .unwrap()
            .update()
            .related_post_ids(serde_json::json!([related.id]))
            .await?;
        laravel::db::table("posts")
            .filter(laravel::db::col("id").is_in([1_i64, related.id]))
            .update(laravel::db::values! { embedding: serde_json::json!([0.25, 0.75]) })
            .await?;
        assert_eq!(app::services::embeddings::compute_related().await?, 2);
        assert_eq!(
            Post::query().find(1).await?.unwrap().related_post_ids,
            Some(serde_json::json!([related.id]))
        );
        assert_eq!(
            Post::query()
                .find(related.id)
                .await?
                .unwrap()
                .related_post_ids,
            Some(serde_json::json!([1]))
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    web.get("/1-old-slug")
        .await
        .assert_ok()
        .assert_see("Keep reading")
        .assert_see("MySQL related article")
        .assert_see("2 min read");

    let _scheduled_newsletter = wiremock::Mock::given(wiremock::matchers::method("GET"))
        .and(wiremock::matchers::path("/api/campaigns"))
        .respond_with(
            wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [], "links": {"next": null}, "meta": {"current_page": 1, "total": 0}
            })),
        )
        .with_priority(1)
        .expect(1)
        .mount_as_scoped(&mailcoach)
        .await;
    app.travel_to(
        "2026-11-30T22:59:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    );
    app.command("schedule-monitor:sync")
        .await
        .assert_successful();
    app.travel_to(
        "2026-11-30T23:00:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    );
    app.command("schedule:run").await.assert_successful();
    app.scope(async || {
        let monitor =
            laravel::container::resolve::<spatie_schedule_monitor::ScheduleMonitor>().await?;
        assert_eq!(monitor.tasks().await?.len(), 5);
        let logs = monitor.logs("responsecache:clear").await?;
        assert_eq!(
            logs.iter().map(|log| log.kind.as_str()).collect::<Vec<_>>(),
            ["starting", "finished"]
        );
        assert_eq!(
            laravel::db::table("rust_jobs").count().await?,
            0,
            "successful scheduled clear does not require a queued edge purge"
        );
        assert_eq!(
            laravel::db::table("monitored_scheduled_tasks")
                .count()
                .await?,
            1
        );
        assert_eq!(
            laravel::db::table("monitored_scheduled_tasks")
                .value::<String>("name")
                .await?,
            Some("PHP sentinel".into())
        );
        assert_eq!(
            laravel::db::table("monitored_scheduled_tasks")
                .value::<i64>("grace_time_in_minutes")
                .await?,
            Some(17)
        );
        assert_eq!(
            laravel::db::table("monitored_scheduled_task_log_items")
                .count()
                .await?,
            1
        );
        assert_eq!(
            laravel::db::table("monitored_scheduled_task_log_items")
                .value::<String>("type")
                .await?,
            Some("starting".into())
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();

    let mut reader = app
        .scope(async || app::models::User::query().find(1).await)
        .await
        .unwrap()
        .unwrap();
    reader.email_verified_at = Some(laravel::time::Timestamp::now());
    app.post("/community/link/create").acting_as(&reader)
        .form(serde_json::json!({"title":"Submitted MySQL guide", "url":"https://example.test/mysql-submission", "text":"**Helpful** <script>unsafe</script>"}))
        .await.assert_status(302).assert_header("location", "/community/thanks");
    app.command("queue:work database --stop-when-empty --max-time=10")
        .await
        .assert_successful();
    let submitted: serde_json::Value = mailcoach
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path() == "/api/transactional-mails/send")
        .map(|request| request.body_json::<serde_json::Value>().unwrap())
        .find(|mail| mail["subject"] == "A link was submitted")
        .unwrap();
    let html = submitted["html"].as_str().unwrap();
    assert!(html.contains("<strong>Helpful</strong>"));
    assert!(!html.contains("<script>"));
    let document = scraper::Html::parse_document(html);
    let signed = document
        .select(&scraper::Selector::parse("a[href]").unwrap())
        .filter_map(|anchor| anchor.value().attr("href"))
        .find(|url| url.contains("/approve-and-create-post?"))
        .unwrap();
    app.get(signed)
        .await
        .assert_ok()
        .assert_see("Link approved and post created");
    app.get(signed)
        .await
        .assert_ok()
        .assert_see("Link already approved");
    app.command("queue:work database --stop-when-empty --max-time=10")
        .await
        .assert_successful();
    app.scope(async || {
        let post = Post::query()
            .filter(Post::external_url.eq("https://example.test/mysql-submission"))
            .first()
            .await?
            .unwrap();
        assert_eq!(post.submitted_by_user_id, Some(reader.id));
        assert_eq!(post.title, "Submitted MySQL guide");
        assert!(!post.published);
        assert_eq!(
            post.publish_date,
            Some("2026-12-01T14:00:00".parse::<laravel::time::civil::DateTime>()?)
        );
        assert_eq!(laravel::db::table("rust_jobs").count().await?, 0);
        assert_eq!(laravel::db::table("rust_failed_jobs").count().await?, 0);
        assert_eq!(
            app::models::Link::query()
                .filter(app::models::Link::url.eq("https://example.test/mysql-submission"))
                .first()
                .await?
                .unwrap()
                .status,
            "approved"
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    let mails = mailcoach.received_requests().await.unwrap();
    let approved: Vec<serde_json::Value> = mails
        .iter()
        .filter(|request| request.url.path() == "/api/transactional-mails/send")
        .map(|request| request.body_json().unwrap())
        .filter(|mail: &serde_json::Value| mail["subject"] == "Your link was approved")
        .collect();
    assert_eq!(approved.len(), 1);
    assert!(
        approved[0]["html"]
            .as_str()
            .unwrap()
            .contains("Submitted MySQL guide")
    );
    let admin = app
        .scope(async || {
            create!(app::models::User {
                name: "Admin fixture",
                email: "freek@spatie.be",
                password: laravel::hash::PasswordHash::from("unusable-fixture-password"),
                admin: false,
            })
            .await
        })
        .await
        .unwrap();
    for (slug, input, expected) in [
        (
            "posts",
            serde_json::json!({"title":"Admin MySQL draft","text":"**Persisted** Markdown","tags":"mysql, rust","publish_date":"2026-12-07T14:23:41"}),
            "Admin MySQL draft",
        ),
        (
            "links",
            serde_json::json!({"title":"Admin link","url":"https://example.test/admin"}),
            "Admin link",
        ),
        (
            "ads",
            serde_json::json!({"text":"Sponsor fixture","starts_at":"2026-12-01","ends_at":"2026-12-31"}),
            "Sponsor fixture",
        ),
        (
            "tags",
            serde_json::json!({"name":"Admin localized tag"}),
            "Admin localized tag",
        ),
        (
            "talks",
            serde_json::json!({"title":"Admin talk","location":"Antwerp","presented_at":"2026-11-23"}),
            "Admin talk",
        ),
        (
            "videos",
            serde_json::json!({"title":"Admin video","text":"A description","embed":"<iframe></iframe>"}),
            "Admin video",
        ),
        (
            "newsletter-testimonials",
            serde_json::json!({"text":"Useful newsletter","author_name":"Admin reader","sort_order":"9","is_active":"true"}),
            "Admin reader",
        ),
        (
            "users",
            serde_json::json!({"name":"Admin-created reader","email":"admin-created@example.test"}),
            "Admin-created reader",
        ),
    ] {
        let response = app
            .post(format!("/admin/{slug}"))
            .acting_as(&admin)
            .form(input.clone())
            .await;
        response.assert_status(302);
        let edit = response.header("location").unwrap();
        app.get(edit)
            .acting_as(&admin)
            .await
            .assert_ok()
            .assert_see(expected);
        app.get(format!("/admin/{slug}"))
            .acting_as(&admin)
            .await
            .assert_ok()
            .assert_see(expected);
        let update = edit.trim_end_matches("/edit");
        app.post(update)
            .acting_as(&admin)
            .form(input)
            .await
            .assert_status(302);
        app.post(format!("{update}/delete"))
            .acting_as(&admin)
            .await
            .assert_status(302);
        app.get(edit).acting_as(&admin).await.assert_status(404);
    }
    {
        use app::models::NewsletterTestimonial;
        let mail = app.scope(async || laravel::mail::fake()).await;
        for _ in 0..15 {
            app.post("/newsletter/recommend")
                .form(serde_json::json!({"text":"MySQL testimonial","author_name":"MySQL reader"}))
                .await
                .assert_redirect_to("/newsletter/recommend/thanks");
        }
        app.post("/newsletter/recommend")
            .json(serde_json::json!({"text":"Blocked","author_name":"MySQL reader"}))
            .await
            .assert_status(422)
            .assert_see("You have submitted too many recommendations");
        let messages = mail.sent::<laravel::mail::Message>();
        assert_eq!(messages.len(), 15);
        assert!(mail.queued::<laravel::mail::Message>().is_empty());
        let document = scraper::Html::parse_document(messages[0].html().unwrap());
        let selector = scraper::Selector::parse("a").unwrap();
        for action in ["approve", "reject"] {
            let signed = document
                .select(&selector)
                .filter_map(|link| link.value().attr("href"))
                .find(|url| url.contains(&format!("/{action}?")))
                .unwrap();
            app.get(signed).await.assert_ok();
        }
        app.scope(async || {
            assert_eq!(NewsletterTestimonial::query().count().await?, 14);
            NewsletterTestimonial::query().delete().await?;
            Ok::<_, laravel::Error>(())
        })
        .await
        .unwrap();
    }
    app.travel_to(
        "2026-12-01T13:00:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    )
    .freeze_time();
    app.command("blog:publish-scheduled-posts")
        .await
        .assert_successful();
    app.scope(async || {
        let post = Post::query()
            .filter(Post::external_url.eq("https://example.test/mysql-submission"))
            .first()
            .await?
            .unwrap();
        assert!(post.published);
        assert_eq!(
            post.publish_date.unwrap().to_string(),
            "2026-12-01T14:00:00"
        );
        assert!(!post.tweet_sent && !post.toot_sent);
        assert!(
            post.html
                .as_deref()
                .unwrap()
                .contains("<strong>Helpful</strong>")
        );
        assert!(!post.html.as_deref().unwrap().contains("<script>"));
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.command("queue:work database --stop-when-empty --max-time=10")
        .await
        .assert_successful();
    app.command("blog:publish-scheduled-posts")
        .await
        .assert_successful()
        .assert_error_output_contains("Published 0 scheduled posts");
    let started = std::sync::Arc::new(tokio::sync::Notify::new());
    let released = std::sync::Arc::new(tokio::sync::Notify::new());
    let reader_started = started.clone();
    let reader_released = released.clone();
    let copy = app::testing::configure()
        .unwrap()
        .with_env("BLOG_READONLY_COPY", "1")
        .with_config(move |config, _| {
            config.app.url = "http://localhost".into();
            config.database.default = "test".into();
            config
                .database
                .add_connection("test", ConnectionConfig::new(&copy_database_url));
        })
        .with_routing(move |routing, _| {
            routing.web(move |route| {
                route.get("/copy-test-reader", move || async move {
                    reader_started.notify_one();
                    reader_released.notified().await;
                    "Rendered before replacement"
                });
            });
        })
        .create();
    copy.get("/").await.assert_status(503);
    app.scope(async || {
        laravel::db::table("rust_copy_preview_state")
            .update(laravel::db::values! {ready: true})
            .await
    })
    .await
    .unwrap();
    let close_preview = async {
        tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
            .await
            .unwrap();
        app.scope(async || {
            let connection = laravel::db::default_connection()?;
            let mut transaction = connection.begin().await?;
            let waits_for_reader = {
                let closing = transaction
                    .query("UPDATE rust_copy_preview_state SET ready = FALSE WHERE id = 1")
                    .update();
                tokio::pin!(closing);
                let blocked =
                    tokio::time::timeout(std::time::Duration::from_millis(100), &mut closing)
                        .await
                        .is_err();
                released.notify_one();
                closing.await?;
                blocked
            };
            transaction.commit().await?;
            assert!(waits_for_reader, "replacement must drain in-flight readers");
            Ok::<_, laravel::Error>(())
        })
        .await
        .unwrap();
    };
    let (reader, ()) = tokio::join!(copy.get("/copy-test-reader"), close_preview);
    reader.assert_ok().assert_see("Rendered before replacement");
    copy.get("/").await.assert_status(503);
    copy.get("/login").await.assert_status(403);
    for title in ["Copy fresh title one", "Copy fresh title two"] {
        app.scope(async || {
            laravel::db::table("rust_copy_preview_state")
                .update(laravel::db::values! {ready: true})
                .await?;
            Post::query()
                .filter(Post::id.eq(1))
                .update()
                .title(title)
                .await
        })
        .await
        .unwrap();
        for path in ["/", "/feed", "/feed/php", "/feed/originals"] {
            copy.get(path)
                .await
                .assert_ok()
                .assert_header("cache-control", "private, no-store")
                .assert_see(title);
        }
    }
    app.scope(async || {
        use spatie_site_search::{Document, Hit, drivers::Driver};
        let mut documents = Vec::new();
        for (id, title, text) in [
            (9001_i64, "Body frequency fixture", "needle ".repeat(50)),
            (
                9002_i64,
                "needle needle needle needle",
                "Unrelated body".into(),
            ),
        ] {
            create!(Post {
                id,
                title,
                slug: format!("ranking-{id}"),
                published: true,
                archived: false,
                original_content: true,
                preview_secret: "disposable-ranking-fixture",
            })
            .await?;
            documents.push(Hit {
                id: format!("ranking-{id}"),
                document: Document {
                    url: format!("http://localhost/{id}-ranking-{id}"),
                    title: title.into(),
                    content: text,
                    ..Default::default()
                },
                score: 0.0,
            });
        }
        spatie_site_search::SiteSearch::new(laravel::db::default_connection()?, "freek")?
            .driver()
            .replace("freek", &documents)
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    // A title-boosted, capped token sum ranks the second post first; PHP MySQL FULLTEXT does not.
    for query in ["needle", "need"] {
        let response = copy.get(format!("/search?query={query}")).await;
        response
            .assert_ok()
            .assert_see("Body frequency fixture")
            .assert_see("needle needle needle needle");
        let html = response.text();
        assert!(
            html.find("Body frequency fixture").unwrap()
                < html.find("needle needle needle needle").unwrap()
        );
    }
    // Production retains PHP's active index and has no native search tables.
    app.scope(async || {
        let connection = laravel::db::default_connection()?;
        connection.query("DROP TABLE site_search_fulltext, site_search_metadata, site_search_terms, site_search_pages").statement().await?;
        connection.query("ALTER TABLE site_search_documents ADD FULLTEXT(entry,page_title,h1,description,url)").statement().await?;
        connection.query("INSERT INTO site_search_configs (name,crawl_url,index_base_name,index_name) VALUES ('freek','https://freek.dev','freek','active-php-index')").insert().await?;
        for (index, url, entry) in [
            ("active-php-index", "https://freek.dev/9001-ranking-9001", "needle ".repeat(50)),
            ("active-php-index", "https://freek.dev/9001-old-slug", "needle ".repeat(20)),
            ("active-php-index", "https://freek.dev/9002-ranking-9002", "needle".into()),
            ("inactive-index", "https://freek.dev/1-mysql-fixture", "needle ".repeat(100)),
        ] {
            laravel::db::query!("INSERT INTO site_search_documents (document_id,index_name,url,entry,page_title,h1,description) VALUES ({url},{index},{url},{entry},'','','')").insert().await?;
        }
        Ok::<_, laravel::Error>(())
    }).await.unwrap();
    let php = app::testing::configure()
        .unwrap()
        .with_env("SITE_SEARCH_USE_PHP_INDEX", "true")
        .with_config(move |config, _| {
            config.app.url = "http://localhost".into();
            config.session.driver = laravel::config::session::Driver::Memory;
            config.cache.default = "memory".into();
            config.database.default = "test".into();
            config
                .database
                .add_connection("test", ConnectionConfig::new(&php_database_url));
        })
        .create();
    for query in ["needle", "need", "%2Bneedle%20%22%27"] {
        let response = php.get(format!("/search?query={query}")).await;
        response
            .assert_ok()
            .assert_see("Body frequency fixture")
            .assert_see("needle needle needle needle")
            .assert_dont_see("Copy fresh title two");
        let html = response.text();
        assert_eq!(html.matches("Body frequency fixture").count(), 1);
        assert!(
            html.find("Body frequency fixture").unwrap()
                < html.find("needle needle needle needle").unwrap()
        );
    }
    php.get("/search?query=%22%27%2B")
        .await
        .assert_ok()
        .assert_dont_see("Body frequency fixture");

    let database = app.config().database.clone();
    let edge = app::testing::configure()
        .unwrap()
        .with_config(move |config, _| {
            config.database = database;
            config.set(app::config::services::EdgeCacheConfig {
                cloud_environment: "fixture-environment".into(),
                cloud_token: "fixture-cloud-token".into(),
                ..Default::default()
            });
        })
        .create();
    edge.freeze_time();
    let http = edge
        .scope(async || {
            laravel::http::client::fake().prevent_stray_requests().with(
                "https://cloud.laravel.com/api/environments/fixture-environment/purge-edge-cache",
                200,
            )
        })
        .await;
    for _ in 0..2 {
        edge.scope(async || app::jobs::edge_cache::PurgeEdgeCache.dispatch_sync().await)
            .await
            .unwrap();
    }
    edge.tick("edge-cache:retry").await.unwrap();
    http.assert_nothing_sent();
    edge.travel(laravel::time::Span::new().seconds(65));
    edge.tick("edge-cache:retry").await.unwrap();
    http.assert_sent_count(1);
    edge.travel(laravel::time::Span::new().seconds(100));
    edge.scope(async || app::jobs::edge_cache::PurgeEdgeCache.dispatch_sync().await)
        .await
        .unwrap();
    edge.tick("edge-cache:retry").await.unwrap();
    http.assert_sent_count(1);
    edge.travel(laravel::time::Span::new().seconds(65));
    edge.tick("edge-cache:retry").await.unwrap();
    edge.tick("edge-cache:retry").await.unwrap();
    http.assert_sent_count(2);

    let database = app.config().database.clone();
    let images = app::testing::configure()
        .unwrap()
        .with_config(move |config, _| {
            config.database = database;
            config.app.url = "http://localhost".into();
            config.set(app::config::services::ImageConfig {
                enabled: true,
                reconcile: true,
                cloudflare_account: "fixture-account".into(),
                cloudflare_token: "fixture-token".into(),
            });
            config.section_mut::<spatie_og_image::Config>().image.scale = 1;
        })
        .create();
    images.freeze_time();
    images
        .scope(async || laravel::storage::fake("public").unwrap())
        .await;
    let captures = images.scope(async || laravel::http::client::fake().prevent_stray_requests().with(
        "https://api.cloudflare.com/client/v4/accounts/fixture-account/browser-rendering/screenshot",
        laravel::http::client::response().body(include_bytes!("../public/images/og-image.jpg").to_vec()),
    )).await;
    let id = images
        .scope(async || {
            laravel::db::default_connection()?
                .schema()
                .drop("rust_jobs")
                .await?;
            let post = Post::query()
                .order_by(Post::id.asc())
                .first()
                .await?
                .unwrap();
            app::services::publication::post_saved(post.id).await?;
            app::services::publication::post_saved(post.id).await?;
            Ok::<_, laravel::Error>(post.id)
        })
        .await
        .unwrap();
    images.tick("post-images:reconcile").await.unwrap();
    captures.assert_sent_count(1);
    images
        .scope(async || {
            use laravel::db::{self, col, values};
            db::table("posts")
                .filter(col("id").eq(id))
                .update(values! { title: "MySQL changed title" })
                .await?;
            app::services::publication::post_saved(id).await
        })
        .await
        .unwrap();
    images.travel(laravel::time::Span::new().seconds(20));
    images.tick("post-images:reconcile").await.unwrap();
    captures.assert_sent_count(2);

    app.scope(async || {
        let backups = laravel::storage::fake("local").unwrap();
        app.command("backup:run --only-db --filename=mysql-fixture.zip")
            .await
            .assert_successful();
        let name = laravel::config()
            .section::<spatie_backup::Config>()
            .backup
            .name
            .clone();
        let path = format!("{name}/mysql-fixture.zip");
        backups.assert_exists(&path).await;
        let archive = laravel::storage::disk("local")
            .unwrap()
            .get(&path)
            .await
            .unwrap();
        assert_eq!(&archive[..4], b"PK\x03\x04");
        assert!(archive.windows(4).any(|bytes| bytes == b".sql"));
    })
    .await;
}
