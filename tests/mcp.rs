#![cfg(feature = "fixtures")]

use app::models::User;
use laravel::config::database::ConnectionConfig;
use laravel::db::{self, Values, col};
use laravel::model::create;
use laravel::testing::{TestResponse, prelude::*};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const TOKEN: &str = "1|mcp-php-compatible-fixture";

async fn app() -> Application {
    app_with_database("sqlite::memory:", |_| {}).await
}

async fn app_with_database(
    database_url: &str,
    configure: impl FnOnce(&mut laravel::config::Config) + 'static,
) -> Application {
    let url = database_url.to_owned();
    let app = app::testing::configure()
        .unwrap()
        .with_config(move |config, _| {
            config.app.url = "https://freek.dev".into();
            config.app.key = Some("base64:eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHg=".into());
            config.session.driver = laravel::config::session::Driver::Memory;
            config.queue.default = "database".into();
            config.cache.default = "database".into();
            let mut connection = ConnectionConfig::new(&url);
            connection.max_connections = 1;
            config.database.default = "test".into();
            config.database.add_connection("test", connection);
            configure(config);
        })
        .create();
    if database_url.starts_with("mysql:") || database_url.starts_with("mariadb:") {
        app.scope(async || {
            let connection = db::default_connection()?;
            let tables: Option<i64> = connection.query("SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = DATABASE()")
                .scalar().await?;
            assert_eq!(tables, Some(0), "requires an empty disposable database");
            connection.query(include_str!("../database/source/mysql-schema.sql")).unprepared().await?;
            connection.query(include_str!("fixtures/mysql-source-additions.sql")).unprepared().await?;
            Ok::<_, laravel::Error>(())
        }).await.unwrap();
        app.command("migrate --force").await.assert_successful();
    } else {
        app.scope(async || {
            app::preview::fixtures::schema().await?;
            schema().await
        })
        .await
        .unwrap();
    }
    app.scope(async || {
        let user = create!(User {
            name: "MCP admin",
            email: "mcp-admin@example.test",
            admin: true,
            password: laravel::hash::PasswordHash::from("unusable-fixture"),
        })
        .await?;
        db::table("personal_access_tokens")
            .insert(
                Values::new()
                    .set("tokenable_type", "App\\Models\\User")
                    .set("tokenable_id", user.id)
                    .set("name", "existing-php-token")
                    .set(
                        "token",
                        hex::encode(Sha256::digest("mcp-php-compatible-fixture")),
                    )
                    .set("abilities", "[\"*\"]"),
            )
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    app
}

async fn schema() -> laravel::Result<()> {
    let connection = db::default_connection()?;
    connection
        .schema()
        .create("personal_access_tokens", |table| {
            table.id();
            table.string("tokenable_type");
            table.big_integer("tokenable_id");
            table.string("name");
            table.string("token").unique();
            table.text("abilities").nullable();
            table.timestamp("last_used_at").nullable();
            table.timestamp("expires_at").nullable();
            table.timestamps();
        })
        .await?;
    connection
        .schema()
        .create("monitored_feeds", |table| {
            table.id();
            table.string("name");
            table.text("url");
            table.string("url_hash").unique();
            table.string("type");
            table.boolean("enabled").default(true);
            table.timestamp("baseline_before").nullable();
            table.timestamp("last_checked_at").nullable();
            table.text("last_error").nullable();
            table.timestamps();
        })
        .await?;
    connection
        .schema()
        .create("seen_feed_items", |table| {
            table.id();
            table.big_integer("monitored_feed_id");
            table.text("identifier");
            table.string("identifier_hash");
            table.text("url");
            table.string("url_hash");
            table.text("title").nullable();
            table.timestamp("published_at").nullable();
            table.timestamp("seen_at");
            table.timestamps();
            table.unique(["monitored_feed_id", "identifier_hash"]);
        })
        .await?;
    Ok(())
}

async fn rpc(app: &Application, method: &str, params: Value) -> TestResponse {
    app.post("/mcp/posts")
        .token(TOKEN)
        .json(json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
        .await
}

async fn tool(app: &Application, name: &str, arguments: Value) -> Value {
    let response = rpc(
        app,
        "tools/call",
        json!({"name":name,"arguments":arguments}),
    )
    .await;
    response
        .assert_ok()
        .assert_header("cache-control", "private, no-store")
        .assert_header_missing("set-cookie");
    let result = response.json()["result"].clone();
    assert_eq!(result["isError"], false, "{name}: {result}");
    let structured = result["structuredContent"].clone();
    assert_eq!(
        serde_json::from_str::<Value>(result["content"][0]["text"].as_str().unwrap()).unwrap(),
        structured
    );
    structured
}

#[tokio::test]
async fn post_writes_record_and_coalesce_edge_purges_without_queue_storage() {
    use laravel::http::client;
    let app = app_with_database("sqlite::memory:", |config| {
        config.set(app::config::services::EdgeCacheConfig {
            cloud_token: "fixture-purge-token".into(),
            cloud_environment: "fixture-environment".into(),
            ..Default::default()
        });
    })
    .await;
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
    let created = tool(
        &app,
        "create-post",
        json!({"title":"Purge fixture", "text":"First body"}),
    )
    .await;
    let id = created["post"]["id"].as_i64().unwrap();
    http.assert_nothing_sent();
    for input in [
        json!({"id":id,"title":"Edited fixture"}),
        json!({"id":id,"published":true}),
        json!({"id":id,"published":false}),
    ] {
        tool(&app, "update-post", input).await;
        http.assert_nothing_sent();
    }
    tool(&app, "delete-post", json!({"id":id,"confirm":true})).await;
    app.travel(65.seconds());
    app.tick("edge-cache:retry").await.unwrap();
    http.assert_sent_count(1);
    http.assert_sent(|request| {
        request.method() == "POST"
            && request.has_header("authorization", "Bearer fixture-purge-token")
            && request.json::<Value>().unwrap() == json!({})
    });
    app.scope(async || {
        assert!(app::models::Post::query().find(id).await?.is_none());
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

async fn tool_error(app: &Application, name: &str, arguments: Value) {
    let response = rpc(
        app,
        "tools/call",
        json!({"name":name,"arguments":arguments}),
    )
    .await;
    response.assert_ok();
    assert_eq!(
        response.json()["result"]["isError"],
        true,
        "{}",
        response.text()
    );
}

#[tokio::test]
async fn authenticates_existing_sanctum_tokens_and_rejects_invalid_owners_expiry_and_revocation() {
    let app = app().await;
    app.travel_to(
        "2026-01-02T10:00:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    )
    .freeze_time();
    for method in ["initialize", "server/discover", "tools/list", "tools/call"] {
        app.post("/mcp/posts")
            .json(json!({"jsonrpc":"2.0","id":1,"method":method}))
            .await
            .assert_status(401)
            .assert_header(
                "www-authenticate",
                "Bearer realm=\"mcp\", error=\"invalid_token\"",
            );
    }
    for token in [
        "wrong",
        "1|wrong",
        "2|mcp-php-compatible-fixture",
        "invalid|mcp-php-compatible-fixture",
    ] {
        app.post("/mcp/posts")
            .token(token)
            .json(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
            .await
            .assert_status(401);
    }
    rpc(&app, "tools/list", json!({})).await.assert_ok();
    app.post("/mcp/posts")
        .token("mcp-php-compatible-fixture")
        .json(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .await
        .assert_ok();
    app.scope(async || {
        assert!(
            db::table("personal_access_tokens")
                .filter(col("last_used_at").is_not_null())
                .exists()
                .await?
        );
        db::table("users")
            .update(Values::new().set("admin", false))
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    rpc(&app, "tools/list", json!({})).await.assert_status(403);
    app.scope(async || {
        db::table("users")
            .update(Values::new().set("admin", true))
            .await?;
        db::table("personal_access_tokens")
            .update(Values::new().set("expires_at", "2000-01-01 00:00:00"))
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    rpc(&app, "tools/list", json!({})).await.assert_status(401);
    app.scope(async || {
        db::table("personal_access_tokens")
            .update(Values::new().set("expires_at", "2026-01-02 12:00:00"))
            .await
    })
    .await
    .unwrap();
    app.travel_to(
        "2026-01-02T10:59:59Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    )
    .freeze_time();
    rpc(&app, "tools/list", json!({})).await.assert_ok();
    app.travel_to(
        "2026-01-02T11:00:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    );
    rpc(&app, "tools/list", json!({})).await.assert_status(401);
    app.scope(async || {
        db::table("personal_access_tokens")
            .update(
                Values::new()
                    .set("expires_at", None::<String>)
                    .set("tokenable_type", "Other\\Model"),
            )
            .await?;
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
    rpc(&app, "tools/list", json!({})).await.assert_status(401);
    app.scope(async || db::table("personal_access_tokens").delete().await)
        .await
        .unwrap();
    rpc(&app, "tools/list", json!({})).await.assert_status(401);
}

#[tokio::test]
async fn supports_php_discovery_schemas_notifications_origin_checks_and_protocol_errors() {
    let app = app().await;
    let response = rpc(&app, "initialize", json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"Test","version":"1"}})).await;
    response.assert_ok();
    assert_eq!(
        response.json()["result"]["serverInfo"],
        json!({"name":"freek.dev posts","version":"1.0.0"})
    );
    assert_eq!(response.json()["result"]["protocolVersion"], "2025-06-18");
    assert!(
        response.json()["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("shared_tweet_url")
    );
    let response = rpc(&app, "tools/list", json!({})).await;
    let body = response.json();
    let tools = body["result"]["tools"].as_array().unwrap();
    assert_eq!(
        tools
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "list-posts",
            "get-post",
            "create-post",
            "update-post",
            "delete-post",
            "list-monitored-feeds",
            "save-monitored-feed",
            "list-seen-feed-items",
            "record-feed-check"
        ]
    );
    assert_eq!(tools[2]["inputSchema"]["required"], json!(["title"]));
    assert_eq!(tools[3]["inputSchema"]["required"], json!(["id"]));
    assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
    assert_eq!(tools[4]["annotations"]["destructiveHint"], true);
    let page = rpc(&app, "tools/list", json!({"per_page":3})).await.json();
    assert_eq!(page["result"]["tools"], json!(tools[..3]));
    let page = rpc(
        &app,
        "tools/list",
        json!({"per_page":3,"cursor":page["result"]["nextCursor"]}),
    )
    .await
    .json();
    assert_eq!(page["result"]["tools"], json!(tools[3..6]));
    let page = rpc(
        &app,
        "tools/list",
        json!({"per_page":3,"cursor":page["result"]["nextCursor"]}),
    )
    .await
    .json();
    assert_eq!(page["result"]["tools"], json!(tools[6..]));
    assert!(page["result"].get("nextCursor").is_none());
    rpc(&app, "tools/list", json!({"per_page":0}))
        .await
        .assert_status(400);
    let response = app.post("/mcp/posts").token(TOKEN)
        .header("mcp-protocol-version", "2026-07-28").header("mcp-method", "server/discover")
        .json(json!({"jsonrpc":"2.0","id":"discover","method":"server/discover","params":{"_meta":{
            "io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}})).await;
    response.assert_ok();
    assert_eq!(
        response.json()["result"]["supportedVersions"],
        json!(["2026-07-28"])
    );
    app.post("/mcp/posts")
        .token(TOKEN)
        .json(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
        .await
        .assert_status(202);
    app.get("/mcp/posts")
        .await
        .assert_status(405)
        .assert_header("allow", "POST");
    app.delete("/mcp/posts").await.assert_status(405);
    app.post("/mcp/posts")
        .token(TOKEN)
        .header("origin", "https://attacker.test")
        .json(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .await
        .assert_status(403);
    rpc(&app, "nonexistent", json!({})).await.assert_status(404);
    rpc(&app, "tools/call", json!({"name":"nonexistent"}))
        .await
        .assert_status(400);
    rpc(
        &app,
        "tools/call",
        json!({"name":"create-post","arguments":[1]}),
    )
    .await
    .assert_status(400);
    app.post("/mcp/posts")
        .token(TOKEN)
        .header("origin", "https://freek.dev")
        .json(json!({"jsonrpc":"2.0","id":1,"method":"ping"}))
        .await
        .assert_ok();
    app.post("/mcp/posts").token(TOKEN)
        .header("mcp-protocol-version", "2026-07-28").header("mcp-method", "tools/list")
        .json(json!({"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":{
            "io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}})).await.assert_status(400);
    tool(&app, "list-posts", json!({})).await;
}

#[tokio::test]
async fn post_tools_preserve_partial_updates_tags_schedules_resource_shapes_and_confirmation() {
    let app = app().await;
    tool_error(&app, "create-post", json!({})).await;
    tool_error(&app, "create-post", json!({"title":" ","text":"Body"})).await;
    tool_error(&app, "create-post", json!({"title":"Missing body"})).await;
    let result = tool(&app, "create-post", json!({"title":"A new blog post","text":"## Original body","tags":["zebra","php"],"original_content":true,"publish_date":"2027-07-03T23:30:00-04:00"})).await;
    let post = &result["post"];
    let id = post["id"].as_i64().unwrap();
    assert_eq!(post["published"], false);
    assert_eq!(post["send_automated_tweet"], false);
    assert_eq!(post["type"], "originalPost");
    assert_eq!(post["publish_date"], "2027-07-04T05:30:00+02:00");
    assert_eq!(post["tags"], json!(["zebra", "php"]));
    assert!(
        post["html"]
            .as_str()
            .unwrap()
            .contains("Original body</h2>")
    );
    assert_eq!(
        post["url"],
        format!("https://freek.dev/{id}-a-new-blog-post")
    );
    assert!(
        post["preview_url"]
            .as_str()
            .unwrap()
            .contains("?preview_secret=")
    );
    assert!(post.get("preview_secret").is_none());
    let result = tool(
        &app,
        "update-post",
        json!({"id":id,"title":"Updated title"}),
    )
    .await;
    assert_eq!(result["post"]["text"], "## Original body");
    assert_eq!(result["post"]["publish_date"], post["publish_date"]);
    assert_eq!(result["post"]["tags"], post["tags"]);
    tool_error(&app, "update-post", json!({"id":id,"title":""})).await;
    tool(
        &app,
        "update-post",
        json!({"id":id,"tags":[],"publish_date":null}),
    )
    .await;
    let result = tool(&app, "get-post", json!({"id":id})).await;
    assert_eq!(result["post"]["tags"], json!([]));
    assert!(result["post"]["publish_date"].is_null());
    let result = tool(&app, "update-post", json!({"id":id,"published":true})).await;
    assert_eq!(result["post"]["published"], true);
    tool_error(&app, "delete-post", json!({"id":id})).await;
    tool_error(&app, "delete-post", json!({"id":id,"confirm":false})).await;
    tool(&app, "get-post", json!({"id":id})).await;
    assert_eq!(
        tool(&app, "delete-post", json!({"id":id,"confirm":true})).await,
        json!({"deleted_post_id":id})
    );
    tool_error(&app, "get-post", json!({"id":id})).await;
    tool_error(&app, "update-post", json!({"id":id,"title":"Gone"})).await;
    tool_error(&app, "delete-post", json!({"id":id,"confirm":true})).await;
}

#[tokio::test]
async fn published_post_dates_survive_mcp_edits_and_accept_explicit_changes() {
    published_dates_survive_edits(&app().await).await;
}

async fn published_dates_survive_edits(app: &Application) {
    app.travel_to(
        "2026-01-02T10:00:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    )
    .freeze_time();
    let created = tool(
        app,
        "create-post",
        json!({"title":"Published date fixture","text":"Original body","published":true}),
    )
    .await;
    let id = created["post"]["id"].clone();
    assert_eq!(created["post"]["publish_date"], "2026-01-02T11:00:00+01:00");
    app.travel_to(
        "2026-07-03T14:23:41Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    )
    .freeze_time();
    for edit in [
        json!({"id":id,"text":"Text-only edit"}),
        json!({"id":id,"text":"Explicit original date","publish_date":"2026-01-02T11:00:00+01:00"}),
    ] {
        let updated = tool(app, "update-post", edit.clone()).await;
        assert_eq!(updated["post"]["publish_date"], "2026-01-02T11:00:00+01:00");
        assert_eq!(updated["post"]["text"], edit["text"]);
        assert_eq!(tool(app, "get-post", json!({"id":id})).await, updated);
    }
    let updated = tool(
        app,
        "update-post",
        json!({"id":id,"publish_date":"2025-07-06T20:13:42-04:00"}),
    )
    .await;
    assert_eq!(updated["post"]["publish_date"], "2025-07-07T02:13:42+02:00");
    assert_eq!(tool(app, "get-post", json!({"id":id})).await, updated);
    tool(app, "delete-post", json!({"id":id,"confirm":true})).await;
    let created = tool(app,"create-post",json!({"title":"Explicit publication date","text":"Backdated body","published":true,"publish_date":"2025-12-08T09:17:43+01:00"})).await;
    assert_eq!(created["post"]["publish_date"], "2025-12-08T09:17:43+01:00");
    tool(
        app,
        "delete-post",
        json!({"id":created["post"]["id"],"confirm":true}),
    )
    .await;
}

#[tokio::test]
async fn finds_posts_by_all_php_filters_with_deterministic_pagination() {
    let app = app().await;
    let mut ids = Vec::new();
    for title in ["Laravel alpha", "Laravel beta", "Laravel gamma"] {
        ids.push(tool(&app, "create-post", json!({"title":title,"text":"Fixture","tags":["php"],"publish_date":"2027-01-01T11:00:00+01:00"})).await["post"]["id"].clone());
    }
    tool(
        &app,
        "create-post",
        json!({"title":"Laravel unrelated","text":"Fixture","original_content":true}),
    )
    .await;
    let result = tool(&app, "list-posts", json!({"search":"Laravel","tag":"php","published":false,"original_content":false,"page":2,"per_page":2})).await;
    assert_eq!(result["posts"].as_array().unwrap().len(), 1);
    assert_eq!(result["posts"][0]["id"], ids[0]);
    assert_eq!(result["total"], 3);
    assert_eq!(result["last_page"], 2);
    assert_eq!(
        tool(&app, "list-posts", json!({"original_content":true})).await["total"],
        1
    );
    assert_eq!(
        tool(&app, "list-posts", json!({"published":true})).await["total"],
        0
    );
    assert_eq!(
        tool(&app, "list-posts", json!({"search":"beta"})).await["posts"][0]["id"],
        ids[1]
    );
    for input in [
        json!({"page":0}),
        json!({"per_page":51}),
        json!({"page":"abc"}),
        json!({"published":null}),
    ] {
        tool_error(&app, "list-posts", input).await;
    }
}

#[tokio::test]
async fn shared_tweets_import_snapshots_preserve_commentary_and_convert_to_regular_posts() {
    let app = app().await;
    let _http = app.scope(async || laravel::http::client::fake().prevent_stray_requests().with(
        "https://publish.x.com/oembed*",
        laravel::http::client::response().json(json!({"author_name":"Tweet Author","html":"<blockquote><p>Tweet &amp; text<br>Second line</p></blockquote>"})),
    )).await;
    let result = tool(&app, "create-post", json!({"title":"Shared tweet","shared_tweet_url":"https://x.com/example/status/123","original_content":true})).await;
    let id = result["post"]["id"].clone();
    assert_eq!(
        result["post"]["shared_tweet_text"],
        "Tweet & text\nSecond line"
    );
    assert_eq!(result["post"]["shared_tweet_author"], "Tweet Author");
    assert_eq!(result["post"]["type"], "tweet");
    assert_eq!(result["post"]["original_content"], false);
    assert_eq!(result["post"]["text"], "");
    tool(
        &app,
        "update-post",
        json!({"id":id,"text":"My **comment**"}),
    )
    .await;
    let result = tool(&app, "update-post", json!({"id":id,"text":null})).await;
    assert_eq!(result["post"]["text"], "");
    assert_eq!(
        tool(&app, "update-post", json!({"id":id,"text":""})).await["post"]["text"],
        ""
    );
    let result = tool(&app,"update-post",json!({"id":id,"shared_tweet_url":"https://twitter.com/other/status/456","shared_tweet_author":"Manual","shared_tweet_text":"Full long text"})).await;
    assert_eq!(result["post"]["shared_tweet_text"], "Full long text");
    tool_error(
        &app,
        "update-post",
        json!({"id":id,"shared_tweet_url":null}),
    )
    .await;
    assert_eq!(
        tool(
            &app,
            "update-post",
            json!({"id":id,"shared_tweet_url":null,"text":"Regular body"})
        )
        .await["post"]["type"],
        "link"
    );
}

#[tokio::test]
async fn private_feeds_upsert_filter_and_preserve_history_and_baselines() {
    let app = app().await;
    let result = tool(&app,"save-monitored-feed",json!({"name":"Example","url":"https://example.test/feed","type":"blog","baseline_before":"2026-01-02T11:00:00+02:00"})).await;
    let id = result["feed"]["id"].clone();
    assert_eq!(
        result["feed"]["baseline_before"],
        "2026-01-02T09:00:00.000000Z"
    );
    assert_eq!(result["feed"]["enabled"], true);
    assert!(result["feed"].get("url_hash").is_none());
    assert_eq!(
        tool(
            &app,
            "save-monitored-feed",
            json!({"url":"https://example.test/feed","name":"Renamed"})
        )
        .await["feed"]["id"],
        id
    );
    tool(
        &app,
        "record-feed-check",
        json!({"feed_id":id,"items":[{"identifier":"one","url":"https://example.test/one"}]}),
    )
    .await;
    tool(
        &app,
        "save-monitored-feed",
        json!({"id":id,"url":"https://example.test/corrected","type":"podcast","enabled":false}),
    )
    .await;
    assert_eq!(
        tool(&app, "list-monitored-feeds", json!({"enabled":true})).await["feeds"],
        json!([])
    );
    let result = tool(
        &app,
        "list-monitored-feeds",
        json!({"enabled":false,"type":"podcast"}),
    )
    .await;
    assert_eq!(result["feeds"][0]["name"], "Renamed");
    assert_eq!(result["feeds"][0]["seen_items_count"], 1);
    assert_eq!(
        result["feeds"][0]["baseline_before"],
        "2026-01-02T09:00:00.000000Z"
    );
    tool_error(
        &app,
        "save-monitored-feed",
        json!({"id":id,"baseline_before":"2026-01-01T00:00:00+00:00"}),
    )
    .await;
    tool(
        &app,
        "save-monitored-feed",
        json!({"name":"Other","url":"https://other.test/feed","type":"blog"}),
    )
    .await;
    tool_error(
        &app,
        "save-monitored-feed",
        json!({"id":id,"url":"https://other.test/feed"}),
    )
    .await;
    assert_eq!(tool(&app, "list-posts", json!({})).await["total"], 0);
}

#[tokio::test]
async fn feed_checks_suppress_backlog_deduplicate_exact_ids_or_urls_and_validate_before_writes() {
    let app = app().await;
    let id = tool(&app,"save-monitored-feed",json!({"name":"Example","url":"https://example.test/feed","type":"blog","baseline_before":"2026-01-02T11:00:00+02:00"})).await["feed"]["id"].clone();
    app.scope(async || {
        // Match the civil timestamp persisted by the PHP app, not a Rust-generated round trip.
        db::table("monitored_feeds")
            .filter(col("id").eq(id.as_i64().unwrap()))
            .update(Values::new().set("baseline_before", "2026-01-02 10:00:00"))
            .await
    })
    .await
    .unwrap();
    let items = json!([
        {"identifier":"old","url":"https://example.test/old","published_at":"2025-12-31T12:00:00+00:00"},
        {"identifier":"boundary","url":"https://example.test/boundary","published_at":"2026-01-02T04:00:00-05:00"},
        {"identifier":"/new/","url":"https://example.test/new","published_at":"2026-01-02T09:00:01+00:00"},
        {"identifier":"changed","url":"https://example.test/new"},
        {"identifier":"/new/","url":"https://example.test/changed"},
        {"identifier":"/NEW/","url":"https://example.test/case-sensitive","published_at":null}
    ]);
    let result = tool(
        &app,
        "record-feed-check",
        json!({"feed_id":id,"items":items}),
    )
    .await;
    assert_eq!(result["new_items"].as_array().unwrap().len(), 2);
    assert_eq!(result["new_items"][0]["identifier"], "/new/");
    assert_eq!(result["new_items"][1]["identifier"], "/NEW/");
    assert_eq!(
        tool(
            &app,
            "record-feed-check",
            json!({"feed_id":id,"items":items})
        )
        .await["new_items"],
        json!([])
    );
    let result = tool(
        &app,
        "list-seen-feed-items",
        json!({"feed_id":id,"per_page":3,"page":2}),
    )
    .await;
    assert_eq!(result["total"], 4);
    assert_eq!(result["items"][0]["identifier"], "old");
    assert!(result["items"][0].get("identifier_hash").is_none());
    for invalid in [
        json!({}),
        json!({"items":[{"identifier":"valid","url":"https://example.test/valid"},{"identifier":"invalid"}]}),
        json!({"items":[{"identifier":"invalid","url":"file:///etc/passwd"}]}),
        json!({"items":[{"identifier":"bad-date","url":"https://example.test/date","published_at":"2026-01-01"}]}),
        json!({"items":[],"error":"Failure"}),
        json!({"error":""}),
        json!({"items":vec![json!({"identifier":"too-many","url":"https://example.test/too-many"});501]}),
        json!({"items":[{"identifier":"valid","url":"https://example.test/valid","unexpected":true}]}),
    ] {
        let mut input = invalid;
        input["feed_id"] = id.clone();
        tool_error(&app, "record-feed-check", input).await;
    }
    assert_eq!(
        tool(&app, "list-seen-feed-items", json!({"feed_id":id})).await["total"],
        4
    );
}

#[tokio::test]
async fn first_nonempty_success_seeds_silently_and_errors_preserve_state_per_source() {
    let app = app().await;
    let id = tool(
        &app,
        "save-monitored-feed",
        json!({"name":"Recovered","url":"https://example.test/feed","type":"podcast"}),
    )
    .await["feed"]["id"]
        .clone();
    let result = tool(
        &app,
        "record-feed-check",
        json!({"feed_id":id,"error":"HTTP 404"}),
    )
    .await;
    assert!(result["feed"]["baseline_before"].is_null());
    assert!(result.get("initialized").is_none());
    assert!(tool(&app,"record-feed-check",json!({"feed_id":id,"items":[]})).await["feed"]["baseline_before"].is_null());
    let items = json!([{"identifier":"seed","url":"https://example.test/seed"}]);
    let result = tool(
        &app,
        "record-feed-check",
        json!({"feed_id":id,"items":items}),
    )
    .await;
    assert_eq!(result["initialized"], true);
    assert_eq!(result["new_items"], json!([]));
    let baseline = result["feed"]["baseline_before"].clone();
    let result = tool(
        &app,
        "record-feed-check",
        json!({"feed_id":id,"error":"Timeout"}),
    )
    .await;
    assert_eq!(result["feed"]["baseline_before"], baseline);
    assert_eq!(result["feed"]["last_error"], "Timeout");
    let result = tool(&app,"record-feed-check",json!({"feed_id":id,"items":[{"identifier":"new","url":"https://example.test/new","published_at":"2030-01-01T00:00:00+00:00"}]})).await;
    assert_eq!(result["new_items"].as_array().unwrap().len(), 1);
    assert!(result["feed"]["last_error"].is_null());
    let other = tool(&app,"save-monitored-feed",json!({"name":"Other","url":"https://other.test/feed","type":"blog","baseline_before":"2020-01-01T00:00:00+00:00"})).await["feed"]["id"].clone();
    assert_eq!(
        tool(
            &app,
            "record-feed-check",
            json!({"feed_id":other,"items":items})
        )
        .await["new_items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn throttles_authenticated_requests_and_disables_mcp_on_readonly_copies() {
    let app = app().await;
    app.travel_to(
        "2026-12-01T12:00:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    )
    .freeze_time();
    for _ in 0..60 {
        rpc(&app, "ping", json!({})).await.assert_ok();
    }
    rpc(&app, "ping", json!({}))
        .await
        .assert_status(429)
        .assert_header("retry-after", "1");
    let copy = app::testing::configure()
        .unwrap()
        .with_env("BLOG_READONLY_COPY", "1")
        .with_config(|config, _| {
            config.database.default = "test".into();
            config
                .database
                .add_connection("test", ConnectionConfig::new("sqlite::memory:"));
        })
        .create();
    copy.post("/mcp/posts")
        .token(TOKEN)
        .json(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .await
        .assert_status(403);
}

#[tokio::test]
async fn tweet_import_failures_leave_no_posts_and_manual_snapshots_skip_x() {
    let app = app().await;
    let _http = app
        .scope(async || {
            laravel::http::client::fake().prevent_stray_requests().with(
                "https://publish.x.com/oembed*",
                laravel::http::client::response().status(503),
            )
        })
        .await;
    tool_error(
        &app,
        "create-post",
        json!({"title":"Unavailable","shared_tweet_url":"https://x.com/example/status/123"}),
    )
    .await;
    tool_error(
        &app,
        "create-post",
        json!({"title":"Bad URL","shared_tweet_url":"https://attacker.test/example/status/123"}),
    )
    .await;
    assert_eq!(tool(&app, "list-posts", json!({})).await["total"], 0);
    let result = tool(&app, "create-post", json!({"title":"Manual snapshot","shared_tweet_url":"https://x.com/example/status/123","shared_tweet_author":"Author","shared_tweet_text":"Full text"})).await;
    assert_eq!(result["post"]["shared_tweet_text"], "Full text");
}

#[tokio::test]
async fn committed_post_writes_return_success_when_the_queue_table_is_missing() {
    let app = app_with_database("sqlite::memory:", |config| {
        config.set(app::config::services::ImageConfig {
            enabled: true,
            reconcile: false,
            cloudflare_account: "fixture-account".into(),
            cloudflare_token: "fixture-capture-token".into(),
        });
    })
    .await;
    committed_writes_with_missing_queue(&app).await;
}

async fn committed_writes_with_missing_queue(app: &Application) {
    app.scope(async || db::default_connection()?.schema().drop("rust_jobs").await)
        .await
        .unwrap();
    let initial = tool(app, "list-posts", json!({})).await["total"]
        .as_u64()
        .unwrap();
    for arguments in [
        json!({"title":"Unscheduled original draft","text":"Original **body**","published":false,"publish_date":null,"send_automated_tweet":false,"original_content":true}),
        json!({"title":"Community link","text":"Link commentary","external_url":"https://example.test/article","tags":["rust"]}),
        json!({"title":"Shared tweet","shared_tweet_url":"https://x.com/example/status/123","shared_tweet_author":"Author","shared_tweet_text":"Snapshot"}),
    ] {
        let response = rpc(
            app,
            "tools/call",
            json!({"name":"create-post","arguments":arguments}),
        )
        .await;
        let saved = tool(app, "list-posts", json!({"search":arguments["title"]})).await;
        assert_eq!(
            saved["total"], 1,
            "the insert committed even if its callback failed"
        );
        response
            .assert_ok()
            .assert_reported::<db::AfterCommitError>();
        let result = response.json()["result"].clone();
        assert_eq!(result["isError"], false, "{result}");
        assert_eq!(result["structuredContent"]["post"], saved["posts"][0]);
        assert_eq!(
            serde_json::from_str::<Value>(result["content"][0]["text"].as_str().unwrap()).unwrap(),
            result["structuredContent"]
        );
        let id = result["structuredContent"]["post"]["id"].clone();
        let updated = tool(
            app,
            "update-post",
            json!({"id":id,"title":"Updated saved post","published":true}),
        )
        .await;
        assert_eq!(updated["post"]["title"], "Updated saved post");
        assert_eq!(updated["post"]["published"], true);
        assert_eq!(tool(app, "get-post", json!({"id":id})).await, updated);
        assert_eq!(
            tool(app, "delete-post", json!({"id":id,"confirm":true})).await,
            json!({"deleted_post_id":id})
        );
        assert_eq!(tool(app, "list-posts", json!({})).await["total"], initial);
    }
    tool_error(
        app,
        "create-post",
        json!({"title":"Rejected before commit"}),
    )
    .await;
    assert_eq!(tool(app, "list-posts", json!({})).await["total"], initial);
    app.scope(async || db::default_connection()?.schema().drop("taggables").await)
        .await
        .unwrap();
    tool_error(
        app,
        "create-post",
        json!({"title":"Resource fails before commit","text":"Must roll back"}),
    )
    .await;
    assert_eq!(
        app.scope(async || app::models::Post::query().count().await)
            .await
            .unwrap(),
        initial,
        "response-building failures must roll back, not return success for an incomplete write"
    );
}

#[tokio::test]
#[ignore = "requires BLOG_TEST_MYSQL_URL pointing at an empty disposable local database"]
async fn all_nine_tools_work_with_the_original_php_mysql_schema_and_existing_rows() {
    let url = std::env::var("BLOG_TEST_MYSQL_URL").expect("set the disposable database URL");
    let parsed = url::Url::parse(&url).unwrap();
    assert_eq!(parsed.host_str(), Some("127.0.0.1"));
    assert!(parsed.path().starts_with("/freek_migration_test"));
    let app = app_with_database(&url, |config| {
        config.set(app::config::services::ImageConfig {
            enabled: true,
            reconcile: false,
            cloudflare_account: "fixture-account".into(),
            cloudflare_token: "fixture-capture-token".into(),
        });
    })
    .await;
    app.travel_to(
        "2026-01-02T09:00:00Z"
            .parse::<laravel::time::Timestamp>()
            .unwrap(),
    )
    .freeze_time();
    let post = tool(
        &app,
        "create-post",
        json!({"title":"MySQL MCP draft","text":"Original **body**","tags":["php"]}),
    )
    .await;
    let id = post["post"]["id"].clone();
    assert_eq!(
        tool(&app, "get-post", json!({"id":id})).await["post"]["published"],
        false
    );
    assert_eq!(
        tool(&app, "list-posts", json!({"tag":"php"})).await["total"],
        1
    );
    assert_eq!(
        tool(
            &app,
            "update-post",
            json!({"id":id,"title":"Edited MySQL MCP draft"})
        )
        .await["post"]["text"],
        "Original **body**"
    );
    assert_eq!(
        tool(&app, "delete-post", json!({"id":id,"confirm":true})).await["deleted_post_id"],
        id
    );
    let feed = tool(
        &app,
        "save-monitored-feed",
        json!({"name":"Imported PHP baseline","url":"https://example.test/feed","type":"blog"}),
    )
    .await;
    let id = feed["feed"]["id"].clone();
    app.scope(async || {
        db::table("monitored_feeds")
            .filter(col("id").eq(id.as_i64().unwrap()))
            .update(Values::new().set("baseline_before", "2026-01-02 10:00:00"))
            .await
    })
    .await
    .unwrap();
    assert_eq!(
        tool(&app, "list-monitored-feeds", json!({})).await["feeds"][0]["baseline_before"],
        "2026-01-02T09:00:00.000000Z"
    );
    let items = json!([
        {"identifier":"old","url":"https://example.test/old","published_at":"2026-01-02T09:00:00+00:00"},
        {"identifier":"new","url":"https://example.test/new","published_at":"2026-01-02T09:00:01+00:00"}
    ]);
    let result = tool(
        &app,
        "record-feed-check",
        json!({"feed_id":id,"items":items}),
    )
    .await;
    assert_eq!(result["new_items"].as_array().unwrap().len(), 1);
    assert_eq!(result["new_items"][0]["identifier"], "new");
    assert_eq!(
        tool(
            &app,
            "record-feed-check",
            json!({"feed_id":id,"items":items})
        )
        .await["new_items"],
        json!([])
    );
    assert_eq!(
        tool(&app, "list-seen-feed-items", json!({"feed_id":id})).await["total"],
        2
    );
    published_dates_survive_edits(&app).await;
    committed_writes_with_missing_queue(&app).await;
}
