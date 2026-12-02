#![cfg(feature = "fixtures")]

use app::{config::services::TaggingConfig, models::Post};
use laravel::{
    config::{Env, database::ConnectionConfig},
    db::{self, values},
    http::client,
    storage,
    testing::prelude::*,
};
use serde_json::json;
use spatie_tags::{HasTags, Tags};

async fn application() -> Application {
    let app = app::testing::configure()
        .unwrap()
        .replace_env(Env::default())
        .with_env("OBJECT_STORAGE_URL", "https://bucket.test")
        .with_env("OBJECT_STORAGE_BUCKET", "fixture-assets")
        .with_env("BACKUP_STORAGE_BUCKET", "fixture-backups")
        .with_config(|config, _| {
            config.app.url = "https://freek.dev".into();
            let mut connection = ConnectionConfig::new("sqlite::memory:");
            connection.max_connections = 1;
            config.database.default = "test".into();
            config.database.add_connection("test", connection);
            config.set(TaggingConfig {
                enabled: false,
                anthropic_key: "test-key".into(),
            });
            config.set(app::config::services::EdgeCacheConfig::default());
        })
        .create();
    app.scope(app::preview::fixtures::schema).await.unwrap();
    app
}

async fn post(id: i64, text: &str) -> Post {
    db::table("posts")
        .insert(values! {
            id: id, title: format!("Article {id}"), slug: format!("article-{id}"),
            text: text, html: app::services::content::editorial(text).unwrap(),
            published: true, archived: false, original_content: false,
            publish_date: "2022-06-15 12:00:00", updated_at: "2020-01-01 00:00:00",
            preview_secret: "fixture"
        })
        .await
        .unwrap();
    Post::find_or_fail(id).await.unwrap()
}

async fn tags(id: i64) -> Vec<String> {
    let mut tags: Vec<_> = app::http::handlers::topics::for_posts(&[id])
        .await
        .unwrap()
        .remove(&id)
        .unwrap_or_default()
        .into_iter()
        .map(|tag| tag.name)
        .collect();
    tags.sort();
    tags
}

#[tokio::test]
async fn reviews_existing_tags_with_dry_run_post_filter_unchanged_and_publication_scope() {
    let app = application().await;
    app.scope(async || {
        for id in 1..=4 {
            post(id, "PHP body").await.taggable().sync_names(&Tags::new("en").unwrap(), &["php"], None).await.unwrap();
        }
        db::table("posts").filter(db::col("id").eq(3_i64)).update(values! {published: false}).await.unwrap();
        db::table("posts").filter(db::col("id").eq(4_i64)).update(values! {archived: true}).await.unwrap();
        let http = client::fake().prevent_stray_requests().with("api.anthropic.com/*", json!({"content":[{"type":"tool_use","name":"post_tags","input":{"tags":["php","laravel"]}}]}));
        app.command("app:review-post-tags --dry-run --post=1").await.assert_successful().assert_error_output_contains("1 post(s) would be updated");
        assert_eq!(tags(1).await, ["php"]);
        app.command("app:review-post-tags --post=1").await.assert_successful();
        assert_eq!(tags(1).await, ["laravel", "php"]);
        assert_eq!(tags(2).await, ["php"]);
        app.command("app:review-post-tags --post=1").await.assert_successful().assert_error_output_contains("0 post(s) updated");
        app.command("app:review-post-tags").await.assert_successful();
        assert_eq!(tags(2).await, ["laravel", "php"]);
        assert_eq!(tags(3).await, ["php"]);
        assert_eq!(tags(4).await, ["php"]);
        http.assert_sent_count(5);
    }).await;
}

#[tokio::test]
async fn tag_review_retries_only_429_and_continues_after_a_failed_post() {
    let app = application().await;
    app.scope(async || {
        for id in 1..=5 { post(id, "Body").await; }
        let http = client::fake().prevent_stray_requests().with("api.anthropic.com/*", client::sequence()
            .push(client::response().status(429).header("retry-after", "0"))
            .push(json!({"content":[{"type":"tool_use","name":"post_tags","input":{"tags":["laravel"]}}]}))
            .push(500)
            .push(json!({"content":[{"type":"tool_use","name":"post_tags","input":{"tags":["testing"]}}]}))
            .push(client::response().status(429).header("retry-after", "0"))
            .push(client::response().status(429).header("retry-after", "0"))
            .push(client::response().status(429).header("retry-after", "0"))
            .push(json!({"content":[{"type":"tool_use","name":"post_tags","input":{"tags":["rust"]}}]})));
        app.command("app:review-post-tags").await.assert_successful().assert_error_output_contains("skipped");
        assert_eq!(tags(1).await, ["laravel"]);
        assert!(tags(2).await.is_empty());
        assert_eq!(tags(3).await, ["testing"]);
        assert!(tags(4).await.is_empty());
        assert_eq!(tags(5).await, ["rust"]);
        http.assert_sent_count(8);
    }).await;
}

#[tokio::test]
async fn backs_up_new_and_changed_assets_skips_equal_sizes_and_never_deletes() {
    let app = application().await;
    app.scope(async || {
        let assets = storage::fake("object-storage").unwrap();
        let backups = storage::fake("backups").unwrap();
        let source = storage::disk("object-storage").unwrap();
        let target = storage::disk("backups").unwrap();
        source.put("uploads/2024/new.png", "image").await.unwrap();
        source.put("avatars/1/avatar.jpg", "avatar").await.unwrap();
        source
            .put("uploads/changed.png", "new contents")
            .await
            .unwrap();
        target
            .put("assets/uploads/changed.png", "old")
            .await
            .unwrap();
        source.put("uploads/unchanged.png", "same").await.unwrap();
        target
            .put("assets/uploads/unchanged.png", "keep")
            .await
            .unwrap();
        target
            .put("assets/uploads/deleted.png", "deleted")
            .await
            .unwrap();
        app.command("app:backup-assets")
            .await
            .assert_successful()
            .assert_error_output_contains("Copied 3 files, 0 failed.");
        assert_eq!(
            target.get("assets/uploads/2024/new.png").await.unwrap(),
            "image"
        );
        assert_eq!(
            target.get("assets/avatars/1/avatar.jpg").await.unwrap(),
            "avatar"
        );
        assert_eq!(
            target.get("assets/uploads/changed.png").await.unwrap(),
            "new contents"
        );
        assert_eq!(
            target.get("assets/uploads/unchanged.png").await.unwrap(),
            "keep"
        );
        backups.assert_exists("assets/uploads/deleted.png").await;
        assets.assert_exists("uploads/changed.png").await;
        app.command("app:backup-assets")
            .await
            .assert_successful()
            .assert_error_output_contains("Copying 0 files...");
    })
    .await;
}

#[tokio::test]
async fn asset_rewrite_matches_php_urls_and_preserves_other_domains_fonts_and_missing_files() {
    let app = application().await;
    app.scope(async || {
        let _assets = storage::fake("object-storage").unwrap();
        for file in ["uploads/2015/01/equality.png", "uploads/2016/02/my image.png", "admin-uploads/screenshot.png", "avatars/12/avatar.jpg", "storage/og-images/abc.jpeg", "fonts/884760/font.woff2"] {
            storage::disk("object-storage").unwrap().put(file, "file").await.unwrap();
        }
        let before = concat!(
            "![](https://freek.dev/uploads/2015/01/equality.png)\n",
            "![](http://www.freek.dev/admin-uploads/screenshot.png)\n",
            "![](/avatars/12/avatar.jpg)\n",
            "<img src=\"//freek.dev/storage/og-images/abc.jpeg\">\n",
            "<img src=\"/uploads/2016/02/my%20image.png?size=2#image\">\n",
            "See https://freek.dev/uploads/2015/01/equality.png.\n",
            "Route::get('/uploads/{path}', ...);\n",
            "![](https://freek.dev/uploads/missing.png)\n",
            "https://example.com/uploads/2015/01/equality.png example.com/uploads/2015/01/equality.png\n",
            "<link href=\"https://freek.dev/fonts/884760/font.woff2\">"
        );
        let expected = concat!(
            "![](https://bucket.test/uploads/2015/01/equality.png)\n",
            "![](https://bucket.test/admin-uploads/screenshot.png)\n",
            "![](https://bucket.test/avatars/12/avatar.jpg)\n",
            "<img src=\"https://bucket.test/storage/og-images/abc.jpeg\">\n",
            "<img src=\"https://bucket.test/uploads/2016/02/my%20image.png?size=2#image\">\n",
            "See https://bucket.test/uploads/2015/01/equality.png.\n",
            "Route::get('/uploads/{path}', ...);\n",
            "![](https://freek.dev/uploads/missing.png)\n",
            "https://example.com/uploads/2015/01/equality.png example.com/uploads/2015/01/equality.png\n",
            "<link href=\"https://freek.dev/fonts/884760/font.woff2\">"
        );
        post(1, before).await;
        db::table("posts").filter(db::col("id").eq(1_i64)).update(values! {html: before}).await.unwrap();
        app.command("app:rewrite-asset-urls --dry-run").await.assert_successful().assert_error_output_contains("Rewriting `posts` #1");
        assert_eq!(Post::find_or_fail(1).await.unwrap().text.as_deref(), Some(before));
        app.command("app:rewrite-asset-urls").await.assert_successful();
        let saved = Post::find_or_fail(1).await.unwrap();
        assert_eq!(saved.text.as_deref(), Some(expected));
        assert_eq!(saved.html.as_deref(), Some(expected));
        let updated: String = db::table("posts").filter(db::col("id").eq(1_i64)).select(["updated_at"]).first().await.unwrap().unwrap();
        assert_eq!(updated, "2020-01-01 00:00:00");
        app.command("app:rewrite-asset-urls").await.assert_successful().assert_error_output_missing("Rewriting");
    }).await;
}

#[tokio::test]
async fn asset_backup_reports_partial_failure_and_still_copies_other_files() {
    let app = application().await;
    app.scope(async || {
        let _assets = storage::fake("object-storage").unwrap();
        let backups = storage::fake("backups").unwrap();
        let source = storage::disk("object-storage").unwrap();
        let target = storage::disk("backups").unwrap();
        source
            .put("uploads/blocked/image.png", "blocked")
            .await
            .unwrap();
        source.put("uploads/good.png", "good").await.unwrap();
        target
            .put("assets/uploads/blocked", "not a directory")
            .await
            .unwrap();
        app.command("app:backup-assets")
            .await
            .assert_failed()
            .assert_error_output_contains("Copied 1 files, 1 failed.");
        backups.assert_exists("assets/uploads/good.png").await;
        assert_eq!(
            target.get("assets/uploads/blocked").await.unwrap(),
            "not a directory"
        );
    })
    .await;
}

#[tokio::test]
async fn asset_rewrite_can_limit_to_a_post_and_rewrites_all_other_content_without_it() {
    let app = application().await;
    app.scope(async || {
        let _assets = storage::fake("object-storage").unwrap();
        storage::disk("object-storage").unwrap().put("uploads/image.png", "file").await.unwrap();
        for id in [1, 2] { post(id, "/uploads/image.png").await; }
        for table in ["ads", "videos"] {
            let mut values = values! {id: 1_i64, text: "/uploads/image.png", html: "<img src=\"/uploads/image.png\">"};
            if table == "ads" {
                values = values.set("starts_at", "2026-01-01").set("ends_at", "2026-12-31");
            } else {
                values = values.set("title", "Title").set("embed", "embed");
            }
            db::table(table).insert(values).await.unwrap();
        }
        db::table("newsletter_testimonials").insert(values! {id: 1_i64, author_name: "Freek", text: "Testimonial", avatar_url: "https://freek.dev/uploads/image.png"}).await.unwrap();
        app.command("app:rewrite-asset-urls --post=1").await.assert_successful();
        assert_eq!(Post::find_or_fail(1).await.unwrap().text.as_deref(), Some("https://bucket.test/uploads/image.png"));
        assert_eq!(Post::find_or_fail(2).await.unwrap().text.as_deref(), Some("/uploads/image.png"));
        let ad: String = db::table("ads").select(["text"]).first().await.unwrap().unwrap();
        assert_eq!(ad, "/uploads/image.png");
        app.command("app:rewrite-asset-urls").await.assert_successful();
        for table in ["ads", "videos"] {
            let (text, html): (String, String) = db::table(table).select(["text", "html"]).first().await.unwrap().unwrap();
            assert_eq!(text, "https://bucket.test/uploads/image.png");
            assert_eq!(html, "<img src=\"https://bucket.test/uploads/image.png\">");
        }
        let avatar: String = db::table("newsletter_testimonials").select(["avatar_url"]).first().await.unwrap().unwrap();
        assert_eq!(avatar, "https://bucket.test/uploads/image.png");
    }).await;
}

#[tokio::test]
async fn asset_rewrite_requires_a_bucket_url() {
    let app = app::testing::configure()
        .unwrap()
        .replace_env(Env::default())
        .create();
    app.command("app:rewrite-asset-urls")
        .await
        .assert_failed()
        .assert_error_output_contains("There is no object storage url configured");
}

#[tokio::test]
async fn tweet_permalink_backfill_preserves_existing_urls_and_non_tweets() {
    let app = application().await;
    app.scope(async || {
        let embed = "<blockquote class=\"twitter-tweet\"><a href=\"https://twitter.com/sebdedeyne/status/1130875746577264642?ref_src=twsrc%5Etfw\">Tweet</a></blockquote>";
        for id in 1..=5 { post(id, embed).await; }
        for id in [1, 2, 3] { Post::find_or_fail(id).await.unwrap().taggable().sync_names(&Tags::new("en").unwrap(), &["tweet"], None).await.unwrap(); }
        db::table("posts").filter(db::col("id").eq(2_i64)).update(values! {external_url: "https://already-exists.com"}).await.unwrap();
        db::table("posts").filter(db::col("id").eq(3_i64)).update(values! {text: "malformed tweet"}).await.unwrap();
        db::table("posts").filter(db::col("id").eq(5_i64)).update(values! {shared_tweet_url: "https://twitter.com/example/status/1"}).await.unwrap();
        app.command("blog:update-external-urls-with-tweet-permalinks").await.assert_successful();
        for id in [1, 5] { assert_eq!(Post::find_or_fail(id).await.unwrap().external_url.as_deref(), Some("https://twitter.com/sebdedeyne/status/1130875746577264642?ref_src=twsrc%5Etfw")); }
        assert_eq!(Post::find_or_fail(2).await.unwrap().external_url.as_deref(), Some("https://already-exists.com"));
        for id in [3, 4] { assert!(Post::find_or_fail(id).await.unwrap().external_url.is_none()); }
    }).await;
}

#[tokio::test]
async fn seo_repair_is_repeat_safe_preserves_content_and_removes_only_archived_search_entries() {
    let app = application().await;
    app.scope(async || {
        let external = [
            (2981, "https://ma.ttias.be/catching-sql-performance-issues-in-phpunit-and-pest-as-part-of-your-test-infrastructure/"),
            (1229, "https://ma.ttias.be/from-laravel-echo-server-to-laravel-websockets-to-reverb/"),
            (1196, "https://ma.ttias.be/how-to-size-scale-your-laravel-queues/"),
            (1233, "https://ma.ttias.be/our-gitlab-ci-pipeline-for-laravel-applications-oh-dear-blog/"),
            (1850, "https://ma.ttias.be/how-we-added-a-favicons-to-our-site-list/"),
            (2643, "https://ma.ttias.be/making-sure-laravels-debug-mode-is-always-disabled-in-production/"),
            (2874, "https://ma.ttias.be/typehinting-laravel-validation-rules-using-phpstans-type-aliases/"),
            (1895, "https://ma.ttias.be/making-our-laravel-test-suite-ready-for-parallel-testing/"),
            (2953, "https://ma.ttias.be/the-effects-of-the-cloudflare-outage-on-oh-dear/"),
            (2137, "https://ohdear.app/features/dns-monitoring"),
            (2419, "https://ohdear.app/features/lighthouse-seo-monitoring"),
        ];
        let archived = [2157_i64, 2231, 2242, 2319, 3043];
        db::default_connection().unwrap().schema().create("site_search_documents", |table| {
            table.id(); table.string("index_name"); table.string("url");
        }).await.unwrap();
        for id in external.iter().map(|(id, _)| *id).chain(archived).chain([9999]) {
            let original = post(id, &format!("Preserved excerpt {id}.")).await;
            db::table("posts").filter(db::col("id").eq(id)).update(values! {external_url: "https://example.com/dead"}).await.unwrap();
            let url = format!("https://freek.dev{}", original.path());
            db::table("site_search_documents").insert(values! {index_name: "blog", url: &url}).await.unwrap();
            let page_id = id.to_string();
            db::table("site_search_pages").insert(values! {id: &page_id, index_name: "freek", url: &url, title: "Article", content: "Body"}).await.unwrap();
            db::table("site_search_terms").insert(values! {page_id: &page_id, term: "body", score: 1_f64}).await.unwrap();
            db::table("site_search_metadata").insert(values! {id: &page_id, document: "{}"}).await.unwrap();
            db::table("site_search_fulltext").insert(values! {id: &page_id, index_name: "freek", title: "Article", content: "Body", h1: "Article", description: "Body", url: &url}).await.unwrap();
        }
        let dead = "https://ohdear.app/news-and-updates/a-fresh-new-look-for-oh-dear";
        post(2343, &format!("We launched the [first redesign of Oh Dear]({dead}). The rest stays.")).await;
        app.command("app:repair-oh-dear-seo --dry-run").await.assert_successful();
        assert!(!Post::find_or_fail(2157).await.unwrap().archived);
        assert_eq!(Post::find_or_fail(2981).await.unwrap().external_url.as_deref(), Some("https://example.com/dead"));
        for _ in 0..2 { app.command("app:repair-oh-dear-seo").await.assert_successful(); }
        for (id, url) in external {
            assert_eq!(Post::find_or_fail(id).await.unwrap().external_url.as_deref(), Some(url));
            let response = app.get(format!("/{id}-article-{id}")).await;
            response.assert_ok().assert_see(&format!("rel=\"canonical\" href=\"{url}\""));
        }
        for id in external.iter().map(|(id, _)| *id).chain(archived).chain([9999]) {
            let saved = Post::find_or_fail(id).await.unwrap();
            assert_eq!(saved.archived, archived.contains(&id));
            assert_eq!(saved.text.as_deref(), Some(format!("Preserved excerpt {id}.").as_str()));
            assert_eq!(saved.html.as_deref(), Some(format!("<p>Preserved excerpt {id}.</p>\n").as_str()));
            assert_eq!(saved.publish_date.unwrap().to_string(), "2022-06-15T12:00:00");
            assert!(saved.published);
            let updated: String = db::table("posts").filter(db::col("id").eq(id)).select(["updated_at"]).first().await.unwrap().unwrap();
            assert_eq!(updated, "2020-01-01 00:00:00");
        }
        assert_eq!(Post::find_or_fail(9999).await.unwrap().external_url.as_deref(), Some("https://example.com/dead"));
        let redesign = Post::find_or_fail(2343).await.unwrap();
        assert_eq!(redesign.text.as_deref(), Some("We launched the first redesign of Oh Dear. The rest stays."));
        assert_eq!(redesign.html.as_deref(), Some("<p>We launched the first redesign of Oh Dear. The rest stays.</p>\n"));
        assert_eq!(Post::query().count().await.unwrap(), 18);
        for table in ["site_search_documents", "site_search_pages", "site_search_terms", "site_search_metadata", "site_search_fulltext"] {
            assert_eq!(db::table(table).count().await.unwrap(), 12);
        }
    }).await;
}

#[tokio::test]
async fn pruning_uses_native_retention_and_preserves_recent_history_and_pending_pings() {
    let app = application().await;
    app.travel_to(
        "2026-12-02T12:00:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    )
    .freeze_time();
    app.scope(async || {
        let now = laravel::now().timestamp().as_second();
        for (id, age) in [("expired", 366_i64), ("boundary", 365), ("recent", 364)] {
            db::table("suspicious_login_attempts").insert(values! {id: id, user_type: "user", successful: true, blocked: false, observed_at: now - age * 86400, data: "{}"}).await.unwrap();
        }
        for (kind, age, pending) in [("expired", 31_i64, false), ("boundary", 30, false), ("recent", 29, false), ("pending", 40, true)] {
            db::table("rust_monitored_scheduled_task_log_items").insert(values! {task_name: "test", kind: kind, created_at: (now - age * 86400) * 1000, ping_pending: pending}).await.unwrap();
        }
        app.command("app:prune").await.assert_successful().assert_error_output_contains("Pruned 2 login attempts and 1 schedule logs");
        let attempts: Vec<String> = db::table("suspicious_login_attempts").select(["id"]).get().await.unwrap();
        assert_eq!(attempts, ["recent"]);
        let logs: Vec<String> = db::table("rust_monitored_scheduled_task_log_items").select(["kind"]).order_by(db::col("id").asc()).get().await.unwrap();
        assert_eq!(logs, ["boundary", "recent", "pending"]);
    }).await;
}

#[tokio::test]
async fn backup_commands_use_php_destinations_retention_and_no_notification_delivery() {
    let app = app::testing::configure()
        .unwrap()
        .replace_env(Env::default())
        .with_env("APP_NAME", "freek.dev")
        .with_env("BACKUP_DISKS", "local,backups")
        .with_env("BACKUP_STORAGE_BUCKET", "fixture-backups")
        .with_config(|config, _| {
            config
                .section_mut::<spatie_backup::Config>()
                .backup
                .source
                .files
                .include = vec!["Cargo.toml".into()];
        })
        .create();
    app.scope(async || {
        let local = storage::fake("local").unwrap();
        let backups = storage::fake("backups").unwrap();
        let config = laravel::config();
        let backup = config.section::<spatie_backup::Config>();
        assert_eq!(backup.backup.destination.disks, ["local", "backups"]);
        assert_eq!(backup.monitor_backups[0].disks, ["local", "backups"]);
        assert_eq!(backup.cleanup.default_strategy.keep_all_backups_for_days, 7);
        assert_eq!(
            backup.cleanup.default_strategy.keep_daily_backups_for_days,
            16
        );
        assert_eq!(
            backup
                .cleanup
                .default_strategy
                .keep_weekly_backups_for_weeks,
            8
        );
        assert_eq!(
            backup
                .cleanup
                .default_strategy
                .keep_monthly_backups_for_months,
            4
        );
        assert_eq!(
            backup
                .cleanup
                .default_strategy
                .keep_yearly_backups_for_years,
            2
        );
        assert!(
            backup
                .notifications
                .notifications
                .values()
                .all(Vec::is_empty)
        );
        app.command("backup:monitor").await.assert_failed();
        app.command("backup:run --only-files --filename=fixture.zip")
            .await
            .assert_successful();
        local.assert_exists("freek.dev/fixture.zip").await;
        backups.assert_exists("freek.dev/fixture.zip").await;
        let bytes = storage::disk("local")
            .unwrap()
            .get("freek.dev/fixture.zip")
            .await
            .unwrap();
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        app.command("backup:monitor").await.assert_successful();
        app.command("backup:clean").await.assert_successful();
        local.assert_exists("freek.dev/fixture.zip").await;
    })
    .await;
}
