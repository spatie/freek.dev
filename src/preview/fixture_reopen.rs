use std::collections::BTreeSet;

use laravel::db::sqlx::AssertSqlSafe;
use laravel::{console::Console, db};
use sha2::{Digest, Sha256};

pub(crate) const APP_URL: &str =
    "https://freek-dev-rust-private-blog-checkpoint-rw3phi.laravel.cloud";
pub(crate) const DATABASE: &str = "freek_migration_test_cloud";
const CLUSTER: &str = "db-a35a0020-6b68-4cf9-8516-c3ce3350cc03";
pub(crate) const TABLES: &str = "ads cache cache_locks failed_jobs job_batches links login_attempts media migrations monitored_feeds monitored_scheduled_task_log_items monitored_scheduled_tasks newsletter_campaigns newsletter_testimonials password_reset_tokens password_resets personal_access_tokens posts redirects response_cache seen_feed_items sessions site_search_configs site_search_documents taggables tags talks users videos webhook_calls rust_cache rust_cache_locks rust_edge_invalidations rust_post_image_requests rust_jobs rust_failed_jobs rust_job_batches rust_job_batch_jobs rust_sessions rust_monitored_scheduled_tasks rust_monitored_scheduled_task_log_items suspicious_login_attempts site_search_pages site_search_terms site_search_metadata site_search_fulltext rust_copy_preview_state rust_copy_transfers";
// Source DDL owns the PHP tables; native migrations 000000/000001/000003 own their
// Rust counterparts. Both rate limiters keep counters in their cache store, not login history.
// Durable accounts, API tokens, security history, schedule definitions and content are not runtime.
pub(crate) const RUNTIME_TABLES: [&str; 17] = [
    "cache",
    "cache_locks",
    "response_cache",
    "rust_cache",
    "rust_cache_locks",
    "rust_edge_invalidations",
    "rust_post_image_requests",
    "sessions",
    "rust_sessions",
    "failed_jobs",
    "job_batches",
    "rust_job_batch_jobs",
    "rust_jobs",
    "rust_failed_jobs",
    "rust_job_batches",
    "password_resets",
    "password_reset_tokens",
];
const MIGRATIONS: [&str; 11] = [
    "2026_11_30_000000_create_rust_sessions",
    "2026_11_30_000001_create_rust_queues",
    "2026_11_30_000002_create_native_package_storage",
    "2026_11_30_000003_create_rust_cache",
    "2026_11_30_000004_create_rust_schedule_monitor",
    "2026_11_30_000005_upgrade_rust_schedule_monitor",
    "2026_12_01_000006_upgrade_native_login_history",
    "2026_12_01_000007_create_copy_preview_state",
    "2026_12_01_000008_upgrade_native_search",
    "2026_12_02_000009_create_edge_invalidations",
    "2026_12_02_000010_create_post_image_requests",
];

#[derive(Debug)]
struct FixtureRejection(&'static str);

impl std::fmt::Display for FixtureRejection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for FixtureRejection {}

pub(crate) fn require(condition: bool, message: &'static str) -> laravel::Result<()> {
    if !condition {
        return Err(laravel::Error::new(500, FixtureRejection(message)));
    }
    Ok(())
}

#[laravel::console::command("fixtures:reopen-preview")]
pub async fn reopen(console: &mut Console) -> laravel::Result<()> {
    run(console, false).await
}

#[laravel::console::command("fixtures:reset-preview")]
pub async fn reset(console: &mut Console) -> laravel::Result<()> {
    run(console, true).await
}

async fn run(console: &mut Console, reset: bool) -> laravel::Result<()> {
    verify_and_reopen(console, reset).await.map_err(|error| {
        // Only our compile-time rejection text is printable, never database messages or values.
        let reason = error.downcast_ref::<FixtureRejection>().map_or(
            "Database/configuration operation failed at the last reported check",
            |rejection| rejection.0,
        );
        laravel::Error::msg(format!("Fixture preview remains closed: {reason}"))
    })?;
    console.info(if reset {
        "Reset isolated fixture data and reseeded app-owned posts/tags; verified migrations, fixture content and idle copy ownership before atomically reopening."
    } else {
        "Verified existing synthetic fixtures, empty copy ledger, idle restore locks and native migrations; sanitized fixture secrets/runtime state and atomically reopened the isolated preview. No fixtures reset or reseeded."
    });
    Ok(())
}

async fn verify_and_reopen(console: &mut Console, reset: bool) -> laravel::Result<()> {
    let config = laravel::config();
    require(
        crate::preview::copy_preview::enabled() && config.app.url == APP_URL,
        "Not the exact isolated read-only preview",
    )?;
    crate::preview::copy_preview::validate(&config)?;
    let configured = config.database.connections.get(&config.database.default);
    require(
        configured.is_some_and(|connection| {
            matches!(&connection.source, laravel::config::database::Source::Url(value)
                if url::Url::parse(value).ok().is_some_and(|url|
                    url.scheme() == "mysql" && url.path() == format!("/{DATABASE}")))
                && connection.read.is_none()
                && connection.write.is_none()
        }),
        "Not the exact isolated database configuration",
    )?;
    // This is the application's normal configured connection: no replacement client or TLS options.
    let connection = db::default_connection()?;
    require(connection.driver_name() == "MySQL", "MySQL required")?;
    let mut tx = connection.begin().await?;
    let database: Option<String> = tx.query("SELECT DATABASE()").scalar().await?;
    require(database.as_deref() == Some(DATABASE), "Database mismatch")?;
    let ready = tx
        .query("SELECT ready FROM rust_copy_preview_state WHERE id=1 FOR UPDATE")
        .scalar::<bool>()
        .await?;
    require(ready == Some(false), "Readiness must already be closed")?;
    console.info("Exact read-only target verified; exclusive closed-readiness lock acquired.");

    // Importers must acquire this same row before inserting their durable transfer ID or writing
    // content. Refuse both historical/partial attempts and an owner waiting on our row lock.
    verify_no_copy(&mut tx, console).await?;
    console.info("Checking schema executables and transactional table engines.");
    for sql in [
        "SELECT COUNT(*) FROM information_schema.triggers WHERE trigger_schema=DATABASE()",
        "SELECT COUNT(*) FROM information_schema.routines WHERE routine_schema=DATABASE()",
        "SELECT COUNT(*) FROM information_schema.events WHERE event_schema=DATABASE()",
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema=DATABASE() AND (table_type<>'BASE TABLE' OR engine<>'InnoDB')",
    ] {
        require(
            tx.query(sql).scalar::<i64>().await? == Some(0),
            "Unexpected executable or nontransactional schema state",
        )?;
    }
    let rows = tx
        .query("SELECT table_name AS fixture_table FROM information_schema.tables WHERE table_schema=DATABASE()")
        .select()
        .await?;
    let mut tables = BTreeSet::new();
    for row in rows {
        tables.insert(row.try_get::<String>("fixture_table")?);
    }
    let mut expected: BTreeSet<_> = TABLES.split_whitespace().map(String::from).collect();
    // Only older fixture builds have the history table retained by the native upgrade.
    // It must be empty, like every other authentication/history table checked below.
    if tables.contains("suspicious_login_attempts_v1") {
        expected.insert("suspicious_login_attempts_v1".into());
    }
    if tables != expected {
        let missing: Vec<_> = expected.difference(&tables).cloned().collect();
        console.info(format!(
            "Table inventory rejected: missing known tables [{}]; unrecognized table count {}.",
            missing.join(", "),
            tables.difference(&expected).count()
        ));
    }
    require(tables == expected, "Unexpected fixture table inventory")?;
    let pending_reset_tokens = tx
        .query("SELECT COUNT(*) FROM password_reset_tokens")
        .scalar::<i64>()
        .await?
        .ok_or_else(|| {
            laravel::Error::new(500, FixtureRejection("Reset-token aggregate unavailable"))
        })?;
    console.info(format!(
        "Isolated reset-token rows awaiting approved sanitation={pending_reset_tokens}; readiness=false."
    ));
    let mut reset_tokens = 0;
    let mut fixture_reset_counts = Vec::new();
    if reset {
        require(
            tx.query("SELECT COUNT(*) FROM rust_copy_preview_state")
                .scalar::<i64>()
                .await?
                == Some(1),
            "Ambiguous readiness state",
        )?;
        verify_migrations(&mut tx).await?;
        // Preserve schema/ledger/guard rows. Delete known FK children first without disabling
        // constraints; all data removal and reseeding rolls back if any later check fails.
        let children = [
            "links",
            "posts",
            "taggables",
            "seen_feed_items",
            "monitored_scheduled_task_log_items",
            "rust_monitored_scheduled_task_log_items",
            "rust_job_batch_jobs",
        ];
        let ordered = children.into_iter().chain(
            tables
                .iter()
                .map(String::as_str)
                .filter(|table| !children.contains(table)),
        );
        for table in ordered {
            if matches!(
                table,
                "migrations" | "rust_copy_preview_state" | "rust_copy_transfers"
            ) {
                continue;
            }
            let removed = tx
                .query(AssertSqlSafe(format!("DELETE FROM `{table}`")))
                .delete()
                .await?;
            if table == "password_reset_tokens" {
                reset_tokens += removed;
            }
            fixture_reset_counts.push(format!("{table}={removed}"));
        }
        crate::preview::fixtures::seed_cloud_preview(&mut tx).await?;
    }
    console.info("Checking required-empty accounts, durable authentication/history and other content tables.");
    for table in &tables {
        if RUNTIME_TABLES.contains(&table.as_str())
            || matches!(
                table.as_str(),
                "posts" | "tags" | "taggables" | "migrations" | "rust_copy_preview_state"
            )
        {
            continue;
        }
        // The table name comes only from the exact, compile-time inventory above.
        let count: Option<i64> = tx
            .query(AssertSqlSafe(format!("SELECT COUNT(*) FROM `{table}`")))
            .scalar()
            .await?;
        if count != Some(0) {
            console.info(format!("Required-empty fixture table rejected: {table}."));
        }
        require(count == Some(0), "Nonfixture or executable state exists")?;
    }
    require(
        tx.query("SELECT COUNT(*) FROM rust_copy_preview_state")
            .scalar::<i64>()
            .await?
            == Some(1),
        "Ambiguous readiness state",
    )?;
    console.info("Checking exact source and native migration ledger.");
    verify_migrations(&mut tx).await?;
    console.info(
        "Empty copy state, transactional schema inventory and native migration ledger verified.",
    );
    verify_posts(&mut tx).await?;
    verify_tags(&mut tx).await?;
    console.info(
        "Exact synthetic post bodies and tag relations verified; no accounts or other content.",
    );
    for (table, column) in [
        ("suspicious_login_attempts", "observed_at"),
        ("rust_monitored_scheduled_tasks", "last_pinged_at"),
        ("rust_monitored_scheduled_tasks", "registered_on_oh_dear_at"),
        ("rust_monitored_scheduled_task_log_items", "output"),
        ("site_search_metadata", "document"),
    ] {
        require(
            tx.schema().has_column(table, column).await?,
            "Native schema upgrade missing",
        )?;
    }
    // Only this finite runtime inventory is disposable, after all fixture and ownership gates.
    // DELETE (not TRUNCATE) keeps every removal atomic with secret rotation and readiness.
    let mut runtime_counts = Vec::new();
    for table in RUNTIME_TABLES {
        let removed = tx
            .query(AssertSqlSafe(format!("DELETE FROM `{table}`")))
            .delete()
            .await?;
        if table == "password_reset_tokens" {
            reset_tokens += removed;
        }
        runtime_counts.push(format!("{table}={removed}"));
        require(
            tx.query(AssertSqlSafe(format!("SELECT COUNT(*) FROM `{table}`")))
                .scalar::<i64>()
                .await?
                == Some(0),
            "Runtime sanitation failed",
        )?;
    }
    tx.query("UPDATE posts SET preview_secret=UPPER(SHA2(RANDOM_BYTES(32),256))")
        .update()
        .await?;
    require(
        tx.query("SELECT COUNT(*) FROM posts WHERE preview_secret NOT REGEXP '^[A-F0-9]{64}$'")
            .scalar::<i64>()
            .await?
            == Some(0),
        "Fixture secret sanitation failed",
    )?;
    verify_no_copy(&mut tx, console).await?;
    tx.query("UPDATE rust_copy_preview_state SET ready=TRUE WHERE id=1 AND ready=FALSE")
        .update()
        .await?;
    tx.commit().await?;
    if reset {
        console.info(format!(
            "Committed isolated fixture reset rows removed: {}.",
            fixture_reset_counts.join(", ")
        ));
    }
    console.info(format!(
        "Committed isolated runtime rows removed: {}.",
        runtime_counts.join(", ")
    ));
    console.info(format!(
        "Committed isolated preview sanitation: reset tokens removed={reset_tokens}; reset tokens remaining=0; readiness=true."
    ));
    Ok(())
}

pub(crate) async fn verify_no_copy(
    tx: &mut db::AnyTransaction<'_>,
    console: &mut Console,
) -> laravel::Result<()> {
    console.info("Checking empty copy transfer ledger.");
    require(
        tx.query("SELECT COUNT(*) FROM rust_copy_transfers")
            .scalar::<i64>()
            .await?
            == Some(0),
        "Copy ledger is not empty",
    )?;
    console.info("Checking canonical and private restore advisory locks are idle.");
    for host in [
        format!("{CLUSTER}.eu-central-1.public.db.laravel.cloud"),
        format!("{CLUSTER}.eu-central-1.db.laravel.cloud"),
    ] {
        let identity = format!("{host}:3306/{DATABASE}");
        let lock = format!(
            "freek-copy:{}",
            &hex::encode(Sha256::digest(identity.as_bytes()))[..40]
        );
        require(
            tx.query("SELECT IS_FREE_LOCK(?)")
                .bind(lock)
                .scalar::<i64>()
                .await?
                == Some(1),
            "Restore is active or pending",
        )?;
    }
    Ok(())
}

pub(crate) async fn verify_migrations(tx: &mut db::AnyTransaction<'_>) -> laravel::Result<()> {
    let mut expected: BTreeSet<String> = include_str!("../../database/source/mysql-schema.sql")
        .lines()
        .filter(|line| line.starts_with("INSERT INTO `migrations`"))
        .filter_map(|line| line.split('\'').nth(1).map(String::from))
        .collect();
    expected.extend(MIGRATIONS.map(String::from));
    let rows = tx
        .query("SELECT migration FROM migrations FOR UPDATE")
        .select()
        .await?;
    require(rows.len() == expected.len(), "Migration inventory differs")?;
    for row in rows {
        require(
            expected.remove(&row.try_get::<String>("migration")?),
            "Unknown migration",
        )?;
    }
    require(expected.is_empty(), "Pending native migration")
}

pub(crate) async fn verify_posts(tx: &mut db::AnyTransaction<'_>) -> laravel::Result<()> {
    let rows = tx
        .query("SELECT * FROM posts ORDER BY id FOR UPDATE")
        .select()
        .await?;
    require(rows.len() == 3, "Fixture post inventory differs")?;
    for (row, (id, title, original, html)) in rows.iter().zip(crate::preview::fixtures::CLOUD_POSTS)
    {
        require(
            row.try_get::<i64>("id")? == id
                && row.try_get::<String>("title")? == title
                && row.try_get::<String>("slug")? == format!("fixture-{id}")
                && row.try_get::<String>("text")? == html
                && row.try_get::<String>("html")? == html
                && row.try_get::<bool>("published")?
                && !row.try_get::<bool>("archived")?
                && row.try_get::<bool>("original_content")? == original
                && !row.try_get::<bool>("tweet_sent")?
                && !row.try_get::<bool>("toot_sent")?
                && row.try_get::<String>("author")? == "Freek Van der Herten"
                && row
                    .try_get::<laravel::time::civil::DateTime>("publish_date")?
                    .to_string()
                    == "2026-11-30T12:00:00",
            "Synthetic post provenance differs",
        )?;
        for column in [
            "embedding",
            "external_url",
            "tweet_url",
            "submitted_by_user_id",
            "series_slug",
            "author_twitter_handle",
            "related_post_ids",
            "shared_tweet_url",
            "shared_tweet_text",
            "shared_tweet_author",
        ] {
            require(
                row.try_get::<Option<String>>(column)?.is_none(),
                "Unexpected post content or relation",
            )?;
        }
    }
    Ok(())
}

pub(crate) async fn verify_tags(tx: &mut db::AnyTransaction<'_>) -> laravel::Result<()> {
    let rows = tx
        .query("SELECT * FROM tags ORDER BY id FOR UPDATE")
        .select()
        .await?;
    require(rows.len() == 3, "Fixture tag inventory differs")?;
    for (row, (id, name)) in rows
        .iter()
        .zip([(1_i64, "laravel"), (2, "php"), (3, "architecture")])
    {
        require(
            row.try_get::<i64>("id")? == id && row.try_get::<Option<String>>("type")?.is_none(),
            "Fixture tag identity differs",
        )?;
        for column in ["name", "slug"] {
            let value: serde_json::Value = serde_json::from_str(&row.try_get::<String>(column)?)?;
            require(
                value == serde_json::json!({"en":name}),
                "Fixture tag content differs",
            )?;
        }
    }
    let rows = tx
        .query("SELECT * FROM taggables ORDER BY taggable_id,tag_id FOR UPDATE")
        .select()
        .await?;
    require(rows.len() == 4, "Fixture tag relation inventory differs")?;
    for (row, (post, tag)) in rows.iter().zip([(1_i64, 1_i64), (1, 2), (2, 2), (3, 3)]) {
        require(
            row.try_get::<i64>("taggable_id")? == post
                && row.try_get::<i64>("tag_id")? == tag
                && row.try_get::<String>("taggable_type")? == "App\\Models\\Post",
            "Fixture tag relation differs",
        )?;
    }
    Ok(())
}
