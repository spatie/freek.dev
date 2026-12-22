use app::models::Post;
use laravel::config::database::ConnectionConfig;
use laravel::model::create;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use spatie_tags::{HasTags, TagQuery, Tags};

#[path = "../database/migrations/2026_12_01_000007_create_copy_preview_state.rs"]
mod copy_state;
#[path = "../database/migrations/2026_11_30_000003_create_rust_cache.rs"]
mod native_cache;
#[path = "../database/migrations/2026_11_30_000001_create_rust_queues.rs"]
mod native_queue;

async fn app() -> Application {
    configured_app(|_| {}).await
}

async fn configured_app(
    configure: impl FnOnce(&mut laravel::config::Config) + 'static,
) -> Application {
    let app = app::testing::configure()
        .unwrap()
        .with_env("MAILCOACH_EMAIL_LIST_UUID", "fixture-list")
        .with_config(move |config, _| {
            config.app.url = "http://localhost".into();
            config.app.key = Some("base64:eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHg=".into());
            config.session.driver = laravel::config::session::Driver::Memory;
            config.cache.default = "memory".into();
            let mut connection = ConnectionConfig::new("sqlite::memory:");
            connection.max_connections = 1;
            config.database.default = "test".into();
            config.database.add_connection("test", connection);
            configure(config);
        })
        .create();
    app.scope(async || {
        let connection = laravel::db::default_connection()?;
        connection
            .schema()
            .create("ads", |table| {
                table.id();
                table.string("display_on_url").nullable();
                table.text("text");
                table.text("html").nullable();
                table.date("starts_at");
                table.date("ends_at");
                table.timestamps();
            })
            .await?;
        connection
            .schema()
            .create("newsletter_testimonials", |table| {
                table.id();
                table.string("author_name");
                table.string("author_title").nullable();
                table.string("author_url").nullable();
                table.string("avatar_url").nullable();
                table.text("text");
                table.boolean("is_active").default(true);
                table.integer("sort_order").default(0);
                table.timestamps();
            })
            .await?;
        laravel::db::default_connection()?
            .schema()
            .create("posts", |table| {
                table.id();
                table.string("title");
                table.string("slug");
                table.text("text").nullable();
                table.text("html").nullable();
                table.string("author").default("Freek Van der Herten");
                table.date_time("publish_date").nullable();
                table.boolean("published");
                table.boolean("archived");
                table.boolean("original_content");
                table.string("external_url").nullable();
                table.big_integer("submitted_by_user_id").nullable();
                table.boolean("send_automated_tweet").default(true);
                table.string("author_twitter_handle").nullable();
                table.boolean("tweet_sent").default(false);
                table.boolean("toot_sent").default(false);
                table.string("tweet_url").nullable();
                table.string("shared_tweet_url").nullable();
                table.text("shared_tweet_text").nullable();
                table.string("shared_tweet_author").nullable();
                table.string("series_slug").nullable();
                table.json("related_post_ids").nullable();
                table.string("preview_secret");
                table.timestamps();
            })
            .await?;
        let connection = laravel::db::default_connection()?;
        let mut transaction = connection.begin().await?;
        spatie_tags::migrate(&mut transaction).await?;
        spatie_suspicious_login::migrate(&mut transaction).await?;
        native_queue::migrate(&mut transaction).await?;
        native_cache::migrate(&mut transaction).await?;
        copy_state::migrate(&mut transaction).await?;
        transaction
            .query("UPDATE rust_copy_preview_state SET ready = TRUE WHERE id = 1")
            .update()
            .await?;
        transaction.commit().await?;
        connection
            .schema()
            .create("redirects", |table| {
                table.id();
                table.string("old_url");
                table.string("new_url");
            })
            .await?;
        connection
            .schema()
            .create("users", |table| {
                table.id();
                table.string("name");
                table.string("email").unique();
                table.string("password");
                table.remember_token();
                table.boolean("admin").default(false);
                table.string("twitter_handle").nullable();
                table.timestamp("email_verified_at").nullable();
                table.timestamps();
            })
            .await?;
        connection
            .schema()
            .create("password_reset_tokens", |table| {
                table.string("email").primary();
                table.string("token");
                table.timestamp("created_at").nullable();
            })
            .await?;
        connection
            .schema()
            .create("links", |table| {
                table.id();
                table.big_integer("user_id");
                table.string("title");
                table.string("slug");
                table.text("text").nullable();
                table.text("url");
                table.string("status").default("pending");
                table.timestamp("publish_date").nullable();
                table.timestamps();
            })
            .await?;
        let password = laravel::hash::PasswordHash::from(
            "$2y$04$nBQavgW9Ti7CyzTmo3vWFuVK7bDQVUb8vjGT4OtWEq1OG7iTXX3nq",
        );
        create!(app::models::User {
            name: "Fixture Reader",
            email: "reader@example.test",
            password,
            admin: false
        })
        .await?;
        for (id, title, published, archived, original, date) in [
            (
                1,
                "Older original",
                true,
                false,
                true,
                "2026-01-01T10:00:00",
            ),
            (
                2,
                "A curated link",
                true,
                false,
                false,
                "2026-02-01T10:00:00",
            ),
            (
                3,
                "Private draft",
                false,
                false,
                true,
                "2026-03-01T10:00:00",
            ),
            (
                4,
                "Archived article",
                true,
                true,
                true,
                "2026-04-01T10:00:00",
            ),
        ] {
            create!(Post {
                id,
                title,
                slug: format!("article-{id}"),
                html: "<p>Editorial HTML</p>",
                published,
                archived,
                original_content: original,
                publish_date: date.parse::<laravel::time::civil::DateTime>()?,
                preview_secret: "fixture-only-preview",
            })
            .await?;
        }
        let tags = Tags::new("en")?;
        for id in [1, 3, 4] {
            Post::query()
                .find(id)
                .await?
                .unwrap()
                .taggable()
                .sync_names(&tags, &["php"], None)
                .await?;
        }
        laravel::db::query!(
            "INSERT INTO redirects (old_url,new_url) VALUES ('/old-page','/about')"
        )
        .insert()
        .await?;
        Ok::<(), laravel::Error>(())
    })
    .await
    .unwrap();
    app
}

fn registration_fields(page: &TestResponse, email: &str) -> Vec<(String, String)> {
    page.assert_ok();
    let document = scraper::Html::parse_document(&page.text());
    let mut fields: Vec<_> = document
        .select(&scraper::Selector::parse("form input[name]:not([type=checkbox])").unwrap())
        .map(|input| {
            (
                input.value().attr("name").unwrap().to_owned(),
                input.value().attr("value").unwrap_or_default().to_owned(),
            )
        })
        .collect();
    for (name, value) in &mut fields {
        match name.as_str() {
            "name" => *value = "New Reader".into(),
            "email" => *value = email.into(),
            "password" | "password_confirmation" => *value = "new-reader-password".into(),
            _ => {}
        }
    }
    fields
}

#[tokio::test]
async fn registration_checks_spam_validation_and_opt_in_without_a_worker() {
    use app::models::User;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_json, header, method, path},
    };

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/email-lists/fixture-list/subscribers"))
        .and(header("authorization", "Bearer fixture-token"))
        .and(body_json(serde_json::json!({"email":"subscribed@example.test"})))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({"data": {
            "uuid":"fixture-subscriber", "email_list_uuid":"fixture-list", "email":"subscribed@example.test"
        }})))
        .expect(1).mount(&server).await;
    Mock::given(method("POST"))
        .and(path("/api/transactional-mails/send"))
        .respond_with(ResponseTemplate::new(204))
        .expect(3)
        .mount(&server)
        .await;
    let endpoint = server.uri();
    let app = configured_app(move |config| {
        config.queue.default = "database".into();
        config.mail.queue_connection = Some("database".into());
        config.mail.default = "mailcoach".into();
        config.mail.add_mailer(
            "mailcoach",
            spatie_mailcoach_mailer::Mailcoach::new("mailcoach.example.test", "fixture-token")
                .api_base_url(&endpoint),
        );
        config.set(spatie_mailcoach_sdk::MailcoachConfig {
            api_token: "fixture-token".into(),
            endpoint,
        });
    })
    .await;
    app.scope(async || {
        laravel::db::default_connection()?
            .schema()
            .drop("rust_jobs")
            .await
    })
    .await
    .unwrap();
    let page = app.get("/register").await;
    let mut fields = registration_fields(&page, "subscribed@example.test");
    app.post("/register")
        .form(&fields)
        .await
        .assert_status(422)
        .assert_guest();
    app.travel(std::time::Duration::from_secs(2));
    fields.push(("newsletter".into(), "true".into()));
    fields.push(("admin".into(), "true".into()));
    let mut invalid = fields.clone();
    invalid
        .iter_mut()
        .find(|(key, _)| key == "twitter_handle")
        .unwrap()
        .1 = "@invalid".into();
    app.post("/register")
        .header("accept", "application/json")
        .form(invalid)
        .await
        .assert_status(422);
    let response = app
        .post("/register")
        .with_cookies_from(&page)
        .form(&fields)
        .await;
    response
        .assert_status(302)
        .assert_header("location", "/community")
        .assert_authenticated()
        .assert_cookie_missing("admin");
    app.get("/community/link/create")
        .with_cookies_from(&response)
        .await
        .assert_status(302)
        .assert_header("location", "http://localhost/email/verify");
    app.scope(async || {
        let user = User::query()
            .filter(User::email.eq("subscribed@example.test"))
            .first()
            .await?
            .unwrap();
        assert!(!user.admin);
        assert!(user.email_verified_at.is_none());
        assert!(user.twitter_handle.is_none());
        assert!(laravel::hash::check("new-reader-password", &user.password).await);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    let verification: serde_json::Value = requests
        .iter()
        .find(|request| request.url.path() == "/api/transactional-mails/send")
        .unwrap()
        .body_json()
        .unwrap();
    assert_eq!(verification["to"], "subscribed@example.test");
    assert_eq!(verification["subject"], "Verify your email address");
    let html = scraper::Html::parse_document(verification["html"].as_str().unwrap());
    let selector = scraper::Selector::parse("a[href]").unwrap();
    let signed = html
        .select(&selector)
        .filter_map(|anchor| anchor.value().attr("href"))
        .find(|url| url.contains("/email/verify/"))
        .unwrap();
    app.post("/email/verify/send-link-again")
        .with_cookies_from(&response)
        .await
        .assert_status(302);
    app.get(signed)
        .with_cookies_from(&response)
        .await
        .assert_ok()
        .assert_see("Email verified");
    let page = app.get("/register").await;
    let fields = registration_fields(&page, "unsubscribed@example.test");
    app.travel(std::time::Duration::from_secs(2));
    app.post("/register")
        .with_cookies_from(&page)
        .form(fields)
        .await
        .assert_status(302)
        .assert_authenticated();
    let requests = server.received_requests().await.unwrap();
    let messages: Vec<serde_json::Value> = requests
        .iter()
        .filter(|request| request.url.path() == "/api/transactional-mails/send")
        .map(|request| request.body_json().unwrap())
        .collect();
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[1]["to"], "subscribed@example.test");
    assert_eq!(messages[2]["to"], "unsubscribed@example.test");
}

#[tokio::test]
async fn registration_honeypot_rejects_filled_fields_and_tampered_timing_without_mail() {
    let app = app().await;
    let mail = app.scope(async || laravel::mail::fake()).await;
    let page = app.get("/register").await;
    let fields = registration_fields(&page, "bot@example.test");
    app.post("/register")
        .form(&fields)
        .await
        .assert_status(422)
        .assert_guest();
    app.post("/register")
        .header("content-type", "text/plain")
        .body("unsupported body")
        .await
        .assert_status(415)
        .assert_guest();
    app.travel(std::time::Duration::from_secs(2));
    let mut spam = fields.clone();
    spam.iter_mut()
        .find(|(name, _)| name.starts_with("my_name_"))
        .unwrap()
        .1 = "filled by bot".into();
    app.post("/register")
        .form(spam)
        .await
        .assert_status(422)
        .assert_guest();
    let mut tampered = fields;
    tampered
        .iter_mut()
        .find(|(name, _)| name == "valid_from")
        .unwrap()
        .1
        .push('x');
    app.post("/register")
        .form(tampered)
        .await
        .assert_status(422)
        .assert_guest();
    mail.assert_nothing_sent();
    app.scope(async || {
        assert_eq!(app::models::User::query().count().await?, 1);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn production_registration_rejects_compromised_password_before_creating_account() {
    use laravel::http::client;
    let app = configured_app(|config| {
        config.app.env = "production".parse().unwrap();
    })
    .await;
    let http = app
        .scope(async || {
            client::fake().prevent_stray_requests().with(
                "https://api.pwnedpasswords.com/range/*",
                client::response().body("1E4C9B93F3F0682250B6CF8331B7EE68FD8:1"),
            )
        })
        .await;
    let page = app.get("/register").await;
    let mut fields = registration_fields(&page, "compromised@example.test");
    for (name, value) in &mut fields {
        if name == "password" || name == "password_confirmation" {
            *value = "password".into();
        }
    }
    app.travel(std::time::Duration::from_secs(2));
    app.post("/register")
        .header("accept", "application/json")
        .form(fields)
        .await
        .assert_status(422)
        .assert_guest();
    http.assert_sent(|request| {
        request.url() == "https://api.pwnedpasswords.com/range/5BAA6"
            && request.has_header("Add-Padding", "true")
    });
    app.scope(async || {
        assert_eq!(app::models::User::query().count().await?, 1);
        assert_eq!(laravel::db::table("rust_jobs").count().await?, 0);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn production_registration_shows_a_retry_error_when_password_safety_check_is_unavailable() {
    use laravel::http::client;

    for connection_failure in [true, false] {
        let app = configured_app(|config| {
            config.app.env = "production".parse().unwrap();
        })
        .await;
        let http = app
            .scope(async || {
                let fake = client::fake().prevent_stray_requests();
                if connection_failure {
                    fake.with(
                        "https://api.pwnedpasswords.com/range/*",
                        client::failed_connection(),
                    )
                } else {
                    fake.with("https://api.pwnedpasswords.com/range/*", 503)
                }
            })
            .await;
        let mail = app.scope(async || laravel::mail::fake()).await;
        let page = app.get("/register").await;
        let fields = registration_fields(&page, "unavailable@example.test");
        app.travel(std::time::Duration::from_secs(2));
        let response = app
            .post("/register")
            .header("referer", "http://localhost/register")
            .form(fields)
            .await;
        response.assert_redirect_to("/register").assert_guest();
        app.get("/register")
            .with_cookies_from(&response)
            .await
            .assert_ok()
            .assert_see("Password safety check unavailable. Please try again.");
        app.scope(async || {
            assert_eq!(app::models::User::query().count().await?, 1);
            Ok::<_, laravel::Error>(())
        })
        .await
        .unwrap();
        mail.assert_nothing_sent();
        http.assert_sent_count(1);
    }
}

#[tokio::test]
async fn listings_read_database_and_hide_drafts_and_archived_posts() {
    let app = app().await;
    app.get("/")
        .await
        .assert_ok()
        .assert_see("A curated link")
        .assert_see("Older original")
        .assert_dont_see("Private draft")
        .assert_dont_see("Archived article");
    app.get("/originals")
        .await
        .assert_ok()
        .assert_see("Older original")
        .assert_dont_see("A curated link");
}

#[tokio::test]
async fn production_edge_cache_is_bounded_to_five_minutes_and_excludes_private_requests() {
    let app = configured_app(|config| {
        config.app.env = "production".parse().unwrap();
    })
    .await;
    for path in [
        "/",
        "/originals",
        "/1-an-old-slug",
        "/archive",
        "/topics",
        "/feed",
        "/feed/php",
        "/feed/originals",
    ] {
        app.get(path)
            .await
            .assert_ok()
            .assert_header("cache-control", "max-age=60, public, s-maxage=300")
            .assert_header_missing("set-cookie");
    }
    for path in [
        "/login",
        "/register",
        "/password/reset",
        "/search",
        "/community",
        "/newsletter/recommend",
        "/admin/posts",
        "/mcp/posts",
        "/?preview_secret=anything",
        "/3-article-3?preview_secret=fixture-preview",
    ] {
        app.get(path)
            .await
            .assert_header("cache-control", "private, no-store");
    }
    for cookie in [
        "freekdev_rust_session=invalid",
        "freek_dev_session=legacy",
        "laravel_session=legacy",
    ] {
        for path in ["/", "/1-an-old-slug"] {
            app.get(path)
                .header("cookie", cookie)
                .await
                .assert_ok()
                .assert_header("cache-control", "private, no-store");
        }
    }
    app.get("/999999-missing")
        .await
        .assert_not_found()
        .assert_header_missing("age");
    // The framework's liveness check deliberately runs before application middleware.
    app.get("/up")
        .await
        .assert_ok()
        .assert_header_missing("cache-control");
    let user = app
        .scope(async || app::models::User::query().find(1).await)
        .await
        .unwrap()
        .unwrap();
    app.get("/admin/posts")
        .acting_as(&user)
        .await
        .assert_header("cache-control", "private, no-store");
    let login = app
        .post("/login")
        .form(serde_json::json!({"email":"reader@example.test", "password":"fixture-password"}))
        .await;
    login.assert_status(302).assert_authenticated();
    app.get("/email/verify")
        .with_cookies_from(&login)
        .await
        .assert_authenticated()
        .assert_header("cache-control", "private, no-store");
    for path in ["/", "/1-an-old-slug", "/feed"] {
        app.get(path)
            .with_cookies_from(&login)
            .await
            .assert_ok()
            .assert_header("cache-control", "private, no-store");
    }
    for (header, value) in [("authorization", "Bearer fixture"), ("range", "bytes=0-10")] {
        app.get("/")
            .header(header, value)
            .await
            .assert_header("cache-control", "private, no-store");
    }
}

#[tokio::test]
async fn admin_edit_hint_is_readable_by_javascript_but_never_authorizes_requests() {
    let app = configured_app(|config| {
        config.app.env = "production".parse().unwrap();
        config.app.url = "https://freek.dev".into();
    })
    .await;
    app.scope(async || {
        app::models::User::query()
            .filter(app::models::User::id.eq(1))
            .update()
            .admin(true)
            .await
    })
    .await
    .unwrap();
    let login = app
        .post("/login")
        .form(serde_json::json!({"email":"reader@example.test", "password":"fixture-password"}))
        .await;
    login
        .assert_authenticated()
        .assert_cookie("admin", "1")
        .assert_header("cache-control", "private, no-store");
    let cookie = login
        .headers()
        .get_all("set-cookie")
        .iter()
        .find_map(|header| {
            header
                .to_str()
                .ok()
                .filter(|value| value.starts_with("admin="))
        })
        .unwrap();
    assert!(!cookie.contains("HttpOnly"));
    assert!(cookie.contains("Secure"));
    assert!(cookie.contains("Max-Age="));
    let article = app.get("/1-article-1").await;
    article
        .assert_ok()
        .assert_see("/admin/posts/1/edit")
        .assert_dont_see("Fixture Reader")
        .assert_dont_see("name=\"_token\"");
    let document = scraper::Html::parse_document(&article.text());
    assert_eq!(
        document
            .select(
                &scraper::Selector::parse(
                    "[data-admin-only][hidden] a[href='/admin/posts/1/edit']"
                )
                .unwrap()
            )
            .count(),
        1,
        "the cached edit shortcut must start hidden"
    );
    app.get("/1-article-1?authenticated-first=1")
        .with_cookies_from(&login)
        .await
        .assert_ok()
        .assert_header("cache-control", "private, no-store")
        .assert_dont_see("Fixture Reader")
        .assert_dont_see_html("name=\"_token\"");
    app.get("/1-article-1?authenticated-first=1")
        .await
        .assert_ok()
        .assert_header("cache-control", "max-age=60, public, s-maxage=300")
        .assert_dont_see("Fixture Reader")
        .assert_dont_see_html("name=\"_token\"");
    app.get("/admin/posts")
        .header("cookie", "admin=forged")
        .await
        .assert_status(302)
        .assert_header("location", "/login");
    app.get("/admin/posts")
        .with_cookies_from(&login)
        .await
        .assert_status(403)
        .assert_authenticated()
        .assert_header("cache-control", "private, no-store");
    app.post("/logout")
        .with_cookies_from(&login)
        .await
        .assert_guest()
        .assert_cookie_expired("admin")
        .assert_header("cache-control", "private, no-store");
}

#[tokio::test]
async fn read_only_copy_blocks_accounts_mutations_draft_secrets_and_external_submission() {
    let app = configured_app(|config| {
        config.set(app::preview::copy_preview::CopyPreview {
            enabled: true,
            asset_origin: Some("https://assets.example.test".into()),
        });
    })
    .await;
    let http = app
        .scope(async || laravel::http::client::fake().prevent_stray_requests())
        .await;
    let home = app.get("/").await;
    home.assert_ok()
        .assert_see("Older original")
        .assert_dont_see("Private draft")
        .assert_header("x-robots-tag", "noindex, nofollow, noarchive")
        .assert_header("cache-control", "private, no-store")
        .assert_see_html("data-readonly-copy");
    let article = app.get("/1-article-1").await;
    article
        .assert_ok()
        .assert_see_html("action=\"#\"")
        .assert_dont_see_html("action=\"https://freek-dev.mailcoach.app");
    let document = scraper::Html::parse_document(&article.text());
    assert_eq!(
        document
            .select(
                &scraper::Selector::parse(
                    "#newsletter-email[disabled], input[type=submit][disabled]"
                )
                .unwrap()
            )
            .count(),
        2
    );
    for path in [
        "/login",
        "/register",
        "/password/reset",
        "/email/verify",
        "/links/1/approve?signature=old",
        "/links/1/approve-and-create-post?signature=old",
        "/links/1/reject?signature=old",
        "/community/link/create",
        "/admin",
        "/mcp/posts",
    ] {
        app.get(path).await.assert_status(403);
    }
    app.post("/login")
        .form([("email", "existing@example.test"), ("password", "unused")])
        .await
        .assert_status(403);
    app.post("/register").await.assert_status(403);
    app.post("/newsletter").await.assert_status(403);
    let preview = app
        .scope(async || {
            let post = Post::query().find(3).await?.unwrap();
            Ok::<_, laravel::Error>(format!(
                "{}?preview_secret={}",
                post.path(),
                post.preview_secret
            ))
        })
        .await
        .unwrap();
    app.get(&preview).await.assert_not_found();
    app.scope(async || {
        create!(Post {
            id: 3006_i64,
            title: "Private Uses",
            slug: "private-uses",
            published: false,
            archived: false,
            original_content: true,
            preview_secret: "synthetic-private-uses",
        })
        .await?;
        assert_eq!(laravel::db::table("users").count().await?, 1);
        assert_eq!(laravel::db::table("rust_jobs").count().await?, 0);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.get("/uses").await.assert_not_found();
    app.get("/uploads/media/music/even.jpg")
        .await
        .assert_status(302)
        .assert_header(
            "location",
            "https://assets.example.test/uploads/media/music/even.jpg",
        );
    app.get("/feed")
        .await
        .assert_ok()
        .assert_see("Older original");
    app.scope(async || {
        Post::query()
            .filter(Post::id.eq(1))
            .update()
            .title("Fresh uncached preview")
            .await
    })
    .await
    .unwrap();
    for path in ["/", "/feed"] {
        app.get(path)
            .await
            .assert_ok()
            .assert_see("Fresh uncached preview")
            .assert_dont_see("Older original")
            .assert_header("cache-control", "private, no-store");
    }
    app.scope(async || {
        Post::query()
            .filter(Post::id.eq(1))
            .update()
            .title("Older original")
            .await
    })
    .await
    .unwrap();
    app.scope(async || {
        laravel::db::table("rust_copy_preview_state")
            .update(laravel::db::values! {ready: false})
            .await?;
        let connection = laravel::db::default_connection()?;
        let mut transaction = connection.begin().await?;
        copy_state::migrate(&mut transaction).await?;
        transaction.commit().await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    for path in [
        "/",
        "/1-article-1",
        "/newsletter",
        "/feed",
        "/search?query=php",
    ] {
        app.get(path)
            .await
            .assert_status(503)
            .assert_header("cache-control", "private, no-store")
            .assert_dont_see("Older original");
    }
    app.get("/login").await.assert_status(403);
    app.get("/up").await.assert_ok();
    app.scope(async || {
        laravel::db::table("rust_copy_preview_state")
            .update(laravel::db::values! {ready: true})
            .await
    })
    .await
    .unwrap();
    app.get("/").await.assert_ok().assert_see("Older original");
    app.scope(async || {
        laravel::db::default_connection()?
            .query("DROP TABLE rust_copy_preview_state")
            .unprepared()
            .await
    })
    .await
    .unwrap();
    app.get("/")
        .await
        .assert_status(503)
        .assert_dont_see("Older original");
    app.get("/up").await.assert_ok();
    http.assert_nothing_sent();
}

#[test]
fn copy_binary_refuses_worker_scheduler_and_provider_commands_before_boot() {
    for arguments in [
        vec!["queue:work", "database", "--once"],
        vec!["schedule:run"],
        vec!["newsletter:generate"],
        vec!["analytics:refresh-popular"],
        vec!["site-search:crawl", "--sync"],
        vec!["fixtures:reopen-preview", "--force"],
        vec!["fixtures:reset-preview", "--force"],
        vec!["fixtures:index-preview", "--force"],
    ] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_freek-dev"))
            .env("BLOG_READONLY_COPY", "1")
            .args(arguments)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8(output.stderr)
                .unwrap()
                .contains("Command disabled in the read-only database copy")
        );
    }
    for (environment, host, database) in [
        (
            "production",
            "https://freek.dev",
            "mysql://unused@127.0.0.1/freek_migration_test_cloud",
        ),
        (
            "production",
            "https://freek-dev-rust-private-blog-checkpoint-rw3phi.laravel.cloud",
            "mysql://unused@127.0.0.1/freek_dev",
        ),
        (
            "local",
            "http://localhost",
            "mysql://unused@production.invalid/freek_migration_test_cloud",
        ),
    ] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_freek-dev"))
            .env("BLOG_READONLY_COPY", "1")
            .env("APP_ENV", environment)
            .env("APP_URL", host)
            .env("DATABASE_URL", database)
            .arg("serve")
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(
            String::from_utf8(output.stderr)
                .unwrap()
                .contains("Unsafe read-only copy configuration")
        );
    }
}

#[tokio::test]
async fn archive_groups_three_available_years_and_preserves_source_navigation() {
    let app = app().await;
    app.scope(async || {
        for (id, year) in [(10_i64, 2025), (11, 2023), (12, 2021), (13, 2017)] {
            create!(Post {
                id,
                title: format!("Archive fixture {year}"),
                slug: format!("archive-{year}"),
                published: true,
                archived: false,
                original_content: true,
                publish_date: format!("{year}-12-31T23:59:59")
                    .parse::<laravel::time::civil::DateTime>()?,
                preview_secret: "archive-fixture-only",
            })
            .await?;
        }
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    let newest = app.get("/archive").await;
    newest
        .assert_ok()
        .assert_see("A curated link")
        .assert_see("Older original")
        .assert_see("Archive fixture 2025")
        .assert_see("Archive fixture 2023")
        .assert_dont_see("Archive fixture 2021")
        .assert_dont_see("Private draft")
        .assert_dont_see("Archived article")
        .assert_see_html("href=\"/archive/2021\"");
    let middle = app.get("/archive/2025").await;
    middle
        .assert_ok()
        .assert_see("Archive fixture 2025")
        .assert_see("Archive fixture 2023")
        .assert_see("Archive fixture 2021")
        .assert_dont_see("Older original")
        .assert_dont_see("Archive fixture 2017")
        .assert_see_html("href=\"/archive/2017\"")
        .assert_see_html("href=\"/archive/2026\"");
    let text = middle.text();
    assert!(
        text.find("Archive fixture 2025").unwrap() < text.find("Archive fixture 2023").unwrap()
    );
    app.get("/archive/2024")
        .await
        .assert_ok()
        .assert_see("Older original");
    for path in ["/archive/not-a-year", "/archive/-2025", "/archive/+2025"] {
        app.get(path).await.assert_status(404);
    }
    app.scope(async || {
        Post::query().filter(Post::id.gt(0)).delete().await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.get("/archive")
        .await
        .assert_ok()
        .assert_see("No posts have been published yet.");
}

#[test]
fn shared_cluster_copy_requires_exact_private_schema_and_scoped_runtime_identity() {
    let mut config = laravel::config::Config::default();
    config.app.env = laravel::config::app::Environment::Production;
    config.app.url = "https://freek-dev-rust-private-blog-checkpoint-rw3phi.laravel.cloud".into();
    config.set(app::preview::copy_preview::CopyPreview {
        enabled: true,
        asset_origin: None,
    });
    let private = "mysql://rust_copy_rw_01a22dc0bc9671bc:synthetic-fixture-password@db-a2e4b5ec-f387-449e-a689-09bd199063af.eu-central-1.db.laravel.cloud:3306/freek_migration_test_rust";
    config.database.default = "copy".into();
    config
        .database
        .add_connection("copy", ConnectionConfig::new(private));
    assert!(app::preview::copy_preview::validate(&config).is_ok());
    for unsafe_url in [
        private.replace("freek_migration_test_rust", "freek_dev"),
        private.replace("rust_copy_rw_01a22dc0bc9671bc", "cloud_default"),
        private.replace(".db.laravel.cloud", ".public.db.laravel.cloud"),
        private.replace(":3306/", ":3307/"),
        private.replace("db-a2e4b5ec-f387-449e-a689-09bd199063af", "another-cluster"),
        format!("{private}?ssl-mode=disabled"),
    ] {
        config
            .database
            .add_connection("copy", ConnectionConfig::new(unsafe_url));
        assert!(app::preview::copy_preview::validate(&config).is_err());
    }
}

#[tokio::test]
async fn newsletter_landing_uses_latest_campaign_and_retains_confirmation_urls() {
    use app::models::NewsletterCampaign;

    let app = app().await;
    app.scope(async || {
        laravel::db::default_connection()?
            .schema()
            .create("newsletter_campaigns", |table| {
                table.id();
                table.string("mailcoach_uuid").unique();
                table.string("name");
                table.string("slug").unique();
                table.integer("edition_number");
                table.text("web_view_html");
                table.timestamp("sent_at");
                table.timestamps();
            })
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.get("/newsletter")
        .await
        .assert_ok()
        .assert_dont_see("Here's the latest edition");
    app.scope(async || {
        for (id, name, sent_at) in [
            (1_i64, "Latest & useful", "2026-11-28T09:35:03"),
            (2, "Older edition", "2025-12-31T23:35:00"),
        ] {
            create!(NewsletterCampaign {
                id, mailcoach_uuid: format!("fixture-{id}"), name, slug: format!("edition-{id}"),
                edition_number: id, web_view_html: "<h1>Mail content</h1><script>window.parent.compromised = true</script>",
                sent_at: sent_at.parse::<laravel::time::civil::DateTime>()?,
            }).await?;
        }
        Ok::<_, laravel::Error>(())
    }).await.unwrap();
    app.get("/newsletter")
        .await
        .assert_ok()
        .assert_see("Latest & useful")
        .assert_see("Sat, Nov 28, 2026 at 9:35 AM")
        .assert_dont_see("Older edition")
        .assert_see_html(
            "sandbox=\"allow-same-origin allow-popups allow-popups-to-escape-sandbox\"",
        )
        .assert_dont_see_html("allow-scripts")
        .assert_dont_see_html("<script>window.parent.compromised");
    app.get("/newsletter/archive/edition-1")
        .await
        .assert_ok()
        .assert_see("Latest & useful")
        .assert_see("Sat, Nov 28, 2026 at 9:35 AM");
    app.get("/newsletter/archive")
        .await
        .assert_ok()
        .assert_see_html("id=\"year-2025\"")
        .assert_see_html("datetime=\"2025-12-31\"");
    for (path, title) in [
        ("/newsletter/confirm", "Almost there…"),
        ("/newsletter/confirmed", "Subscribed!"),
        ("/newsletter/already-subscribed", "Already subscribed!"),
        (
            "/newsletter/dislike",
            "Oh no! You didn't like the newsletter...",
        ),
        (
            "/newsletter/recommend/thanks",
            "Your testimonial has been submitted.",
        ),
    ] {
        app.get(path).await.assert_ok().assert_see(title);
    }
    for path in [
        "/",
        "/newsletter",
        "/newsletter/archive",
        "/newsletter/archive/edition-1",
    ] {
        let response = app.get(format!("{path}?utm_source=tracking")).await;
        response.assert_ok().assert_see_html(&format!(
            "rel=\"canonical\" href=\"http://localhost{path}\""
        ));
        assert_eq!(response.text().matches("rel=\"canonical\"").count(), 1);
    }
}

#[tokio::test]
async fn profile_pages_keep_release_catalog_and_group_talks_by_latest_presentation() {
    use app::models::{Talk, Video};

    let app = app().await;
    app.get("/music")
        .await
        .assert_ok()
        .assert_see("Beach Architecture")
        .assert_see("Silve")
        .assert_see_html("/uploads/media/music/even.jpg")
        .assert_see_html("https://open.spotify.com/album/6pJRmFAhWvUjgUvRHYdbym");
    app.scope(async || {
        let connection = laravel::db::default_connection()?;
        connection
            .schema()
            .create("talks", |table| {
                table.id();
                table.string("title");
                table.string("location");
                table.timestamp("presented_at");
                table.string("video_link").nullable();
                table.string("slides_link").nullable();
                table.string("joindin_link").nullable();
                table.timestamps();
            })
            .await?;
        connection
            .schema()
            .create("videos", |table| {
                table.id();
                table.string("title");
                table.text("text");
                table.string("embed");
                table.text("html").nullable();
                table.timestamps();
            })
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.get("/speaking")
        .await
        .assert_ok()
        .assert_see("All talks");
    app.scope(async || {
        for (id, title, location, date) in [
            (1_i64, "Recurring talk", "Antwerp", "2026-02-11T12:00:00Z"),
            (2, "Other talk", "Ghent", "2026-02-22T12:00:00Z"),
            (3, "Recurring talk", "Brussels", "2026-03-01T12:00:00Z"),
        ] {
            create!(Talk {id, title, location, presented_at: date.parse::<laravel::time::Timestamp>()?, slides_link: "https://slides.example.test/talk"}).await?;
        }
        create!(Video {
            title: "Synthetic video", text: "Fixture description", html: "<p>Recorded fixture description</p>",
            embed: "<iframe width=\"560\" height=\"315\" title=\"Fixture video\" src=\"https://video.example.test/embed\"></iframe>",
        }).await?;
        Ok::<_, laravel::Error>(())
    }).await.unwrap();
    let response = app.get("/speaking").await;
    response
        .assert_ok()
        .assert_see("Synthetic video")
        .assert_see("Recorded fixture description")
        .assert_see("Mar 1st 2026")
        .assert_see("Feb 11th 2026")
        .assert_see("Feb 22nd 2026")
        .assert_see_html("data-lazy-content")
        .assert_dont_see_html("width=\"560\" height=\"315\"");
    let text = response.text();
    assert_eq!(text.matches("Recurring talk").count(), 1);
    assert!(text.find("Brussels").unwrap() < text.find("Antwerp").unwrap());
    assert!(text.find("Antwerp").unwrap() < text.find("Other talk").unwrap());
}

#[tokio::test]
async fn uses_keeps_fixed_post_canonical_and_post_navigation_excludes_private_neighbors() {
    let app = app().await;
    app.get("/uses")
        .await
        .assert_ok()
        .assert_see("The uses post doesn't exist in this environment.");
    app.scope(async || {
        create!(Post {
            id: 3006_i64,
            title: "My synthetic setup",
            slug: "fixture-setup",
            html: "<p>Disposable uses content</p>",
            published: true,
            archived: false,
            original_content: true,
            publish_date: "2026-02-20T00:00:00".parse::<laravel::time::civil::DateTime>()?,
            preview_secret: "fixture-only",
        })
        .await?;
        create!(Post {
            id: 3007_i64,
            title: "Later visible post",
            slug: "fixture-later",
            published: true,
            archived: false,
            original_content: true,
            publish_date: "2026-05-01T00:00:00".parse::<laravel::time::civil::DateTime>()?,
            preview_secret: "fixture-only",
        })
        .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    for path in ["/uses", "/3006-old-slug"] {
        app.get(path)
            .await
            .assert_ok()
            .assert_see("Disposable uses content")
            .assert_see_html("rel=\"canonical\" href=\"http://localhost/uses\"")
            .assert_see_html("href=\"/3007-fixture-later\"")
            .assert_dont_see("Private draft")
            .assert_dont_see("Archived article");
    }
    app.get("/1-old-slug")
        .await
        .assert_ok()
        .assert_see_html("href=\"/2-article-2\"");
}

#[tokio::test]
async fn keep_reading_preserves_related_priority_visibility_limits_and_reading_times() {
    let app = app().await;
    app.scope(async || {
        for id in [6_i64, 7, 9, 10, 11, 12] {
            let text = match id {
                7 => format!(
                    "{}<p title=\"ignored > attribute words\">alpha</p><p>beta</p>",
                    "word ".repeat(199)
                ),
                9 => format!("{}last", "one-two can't ".repeat(100)),
                10 => String::new(),
                11 => format!("{} - ", "word ".repeat(200)),
                _ => "A short post".into(),
            };
            create!(Post {
                id,
                title: format!("Recommendation {id} <script>"),
                slug: format!("recommendation-{id}"),
                text,
                html: "<p>Much shorter rendered HTML</p>",
                published: true,
                archived: false,
                original_content: true,
                preview_secret: "recommendation-fixture",
            })
            .await?;
        }
        Post::query()
            .find(1)
            .await?
            .unwrap()
            .update()
            .related_post_ids(serde_json::json!([9, 3, 4, 999, 7, 6]))
            .await?;
        laravel::cache::store("database")?
            .put(
                "freekdev.popular-posts.v1",
                vec![2_i64, 9, 1, 10, 11, 12],
                std::time::Duration::from_secs(3600),
            )
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    let response = app.get("/1-old-slug").await;
    response.assert_ok();
    let html = scraper::Html::parse_document(&response.text());
    let section = html
        .select(
            &scraper::Selector::parse(
                "section[aria-labelledby=keep-reading-heading][data-no-index]",
            )
            .unwrap(),
        )
        .next()
        .unwrap();
    let links: Vec<_> = section
        .select(&scraper::Selector::parse("li a").unwrap())
        .map(|link| link.value().attr("href").unwrap())
        .collect();
    assert_eq!(
        links,
        [
            "/9-recommendation-9",
            "/7-recommendation-7",
            "/2-article-2",
            "/10-recommendation-10",
            "/11-recommendation-11"
        ]
    );
    let rows: Vec<_> = section
        .select(&scraper::Selector::parse("li").unwrap())
        .map(|row| row.text().collect::<String>())
        .collect();
    assert!(rows[0].contains("2 min read"));
    assert!(rows[1].contains("1 min read"));
    assert!(rows[3].contains("0 min read"));
    assert!(rows[4].contains("2 min read"));
    assert!(
        section
            .select(&scraper::Selector::parse("script").unwrap())
            .next()
            .is_none()
    );

    app.scope(async || {
        Post::query()
            .find(1)
            .await?
            .unwrap()
            .update()
            .related_post_ids(serde_json::json!([9, 3, 4, 999, 998, 6]))
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    let response = app.get("/1-old-slug").await;
    let html = scraper::Html::parse_document(&response.text());
    let links: Vec<_> = html
        .select(
            &scraper::Selector::parse("section[aria-labelledby=keep-reading-heading] li a")
                .unwrap(),
        )
        .map(|link| link.value().attr("href").unwrap())
        .collect();
    assert_eq!(
        links,
        [
            "/9-recommendation-9",
            "/2-article-2",
            "/10-recommendation-10",
            "/11-recommendation-11"
        ]
    );
    app.scope(async || {
        laravel::cache::store("database")?
            .forget("freekdev.popular-posts.v1")
            .await?;
        Post::query()
            .find(1)
            .await?
            .unwrap()
            .update()
            .related_post_ids(serde_json::json!([]))
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.get("/1-old-slug")
        .await
        .assert_ok()
        .assert_dont_see("Keep reading");
}

#[tokio::test]
async fn demo_uses_ten_post_pages_not_homepage_page_size() {
    let app = app().await;
    app.scope(async || {
        for id in 10_i64..21 {
            create!(Post {
                id,
                title: format!("Demo fixture {id}"),
                slug: format!("demo-{id}"),
                published: true,
                archived: false,
                original_content: true,
                publish_date: "2026-04-01T00:00:00".parse::<laravel::time::civil::DateTime>()?,
                preview_secret: "fixture-only",
            })
            .await?;
        }
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.get("/demo")
        .await
        .assert_ok()
        .assert_see("Demo fixture 20")
        .assert_see("Demo fixture 11")
        .assert_dont_see("Demo fixture 10")
        .assert_see_html("rel=\"next\"");
    app.get("/demo?page=2")
        .await
        .assert_ok()
        .assert_see("Demo fixture 10")
        .assert_dont_see("Demo fixture 11")
        .assert_dont_see("Private draft")
        .assert_dont_see("Archived article");
}

#[tokio::test]
async fn post_navigation_uses_nearest_visible_dates_and_omits_undated_links() {
    let app = app().await;
    app.scope(async || {
        for (id, date) in [(5_i64, "2026-01-15T10:00:00"), (6, "2026-05-01T10:00:00")] {
            create!(Post {
                id,
                title: format!("Navigation post {id}"),
                slug: format!("navigation-{id}"),
                published: true,
                archived: false,
                original_content: true,
                publish_date: date.parse::<laravel::time::civil::DateTime>()?,
                preview_secret: "navigation-fixture",
            })
            .await?;
        }
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();

    let page = app.get("/2-article-2").await;
    page.assert_ok();
    let html = scraper::Html::parse_document(&page.text());
    let selector = scraper::Selector::parse("nav[aria-label='Post navigation'] a").unwrap();
    let links: Vec<_> = html
        .select(&selector)
        .map(|link| link.value().attr("href").unwrap())
        .collect();
    assert_eq!(links, ["/5-navigation-5", "/6-navigation-6"]);

    app.scope(async || {
        Post::query()
            .filter(Post::id.eq(2))
            .update()
            .publish_date(None::<laravel::time::civil::DateTime>)
            .await
    })
    .await
    .unwrap();
    app.get("/2-article-2")
        .await
        .assert_ok()
        .assert_dont_see_html("aria-label=\"Post navigation\"");
}

#[tokio::test]
async fn post_id_routes_preserve_old_slug_behavior_and_private_previews() {
    let app = app().await;
    app.get("/1-an-old-slug")
        .await
        .assert_ok()
        .assert_see("Older original");
    app.get("/3-article-3").await.assert_not_found();
    app.get("/3-article-3?preview_secret=wrong")
        .await
        .assert_not_found();
    app.get("/3-article-3?preview_secret=fixture-only-preview")
        .await
        .assert_ok()
        .assert_see("Private draft")
        .assert_header("cache-control", "private, no-store");
    app.get("/4-article-4")
        .await
        .assert_ok()
        .assert_header("site-search-do-not-index", "true");
    app.get("/999-missing").await.assert_not_found();
}

#[tokio::test]
async fn shared_tweets_keep_escaped_snapshots_local_links_and_source_post_metadata() {
    let app = app().await;
    app.scope(async || {
        Post::query()
            .find(1)
            .await?
            .unwrap()
            .update()
            .author("freekmurze & friends")
            .await?;
        create!(Post {
            id: 5_i64,
            title: "A tweet & \"quoted title\"",
            slug: "shared-tweet",
            text: "My commentary",
            html: "<p>My <strong>commentary</strong> &amp; context</p>",
            published: true,
            archived: false,
            original_content: false,
            external_url: "https://example.test/not-the-tweet",
            shared_tweet_url: "https://x.com/fixture_handle/status/123456789",
            shared_tweet_author: "Éditor <script>alert(1)</script>",
            shared_tweet_text: "First line\n<script>alert(2)</script>\nLast & line",
            publish_date: "2026-06-15T12:34:56".parse::<laravel::time::civil::DateTime>()?,
            preview_secret: "tweet-fixture",
        })
        .await?;
        let legacy = create!(Post {
            id: 6_i64,
            title: "Legacy tagged tweet",
            slug: "legacy-tweet",
            html: "<p>Old embedded markup</p>",
            published: true,
            archived: false,
            original_content: false,
            preview_secret: "legacy-tweet-fixture",
        })
        .await?;
        legacy
            .taggable()
            .sync_names(&Tags::new("en")?, &["tweet"], None)
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    let response = app.get("/5-old-slug").await;
    response
        .assert_ok()
        .assert_see("My")
        .assert_see("Worth sharing");
    let html = scraper::Html::parse_document(&response.text());
    let select = |selector| scraper::Selector::parse(selector).unwrap();
    let card = html.select(&select(".tweet-card")).next().unwrap();
    assert_eq!(
        card.select(&select(".tweet-card-avatar"))
            .next()
            .unwrap()
            .text()
            .collect::<String>(),
        "É"
    );
    assert!(
        card.text()
            .collect::<String>()
            .contains("First line\n<script>alert(2)</script>\nLast & line")
    );
    assert_eq!(card.select(&select("script")).count(), 0);
    assert_eq!(html.select(&select("article > p a")).count(), 0);
    assert_eq!(
        html.select(&select("meta[property='article:published_time']"))
            .next()
            .unwrap()
            .value()
            .attr("content"),
        Some("2026-06-15T12:34:56+02:00")
    );
    assert_eq!(
        html.select(&select("meta[name=description]"))
            .next()
            .unwrap()
            .value()
            .attr("content"),
        Some("My commentary & context")
    );
    assert_eq!(
        html.select(&select("[data-copy-url]"))
            .next()
            .unwrap()
            .value()
            .attr("data-copy-url"),
        Some("http://localhost/5-shared-tweet")
    );
    let share = html
        .select(&select("a[href^='https://x.com/intent/tweet?']"))
        .next()
        .unwrap();
    let share = url::Url::parse(share.value().attr("href").unwrap()).unwrap();
    let pairs: std::collections::HashMap<_, _> = share.query_pairs().collect();
    assert_eq!(pairs["url"], "http://localhost/5-shared-tweet");
    assert_eq!(pairs["text"], "A tweet & \"quoted title\"");
    let home = app.get("/").await;
    home.assert_ok().assert_see("by freekmurze & friends");
    let home = scraper::Html::parse_document(&home.text());
    let article = home
        .select(&select("article"))
        .find(|article| article.text().collect::<String>().contains("A tweet &"))
        .unwrap();
    assert_eq!(
        article
            .select(&select("h2 a"))
            .next()
            .unwrap()
            .value()
            .attr("href"),
        Some("/5-shared-tweet")
    );
    assert!(
        !article
            .value()
            .attr("class")
            .unwrap()
            .contains("opacity-80")
    );
    assert_eq!(article.select(&select(".post-read-more")).count(), 0);
    assert_eq!(article.select(&select(".tweet-card")).count(), 1);
    let legacy = home
        .select(&select("article"))
        .find(|article| {
            article
                .text()
                .collect::<String>()
                .contains("Legacy tagged tweet")
        })
        .unwrap();
    assert_eq!(legacy.select(&select(".post-read-more")).count(), 0);
    app.get("/4-archived")
        .await
        .assert_ok()
        .assert_see_html("name=\"robots\" content=\"noindex, follow\"");
    app.get("/1-original")
        .await
        .assert_ok()
        .assert_see("by freekmurze & friends")
        .assert_see_html("content=\"2026-01-01T10:00:00+01:00\"");
    app.get("/originals")
        .await
        .assert_ok()
        .assert_dont_see("by freekmurze & friends");
}

#[tokio::test]
async fn community_dates_use_the_source_ordinal_format() {
    let app = app().await;
    app.scope(async || {
        for day in [11, 12, 13, 21, 22, 23, 30] {
            create!(app::models::Link {
                user_id: 1_i64,
                title: format!("Link on day {day}"),
                slug: format!("day-{day}"),
                url: format!("https://example.test/day-{day}"),
                status: "approved",
                created_at: format!("2026-11-{day}T23:30:00Z")
                    .parse::<laravel::time::Timestamp>()?,
            })
            .await?;
        }
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    let page = app.get("/community").await;
    page.assert_ok();
    for date in [
        "Nov 11th 2026",
        "Nov 12th 2026",
        "Nov 13th 2026",
        "Nov 21st 2026",
        "Nov 22nd 2026",
        "Nov 23rd 2026",
        "Nov 30th 2026",
    ] {
        page.assert_see(date);
    }
}

#[tokio::test]
async fn public_posts_credit_submitters_without_exposing_account_details() {
    use app::models::User;

    let app = app().await;
    app.scope(async || {
        User::query()
            .filter(User::id.eq(1))
            .update()
            .twitter_handle("fixture_reader")
            .await?;
        Post::query()
            .filter(Post::id.is_in([1_i64, 2]))
            .update()
            .submitted_by_user_id(1_i64)
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    for (path, credits) in [("/", 2), ("/1-article-1", 1), ("/2-article-2", 1)] {
        let page = app.get(path).await;
        page.assert_ok().assert_dont_see("reader@example.test");
        let document = scraper::Html::parse_document(&page.text());
        let anchors: Vec<_> = document
            .select(
                &scraper::Selector::parse(
                    "article header p a[href='https://twitter.com/fixture_reader']",
                )
                .unwrap(),
            )
            .collect();
        assert_eq!(anchors.len(), credits, "{path}");
        assert!(
            anchors
                .iter()
                .all(|anchor| anchor.text().collect::<String>() == "Fixture Reader")
        );
    }
    app.scope(async || {
        User::query()
            .filter(User::id.eq(1))
            .update()
            .twitter_handle(None::<String>)
            .await
    })
    .await
    .unwrap();
    let page = app.get("/2-article-2").await;
    page.assert_ok().assert_dont_see("reader@example.test");
    let document = scraper::Html::parse_document(&page.text());
    let header = document
        .select(&scraper::Selector::parse("article header p").unwrap())
        .next()
        .unwrap();
    assert!(
        header
            .text()
            .collect::<String>()
            .contains("- submitted by Fixture Reader")
    );
    assert!(!header.html().contains("https://twitter.com/"));
}

#[tokio::test]
async fn topics_count_only_visible_posts_and_use_the_php_morph_alias() {
    let app = app().await;
    app.get("/topics")
        .await
        .assert_ok()
        .assert_dont_see_html("href=\"/topics/php\"");
    for path in ["/topics/php", "/tags/php"] {
        app.get(path)
            .await
            .assert_ok()
            .assert_see("Older original")
            .assert_dont_see("A curated link")
            .assert_dont_see("Private draft")
            .assert_dont_see("Archived article");
    }
    app.get("/tags/nonexistent").await.assert_not_found();

    app.scope(async || {
        let tags = Tags::new("en")?;
        let mut php = tags.find("php", None).await?.unwrap();
        let dutch = Tags::new("nl")?;
        dutch.rename(&mut php, "Nederlands PHP").await?;
        assert_eq!(tags.find("php", None).await?.unwrap().id, php.id);
        assert_eq!(
            dutch.find("nederlands-php", None).await?.unwrap().id,
            php.id
        );
        assert_eq!(
            Post::query()
                .with_any_tag_names(&dutch, &["Nederlands PHP"], None)
                .count()
                .await?,
            3
        );
        for (id, names) in [
            (1, vec!["php", "laravel", "less-common", "more-common"]),
            (2, vec!["more-common", "ai"]),
            (3, vec!["private-only"]),
            (4, vec!["archived-only"]),
        ] {
            Post::query()
                .find(id)
                .await?
                .unwrap()
                .taggable()
                .sync_names(&tags, &names, None)
                .await?;
        }
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    let homepage = app.get("/").await;
    homepage
        .assert_ok()
        .assert_dont_see("private-only")
        .assert_dont_see("archived-only");
    let html = scraper::Html::parse_document(&homepage.text());
    let topics: Vec<_> = html
        .select(
            &scraper::Selector::parse(
                "aside section[aria-labelledby='browse-topics-heading'] div a",
            )
            .unwrap(),
        )
        .map(|anchor| anchor.text().collect::<String>())
        .collect();
    assert_eq!(
        topics,
        ["laravel", "php", "ai", "more-common", "less-common"]
    );
    app.get("/?page=2")
        .await
        .assert_ok()
        .assert_dont_see("Browse by topic");
    app.scope(async || {
        let post = Post::find_or_fail(1).await?;
        post.clone().delete().await?;
        assert!(post.taggable().tags().get().await?.is_empty());
        assert_eq!(
            Post::find_or_fail(2)
                .await?
                .taggable()
                .tags()
                .get()
                .await?
                .len(),
            2
        );
        assert!(Tags::new("en")?.find("php", None).await?.is_some());
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.get("/topics")
        .await
        .assert_ok()
        .assert_dont_see("less-common")
        .assert_dont_see("more-common");
}

#[tokio::test]
async fn topics_directory_requires_more_than_twenty_and_paginates_visible_posts() {
    let app = app().await;
    app.scope(async || {
        let tags = Tags::new("en")?;
        for id in 10..31 {
            let post = create!(Post {
                id,
                title: format!("Topic article {id}"),
                slug: format!("topic-{id}"),
                html: "<p>Topic excerpt</p>",
                published: true,
                archived: false,
                original_content: id == 30,
                publish_date: "2026-06-01T10:00:00".parse::<laravel::time::civil::DateTime>()?,
                preview_secret: "fixture-topic-preview",
            })
            .await?;
            let names = if id == 30 {
                vec!["over-boundary"]
            } else {
                vec!["at-boundary", "over-boundary"]
            };
            post.taggable().sync_names(&tags, &names, None).await?;
        }
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.get("/topics")
        .await
        .assert_ok()
        .assert_see_html("href=\"/topics/over-boundary\"")
        .assert_see("21 posts")
        .assert_dont_see_html("href=\"/topics/at-boundary\"");
    app.get("/topics/over-boundary")
        .await
        .assert_ok()
        .assert_see("1 article and 20 curated links")
        .assert_see("Topic article 30")
        .assert_dont_see("Topic article 10");
    app.get("/topics/over-boundary?page=2")
        .await
        .assert_ok()
        .assert_see("Topic article 10")
        .assert_dont_see("Topic article 30");
}

#[tokio::test]
async fn public_pages_select_current_ads_and_active_testimonials() {
    let app = app().await;
    app.scope(async || {
        let today = laravel::time::Timestamp::now().to_zoned_datetime(laravel::time::tz::TimeZone::get("Europe/Brussels")?).date().to_string();
        let start = format!("{today} 23:59:59");
        laravel::db::query!("INSERT INTO ads (display_on_url, text, html, starts_at, ends_at) VALUES ('', '', '<p>Sitewide sponsor</p>', {start}, {today}), ('about', '', '<p>About sponsor</p>', {start}, {today}), ('legal', '', '<p>Expired sponsor</p>', '2001-01-01', '2001-01-02')").insert().await?;
        laravel::db::query!("INSERT INTO newsletter_testimonials (author_name, text, is_active) VALUES ('Active reader', 'Useful newsletter', TRUE), ('Hidden reader', 'Pending approval', FALSE)").insert().await?;
        Ok::<_, laravel::Error>(())
    }).await.unwrap();
    app.get("/about")
        .await
        .assert_ok()
        .assert_see("About sponsor")
        .assert_dont_see("Sitewide sponsor");
    app.get("/legal")
        .await
        .assert_ok()
        .assert_see("Sitewide sponsor")
        .assert_dont_see("Expired sponsor");
    app.get("/about")
        .await
        .assert_ok()
        .assert_see("Useful newsletter")
        .assert_see("Active reader")
        .assert_dont_see("Hidden reader");
    app.get("/newsletter/like")
        .await
        .assert_ok()
        .assert_see("Thanks for reading and liking");
    app.get("/newsletter/recommend")
        .await
        .assert_ok()
        .assert_see("Recommend this newsletter");
    app.get("/page-that-does-not-exist")
        .await
        .assert_not_found()
        .assert_see("Computer says no");
}

#[tokio::test]
async fn atom_feeds_keep_numeric_ids_canonical_links_and_visibility_filters() {
    let app = app().await;
    let feed = app.get("/feed").await;
    feed.assert_ok()
        .assert_header("content-type", "application/xml;charset=UTF-8")
        .assert_see("A curated link")
        .assert_dont_see("Private draft")
        .assert_dont_see("Archived article");
    let xml = feed.text();
    assert!(xml.contains("<?xml-stylesheet href=\"/vendor/feed/atom.xsl\" type=\"text/xsl\"?>"));
    assert!(xml.contains("<id>http://localhost/1</id>"), "{xml}");
    assert!(xml.contains("http://localhost/1-article-1"), "{xml}");
    assert!(xml.find("A curated link").unwrap() < xml.find("Older original").unwrap());
    for path in ["/feed/php", "/feed/originals"] {
        app.get(path)
            .await
            .assert_ok()
            .assert_see("Older original")
            .assert_dont_see("A curated link");
    }
}

#[tokio::test]
async fn legacy_redirects_are_dynamic_and_do_not_capture_extra_segments() {
    let app = app().await;
    app.get("/article-1")
        .await
        .assert_status(301)
        .assert_header("location", "/1-article-1");
    app.get("/article-1/extra").await.assert_not_found();
    app.get("/old-page")
        .await
        .assert_status(301)
        .assert_header("location", "/about");
    app.get("/links")
        .await
        .assert_status(302)
        .assert_header("location", "/community");
    app.get("/me")
        .await
        .assert_status(302)
        .assert_header("location", "/about");
}

#[tokio::test]
async fn login_with_disabled_providers_ignores_cached_location_and_reputation() {
    use laravel::time::ToSpan;
    use spatie_suspicious_login::drivers::{Location, Reputation};

    let app = app().await;
    let http = app
        .scope(async || laravel::http::client::fake().prevent_stray_requests())
        .await;
    let _mail = app.scope(async || laravel::mail::fake()).await;
    app.scope(async || {
        laravel::cache::put(
            "suspicious-login:location:81.82.83.84",
            Some(Location {
                country: "BE".into(),
                city: Some("Antwerp".into()),
                latitude: Some(51.22),
                longitude: Some(4.4),
            }),
            1.hours(),
        )
        .await?;
        laravel::cache::put(
            "suspicious-login:reputation:81.82.83.84",
            Reputation {
                tor: true,
                abuse_score: Some(100),
            },
            1.hours(),
        )
        .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.post("/login")
        .with_ip([81, 82, 83, 84])
        .header("user-agent", "Mozilla/5.0 Chrome/142.0 Safari/537.36")
        .form(serde_json::json!({"email":"reader@example.test","password":"fixture-password"}))
        .await
        .assert_status(302)
        .assert_authenticated();
    app.scope(async || {
        let monitor =
            laravel::container::resolve::<spatie_suspicious_login::SuspiciousLogin>().await?;
        let attempts = monitor.attempts_for::<app::models::User>(&1).await?;
        assert_eq!(attempts.len(), 1);
        assert!(attempts[0].location.is_none());
        assert!(!attempts[0].blocked);
        assert_eq!(attempts[0].risk_score, Some(0));
        assert_eq!(
            laravel::config()
                .section::<spatie_suspicious_login::Config>()
                .reputation
                .check("81.82.83.84".parse().unwrap())
                .await?,
            Reputation::default()
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    http.assert_nothing_sent();
}

#[tokio::test]
async fn imported_php_bcrypt_login_persists_a_session_and_records_monitoring() {
    let app = app().await;
    let mail = app.scope(async || laravel::mail::fake()).await;
    assert_eq!(app.config().session.cookie, "freekdev_rust_session");
    assert_eq!(app.config().session.table, "rust_sessions");
    assert_eq!(
        app.config().session.files.to_str(),
        Some("storage/framework/rust-sessions")
    );
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/php-auth-dates.json")).unwrap();
    app.get("/email/verify")
        .header(
            "cookie",
            format!(
                "{}={}; {}={}",
                fixture["session_cookie_name"].as_str().unwrap(),
                fixture["session_cookie"].as_str().unwrap(),
                fixture["recaller_name"].as_str().unwrap(),
                fixture["recaller_cookie"].as_str().unwrap(),
            ),
        )
        .await
        .assert_guest()
        .assert_status(302);
    app.post("/login")
        .form(serde_json::json!({"email":"reader@example.test","password":"wrong"}))
        .await
        .assert_guest();
    let response = app
        .post("/login")
        .form(serde_json::json!({"email":"reader@example.test","password":"fixture-password"}))
        .await;
    response
        .assert_status(302)
        .assert_header("location", "/community")
        .assert_cookie_missing("admin")
        .assert_authenticated();
    app.get("/login")
        .with_cookies_from(&response)
        .await
        .assert_status(302)
        .assert_header("location", "http://localhost");
    app.get("/email/verify")
        .with_cookies_from(&response)
        .await
        .assert_ok()
        .assert_authenticated();
    let count = app
        .scope(async || {
            Ok::<_, laravel::Error>(
                laravel::container::resolve::<spatie_suspicious_login::SuspiciousLogin>()
                    .await?
                    .attempts_for::<app::models::User>(&1)
                    .await?
                    .len(),
            )
        })
        .await
        .unwrap();
    assert_eq!(count, 1);
    let logout = app.post("/logout").with_cookies_from(&response).await;
    logout.assert_status(302).assert_guest();
    app.get("/email/verify")
        .with_cookies_from(&logout)
        .await
        .assert_status(302);
    app.post("/login")
        .header("user-agent", "curl/8.0")
        .form(serde_json::json!({"email":"reader@example.test","password":"fixture-password"}))
        .await
        .assert_status(302)
        .assert_authenticated();
    let warnings = mail.queued::<spatie_suspicious_login::SuspiciousLoginMail>();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].mailable().attempt.successful);
    assert!(!warnings[0].mailable().attempt.blocked);
    assert!(warnings[0].mailable().attempt.location.is_none());
    assert!(
        mail.sent::<spatie_suspicious_login::SuspiciousLoginMail>()
            .is_empty()
    );
}

#[tokio::test]
async fn password_reset_uses_single_use_database_tokens_and_invalidates_old_sessions() {
    use laravel::db::{self, col, values};
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/transactional-mails/send"))
        .respond_with(ResponseTemplate::new(204))
        .expect(3)
        .mount(&server)
        .await;
    let endpoint = server.uri();
    let app = configured_app(move |config| {
        // Testing reroutes even explicit sync deliveries to the default database queue.
        config.app.env = "local".parse().unwrap();
        config.queue.default = "database".into();
        config.mail.queue_connection = Some("database".into());
        config.mail.default = "mailcoach".into();
        config.mail.add_mailer(
            "mailcoach",
            spatie_mailcoach_mailer::Mailcoach::new("mailcoach.example.test", "fixture-token")
                .api_base_url(endpoint),
        );
    })
    .await;
    app.scope(async || {
        laravel::db::default_connection()?
            .schema()
            .drop("rust_jobs")
            .await?;
        app::models::User::query()
            .filter(app::models::User::id.eq(1))
            .update()
            .admin(true)
            .email("reader+reset@example.test")
            .await
    })
    .await
    .unwrap();
    app.get("/password/reset")
        .await
        .assert_ok()
        .assert_see("Send reset link");
    let login = app
        .post("/login")
        .form(serde_json::json!({
            "email":"reader+reset@example.test", "password":"fixture-password", "remember": true,
        }))
        .await;
    login.assert_authenticated();
    let request = serde_json::json!({"email":"reader+reset@example.test"});
    for _ in 0..2 {
        app.post("/password/email")
            .form(&request)
            .await
            .assert_status(302);
    }
    app.post("/password/email")
        .form(serde_json::json!({"email":"missing@example.test"}))
        .await
        .assert_status(302);
    let messages = server.received_requests().await.unwrap();
    assert_eq!(
        messages.len(),
        1,
        "resends are throttled without revealing unknown accounts"
    );
    let message: serde_json::Value = messages[0].body_json().unwrap();
    assert_eq!(message["to"], "reader+reset@example.test");
    assert_eq!(message["subject"], "Reset Password Notification");
    // Mailcoach's Twig renderer rawurldecodes HTML before sending it.
    let delivered_html = message["html"]
        .as_str()
        .unwrap()
        .replace("%2B", "+")
        .replace("%40", "@");
    let document = scraper::Html::parse_document(&delivered_html);
    let selector = scraper::Selector::parse("a").unwrap();
    let url = url::Url::parse(
        document
            .select(&selector)
            .next()
            .unwrap()
            .value()
            .attr("href")
            .unwrap(),
    )
    .unwrap();
    let token = url.path_segments().unwrap().next_back().unwrap();
    let form = app.get(url.as_str()).await;
    form.assert_ok().assert_see("Confirm password");
    let document = scraper::Html::parse_document(&form.text());
    let email = document
        .select(&scraper::Selector::parse("input[name=email]").unwrap())
        .next()
        .unwrap()
        .value()
        .attr("value")
        .unwrap();
    assert_eq!(email, "reader+reset@example.test");
    let mut reset = serde_json::json!({"email":email, "token":token,
        "password":"changed-password", "password_confirmation":"different-password"});
    app.post("/password/reset")
        .header("accept", "application/json")
        .form(&reset)
        .await
        .assert_status(422);
    reset["password_confirmation"] = "changed-password".into();
    let row = app
        .scope(async || {
            db::table("password_reset_tokens")
                .select(["token"])
                .first::<(String,)>()
                .await
        })
        .await
        .unwrap()
        .unwrap();
    assert_ne!(row.0, token);
    // An otherwise valid token cannot be used after the source broker's one-hour lifetime.
    app.scope(async || db::table("password_reset_tokens").update(values! {
        created_at: laravel::time::Timestamp::now().checked_sub(std::time::Duration::from_secs(3601))?,
    }).await).await.unwrap();
    app.post("/password/reset")
        .header("accept", "application/json")
        .form(&reset)
        .await
        .assert_status(422);
    app.scope(async || {
        db::table("password_reset_tokens")
            .filter(col("email").eq("reader+reset@example.test"))
            .update(values! {
                created_at: laravel::time::Timestamp::now(),
            })
            .await
    })
    .await
    .unwrap();
    app.post("/password/reset")
        .form(&reset)
        .await
        .assert_status(302)
        .assert_authenticated()
        .assert_header("location", "/admin")
        .assert_cookie("admin", "1");
    app.scope(async || {
        let monitor =
            laravel::container::resolve::<spatie_suspicious_login::SuspiciousLogin>().await?;
        assert_eq!(
            monitor.attempts_for::<app::models::User>(&1).await?.len(),
            2
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.post("/password/reset")
        .header("accept", "application/json")
        .form(&reset)
        .await
        .assert_status(422);
    app.get("/email/verify")
        .with_cookies_from(&login)
        .await
        .assert_status(302)
        .assert_guest();
    app.post("/login")
        .form(
            serde_json::json!({"email":"reader+reset@example.test","password":"fixture-password"}),
        )
        .await
        .assert_guest();
    app.post("/login")
        .form(
            serde_json::json!({"email":"reader+reset@example.test","password":"changed-password"}),
        )
        .await
        .assert_authenticated();
    let messages = server.received_requests().await.unwrap();
    assert_eq!(messages.len(), 3);
    for request in &messages[1..] {
        let warning: serde_json::Value = request.body_json().unwrap();
        assert_eq!(warning["to"], "reader+reset@example.test");
        assert!(
            warning["subject"]
                .as_str()
                .unwrap()
                .starts_with("Suspicious login to your ")
        );
    }
}

#[tokio::test]
async fn verification_resend_requires_authentication_and_skips_verified_users() {
    use app::models::User;
    let app = app().await;
    let mail = app.scope(async || laravel::mail::fake()).await;
    app.post("/email/verify/send-link-again")
        .await
        .assert_status(302);
    let mut user = app
        .scope(async || User::query().find(1).await)
        .await
        .unwrap()
        .unwrap();
    let response = app
        .post("/email/verify/send-link-again")
        .acting_as(&user)
        .await;
    response.assert_status(302);
    assert_eq!(mail.sent::<laravel::auth::VerificationEmail>().len(), 1);
    user.email_verified_at = Some(laravel::time::Timestamp::now());
    app.post("/email/verify/send-link-again")
        .acting_as(&user)
        .await
        .assert_status(302);
    assert_eq!(mail.sent::<laravel::auth::VerificationEmail>().len(), 1);
}

#[tokio::test]
async fn public_html_and_xml_always_render_current_content_without_database_response_caching() {
    let app = app().await;
    for path in ["/", "/feed", "/feed/php", "/feed/originals"] {
        let response = app.get(path).await;
        response.assert_ok().assert_see("Older original");
        assert!(!response.headers().contains_key("set-cookie"));
    }
    app.scope(async || {
        Post::query()
            .filter(Post::id.eq(1))
            .update()
            .title("Changed title")
            .await
    })
    .await
    .unwrap();
    for name in [
        "cf-ray",
        "x-request-id",
        "x-amzn-trace-id",
        "traceparent",
        "tracestate",
        "cf-connecting-ip",
        "x-forwarded-for",
        "user-agent",
        "referer",
        "accept-language",
    ] {
        app.get("/")
            .header(name, "different-delivery-id")
            .await
            .assert_see("Changed title")
            .assert_dont_see("Older original");
    }
    for path in ["/", "/feed", "/feed/php", "/feed/originals"] {
        app.get(path)
            .await
            .assert_see("Changed title")
            .assert_dont_see("Older original");
    }
    app.get("/")
        .header("accept", "application/json")
        .await
        .assert_see("Changed title");
    for title in ["Changed title", "Latest title"] {
        app.scope(async || {
            Post::query()
                .filter(Post::id.eq(1))
                .update()
                .title(title)
                .await
        })
        .await
        .unwrap();
        app.get("/?preview_secret=synthetic-preview")
            .await
            .assert_see(title);
        for (name, value) in [
            ("cookie", "fixture=value"),
            ("authorization", "Bearer synthetic-invalid"),
            ("cache-control", "no-store"),
            ("x-livewire", "true"),
            ("x-inertia", "true"),
        ] {
            app.get("/").header(name, value).await.assert_see(title);
        }
    }
    app.get("/")
        .header("accept", "application/json")
        .await
        .assert_see("Latest title")
        .assert_dont_see("Changed title");
    app.get("/")
        .await
        .assert_see("Latest title")
        .assert_dont_see("Older original");
    for path in ["/", "/feed", "/feed/php", "/feed/originals"] {
        app.get(path)
            .await
            .assert_see("Latest title")
            .assert_dont_see("Older original");
    }
    assert_eq!(
        app.scope(async || laravel::db::table("rust_cache").count().await)
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn public_pages_and_feeds_do_not_store_arbitrary_query_variants() {
    let app = app().await;
    for path in ["/?page=1", "/originals?page=1", "/feed"] {
        app.get(path).await.assert_ok().assert_see("Older original");
    }
    let rows = app
        .scope(async || laravel::db::table("rust_cache").count().await)
        .await
        .unwrap();
    app.scope(async || {
        Post::query()
            .filter(Post::id.eq(1))
            .update()
            .title("Uncached query result")
            .await
    })
    .await
    .unwrap();
    for path in [
        "/?random=unique",
        "/?page=01",
        "/?page=0",
        "/?page=1&tracking=unique",
        "/originals?tracking=unique",
        "/feed?tracking=unique",
    ] {
        app.get(path)
            .await
            .assert_ok()
            .assert_see("Uncached query result");
    }
    for path in ["/?page=1", "/originals?page=1", "/feed"] {
        app.get(path).await.assert_see("Uncached query result");
    }
    assert_eq!(
        app.scope(async || laravel::db::table("rust_cache").count().await)
            .await
            .unwrap(),
        rows
    );
}

#[tokio::test]
async fn php_hmac_signed_verification_is_accepted_but_tampering_is_denied() {
    let app = app().await;
    let login = app
        .post("/login")
        .form(serde_json::json!({"email":"reader@example.test","password":"fixture-password"}))
        .await;
    login.assert_authenticated();
    // Independently generated with PHP hash_hmac('sha256', absolute_url, raw_APP_KEY).
    let signed = "/email/verify/1/c5170e191be7c618871b8345e24ce550831022df?expires=4102444800&signature=ca6d55ba2ecb65eb3521aad53139ec23b672e6e087483748e08cbf2d790b82f0";
    app.get(format!("{signed}&unexpected=1"))
        .with_cookies_from(&login)
        .await
        .assert_status(403);
    app.get(signed)
        .with_cookies_from(&login)
        .await
        .assert_ok()
        .assert_see("Email verified");
    let verified = app
        .scope(async || app::models::User::query().find(1).await)
        .await
        .unwrap()
        .unwrap();
    assert!(verified.email_verified_at.is_some());
}

#[tokio::test]
async fn community_submission_requires_verification_and_signed_moderation_is_idempotent() {
    use app::models::{Link, User};
    let app = app().await;
    let mail = app.scope(async || laravel::mail::fake()).await;
    let mut user = app
        .scope(async || User::query().find(1).await)
        .await
        .unwrap()
        .unwrap();
    let submission = serde_json::json!({"title":"A community guide", "url":"https://example.test/guide", "text":"<script>untrusted</script>"});
    app.get("/community/link/create")
        .await
        .assert_status(302)
        .assert_header("location", "http://localhost/login");
    app.post("/community/link/create")
        .acting_as(&user)
        .form(&submission)
        .await
        .assert_status(302)
        .assert_header("location", "http://localhost/email/verify");
    user.email_verified_at = Some(laravel::time::Timestamp::now());
    app.get("/community/link/create")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_see("Submit a link");
    app.post("/community/link/create")
        .acting_as(&user)
        .header("sec-fetch-site", "cross-site")
        .form(&submission)
        .await
        .assert_status(419);
    app.post("/community/link/create")
        .acting_as(&user)
        .form(&submission)
        .await
        .assert_status(302)
        .assert_header("location", "/community/thanks");
    let link = app
        .scope(async || Link::query().first().await)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.status, "pending");
    app.get("/community")
        .await
        .assert_ok()
        .assert_dont_see("A community guide");
    app.post("/community/link/create")
        .acting_as(&user)
        .header("accept", "application/json")
        .form(&submission)
        .await
        .assert_status(422);
    let sent = mail.sent::<laravel::mail::Message>();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].has_to("freek@spatie.be"));
    let html = sent[0].html().unwrap();
    assert!(
        !html.contains("<script>"),
        "untrusted descriptions must be escaped in mail"
    );
    let document = scraper::Html::parse_document(html);
    let selector = scraper::Selector::parse("a").unwrap();
    let approval = document
        .select(&selector)
        .filter_map(|a| a.value().attr("href"))
        .find(|url| url.contains("/approve?"))
        .unwrap();
    let rejection = document
        .select(&selector)
        .filter_map(|a| a.value().attr("href"))
        .find(|url| url.contains("/reject?"))
        .unwrap();
    app.get(format!("{approval}&tamper=1"))
        .await
        .assert_status(403);
    app.get("/links/1/approve").await.assert_status(403);
    app.get(approval)
        .await
        .assert_ok()
        .assert_see("Link approved");
    app.get(approval)
        .await
        .assert_ok()
        .assert_see("Link already approved");
    let messages = mail.sent::<laravel::mail::Message>();
    assert_eq!(messages.len(), 2);
    assert!(messages[1].has_to("reader@example.test"));
    let approved = messages[1].html().unwrap();
    for text in [
        "A community guide",
        "Oh Dear",
        "Flare",
        "There There",
        "Mailcoach",
    ] {
        assert!(approved.contains(text));
    }
    assert!(!approved.contains("coupon"));
    assert!(approved.contains("http://localhost/community"));
    app.get("/community")
        .await
        .assert_ok()
        .assert_see("A community guide")
        .assert_dont_see_html("<script>untrusted</script>");
    app.get(rejection)
        .await
        .assert_ok()
        .assert_see("Link rejected");
    app.get("/community")
        .await
        .assert_dont_see("A community guide");
}

#[tokio::test]
async fn community_submission_and_approval_send_mail_without_queue_tables_or_a_worker() {
    use app::models::{Link, User};
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    let mailcoach = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/transactional-mails/send"))
        .respond_with(ResponseTemplate::new(204))
        .expect(2)
        .mount(&mailcoach)
        .await;
    let endpoint = mailcoach.uri();
    let app = configured_app(move |config| {
        config.queue.default = "database".into();
        config.mail.queue_connection = Some("database".into());
        config.mail.default = "mailcoach".into();
        config.mail.add_mailer(
            "mailcoach",
            spatie_mailcoach_mailer::Mailcoach::new("mailcoach.example.test", "fixture-token")
                .api_base_url(endpoint),
        );
    })
    .await;
    app.scope(async || {
        laravel::db::default_connection()?
            .schema()
            .drop("rust_jobs")
            .await
    })
    .await
    .unwrap();
    let mut user = app
        .scope(async || User::query().find(1).await)
        .await
        .unwrap()
        .unwrap();
    user.email_verified_at = Some(app.scope(async || laravel::now().timestamp()).await);
    app.post("/community/link/create")
        .acting_as(&user)
        .form(serde_json::json!({
            "title": "A guide without a worker",
            "url": "https://example.test/without-worker",
            "text": "**Helpful** <script>unsafe</script>",
        }))
        .await
        .assert_redirect_to("/community/thanks");
    let requests = mailcoach.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    let submitted: serde_json::Value = requests[0].body_json().unwrap();
    assert_eq!(submitted["subject"], "A link was submitted");
    assert_eq!(submitted["to"], "freek@spatie.be");
    let html = submitted["html"].as_str().unwrap();
    assert!(html.contains("<strong>Helpful</strong>"));
    assert!(!html.contains("<script>"));
    let approval = moderation_url(html, "approve");
    app.get(&approval)
        .await
        .assert_ok()
        .assert_see("Link approved");
    app.get(&approval)
        .await
        .assert_ok()
        .assert_see("Link already approved");
    let requests = mailcoach.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    let approved: serde_json::Value = requests[1].body_json().unwrap();
    assert_eq!(approved["subject"], "Your link was approved");
    assert_eq!(approved["to"], user.email);
    let link = app
        .scope(async || Link::query().first().await)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.status, "approved");
    app.get("/community")
        .await
        .assert_ok()
        .assert_see("A guide without a worker");
}

#[tokio::test]
async fn community_submission_validates_fields_and_accepts_optional_description() {
    use app::models::{Link, User};
    let app = app().await;
    let mail = app.scope(async || laravel::mail::fake()).await;
    let mut user = app
        .scope(async || User::query().find(1).await)
        .await
        .unwrap()
        .unwrap();
    user.email_verified_at = Some(laravel::time::Timestamp::now());
    for submission in [
        serde_json::json!({"title":"", "url":"https://example.test/article"}),
        serde_json::json!({"title":"a".repeat(256), "url":"https://example.test/article"}),
        serde_json::json!({"title":"An article", "url":""}),
        serde_json::json!({"title":"An article", "url":"not-a-url"}),
        serde_json::json!({"title":"An article", "url":"javascript:alert(1)"}),
        serde_json::json!({"title":"An article", "url":"ftp://example.test/article"}),
    ] {
        app.post("/community/link/create")
            .acting_as(&user)
            .header("accept", "application/json")
            .form(submission)
            .await
            .assert_status(422);
    }
    mail.assert_nothing_sent();
    app.scope(async || {
        assert_eq!(Link::query().count().await?, 0);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.post("/community/link/create")
        .acting_as(&user)
        .from("/community/link/create")
        .form(serde_json::json!({
            "title": "a".repeat(255),
            "url": "https://example.test/article",
            "text": "",
        }))
        .await
        .assert_status(302)
        .assert_header("location", "/community/thanks");
    app.scope(async || {
        let link = Link::query().first().await?.unwrap();
        assert_eq!(link.user_id, user.id);
        assert_eq!(link.title, "a".repeat(255));
        assert_eq!(link.url, "https://example.test/article");
        assert_eq!(link.text.as_deref(), Some(""));
        assert_eq!(link.status, "pending");
        assert!(link.publish_date.is_none());
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    assert_eq!(mail.sent::<laravel::mail::Message>().len(), 1);
    app.get("/community/thanks")
        .await
        .assert_ok()
        .assert_see("Link submitted!")
        .assert_see_html("href=\"https://laravel-news.com/links\"")
        .assert_see_html("href=\"https://news.ycombinator.com\"")
        .assert_see_html("href=\"https://reddit.com\"")
        .assert_dont_see("aggregate.stitcher.io");
}

fn moderation_url(html: &str, action: &str) -> String {
    scraper::Html::parse_document(html)
        .select(&scraper::Selector::parse("a[href]").unwrap())
        .filter_map(|anchor| anchor.value().attr("href"))
        .find(|url| url.contains(&format!("/{action}?")))
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn community_moderation_links_require_untampered_unexpired_signatures() {
    use app::models::{Link, User};
    let app = app().await;
    let mail = app.scope(async || laravel::mail::fake()).await;
    let mut user = app
        .scope(async || User::query().find(1).await)
        .await
        .unwrap()
        .unwrap();
    user.email_verified_at = Some(laravel::time::Timestamp::now());
    app.post("/community/link/create")
        .acting_as(&user)
        .form(serde_json::json!({"title":"Signed actions", "url":"https://example.test/signed"}))
        .await
        .assert_status(302);
    let messages = mail.sent::<laravel::mail::Message>();
    let mut urls = Vec::new();
    for action in ["approve", "approve-and-create-post", "reject"] {
        let signed = moderation_url(messages[0].html().unwrap(), action);
        app.get(format!("/links/1/{action}"))
            .await
            .assert_status(403);
        app.get(format!("{signed}&unexpected=1"))
            .await
            .assert_status(403);
        app.get(signed.replace("/links/1/", "/links/2/"))
            .await
            .assert_status(403);
        app.get(signed.replace("http://localhost/", "http://attacker.test/"))
            .await
            .assert_status(403);
        urls.push(signed);
    }
    app.travel(std::time::Duration::from_secs(32 * 24 * 3600));
    for url in urls {
        app.get(url).await.assert_status(403);
    }
    app.scope(async || {
        assert_eq!(Link::query().first().await?.unwrap().status, "pending");
        assert_eq!(Post::query().count().await?, 4);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    assert_eq!(mail.sent::<laravel::mail::Message>().len(), 1);
}

#[tokio::test]
async fn community_moderation_shows_a_notice_when_an_emailed_submission_no_longer_exists() {
    use app::models::{Link, User};
    let app = app().await;
    let mail = app.scope(async || laravel::mail::fake()).await;
    let mut user = app
        .scope(async || User::query().find(1).await)
        .await
        .unwrap()
        .unwrap();
    user.email_verified_at = Some(laravel::time::Timestamp::now());
    app.post("/community/link/create")
        .acting_as(&user)
        .form(serde_json::json!({"title":"A removed submission", "url":"https://example.test/removed"}))
        .await
        .assert_redirect_to("/community/thanks");
    app.scope(async || Link::query().delete().await)
        .await
        .unwrap();

    let messages = mail.sent::<laravel::mail::Message>();
    for action in ["approve", "approve-and-create-post", "reject"] {
        let signed = moderation_url(messages[0].html().unwrap(), action);
        app.get(format!("{signed}&unexpected=1"))
            .await
            .assert_status(403);
        app.get(signed)
            .await
            .assert_ok()
            .assert_see("This submission no longer exists")
            .assert_see("No changes were made.");
    }
    app.scope(async || {
        assert_eq!(Link::query().count().await?, 0);
        assert_eq!(Post::query().count().await?, 4);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    assert_eq!(mail.sent::<laravel::mail::Message>().len(), 1);
}

#[tokio::test]
async fn community_approve_and_create_post_schedules_drafts_once_on_free_brussels_weekdays() {
    use app::models::{Link, User};
    let app = app().await;
    let mail = app.scope(async || laravel::mail::fake()).await;
    let mut user = app
        .scope(async || User::query().find(1).await)
        .await
        .unwrap()
        .unwrap();
    user.email_verified_at = Some(laravel::time::Timestamp::now());
    // Friday is occupied by an unpublished post, followed by the DST-change weekend.
    app.travel_to(
        "2026-03-27T17:23:45Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    )
    .freeze_time();
    app.scope(async || {
        Post::query()
            .filter(Post::id.eq(3))
            .update()
            .publish_date("2026-03-27T01:02:03".parse::<laravel::time::civil::DateTime>()?)
            .await
    })
    .await
    .unwrap();
    for (suffix, expected) in [
        ("first", "2026-03-30T14:23:45"),
        ("second", "2026-03-31T14:23:45"),
    ] {
        app.post("/community/link/create").acting_as(&user)
            .form(serde_json::json!({"title":format!("Community {suffix}"), "url":format!("https://example.test/{suffix}"), "text":"**Useful** <script>untrusted</script>"}))
            .await.assert_status(302);
        let messages = mail.sent::<laravel::mail::Message>();
        let submitted = messages.last().unwrap();
        let approve = moderation_url(submitted.html().unwrap(), "approve");
        let create_post = moderation_url(submitted.html().unwrap(), "approve-and-create-post");
        app.get(&create_post)
            .await
            .assert_ok()
            .assert_see("Link approved and post created");
        app.get(&create_post)
            .await
            .assert_ok()
            .assert_see("Link already approved");
        app.get(approve)
            .await
            .assert_ok()
            .assert_see("Link already approved");
        let post = app
            .scope(async || {
                let post = Post::query()
                    .filter(Post::external_url.eq(format!("https://example.test/{suffix}")))
                    .first()
                    .await?
                    .unwrap();
                assert_eq!(post.submitted_by_user_id, Some(user.id));
                assert_eq!(post.title, format!("Community {suffix}"));
                assert_eq!(
                    post.text.as_deref(),
                    Some("**Useful** <script>untrusted</script>")
                );
                assert_eq!(post.slug, format!("community-{suffix}"));
                assert!(!post.published);
                assert!(!post.original_content);
                assert!(post.send_automated_tweet);
                assert_eq!(
                    post.publish_date,
                    Some(expected.parse::<laravel::time::civil::DateTime>()?)
                );
                assert!(
                    post.html
                        .as_ref()
                        .unwrap()
                        .contains("<strong>Useful</strong>")
                );
                assert!(!post.html.as_ref().unwrap().contains("<script>"));
                assert!(!post.preview_secret.is_empty());
                let link = Link::query()
                    .filter(Link::url.eq(format!("https://example.test/{suffix}")))
                    .first()
                    .await?
                    .unwrap();
                assert_eq!(link.status, "approved");
                assert_eq!(
                    link.publish_date,
                    Some("2026-03-27T17:23:45Z".parse::<laravel::time::Timestamp>()?)
                );
                Ok::<_, laravel::Error>(post)
            })
            .await
            .unwrap();
        app.get(post.path()).await.assert_not_found();
    }
    assert_eq!(mail.sent::<laravel::mail::Message>().len(), 4);
    app.scope(async || {
        assert_eq!(Post::query().count().await?, 6);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn community_submission_mail_warns_about_published_and_scheduled_posts_and_rejection_sends_no_mail()
 {
    use app::models::{Link, User};
    let app = app().await;
    let mail = app.scope(async || laravel::mail::fake()).await;
    let mut user = app
        .scope(async || User::query().find(1).await)
        .await
        .unwrap()
        .unwrap();
    user.email_verified_at = Some(laravel::time::Timestamp::now());
    for (id, status) in [(2_i64, "published"), (3, "scheduled")] {
        app.scope(async || {
            Post::query()
                .filter(Post::id.eq(id))
                .update()
                .external_url(format!("https://example.test/existing-{id}"))
                .await
        })
        .await
        .unwrap();
        app.post("/community/link/create").acting_as(&user)
            .form(serde_json::json!({"title":"Another submission", "url":format!("https://example.test/existing-{id}")}))
            .await.assert_status(302);
        let messages = mail.sent::<laravel::mail::Message>();
        let submitted = messages.last().unwrap();
        assert!(submitted.has_to("freek@spatie.be"));
        let html = submitted.html().unwrap();
        assert!(html.contains(&format!("already {status}")));
        assert!(html.contains(&format!("http://localhost/{id}-article-{id}")));
        assert!(html.contains(if id == 2 {
            "Feb 1, 2026"
        } else {
            "Mar 1, 2026"
        }));
        let rejection = moderation_url(html, "reject");
        app.get(&rejection)
            .await
            .assert_ok()
            .assert_see("Link rejected");
        app.get(&rejection).await.assert_ok();
        app.scope(async || {
            assert_eq!(
                Link::query()
                    .filter(Link::url.eq(format!("https://example.test/existing-{id}")))
                    .first()
                    .await?
                    .unwrap()
                    .status,
                "rejected"
            );
            Ok::<_, laravel::Error>(())
        })
        .await
        .unwrap();
    }
    assert_eq!(mail.sent::<laravel::mail::Message>().len(), 2);
}

#[tokio::test]
async fn community_create_post_keeps_php_same_day_scheduling_even_after_fourteen() {
    use app::{http::handlers::community, models::Link};
    let app = app().await;
    let _mail = app.scope(async || laravel::mail::fake()).await;
    app.travel_to(
        "2024-01-01T22:00:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    )
    .freeze_time();
    app.scope(async || {
        for expected in ["2024-01-01T14:00:00", "2024-01-02T14:00:00"] {
            let link = create!(Link {
                user_id: 1_i64,
                title: "An article",
                slug: "an-article",
                url: format!("https://example.test/{expected}"),
                status: "pending"
            })
            .await?;
            assert_eq!(
                community::approve_link_and_create_post(link.id).await?,
                Some(expected.parse::<laravel::time::civil::DateTime>()?)
            );
        }
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn empty_feeds_remain_valid_atom_without_entries() {
    let app = app().await;
    app.scope(async || Post::query().delete().await)
        .await
        .unwrap();
    for path in ["/feed", "/feed/php", "/feed/originals"] {
        let response = app.get(path).await;
        response
            .assert_ok()
            .assert_header("content-type", "application/xml;charset=UTF-8")
            .assert_see_html("<updated>")
            .assert_dont_see_html("<entry");
        assert_eq!(response.text().matches("<updated>").count(), 1);
    }
}

#[tokio::test]
async fn search_preserves_rank_deduplicates_post_ids_and_hides_stale_private_records() {
    let app = app().await;
    app.scope(async || {
        let connection = laravel::db::default_connection()?;
        spatie_site_search::SiteSearch::new(connection, "freek")?
            .migrate()
            .await?;
        let mut documents = Vec::new();
        for (id, path, score) in [
            ("missing", "/999-missing", 12),
            ("archived", "/4-article-4", 11),
            ("draft", "/3-article-3", 10),
            ("first", "/1-article-1", 9),
            ("duplicate", "/1-old-slug", 8),
            ("second", "/2-article-2", 2),
        ] {
            let url = format!("http://localhost{path}");
            documents.push(spatie_site_search::Hit {
                id: id.into(),
                document: spatie_site_search::Document {
                    url,
                    title: "Fixture".into(),
                    content: "needle ".repeat(score),
                    ..Default::default()
                },
                score: 0.0,
            });
        }
        use spatie_site_search::drivers::Driver;
        spatie_site_search::SiteSearch::new(laravel::db::default_connection()?, "freek")?
            .driver()
            .replace("freek", &documents)
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    for query in ["needle", "need"] {
        let response = app.get(format!("/search?query={query}")).await;
        response
            .assert_ok()
            .assert_see("Older original")
            .assert_see("A curated link")
            .assert_dont_see("Private draft")
            .assert_dont_see("Archived article");
        let html = response.text();
        assert_eq!(html.matches("Older original").count(), 1);
        assert!(html.find("Older original").unwrap() < html.find("A curated link").unwrap());
        let document = scraper::Html::parse_document(&html);
        let rows: Vec<_> = document
            .select(&scraper::Selector::parse("[data-search-results] li").unwrap())
            .map(|row| {
                row.text()
                    .collect::<String>()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        assert!(rows[0].starts_with("Older original original Jan 1, 2026"));
        assert!(rows[1].starts_with("A curated link Feb 1, 2026"));
    }
}

#[tokio::test]
async fn preview_email_assets_are_allowed_only_on_newsletter_content_pages() {
    let app = configured_app(|config| {
        config.set(app::preview::copy_preview::CopyPreview {
            enabled: true,
            asset_origin: Some("https://assets.example.test".into()),
        });
    })
    .await;
    app.scope(async || {
        laravel::db::default_connection()?.query("CREATE TABLE newsletter_campaigns (id INTEGER PRIMARY KEY, mailcoach_uuid TEXT, name TEXT, slug TEXT, edition_number INTEGER, web_view_html TEXT, sent_at TEXT, created_at TEXT, updated_at TEXT)").statement().await?;
        create!(app::models::NewsletterCampaign {
            mailcoach_uuid: "email-policy", name: "Email policy", slug: "email-policy", edition_number: 84_i64,
            web_view_html: "<link rel=stylesheet href='https://fonts.googleapis.com/css?family=Open+Sans:400'><p style='font-family:Open Sans'>Hi there,</p><img src='https://freek.dev/images/murzicoon.png'><script>window.parent.compromised=true</script>",
            sent_at: "2026-11-28T09:35:00".parse::<laravel::time::civil::DateTime>()?,
        }).await?;
        Ok::<_, laravel::Error>(())
    }).await.unwrap();
    for path in [
        "/newsletter",
        "/newsletter/archive/email-policy",
        "/",
        "/search",
    ] {
        let response = app.get(path).await;
        response.assert_ok();
        let policy = response.headers()["content-security-policy"]
            .to_str()
            .unwrap();
        let email = path.starts_with("/newsletter");
        assert_eq!(policy.contains("https://fonts.googleapis.com"), email);
        assert_eq!(policy.contains("https://fonts.gstatic.com"), email);
        assert_eq!(
            policy.contains("img-src 'self' data: https://assets.example.test https://freek.dev;"),
            email
        );
        for directive in [
            "script-src 'self';",
            "connect-src 'none';",
            "form-action 'none';",
            "frame-src 'self';",
            "object-src 'none';",
            "frame-ancestors 'none'",
        ] {
            assert!(policy.contains(directive), "{path}: {directive}");
        }
        if email {
            response
                .assert_see_html(" inert")
                .assert_see_html("sandbox=\"allow-same-origin\"")
                .assert_dont_see_html("allow-scripts")
                .assert_dont_see_html("<script>window.parent.compromised");
        }
    }
}

#[tokio::test]
async fn legacy_assets_redirect_images_but_serve_fonts_same_origin() {
    let bucket = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("GET"))
        .and(wiremock::matchers::path("/fonts/884760/example.css"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_raw(
            "@font-face{font-family:Whitney;src:url(data:font/woff2;base64,fixture)}",
            "text/css",
        ))
        .expect(1)
        .mount(&bucket)
        .await;
    let app = app::testing::configure()
        .unwrap()
        .with_env("OBJECT_STORAGE_URL", bucket.uri())
        .create();
    for segment in ["avatars", "uploads", "admin-uploads", "storage"] {
        app.get(format!("/{segment}/portrait%20photo.jpg?version=1"))
            .await
            .assert_status(301)
            .assert_header(
                "location",
                &format!("{}/{segment}/portrait%20photo.jpg?version=1", bucket.uri()),
            );
    }
    app.get("/fonts/884760/example.css")
        .await
        .assert_ok()
        .assert_header("content-type", "text/css")
        .assert_header("cache-control", "public, max-age=2592000")
        .assert_see("font-family:Whitney");
    app.get("/fonts/missing.css").await.assert_status(404);
    app.get("/fonts/%252e%252e/private")
        .await
        .assert_status(404);
    app.post("/fonts/884760/example.css")
        .await
        .assert_status(405);
}

#[tokio::test]
async fn testimonials_submit_pending_and_send_signed_moderation_mail_synchronously() {
    use app::models::NewsletterTestimonial;
    let app = app().await;
    let mail = app.scope(async || laravel::mail::fake()).await;
    app.get("/newsletter/recommend")
        .await
        .assert_ok()
        .assert_see("Recommend this newsletter")
        .assert_see_html("enctype=\"multipart/form-data\"")
        .assert_see_html("name=\"_token\"")
        .assert_header("cache-control", "private, no-store")
        .assert_dont_see("Recommendations are not available");
    app.post("/newsletter/recommend")
        .form(serde_json::json!({
            "text": "Practical <script>alert(1)</script> tips!", "author_name": "John Doe",
            "author_title": "Developer", "author_url": "https://example.com",
            "is_active": "1", "sort_order": "99",
        }))
        .await
        .assert_redirect_to("/newsletter/recommend/thanks");
    let testimonial = app
        .scope(async || NewsletterTestimonial::query().first().await)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        testimonial.text,
        "Practical <script>alert(1)</script> tips!"
    );
    assert_eq!(testimonial.author_name, "John Doe");
    assert_eq!(testimonial.author_title.as_deref(), Some("Developer"));
    assert_eq!(
        testimonial.author_url.as_deref(),
        Some("https://example.com")
    );
    assert!(!testimonial.is_active);
    assert_eq!(testimonial.sort_order, 0);
    assert!(testimonial.avatar_url.is_none());
    mail.assert_sent_times::<laravel::mail::Message>(1);
    assert!(mail.queued::<laravel::mail::Message>().is_empty());
    let messages = mail.sent::<laravel::mail::Message>();
    assert!(messages[0].has_to("freek@spatie.be"));
    assert!(!messages[0].html().unwrap().contains("<script>"));
    let approve = moderation_url(messages[0].html().unwrap(), "approve");
    let reject = moderation_url(messages[0].html().unwrap(), "reject");
    app.get("/1-article-1")
        .await
        .assert_ok()
        .assert_dont_see("John Doe");
    app.get(&approve)
        .await
        .assert_ok()
        .assert_see("Testimonial approved");
    let active = app
        .scope(async || NewsletterTestimonial::query().find(testimonial.id).await)
        .await
        .unwrap()
        .unwrap();
    assert!(active.is_active);
    app.get("/1-article-1")
        .await
        .assert_ok()
        .assert_see("John Doe");
    app.get(&reject)
        .await
        .assert_ok()
        .assert_see("Testimonial rejected");
    assert_eq!(
        app.scope(async || NewsletterTestimonial::query().count().await)
            .await
            .unwrap(),
        0
    );
    app.get(&reject).await.assert_not_found();
}

#[tokio::test]
async fn testimonials_validate_required_fields_lengths_and_safe_urls() {
    use app::models::NewsletterTestimonial;
    let app = app().await;
    let mail = app.scope(async || laravel::mail::fake()).await;
    for input in [
        serde_json::json!({}),
        serde_json::json!({"text":" ","author_name":" "}),
        serde_json::json!({"text":"x".repeat(501),"author_name":"Reader"}),
        serde_json::json!({"text":"Useful","author_name":"x".repeat(256)}),
        serde_json::json!({"text":"Useful","author_name":"Reader","author_title":"x".repeat(256)}),
        serde_json::json!({"text":"Useful","author_name":"Reader","author_url":"not-a-url"}),
        serde_json::json!({"text":"Useful","author_name":"Reader","author_url":"javascript:alert(1)"}),
    ] {
        app.post("/newsletter/recommend")
            .json(input)
            .await
            .assert_status(422);
    }
    assert_eq!(
        app.scope(async || NewsletterTestimonial::query().count().await)
            .await
            .unwrap(),
        0
    );
    mail.assert_nothing_sent();
    app.post("/newsletter/recommend")
        .form(serde_json::json!({
            "text":"x".repeat(500),"author_name":"n".repeat(255),"author_title":"t".repeat(255),
            "author_url":"",
        }))
        .await
        .assert_redirect_to("/newsletter/recommend/thanks");
    let invalid = app
        .post("/newsletter/recommend")
        .header("referer", "http://localhost/newsletter/recommend")
        .form(serde_json::json!({"text":"Keep my recommendation","author_name":""}))
        .await;
    invalid.assert_redirect_to("http://localhost/newsletter/recommend");
    app.get("/newsletter/recommend")
        .with_cookies_from(&invalid)
        .await
        .assert_ok()
        .assert_see("Keep my recommendation")
        .assert_see_html("aria-invalid=\"true\"");
}

#[tokio::test]
async fn testimonials_avatar_is_decoded_resized_stored_and_deleted_on_rejection() {
    use app::models::NewsletterTestimonial;
    use laravel::http::client::Attachment;
    let app = app().await;
    let mail = app.scope(async || laravel::mail::fake()).await;
    let disk = app
        .scope(async || laravel::storage::fake("avatars"))
        .await
        .unwrap();
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(1600, 800, image::Rgb([30, 80, 140]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    app.post("/newsletter/recommend")
        .form(serde_json::json!({"text":"Useful!","author_name":"Jane"}))
        .attach(
            "avatar",
            Attachment::from_data(bytes.into_inner(), "../../portrait.png"),
        )
        .await
        .assert_redirect_to("/newsletter/recommend/thanks");
    let testimonial = app
        .scope(async || NewsletterTestimonial::query().first().await)
        .await
        .unwrap()
        .unwrap();
    let path = format!("rust-testimonials/{}.jpg", testimonial.id);
    assert_eq!(
        testimonial.avatar_url,
        Some(format!("http://localhost/avatars/{path}"))
    );
    let converted = app
        .scope(async || laravel::storage::disk("avatars")?.get(&path).await)
        .await
        .unwrap();
    assert_eq!(
        image::guess_format(&converted).unwrap(),
        image::ImageFormat::Jpeg
    );
    let converted = image::load_from_memory(&converted).unwrap();
    assert_eq!((converted.width(), converted.height()), (1024, 512));
    app.get(testimonial.avatar_url.unwrap())
        .await
        .assert_ok()
        .assert_header("content-type", "image/jpeg");
    let messages = mail.sent::<laravel::mail::Message>();
    app.get(moderation_url(messages[0].html().unwrap(), "reject"))
        .await
        .assert_ok();
    app.scope(async || disk.assert_missing(&path).await).await;
}

#[tokio::test]
async fn testimonials_reject_non_images_corrupt_images_and_oversized_uploads() {
    use app::models::NewsletterTestimonial;
    use laravel::http::client::Attachment;
    let app = app().await;
    let mail = app.scope(async || laravel::mail::fake()).await;
    for (name, bytes) in [
        ("document.pdf", b"%PDF-1.4 not an image".to_vec()),
        ("script.png", b"<?php echo 'unsafe';".to_vec()),
        ("broken.png", b"\x89PNG\r\n\x1a\ntruncated".to_vec()),
        (
            "huge.jpg",
            [b"\xff\xd8\xff\xe0".as_slice(), &vec![0; 1024 * 1024]].concat(),
        ),
    ] {
        let response = app
            .post("/newsletter/recommend")
            .header("accept", "application/json")
            .form(serde_json::json!({"text":"Useful!","author_name":"Jane"}))
            .attach(
                "avatar",
                Attachment::from_data(bytes, name).mime("image/png"),
            )
            .await;
        response.assert_status(422);
        assert!(response.json()["errors"]["avatar"][0].is_string());
    }
    assert_eq!(
        app.scope(async || NewsletterTestimonial::query().count().await)
            .await
            .unwrap(),
        0
    );
    mail.assert_nothing_sent();
}

#[tokio::test]
async fn testimonials_enforce_fifteen_successful_submissions_per_ip_fixed_hour() {
    use app::models::NewsletterTestimonial;
    let app = app().await;
    let mail = app.scope(async || laravel::mail::fake()).await;
    for _ in 0..14 {
        app.post("/newsletter/recommend")
            .form(serde_json::json!({"text":"Useful","author_name":"Reader"}))
            .await
            .assert_redirect_to("/newsletter/recommend/thanks");
    }
    let input = serde_json::json!({"text":"Last slot","author_name":"Reader"});
    let (first, second) = tokio::join!(
        app.post("/newsletter/recommend")
            .header("accept", "application/json")
            .form(&input),
        app.post("/newsletter/recommend")
            .header("accept", "application/json")
            .form(&input),
    );
    let mut statuses = [first.status().as_u16(), second.status().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [302, 422]);
    app.travel(std::time::Duration::from_secs(3599));
    app.post("/newsletter/recommend")
        .json(serde_json::json!({"text":"Still blocked","author_name":"Reader"}))
        .await
        .assert_status(422)
        .assert_see("You have submitted too many recommendations");
    assert_eq!(
        app.scope(async || NewsletterTestimonial::query().count().await)
            .await
            .unwrap(),
        15
    );
    mail.assert_sent_times::<laravel::mail::Message>(15);
    app.post("/newsletter/recommend")
        .with_ip(std::net::IpAddr::from([203, 0, 113, 9]))
        .form(serde_json::json!({"text":"Different reader","author_name":"Reader"}))
        .await
        .assert_redirect_to("/newsletter/recommend/thanks");
    app.travel(std::time::Duration::from_secs(2));
    app.post("/newsletter/recommend")
        .form(serde_json::json!({"text":"Allowed again","author_name":"Reader"}))
        .await
        .assert_redirect_to("/newsletter/recommend/thanks");
    mail.assert_sent_times::<laravel::mail::Message>(17);
}

#[tokio::test]
async fn testimonials_moderation_requires_untampered_unexpired_signed_urls() {
    use app::models::NewsletterTestimonial;
    let app = app().await;
    let mail = app.scope(async || laravel::mail::fake()).await;
    app.post("/newsletter/recommend")
        .form(serde_json::json!({"text":"Pending","author_name":"Reader"}))
        .await
        .assert_redirect();
    let messages = mail.sent::<laravel::mail::Message>();
    let mut signed_urls = Vec::new();
    for action in ["approve", "reject"] {
        let url = moderation_url(messages[0].html().unwrap(), action);
        app.get(format!("/testimonials/1/{action}"))
            .await
            .assert_status(403);
        app.get(format!("{url}&unexpected=1"))
            .await
            .assert_status(403);
        app.get(url.replace("/testimonials/1/", "/testimonials/2/"))
            .await
            .assert_status(403);
        app.get(url.replace("http://localhost/", "http://attacker.test/"))
            .await
            .assert_status(403);
        signed_urls.push(url);
    }
    app.travel(std::time::Duration::from_secs(32 * 24 * 3600));
    for url in signed_urls {
        app.get(url).await.assert_status(403);
    }
    let testimonial = app
        .scope(async || NewsletterTestimonial::query().first().await)
        .await
        .unwrap()
        .unwrap();
    assert!(!testimonial.is_active);
}

#[tokio::test]
async fn testimonials_use_the_attached_assets_bucket_instead_of_local_avatars() {
    use app::models::NewsletterTestimonial;
    use laravel::config::filesystems::LaravelCloudDisk;
    use laravel::http::client::Attachment;
    let app = configured_app(|config| {
        config.filesystems.add_disk(
            "object-storage",
            LaravelCloudDisk::new(
                "assets",
                "https://objects.example.test",
                "fixture-key",
                "fixture-secret",
            )
            .public_url("https://assets.example.test"),
        );
    })
    .await;
    let mail = app.scope(async || laravel::mail::fake()).await;
    let disk = app
        .scope(async || laravel::storage::fake("object-storage"))
        .await
        .unwrap();
    app.post("/newsletter/recommend")
        .form(serde_json::json!({"text":"Useful!","author_name":"Cloud reader"}))
        .attach("avatar", Attachment::from_path("public/images/avatar.webp"))
        .await
        .assert_redirect_to("/newsletter/recommend/thanks");
    let testimonial = app
        .scope(async || NewsletterTestimonial::query().first().await)
        .await
        .unwrap()
        .unwrap();
    let path = format!("avatars/rust-testimonials/{}.jpg", testimonial.id);
    app.scope(async || disk.assert_exists(&path).await).await;
    assert!(testimonial.avatar_url.unwrap().ends_with(&path));
    let messages = mail.sent::<laravel::mail::Message>();
    app.get(moderation_url(messages[0].html().unwrap(), "reject"))
        .await
        .assert_ok();
    app.scope(async || disk.assert_missing(&path).await).await;
}

#[tokio::test]
async fn testimonials_roll_back_and_remove_the_avatar_when_mail_fails() {
    use app::models::NewsletterTestimonial;
    use laravel::http::client::Attachment;
    let app = configured_app(|config| {
        config.mail.default = "resend".into();
        config
            .mail
            .add_mailer("resend", laravel::config::mail::Resend::new(""));
    })
    .await;
    let disk = app
        .scope(async || laravel::storage::fake("avatars"))
        .await
        .unwrap();
    app.post("/newsletter/recommend")
        .form(serde_json::json!({"text":"Useful!","author_name":"Reader"}))
        .attach("avatar", Attachment::from_path("public/images/avatar.webp"))
        .await
        .assert_status(500);
    app.scope(async || {
        assert_eq!(NewsletterTestimonial::query().count().await?, 0);
        disk.assert_missing("rust-testimonials/1.jpg").await;
        assert_eq!(
            laravel::cache::get::<i64>("testimonial-submission:127.0.0.1").await?,
            None
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}
