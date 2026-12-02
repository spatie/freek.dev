#![cfg(feature = "fixtures")]

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use app::{models::Post, services::publication::post_saved};
use laravel::{
    config::database::ConnectionConfig,
    db::{self, col, values},
    http::client,
    model::create,
    storage,
    testing::prelude::*,
    time::ToSpan,
};

const CAPTURE: &str =
    "https://api.cloudflare.com/client/v4/accounts/fixture-account/browser-rendering/screenshot";
const JPEG: &[u8] = include_bytes!("../public/images/og-image.jpg");

fn application(url: &str, capture: bool, reconcile: bool, copy: bool) -> Application {
    let url = url.to_owned();
    let app = app::testing::configure()
        .unwrap()
        .with_env("BLOG_READONLY_COPY", if copy { "true" } else { "false" })
        .with_config(move |config, _| {
            let mut connection = ConnectionConfig::new(&url);
            connection.max_connections = 1;
            config.database.default = "test".into();
            config.database.add_connection("test", connection);
            config.queue.default = "database".into();
            config.app.url = "http://localhost".into();
            config.set(app::config::services::ImageConfig {
                enabled: capture,
                reconcile,
                cloudflare_account: "fixture-account".into(),
                cloudflare_token: "fixture-token".into(),
            });
            config.set(app::config::services::EdgeCacheConfig::default());
            config.section_mut::<spatie_og_image::Config>().image.scale = 1;
        })
        .create();
    app.travel_to(
        "2026-12-02T12:00:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    )
    .freeze_time();
    app
}

async fn seed(app: &Application) {
    app.scope(async || {
        app::preview::fixtures::schema().await?;
        db::default_connection()?.schema().drop("rust_jobs").await?;
        for id in 1_i64..=2 {
            create!(Post {
                id,
                title: format!("Card {id}"),
                slug: format!("card-{id}"),
                text: "Body",
                published: true,
                archived: false,
                original_content: true,
                preview_secret: "fixture-draft-access",
            })
            .await?;
        }
        post_saved(1).await
    })
    .await
    .unwrap();
}

async fn image_path(app: &Application) -> String {
    let response = app.get("/1-card-1").await;
    response.assert_ok();
    let html = response.text();
    let document = scraper::Html::parse_document(&html);
    let selector = scraper::Selector::parse("meta[property='og:image']").unwrap();
    let url = document
        .select(&selector)
        .next()
        .unwrap()
        .value()
        .attr("content")
        .unwrap();
    url::Url::parse(url).unwrap().path().to_owned()
}

#[tokio::test]
async fn saves_capture_without_a_worker_and_title_edits_keep_old_files() {
    let app = application("sqlite::memory:", true, true, false);
    seed(&app).await;
    let disk = app.scope(async || storage::fake("public").unwrap()).await;
    let http = app
        .scope(async || {
            client::fake()
                .prevent_stray_requests()
                .with(CAPTURE, client::response().body(JPEG.to_vec()))
        })
        .await;
    let old = image_path(&app).await;
    app.get(&old)
        .await
        .assert_status(302)
        .assert_header("cache-control", "no-store");
    http.assert_nothing_sent();
    app.tick("post-images:reconcile").await.unwrap();
    app.get(&old).await.assert_ok();
    app.scope(async || {
        db::table("posts")
            .filter(col("id").eq(1_i64))
            .update(values! { title: "Changed <title>" })
            .await?;
        post_saved(1).await
    })
    .await
    .unwrap();
    let new = image_path(&app).await;
    assert_ne!(old, new);
    app.travel(19.seconds());
    app.tick("post-images:reconcile").await.unwrap();
    http.assert_sent_count(1);
    app.travel(1.seconds());
    app.tick("post-images:reconcile").await.unwrap();
    http.assert_sent_count(2).assert_sent(|request| {
        request.json::<serde_json::Value>().unwrap()["html"]
            .as_str()
            .unwrap()
            .contains("Changed &lt;title&gt;")
    });
    for path in [&old, &new] {
        app.get(path)
            .await
            .assert_ok()
            .assert_header("content-type", "image/jpeg");
        app.scope(async || {
            disk.assert_contents(
                &format!("og-images/{}", path.rsplit('/').next().unwrap()),
                JPEG,
            )
            .await
        })
        .await;
    }
    app.scope(async || post_saved(1).await).await.unwrap();
    app.travel(20.seconds());
    app.tick("post-images:reconcile").await.unwrap();
    http.assert_sent_count(2); // An unchanged title reuses the existing file; post two was never saved.
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn edits_during_capture_survive_acknowledgement_and_competing_ticks() {
    let app = Arc::new(application("sqlite::memory:", true, true, false));
    seed(&app).await;
    app.scope(async || storage::fake("public").unwrap()).await;
    let during = Arc::clone(&app);
    let first = AtomicBool::new(true);
    let http = app
        .scope(async || {
            client::fake()
                .prevent_stray_requests()
                .with(CAPTURE, move |_: &client::Request| {
                    if first.swap(false, Ordering::SeqCst) {
                        tokio::task::block_in_place(|| {
                            tokio::runtime::Handle::current().block_on(async {
                                during
                                    .scope(async || {
                                        db::table("posts")
                                            .filter(col("id").eq(1_i64))
                                            .update(values! { title: "Saved during capture" })
                                            .await?;
                                        post_saved(1).await?;
                                        post_saved(2).await
                                    })
                                    .await
                                    .unwrap();
                                during.tick("post-images:reconcile").await.unwrap();
                            })
                        });
                    }
                    client::response().body(JPEG.to_vec())
                })
        })
        .await;
    app.tick("post-images:reconcile").await.unwrap();
    http.assert_sent_count(1);
    app.scope(async || {
        assert_eq!(
            db::table("rust_post_image_requests")
                .filter(col("post_id").eq(1_i64))
                .select(["generation", "completed_generation"])
                .first::<(i64, i64)>()
                .await?,
            Some((2, 1))
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.travel(20.seconds());
    app.tick("post-images:reconcile").await.unwrap();
    http.assert_sent_count(2).assert_sent(|request| {
        request.json::<serde_json::Value>().unwrap()["html"]
            .as_str()
            .unwrap()
            .contains("Saved during capture")
    });
}

#[tokio::test]
async fn provider_failures_keep_intent_and_respect_retry_after() {
    for (status, body, delay) in [
        (429, "Rate limit exceeded", 67_i64),
        (429, "Browser time limit exceeded", 3600),
        (403, "Authentication error", 300),
        (200, "not an image", 300),
    ] {
        let app = application("sqlite::memory:", true, true, false);
        seed(&app).await;
        app.scope(async || storage::fake("public").unwrap()).await;
        let mut failure = client::response().status(status).body(body);
        if delay == 67 {
            failure = failure.header("retry-after", "67");
        }
        let http = app
            .scope(async || {
                client::fake().prevent_stray_requests().with(
                    CAPTURE,
                    client::sequence()
                        .push(failure)
                        .push(client::response().body(JPEG.to_vec()))
                        .push(client::response().body(JPEG.to_vec())),
                )
            })
            .await;
        let result = app.tick("post-images:reconcile").await;
        assert_eq!(result.is_err(), status != 429);
        if status == 429 {
            app.scope(async || post_saved(2).await).await.unwrap();
        }
        app.travel((delay - 1).seconds());
        app.tick("post-images:reconcile").await.unwrap();
        http.assert_sent_count(1);
        app.travel(1.seconds());
        app.tick("post-images:reconcile").await.unwrap();
        http.assert_sent_count(2);
        if status == 429 {
            app.travel(20.seconds());
            app.tick("post-images:reconcile").await.unwrap();
            http.assert_sent_count(3);
        }
        app.get(image_path(&app).await).await.assert_ok();
    }
}

#[tokio::test]
async fn restarts_recover_interrupted_captures_after_the_persistent_lease() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".amp/in/orb-backup");
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("og-restart-{}.sqlite", laravel::str::uuid()));
    let url = format!("sqlite://{}?mode=rwc", path.display());
    let app = application(&url, true, true, false);
    seed(&app).await;
    let http = app
        .scope(async || {
            client::fake()
                .prevent_stray_requests()
                .with(CAPTURE, |_: &client::Request| -> u16 {
                    panic!("simulated interruption before capture acknowledgement")
                })
        })
        .await;
    assert!(app.tick("post-images:reconcile").await.is_err());
    drop(http);
    drop(app);
    let app = application(&url, true, true, false);
    app.scope(async || storage::fake("public").unwrap()).await;
    let http = app
        .scope(async || {
            client::fake()
                .prevent_stray_requests()
                .with(CAPTURE, client::response().body(JPEG.to_vec()))
        })
        .await;
    app.travel(139.seconds());
    app.tick("post-images:reconcile").await.unwrap();
    http.assert_nothing_sent();
    app.travel(1.seconds());
    app.tick("post-images:reconcile").await.unwrap();
    http.assert_sent_count(1);
    app.get(image_path(&app).await).await.assert_ok();
    app.scope(async || post_saved(2).await).await.unwrap();
    drop(http);
    drop(app);

    let app = application(&url, true, true, false);
    app.scope(async || storage::fake("public").unwrap()).await;
    let http = app
        .scope(async || {
            client::fake()
                .prevent_stray_requests()
                .with(CAPTURE, client::response().body(JPEG.to_vec()))
        })
        .await;
    app.travel(159.seconds());
    app.tick("post-images:reconcile").await.unwrap();
    http.assert_nothing_sent();
    app.travel(1.seconds());
    app.tick("post-images:reconcile").await.unwrap();
    http.assert_sent_count(1);
    drop(http);
    drop(app);
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn draft_cards_stay_private_and_tweets_archived_and_deleted_posts_are_skipped() {
    use spatie_tags::{HasTags, Tags};
    let app = application("sqlite::memory:", true, true, false);
    seed(&app).await;
    app.scope(async || storage::fake("public").unwrap()).await;
    let http = app
        .scope(async || {
            client::fake()
                .prevent_stray_requests()
                .with(CAPTURE, client::response().body(JPEG.to_vec()))
        })
        .await;
    app.scope(async || {
        let post = Post::query().find(1_i64).await?.unwrap();
        post.taggable()
            .sync_names(&Tags::new("en")?, &["tweet"], None)
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.tick("post-images:reconcile").await.unwrap();
    for updates in [
        values! { shared_tweet_url: "https://x.com/example/status/123" },
        values! { archived: true, shared_tweet_url: None::<String> },
    ] {
        app.scope(async || {
            db::table("posts")
                .filter(col("id").eq(2_i64))
                .update(updates)
                .await?;
            post_saved(2).await
        })
        .await
        .unwrap();
        app.travel(20.seconds());
        app.tick("post-images:reconcile").await.unwrap();
    }
    app.scope(async || {
        post_saved(1).await?;
        db::table("posts")
            .filter(col("id").eq(1_i64))
            .delete()
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.travel(20.seconds());
    app.tick("post-images:reconcile").await.unwrap();
    http.assert_nothing_sent();
    app.scope(async || {
        db::table("posts")
            .filter(col("id").eq(2_i64))
            .update(values! { published: false, archived: false, shared_tweet_url: None::<String> })
            .await?;
        post_saved(2).await
    })
    .await
    .unwrap();
    app.travel(20.seconds());
    app.tick("post-images:reconcile").await.unwrap();
    http.assert_sent_count(1).assert_sent(|request| {
        let body: serde_json::Value = request.json().unwrap();
        let html = body["html"].as_str().unwrap();
        html.contains("Card 2")
            && !html.contains("preview_secret")
            && !html.contains("fixture-draft-access")
    });
    app.get("/2-card-2").await.assert_not_found();
    app.get("/2-card-2?ogimage").await.assert_not_found();
}

#[tokio::test]
async fn rolled_back_saves_leave_no_capture_intent() {
    let app = application("sqlite::memory:", true, true, false);
    seed(&app).await;
    app.scope(async || {
        db::table("rust_post_image_requests").delete().await?;
        let result: laravel::Result<()> = db::transaction(async |_| {
            post_saved(2).await?;
            Err(laravel::Error::msg("rollback"))
        })
        .await;
        assert!(result.is_err());
        assert_eq!(db::table("rust_post_image_requests").count().await?, 0);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    let http = app
        .scope(async || client::fake().prevent_stray_requests())
        .await;
    app.tick("post-images:reconcile").await.unwrap();
    http.assert_nothing_sent();
}

#[tokio::test]
async fn disabled_and_readonly_ticks_need_no_request_table_or_provider() {
    for (capture, reconcile, copy) in [
        (false, true, false),
        (true, false, false),
        (true, true, true),
    ] {
        let app = application("sqlite::memory:", capture, reconcile, copy);
        let http = app
            .scope(async || client::fake().prevent_stray_requests())
            .await;
        app.tick("post-images:reconcile").await.unwrap();
        http.assert_nothing_sent();
    }
}

#[tokio::test]
async fn targeted_migration_leaves_all_other_pending_migrations_alone() {
    let app = application("sqlite::memory:", false, false, false);
    app.scope(async || {
        db::default_connection()?
            .schema()
            .create("migrations", |table| {
                table.string("migration");
                table.integer("batch");
            })
            .await?;
        db::table("migrations")
            .insert(values! { migration: "php_sentinel", batch: 17_i64 })
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    for _ in 0..2 {
        app.command("app:migrate-og-requests")
            .await
            .assert_successful();
    }
    app.scope(async || {
        assert!(
            db::default_connection()?
                .schema()
                .has_table("rust_post_image_requests")
                .await?
        );
        assert!(
            !db::default_connection()?
                .schema()
                .has_table("rust_sessions")
                .await?
        );
        assert_eq!(db::table("migrations").count().await?, 2);
        assert_eq!(
            db::table("migrations")
                .order_by(col("batch").desc())
                .select(["batch"])
                .first::<(i64,)>()
                .await?,
            Some((18,))
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}
