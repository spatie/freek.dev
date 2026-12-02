#![cfg(feature = "fixtures")]

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use app::{models::Post, services::publication::post_saved};
use laravel::{
    config::database::ConnectionConfig,
    db::{self, col},
    http::client,
    model::create,
    testing::prelude::*,
    time::ToSpan,
};

const CLOUD: &str =
    "https://cloud.laravel.com/api/environments/fixture-environment/purge-edge-cache";
const CLOUDFLARE: &str = "https://api.cloudflare.com/client/v4/zones/fixture-zone/purge_cache";

fn application(url: &str) -> Application {
    let url = url.to_owned();
    let app = app::testing::configure()
        .unwrap()
        .with_config(move |config, _| {
            let mut connection = ConnectionConfig::new(&url);
            connection.max_connections = 1;
            config.database.default = "test".into();
            config.database.add_connection("test", connection);
            config.queue.default = "database".into();
            config.set(app::config::services::EdgeCacheConfig {
                cloud_environment: "fixture-environment".into(),
                cloud_token: "fixture-cloud-token".into(),
                cloudflare_zone: "fixture-zone".into(),
                cloudflare_token: "fixture-edge-token".into(),
            });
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
        create!(Post {
            id: 1_i64,
            title: "Edge fixture",
            slug: "edge-fixture",
            text: "Body",
            published: false,
            archived: false,
            original_content: true,
            preview_secret: "edge-fixture-preview"
        })
        .await?;
        post_saved(1).await
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn failed_purges_remain_pending_without_repeating_successful_providers() {
    let app = application("sqlite::memory:");
    seed(&app).await;
    let http = app
        .scope(async || {
            client::fake()
                .prevent_stray_requests()
                .with(CLOUD, client::sequence().push(503).push(200))
                .with(CLOUDFLARE, 200)
        })
        .await;
    app.travel(65.seconds());
    app.tick("edge-cache:retry").await.unwrap();
    http.assert_sent_count(2);
    app.travel(64.seconds());
    app.tick("edge-cache:retry").await.unwrap();
    http.assert_sent_count(2);
    app.travel(1.seconds());
    app.tick("edge-cache:retry").await.unwrap();
    app.tick("edge-cache:retry").await.unwrap();
    http.assert_sent_count(3);
    app.scope(async || {
        assert_eq!(
            db::table("rust_edge_invalidations")
                .filter(col("generation").gt(col("purged_generation")))
                .count()
                .await?,
            0
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_save_during_a_purge_survives_its_acknowledgement_and_a_competing_tick() {
    let app = Arc::new(application("sqlite::memory:"));
    seed(&app).await;
    let save_during_purge = Arc::clone(&app);
    let first = AtomicBool::new(true);
    let http = app
        .scope(async || {
            client::fake()
                .prevent_stray_requests()
                .with(CLOUD, move |_: &client::Request| {
                    if first.swap(false, Ordering::SeqCst) {
                        tokio::task::block_in_place(|| {
                            tokio::runtime::Handle::current().block_on(async {
                                save_during_purge
                                    .scope(async || post_saved(1).await)
                                    .await
                                    .unwrap();
                                save_during_purge.tick("edge-cache:retry").await.unwrap();
                            })
                        });
                    }
                    client::response().status(200)
                })
                .with(CLOUDFLARE, 200)
        })
        .await;
    app.travel(65.seconds());
    app.tick("edge-cache:retry").await.unwrap();
    // The competing tick can purge Cloudflare, but cannot claim the in-flight Cloud purge.
    http.assert_sent_count(2);
    app.scope(async || {
        assert_eq!(
            db::table("rust_edge_invalidations")
                .filter(col("target").eq(CLOUD))
                .select(["generation", "purged_generation"])
                .first::<(i64, i64)>()
                .await?,
            Some((2, 1))
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.travel(64.seconds());
    app.tick("edge-cache:retry").await.unwrap();
    http.assert_sent_count(2);
    app.travel(1.seconds());
    app.tick("edge-cache:retry").await.unwrap();
    app.tick("edge-cache:retry").await.unwrap();
    http.assert_sent_count(3);
}

#[tokio::test]
async fn restarts_recover_an_interrupted_claim_and_preserve_the_next_cooldown() {
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".amp/in/orb-backup");
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("edge-restart-{}.sqlite", laravel::str::uuid()));
    let url = format!("sqlite://{}?mode=rwc", path.display());
    let app = application(&url);
    seed(&app).await;
    let http = app
        .scope(async || {
            client::fake()
                .prevent_stray_requests()
                .with(CLOUD, |_: &client::Request| -> u16 {
                    panic!("simulated process interruption before acknowledging the purge")
                })
                .with(CLOUDFLARE, 200)
        })
        .await;
    app.travel(65.seconds());
    assert!(app.tick("edge-cache:retry").await.is_err());
    drop(http);
    drop(app);

    let app = application(&url);
    let http = app
        .scope(async || {
            client::fake()
                .prevent_stray_requests()
                .with(CLOUD, 200)
                .with(CLOUDFLARE, 200)
        })
        .await;
    app.travel(139.seconds());
    app.tick("edge-cache:retry").await.unwrap();
    http.assert_sent_count(1); // Cloudflare was not claimed before the interruption.
    app.travel(1.seconds());
    app.tick("edge-cache:retry").await.unwrap();
    http.assert_sent_count(2);
    app.scope(async || post_saved(1).await).await.unwrap();
    drop(http);
    drop(app);

    let app = application(&url);
    let http = app
        .scope(async || {
            client::fake()
                .prevent_stray_requests()
                .with(CLOUD, 200)
                .with(CLOUDFLARE, 200)
        })
        .await;
    app.travel(203.seconds());
    app.tick("edge-cache:retry").await.unwrap();
    http.assert_nothing_sent();
    app.travel(1.seconds());
    app.tick("edge-cache:retry").await.unwrap();
    http.assert_nothing_sent();
    app.travel(1.seconds());
    app.tick("edge-cache:retry").await.unwrap();
    app.tick("edge-cache:retry").await.unwrap();
    http.assert_sent_count(2);
    app.travel(95.seconds());
    app.scope(async || post_saved(1).await).await.unwrap();
    app.tick("edge-cache:retry").await.unwrap();
    http.assert_sent_count(2);
    app.travel(65.seconds());
    app.tick("edge-cache:retry").await.unwrap();
    http.assert_sent_count(4);
    drop(http);
    drop(app);
    std::fs::remove_file(path).unwrap();
}
