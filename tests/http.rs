use freek_dev::models::Post;
use laravel::config::database::ConnectionConfig;
use laravel::model::create;
use laravel::testing::prelude::*;
use sha2::{Digest, Sha256};
use spatie_tags::{HasTags, Tags};

async fn app() -> Application {
    let app = freek_dev::application()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_config(|config, _| {
            config.app.url = "http://localhost".into();
            config.app.key = Some("base64:eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHg=".into());
            config.session.driver = laravel::config::session::Driver::Memory;
            let mut connection = ConnectionConfig::new("sqlite::memory:");
            connection.max_connections = 1;
            config.database.default = "test".into();
            config.database.add_connection("test", connection);
        })
        .create();
    app.scope(async || {
        laravel::db::default_connection()?
            .schema()
            .create("posts", |table| {
                table.id();
                table.string("title");
                table.string("slug");
                table.text("text").nullable();
                table.text("html").nullable();
                table.timestamp("publish_date").nullable();
                table.boolean("published");
                table.boolean("archived");
                table.boolean("original_content");
                table.string("external_url").nullable();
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
        create!(freek_dev::models::User {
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
                "2026-01-01T10:00:00Z",
            ),
            (
                2,
                "A curated link",
                true,
                false,
                false,
                "2026-02-01T10:00:00Z",
            ),
            (
                3,
                "Private draft",
                false,
                false,
                true,
                "2026-03-01T10:00:00Z",
            ),
            (
                4,
                "Archived article",
                true,
                true,
                true,
                "2026-04-01T10:00:00Z",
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
                publish_date: date.parse::<laravel::time::Timestamp>()?,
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
async fn topics_count_only_visible_posts_and_use_the_php_morph_alias() {
    let app = app().await;
    app.get("/topics")
        .await
        .assert_ok()
        .assert_see("php")
        .assert_see("1 posts");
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
async fn imported_php_bcrypt_login_persists_a_session_and_records_monitoring() {
    let app = app().await;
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
        .assert_authenticated();
    app.get("/email/verify")
        .with_cookies_from(&response)
        .await
        .assert_ok()
        .assert_authenticated();
    let count = app
        .scope(async || {
            Ok::<_, laravel::Error>(
                spatie_suspicious_login::attempts_for::<freek_dev::models::User>(&1)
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
}

#[tokio::test]
async fn public_html_cache_requires_namespace_invalidation_and_emits_no_session_cookie() {
    let app = app().await;
    let response = app.get("/").await;
    response.assert_ok();
    assert!(!response.headers().contains_key("set-cookie"));
    app.scope(async || {
        Post::query()
            .filter(Post::id.eq(1))
            .update()
            .title("Changed title")
            .await
    })
    .await
    .unwrap();
    app.get("/")
        .await
        .assert_see("Older original")
        .assert_dont_see("Changed title");
    app.scope(async || {
        spatie_responsecache::ResponseCache::new("memory", "blog")
            .clear()
            .await
    })
    .await
    .unwrap();
    app.get("/")
        .await
        .assert_see("Changed title")
        .assert_dont_see("Older original");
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
        .scope(async || freek_dev::models::User::query().find(1).await)
        .await
        .unwrap()
        .unwrap();
    assert!(verified.email_verified_at.is_some());
}

#[tokio::test]
async fn community_submission_requires_verification_and_signed_moderation_is_idempotent() {
    use freek_dev::models::{Link, User};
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
    let queued = mail.queued::<laravel::mail::Message>();
    assert_eq!(queued.len(), 1);
    assert!(queued[0].has_to("freek@spatie.be"));
    let html = queued[0].html().unwrap();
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
    assert_eq!(mail.queued::<laravel::mail::Message>().len(), 2);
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
        spatie_site_search::SiteSearch::new(connection, "freek")?.migrate().await?;
        let term = hex::encode(Sha256::digest("needle"));
        for (id, path, score) in [
            ("missing", "/999-missing", 12),
            ("archived", "/4-article-4", 11),
            ("draft", "/3-article-3", 10),
            ("first", "/1-article-1", 9),
            ("duplicate", "/1-old-slug", 8),
            ("second", "/2-article-2", 2),
        ] {
            let url = format!("http://localhost{path}");
            laravel::db::query!("INSERT INTO site_search_pages (id,index_name,url,title,content) VALUES ({id},'freek',{url},'Needle','Needle')").insert().await?;
            laravel::db::query!("INSERT INTO site_search_terms (term,page_id,score) VALUES ({term},{id},{score})").insert().await?;
        }
        Ok::<_,laravel::Error>(())
    }).await.unwrap();
    let response = app.get("/search?query=needle").await;
    response
        .assert_ok()
        .assert_see("Older original")
        .assert_see("A curated link")
        .assert_dont_see("Private draft")
        .assert_dont_see("Archived article");
    let html = response.text();
    assert_eq!(html.matches("Older original").count(), 1);
    assert!(html.find("Older original").unwrap() < html.find("A curated link").unwrap());
}
