#![cfg(feature = "fixtures")]

use freek_dev::models::Post;
use laravel::config::database::ConnectionConfig;
use laravel::model::create;
use laravel::testing::prelude::*;
use spatie_tags::{HasTags, Tags};

#[tokio::test]
#[ignore = "requires BLOG_TEST_MYSQL_URL pointing at an empty disposable local database"]
async fn mysql_fixture_routes_use_real_models_tags_and_feeds() {
    let url = std::env::var("BLOG_TEST_MYSQL_URL").expect("set the disposable database URL");
    let parsed = url::Url::parse(&url).unwrap();
    assert_eq!(parsed.host_str(), Some("127.0.0.1"));
    assert!(parsed.path().starts_with("/freek_migration_test"));
    let app = freek_dev::application()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_config(move |config, _| {
            config.app.url = "http://localhost".into();
            config.database.default = "test".into();
            config
                .database
                .add_connection("test", ConnectionConfig::new(&url));
        })
        .create();
    app.scope(async || {
        freek_dev::fixtures::schema().await?;
        let post = create!(Post {
            title: "MySQL fixture",
            slug: "mysql-fixture",
            html: "<p>Persisted editorial HTML</p>",
            published: true,
            archived: false,
            original_content: true,
            publish_date: "2026-02-10T12:00:00Z".parse::<laravel::time::Timestamp>()?,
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
    app.get("/").await.assert_ok().assert_see("MySQL fixture");
    app.get("/topics").await.assert_ok().assert_see("1 posts");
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
}
