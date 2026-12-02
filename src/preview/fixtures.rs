use laravel::console::Console;
use laravel::db;
use laravel::model::create;
use laravel::time::{Timestamp, civil::DateTime};
use spatie_tags::{HasTags, Tags};

use crate::{console::migrate_post_images::schema as post_image_requests, models::Post};

#[path = "../../database/migrations/2026_12_01_000007_create_copy_preview_state.rs"]
mod copy_state;
#[path = "../../database/migrations/2026_12_02_000009_create_edge_invalidations.rs"]
mod edge_invalidations;
#[path = "../../database/migrations/2026_11_30_000003_create_rust_cache.rs"]
mod native_cache;
#[path = "../../database/migrations/2026_11_30_000004_create_rust_schedule_monitor.rs"]
mod native_monitor;
#[path = "../../database/migrations/2026_11_30_000002_create_native_package_storage.rs"]
mod native_packages;
#[path = "../../database/migrations/2026_11_30_000001_create_rust_queues.rs"]
mod native_queue;
#[path = "../../database/migrations/2026_11_30_000000_create_rust_sessions.rs"]
mod native_sessions;

#[laravel::console::command("flare:test-isolated")]
pub async fn flare_test(console: &mut Console) -> u8 {
    let config = laravel::config();
    if !crate::preview::copy_preview::enabled()
        || config.app.url != crate::preview::fixture_reopen::APP_URL
        || std::env::var("FLARE_ENVIRONMENT").as_deref() != Ok("freek-dev-rust-isolated")
    {
        console.error("Flare test requires the isolated read-only application");
        return 1;
    }
    let error = std::io::Error::other("Freek.dev Rust isolated Laravel Cloud integration test");
    let Some(id) = flareapp::report_error(&error) else {
        console.error("Flare client did not queue the test report");
        return 1;
    };
    let drained = flareapp::flush(std::time::Duration::from_secs(30));
    console.info(format!(
        "Flare test tracking UUID: {id}; queue drained: {drained}"
    ));
    // Queue drain is not delivery acceptance; verify the SDK's HTTP response separately.
    u8::from(!drained)
}

async fn migrate_storage(connection: db::AnyConnection) -> laravel::Result<()> {
    let mut transaction = connection.begin().await?;
    native_sessions::migrate(&mut transaction).await?;
    native_queue::migrate(&mut transaction).await?;
    native_cache::migrate(&mut transaction).await?;
    edge_invalidations::migrate(&mut transaction).await?;
    post_image_requests::migrate(&mut transaction).await?;
    copy_state::migrate(&mut transaction).await?;
    transaction
        .query("UPDATE rust_copy_preview_state SET ready = TRUE WHERE id = 1")
        .update()
        .await?;
    transaction.commit().await?;
    native_packages::migrate(&connection).await?;
    native_monitor::migrate(&connection).await?;
    Ok(())
}

pub async fn schema() -> laravel::Result<()> {
    let connection = db::default_connection()?;
    connection
        .schema()
        .create("posts", |table| {
            table.id();
            table.string("title");
            table.string("slug");
            table.text("text").nullable();
            table.text("html").nullable();
            table.string("author").default("Freek Van der Herten");
            table.date_time("publish_date").nullable();
            table.boolean("published").default(false);
            table.boolean("archived").default(false);
            table.boolean("original_content").default(false);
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
            table.json("embedding").nullable();
            table.json("related_post_ids").nullable();
            table.string("preview_secret");
            table.timestamps();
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
    connection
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
    connection
        .schema()
        .create("ads", |table| {
            table.id();
            table.text("text");
            table.text("html").nullable();
            table.string("display_on_url").nullable();
            table.date("starts_at");
            table.date("ends_at");
            table.timestamps();
        })
        .await?;
    connection
        .schema()
        .create("newsletter_testimonials", |table| {
            table.id();
            table.text("text");
            table.string("author_name");
            table.string("author_title").nullable();
            table.string("author_url").nullable();
            table.string("avatar_url").nullable();
            table.boolean("is_active").default(true);
            table.integer("sort_order").default(0);
            table.timestamps();
        })
        .await?;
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
    let mut transaction = connection.begin().await?;
    spatie_tags::migrate(&mut transaction).await?;
    transaction.commit().await?;
    connection
        .schema()
        .create("redirects", |table| {
            table.id();
            table.string("old_url");
            table.string("new_url");
            table.timestamps();
        })
        .await?;
    migrate_storage(connection).await?;
    Ok(())
}

#[laravel::console::command("fixtures:create")]
pub async fn fixture_command(console: &mut Console) -> laravel::Result<()> {
    laravel::abort_unless(laravel::config().app.env.is_local(), 403)?;
    laravel::abort_unless(db::default_connection()?.driver_name() == "SQLite", 403)?;
    schema().await?;
    let password = laravel::hash::PasswordHash::from(
        "$2y$04$nBQavgW9Ti7CyzTmo3vWFuVK7bDQVUb8vjGT4OtWEq1OG7iTXX3nq",
    );
    create!(crate::models::User {
        name: "Preview reader",
        email: "reader@example.test",
        password,
        email_verified_at: Timestamp::now(),
        admin: false,
    })
    .await?;
    seed_posts().await?;
    console.info("Created disposable SQLite fixture schema, three posts, and reader@example.test (password: fixture-password); no production migrations ran.");
    Ok(())
}

#[laravel::console::command("fixtures:cloud")]
pub async fn cloud_command(console: &mut Console) -> laravel::Result<()> {
    let connection = db::default_connection()?;
    laravel::abort_unless(
        std::env::var("BLOG_CLOUD_FIXTURES").as_deref() == Ok("1")
            && std::env::var("LARAVEL_CLOUD").as_deref() == Ok("1")
            && connection.driver_name() == "MySQL",
        403,
    )?;
    let name: Option<String> = connection.query("SELECT DATABASE()").scalar().await?;
    laravel::abort_unless(name.as_deref() == Some("freek_migration_test_cloud"), 403)?;
    let tables: Option<i64> = connection
        .query("SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = DATABASE()")
        .scalar()
        .await?;
    // The retained source dump contains DROP statements: never import into a populated database.
    laravel::abort_unless(tables == Some(0), 409)?;
    connection
        .query(include_str!("../../database/source/mysql-schema.sql"))
        .unprepared()
        .await?;
    connection
        .query(include_str!(
            "../../tests/fixtures/mysql-source-additions.sql"
        ))
        .unprepared()
        .await?;
    migrate_storage(connection).await?;
    seed_posts().await?;
    console.info("Created empty-database-only Cloud fixtures: original MySQL schema, native storage and three synthetic posts; no user accounts.");
    Ok(())
}

pub(crate) const CLOUD_POSTS: [(i64, &str, bool, &str); 3] = [
    (
        1,
        "A better way to work with your Laravel application",
        true,
        "<p>This is disposable editorial content for the private migration preview. It exercises the existing blog layout without copying or reading production records.</p>\n<h2>Keep the useful parts</h2>\n<p>The blog brings together things learned while building applications, maintaining open source packages, and helping other developers.</p>\n<pre><code>php artisan test</code></pre>",
    ),
    (
        2,
        "Small improvements that make a difference",
        false,
        "<p>A useful article from the community about making day-to-day development a little easier.</p>",
    ),
    (
        3,
        "What I learned from maintaining open source",
        true,
        "<p>Good tools grow from real problems. A short collection of lessons about keeping packages useful and approachable.</p>",
    ),
];

pub(crate) async fn seed_cloud_preview(tx: &mut db::AnyTransaction<'_>) -> laravel::Result<()> {
    for (id, title, original, html) in CLOUD_POSTS {
        tx.query("INSERT INTO posts (id,title,slug,text,html,published,archived,original_content,author,publish_date,preview_secret) VALUES (?,?,?,?,?,TRUE,FALSE,?,'Freek Van der Herten','2026-11-30 12:00:00',UPPER(SHA2(RANDOM_BYTES(32),256)))")
            .bind(id)
            .bind(title)
            .bind(format!("fixture-{id}"))
            .bind(html)
            .bind(html)
            .bind(original)
            .insert()
            .await?;
    }
    for (id, name) in [(1_i64, "laravel"), (2, "php"), (3, "architecture")] {
        let translation = serde_json::json!({"en":name}).to_string();
        tx.query("INSERT INTO tags (id,name,slug) VALUES (?,?,?)")
            .bind(id)
            .bind(&translation)
            .bind(&translation)
            .insert()
            .await?;
    }
    for (post, tag) in [(1_i64, 1_i64), (1, 2), (2, 2), (3, 3)] {
        tx.query("INSERT INTO taggables (tag_id,taggable_type,taggable_id) VALUES (?,?,?)")
            .bind(tag)
            .bind("App\\Models\\Post")
            .bind(post)
            .insert()
            .await?;
    }
    Ok(())
}

async fn seed_posts() -> laravel::Result<()> {
    for (id, title, original, html) in CLOUD_POSTS {
        create!(Post {
            id,
            title,
            slug: format!("fixture-{id}"),
            text: html,
            html,
            published: true,
            archived: false,
            original_content: original,
            publish_date: "2026-11-30T12:00:00".parse::<DateTime>()?,
            preview_secret: "local-fixture-only",
        })
        .await?;
    }
    let tags = Tags::new("en")?;
    for (id, names) in [
        (1, vec!["laravel", "php"]),
        (2, vec!["php"]),
        (3, vec!["architecture"]),
    ] {
        if let Some(post) = Post::query().find(id).await? {
            post.taggable().sync_names(&tags, &names, None).await?;
        }
    }
    Ok(())
}
