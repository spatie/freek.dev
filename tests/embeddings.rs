#![cfg(feature = "fixtures")]

use app::{config::services::EdgeCacheConfig, models::Post};
use laravel::{
    config::database::ConnectionConfig,
    db::{self, col, values},
    http::client,
    model::create,
    testing::prelude::*,
};
use serde_json::{Value, json};

async fn app(enabled: bool, key: bool, copy: bool) -> Application {
    let app = app::testing::configure()
        .unwrap()
        .with_env(
            "BLOG_EMBEDDINGS_ENABLED",
            if enabled { "true" } else { "false" },
        )
        .with_env("OPENAI_API_KEY", if key { "fixture-openai" } else { "" })
        .with_env("BLOG_READONLY_COPY", if copy { "true" } else { "false" })
        .with_config(|config, _| {
            config.app.url = "http://localhost".into();
            config.queue.default = "database".into();
            let mut connection = ConnectionConfig::new("sqlite::memory:");
            connection.max_connections = 1;
            config.database.default = "test".into();
            config.database.add_connection("test", connection);
            config.set(EdgeCacheConfig::default());
        })
        .create();
    app.scope(app::preview::fixtures::schema).await.unwrap();
    app
}

async fn post(id: i64, embedding: Value, published: bool, archived: bool) -> laravel::Result<()> {
    create!(Post {
        id,
        title: format!("Article {id}"),
        slug: format!("article-{id}"),
        text: "<p>Rust &amp; PHP</p><!--hidden--><a title='a > b'>body</a>",
        published,
        archived,
        original_content: true,
        preview_secret: "fixture-preview",
    })
    .await?;
    if !embedding.is_null() {
        db::table("posts")
            .filter(col("id").eq(id))
            .update(values! { embedding: embedding })
            .await?;
    }
    Ok(())
}

#[tokio::test]
async fn generation_is_inline_resumable_and_force_is_bounded_to_visible_posts() {
    let app = app(true, true, false).await;
    app.scope(async || {
        for id in 1..=102 {
            post(id, Value::Null, true, false).await?;
        }
        post(103, json!([0.25, 0.75]), true, false).await?;
        post(104, Value::Null, false, false).await?;
        post(105, Value::Null, true, true).await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    let vector = vec![0.5; 1536];
    let http = app
        .scope(async || {
            client::fake().prevent_stray_requests().with(
                "https://api.openai.com/v1/embeddings",
                json!({"data":[{"embedding":vector}],"usage":{"prompt_tokens":17}}),
            )
        })
        .await;
    app.command("app:generate-embeddings")
        .await
        .assert_successful()
        .assert_error_output_contains(
            "Generated embeddings for 102 posts; 1734 input tokens reported by OpenAI",
        );
    http.assert_sent_count(102);
    http.assert_sent(|request| {
        request.has_header("authorization", "Bearer fixture-openai")
            && request.data()
                == json!({
                    "model":"text-embedding-3-small", "dimensions":1536, "encoding_format":"float",
                    "input":["Article 1\n\nRust &amp; PHPbody"],
                })
    });
    app.command("app:generate-embeddings")
        .await
        .assert_successful()
        .assert_error_output_contains(
            "Generated embeddings for 0 posts; 0 input tokens reported by OpenAI",
        );
    app.command("app:generate-embeddings --force --limit=1")
        .await
        .assert_successful()
        .assert_error_output_contains(
            "Generated embeddings for 1 posts; 17 input tokens reported by OpenAI",
        );
    http.assert_sent_count(103);
    app.scope(async || {
        assert_eq!(
            db::table("posts")
                .filter(col("embedding").is_not_null())
                .count()
                .await?,
            103
        );
        let saved = db::table("posts")
            .filter(col("id").eq(1_i64))
            .value::<Value>("embedding")
            .await?;
        assert_eq!(saved, Some(json!(vec![0.5; 1536])));
        let untouched = db::table("posts")
            .filter(col("id").eq(103_i64))
            .value::<Value>("embedding")
            .await?;
        assert_eq!(untouched, Some(json!([0.25, 0.75])));
        assert_eq!(db::table("rust_jobs").count().await?, 0);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn generation_dry_run_and_opt_in_guards_never_call_a_provider() {
    for (enabled, key, copy) in [
        (false, true, false),
        (true, false, false),
        (true, true, true),
    ] {
        let app = app(enabled, key, copy).await;
        app.scope(async || {
            post(1, Value::Null, true, false).await?;
            post(2, json!([1.0, 0.0]), true, false).await?;
            post(3, Value::Null, false, false).await?;
            post(4, Value::Null, true, true).await?;
            Ok::<_, laravel::Error>(())
        })
        .await
        .unwrap();
        let http = app
            .scope(async || client::fake().prevent_stray_requests())
            .await;
        app.command("app:generate-embeddings").await.assert_failed();
        if copy {
            app.command("app:compute-related-posts")
                .await
                .assert_failed();
        } else {
            app.command("app:generate-embeddings --dry-run")
                .await
                .assert_successful()
                .assert_error_output_contains("Would generate embeddings for 1 posts");
            app.command("app:generate-embeddings --dry-run --force")
                .await
                .assert_successful()
                .assert_error_output_contains("Would generate embeddings for 2 posts");
            app.command("app:generate-embeddings --dry-run --force --limit=1")
                .await
                .assert_successful()
                .assert_error_output_contains("Would generate embeddings for 1 posts");
        }
        http.assert_nothing_sent();
        app.scope(async || {
            assert_eq!(
                db::table("posts")
                    .filter(col("embedding").is_not_null())
                    .count()
                    .await?,
                1
            );
            Ok::<_, laravel::Error>(())
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn generation_preserves_saved_vectors_on_provider_failure_and_resumes_missing_posts() {
    let app = app(true, true, false).await;
    app.scope(async || {
        post(1, Value::Null, true, false).await?;
        post(2, Value::Null, true, false).await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    let http = app
        .scope(async || {
            client::fake().prevent_stray_requests().with(
                "https://api.openai.com/v1/embeddings",
                client::sequence()
                    .push(json!({"data":[{"embedding":vec![0.5;1536]}],"usage":{"prompt_tokens":17}}))
                    .push(429)
                    .push(json!({"data":[{"embedding":vec![0.75;1536]}],"usage":{"prompt_tokens":23}})),
            )
        })
        .await;
    app.command("app:generate-embeddings").await.assert_failed();
    app.command("app:generate-embeddings")
        .await
        .assert_successful()
        .assert_error_output_contains(
            "Generated embeddings for 1 posts; 23 input tokens reported by OpenAI",
        );
    http.assert_sent_count(3);
    app.scope(async || {
        for (id, expected) in [(1_i64, 0.5), (2, 0.75)] {
            assert_eq!(
                db::table("posts")
                    .filter(col("id").eq(id))
                    .value::<Value>("embedding")
                    .await?,
                Some(json!(vec![expected; 1536]))
            );
        }
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn generation_truncates_unicode_at_characters_and_rejects_invalid_provider_vectors() {
    let app = app(true, true, false).await;
    app.scope(async || {
        post(1, Value::Null, true, false).await?;
        db::table("posts")
            .filter(col("id").eq(1_i64))
            .update(values! {title:"é".repeat(31998),text:"界界界"})
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    let http = app
        .scope(async || {
            client::fake().prevent_stray_requests().with(
                "https://api.openai.com/v1/embeddings",
                client::sequence()
                    .push(json!({"data":[],"usage":{"prompt_tokens":7}}))
                    .push(json!({"data":[{"embedding":[0.1,0.2]}],"usage":{"prompt_tokens":7}}))
                    .push(json!({"data":[{"embedding":vec![0.5;1536]}]})),
            )
        })
        .await;
    app.command("app:generate-embeddings").await.assert_failed();
    app.command("app:generate-embeddings").await.assert_failed();
    app.command("app:generate-embeddings").await.assert_failed();
    http.assert_sent(|request| request.data()["input"][0] == format!("{}\n\n", "é".repeat(31998)));
    app.scope(async || {
        assert_eq!(
            db::table("posts")
                .filter(col("embedding").is_not_null())
                .count()
                .await?,
            0
        );
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn related_computation_ranks_cosine_limits_to_five_and_refreshes_cached_http() {
    let app = app(false, false, false).await;
    app.scope(async || {
        for (id, vector, published, archived) in [
            (1, json!([1.0, 0.0]), true, false),
            (2, json!([0.9, 0.1]), true, false),
            (3, json!([5.0, 5.0]), true, false),
            (4, json!([0.1, 0.9]), true, false),
            (5, json!([0.0, 1.0]), true, false),
            (6, json!([-1.0, 0.0]), true, false),
            (7, json!([0.0, 0.0]), true, false),
            (8, json!([1.0, 0.0]), false, false),
            (9, json!([1.0, 0.0]), true, true),
            (10, Value::Null, true, false),
            (11, json!([]), true, false),
        ] {
            post(id, vector, published, archived).await?;
        }
        db::table("posts")
            .filter(col("id").eq(11_i64))
            .update(values! {related_post_ids:json!([99])})
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    let http = app
        .scope(async || client::fake().prevent_stray_requests())
        .await;
    app.get("/1-article-1")
        .await
        .assert_ok()
        .assert_dont_see("Keep reading");
    app.command("app:compute-related-posts")
        .await
        .assert_successful()
        .assert_error_output_contains("Computed related posts for 8 posts");
    app.scope(async || {
        assert_eq!(
            Post::query().find(1).await?.unwrap().related_post_ids,
            Some(json!([2, 3, 4, 7, 5]))
        );
        assert_eq!(
            Post::query().find(7).await?.unwrap().related_post_ids,
            Some(json!([6, 5, 4, 3, 2]))
        );
        assert_eq!(
            Post::query().find(11).await?.unwrap().related_post_ids,
            Some(json!([]))
        );
        for id in [8, 9, 10] {
            assert_eq!(
                Post::query().find(id).await?.unwrap().related_post_ids,
                None
            );
        }
        assert_eq!(db::table("rust_jobs").count().await?, 0);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    let response = app.get("/1-article-1").await;
    response.assert_ok().assert_see("Keep reading");
    let document = scraper::Html::parse_document(&response.text());
    let related: Vec<_> = document
        .select(
            &scraper::Selector::parse("section[aria-labelledby=keep-reading-heading] a").unwrap(),
        )
        .map(|link| link.value().attr("href").unwrap().to_owned())
        .collect();
    assert_eq!(
        related,
        [
            "/2-article-2",
            "/3-article-3",
            "/4-article-4",
            "/7-article-7",
            "/5-article-5"
        ]
    );
    http.assert_nothing_sent();
}

#[tokio::test]
async fn incompatible_vectors_fail_before_changing_existing_related_posts() {
    let app = app(false, false, false).await;
    app.scope(async || {
        post(1, json!([1.0, 0.0]), true, false).await?;
        post(2, json!([1.0, 0.0, 0.0]), true, false).await?;
        db::table("posts")
            .filter(col("id").eq(1_i64))
            .update(values! { related_post_ids:json!([99]) })
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app.command("app:compute-related-posts")
        .await
        .assert_failed();
    app.scope(async || {
        assert_eq!(
            Post::query().find(1).await?.unwrap().related_post_ids,
            Some(json!([99]))
        );
        assert_eq!(Post::query().find(2).await?.unwrap().related_post_ids, None);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}
