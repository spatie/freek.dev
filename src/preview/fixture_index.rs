use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use laravel::db::sqlx::AssertSqlSafe;
use laravel::{console::Console, db};
use spatie_crawler::{FetchRequest, Fetcher, HttpFetcher, ResponseBodyPolicy};
use spatie_site_search::{DefaultIndexer, Hit, SearchConfig, SiteSearch, drivers::Driver};

use crate::preview::fixture_reopen::{
    APP_URL, DATABASE, RUNTIME_TABLES, TABLES, require, verify_migrations, verify_no_copy,
    verify_posts, verify_tags,
};

const INDEX_TABLES: [&str; 4] = [
    "site_search_pages",
    "site_search_terms",
    "site_search_metadata",
    "site_search_fulltext",
];

#[laravel::console::command("fixtures:index-preview")]
pub async fn run(console: &mut Console) -> laravel::Result<()> {
    let fetcher = HttpFetcher::builder().max_redirects(0).build()?;
    index(console, &fetcher).await.map_err(|_| {
        laravel::Error::msg(
            "Fixture indexing failed; inspect the last check and index before retrying",
        )
    })?;
    console.info("Indexed exactly three own-host synthetic posts; all non-index rows and readiness preserved.");
    Ok(())
}

async fn index(console: &mut Console, fetcher: &impl Fetcher) -> laravel::Result<()> {
    let config = laravel::config();
    require(
        crate::preview::copy_preview::enabled() && config.app.url == APP_URL,
        "Not the exact isolated read-only preview",
    )?;
    crate::preview::copy_preview::validate(&config)?;
    let connection = db::default_connection()?;
    require(connection.driver_name() == "MySQL", "MySQL required")?;
    connection.transaction(async |tx| {
        require(tx.query("SELECT DATABASE()").scalar::<String>().await?.as_deref() == Some(DATABASE), "Database mismatch")?;
        // Importers need this row exclusively. Readers keep using compatible shared locks.
        require(tx.query("SELECT ready FROM rust_copy_preview_state WHERE id=1 LOCK IN SHARE MODE").scalar::<bool>().await? == Some(true), "Preview must already be ready")?;
        verify_no_copy(tx, console).await?;
        for sql in [
            "SELECT COUNT(*) FROM information_schema.triggers WHERE trigger_schema=DATABASE()",
            "SELECT COUNT(*) FROM information_schema.routines WHERE routine_schema=DATABASE()",
            "SELECT COUNT(*) FROM information_schema.events WHERE event_schema=DATABASE()",
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema=DATABASE() AND (table_type<>'BASE TABLE' OR engine<>'InnoDB')",
        ] {
            require(tx.query(sql).scalar::<i64>().await? == Some(0), "Unexpected executable or nontransactional schema")?;
        }
        let tables: BTreeSet<String> = tx.query("SELECT table_name FROM information_schema.tables WHERE table_schema=DATABASE()").select_as::<String>().await?.into_iter().collect();
        let mut expected: BTreeSet<_> = TABLES.split_whitespace().map(String::from).collect();
        if tables.contains("suspicious_login_attempts_v1") { expected.insert("suspicious_login_attempts_v1".into()); }
        require(tables == expected, "Unexpected fixture table inventory")?;
        verify_migrations(tx).await?;
        verify_posts(tx).await?;
        verify_tags(tx).await?;
        require(tx.query("SELECT COUNT(*) FROM posts WHERE preview_secret NOT REGEXP '^[A-F0-9]{64}$'").scalar::<i64>().await? == Some(0), "Unexpected fixture secrets")?;
        let before = snapshot(tx, &tables).await?;
        for (table, rows) in &before {
            if !RUNTIME_TABLES.contains(&table.as_str()) && !matches!(table.as_str(), "posts" | "tags" | "taggables" | "migrations" | "rust_copy_preview_state") {
                require(rows.is_empty(), "Nonfixture account, content or ownership state")?;
            }
        }
        require(before["rust_copy_preview_state"].len() == 1, "Ambiguous readiness state")?;
        console.info("Exact target, schema, synthetic bodies/tags, empty accounts/copy ledger and idle locks verified.");
        let pages = fetch_posts(fetcher).await?;
        let urls: BTreeSet<_> = pages.iter().map(|page| page.url.as_str()).collect();
        for row in tx.query("SELECT index_name,url FROM site_search_pages FOR UPDATE").select().await? {
            require(row.try_get::<String>("index_name")? == "freek" && urls.contains(row.try_get::<String>("url")?.as_str()), "Nonfixture search index exists")?;
        }
        for sql in [
            "SELECT COUNT(*) FROM site_search_metadata m LEFT JOIN site_search_pages p ON p.id=m.id WHERE p.id IS NULL",
            "SELECT COUNT(*) FROM site_search_terms t LEFT JOIN site_search_pages p ON p.id=t.page_id WHERE p.id IS NULL",
            "SELECT COUNT(*) FROM site_search_fulltext f LEFT JOIN site_search_pages p ON p.id=f.id AND p.index_name=f.index_name WHERE p.id IS NULL",
        ] {
            require(tx.query(sql).scalar::<i64>().await? == Some(0), "Unowned search index rows exist")?;
        }
        verify_no_copy(tx, console).await?;
        let search = SiteSearch::new(connection.clone(), "freek")?;
        // The SDK joins this connection's outer transaction using a savepoint.
        search.driver().replace("freek", &pages).await?;
        require(search.driver().document_count("freek").await? == 3, "Incomplete index")?;
        require(search.query("Laravel application", 10).await?.iter().any(|hit| hit.url == format!("{APP_URL}/1-fixture-1")), "Positive fixture query failed")?;
        require(snapshot(tx, &tables).await? == before, "Non-index state changed")?;
        verify_no_copy(tx, console).await?;
        console.info("SDK index replacement and positive fixture query verified; non-index fingerprints unchanged.");
        Ok(())
    }).await
}

async fn fetch_posts(fetcher: &impl Fetcher) -> laravel::Result<Vec<Hit>> {
    let config =
        SearchConfig::new(APP_URL)?.strip_title_suffixes([" - Freek Van der Herten's blog"]);
    let mut pages = Vec::new();
    for (id, title, original, html) in crate::preview::fixtures::CLOUD_POSTS {
        let url = url::Url::parse(&format!("{APP_URL}/{id}-fixture-{id}"))?;
        let response = fetcher
            .fetch(FetchRequest {
                url: url.clone(),
                headers: Default::default(),
                max_bytes: 1_048_576,
                body_policy: ResponseBodyPolicy::Reject,
                timeout: Duration::from_secs(15),
                redirect_policy: Arc::new(|_: &url::Url| false),
            })
            .await?;
        require(
            response.status == 200 && response.final_url == url && response.redirects.is_empty(),
            "Fixture fetch redirected or failed",
        )?;
        require(
            response.content_type().starts_with("text/html"),
            "Expected fixture HTML",
        )?;
        let body = response.text();
        require(body.contains(html), "Served synthetic content differs")?;
        // Explicit internal indexing of these three URLs only. Do not modify the served robots
        // headers, discover links, load assets/scripts, or run the general crawl pipeline.
        let document = DefaultIndexer.html(url.as_str(), &body, &config)?;
        let heading = if original {
            format!("{title} original")
        } else {
            title.to_owned()
        };
        require(
            document.url == url.as_str()
                && document.title == title
                && document.h1.as_deref() == Some(heading.as_str()),
            "Served fixture identity differs",
        )?;
        pages.push(Hit {
            id: format!("fixture-preview-{id}"),
            document,
            score: 0.0,
        });
    }
    Ok(pages)
}

async fn snapshot(
    tx: &mut db::AnyTransaction<'_>,
    tables: &BTreeSet<String>,
) -> laravel::Result<BTreeMap<String, Vec<String>>> {
    let mut snapshot = BTreeMap::new();
    for table in tables
        .iter()
        .filter(|table| !INDEX_TABLES.contains(&table.as_str()))
    {
        let columns = tx.query("SELECT column_name FROM information_schema.columns WHERE table_schema=DATABASE() AND table_name=? ORDER BY ordinal_position")
            .bind(table).select_as::<String>().await?;
        let columns = columns
            .iter()
            .map(|column| format!("HEX(`{}`)", column.replace('`', "``")))
            .collect::<Vec<_>>()
            .join(",");
        let lock = if table == "rust_copy_preview_state" {
            ""
        } else {
            " FOR UPDATE"
        };
        let mut rows = tx
            .query(AssertSqlSafe(format!(
                "SELECT SHA2(JSON_ARRAY({columns}),256) FROM `{table}`{lock}"
            )))
            .select_as::<String>()
            .await?;
        rows.sort();
        snapshot.insert(table.clone(), rows);
    }
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use laravel::config::database::ConnectionConfig;
    use laravel::testing::{MakesConsoleRequests, MakesHttpRequests};
    use spatie_crawler::{FakeFetcher, FakeResponse};

    #[laravel::console::command("test:fixture-index")]
    async fn fake_command(console: &mut Console) -> laravel::Result<()> {
        let fetcher = laravel::container::resolve::<FakeFetcher>().await?;
        index(console, &*fetcher).await
    }

    fn responses(bad_response: bool) -> FakeFetcher {
        let mut fetcher = FakeFetcher::new();
        for (id, title, original, html) in crate::preview::fixtures::CLOUD_POSTS {
            let badge = if original {
                " <span>original</span>"
            } else {
                ""
            };
            let body = format!(
                "<title>{title} - Freek Van der Herten's blog</title><meta name='robots' content='noindex,nofollow'><header data-no-index><h1>Freek.dev</h1></header><main><h1>{title}{badge}</h1>{html}</main><a href='https://outside.invalid/'>Outside</a><img src='https://outside.invalid/asset'>"
            );
            let mut response = FakeResponse::html(body)
                .header("x-robots-tag", "noindex,nofollow")
                .unwrap();
            if bad_response && id == 3 {
                response = response
                    .status(302)
                    .header("location", "https://outside.invalid/")
                    .unwrap();
            }
            fetcher = fetcher.route(format!("{APP_URL}/{id}-fixture-{id}"), response);
        }
        fetcher
    }

    fn application(
        url: &str,
        fetcher: FakeFetcher,
        host: &str,
        copy: bool,
    ) -> laravel::Application {
        let url = url.to_owned();
        let host = host.to_owned();
        crate::configure()
            .unwrap()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_env("BLOG_READONLY_COPY", if copy { "1" } else { "0" })
            .with_config(move |config, _| {
                config.app.url = host.clone();
                config.database.default = "fixture-index".into();
                config
                    .database
                    .add_connection("fixture-index", ConnectionConfig::new(&url));
            })
            .with_services(move |services| {
                services.instance(fetcher.clone());
            })
            .with_commands(|commands, _| {
                commands.add::<fake_command>();
            })
            .create()
    }

    #[tokio::test]
    #[ignore = "invoked by disposable original-DDL fixture test with prepared local MySQL"]
    async fn operator_refuses_drift_then_indexes_only_verified_fixture_pages() {
        let url = std::env::var("BLOG_FIXTURE_INDEX_TEST_MYSQL_URL").unwrap();
        let parsed = url::Url::parse(&url).unwrap();
        assert_eq!(parsed.host_str(), Some("127.0.0.1"));
        assert_eq!(parsed.path(), format!("/{DATABASE}"));
        let renderer = application(&url, responses(false), APP_URL, true);
        let mut served = FakeFetcher::new();
        for (id, _, _, _) in crate::preview::fixtures::CLOUD_POSTS {
            let path = format!("/{id}-fixture-{id}");
            let response = renderer.get(&path).await;
            response.assert_ok();
            served = served.route(
                format!("{APP_URL}{path}"),
                FakeResponse::html(response.text()),
            );
        }
        let app = application(&url, served, APP_URL, true);
        let before = app.scope(async || {
            let connection = db::default_connection()?;
            connection.query("INSERT INTO rust_cache (`key`,value,expiration) VALUES ('index-preservation','untouched','2099-01-01')").insert().await?;
            connection.transaction(async |tx| snapshot(tx, &TABLES.split_whitespace().map(String::from).collect()).await).await
        }).await.unwrap();
        let cases = [
            (
                "UPDATE rust_copy_preview_state SET ready=FALSE",
                "UPDATE rust_copy_preview_state SET ready=TRUE",
            ),
            (
                "INSERT INTO rust_copy_transfers VALUES ('pending-index-copy')",
                "DELETE FROM rust_copy_transfers",
            ),
            (
                "UPDATE posts SET html='ambiguous' WHERE id=1",
                "UPDATE posts SET html=text WHERE id=1",
            ),
            (
                "INSERT INTO users (id,name,email,password) VALUES (1,'Extra','extra@example.invalid','opaque')",
                "DELETE FROM users",
            ),
            (
                "INSERT INTO site_search_metadata VALUES ('unowned','{}')",
                "DELETE FROM site_search_metadata",
            ),
        ];
        for (change, undo) in cases {
            app.scope(async || db::default_connection()?.query(change).statement().await)
                .await
                .unwrap();
            app.command("test:fixture-index").await.assert_failed();
            app.scope(async || {
                assert_eq!(db::table("site_search_pages").count().await?, 0);
                db::default_connection()?.query(undo).statement().await
            })
            .await
            .unwrap();
        }
        application(&url, responses(false), "https://outside.invalid", true)
            .command("test:fixture-index")
            .await
            .assert_failed();
        application(&url, responses(false), APP_URL, false)
            .command("test:fixture-index")
            .await
            .assert_failed();
        application(
            &url.replace(DATABASE, "freek_migration_test_wrong_target"),
            responses(false),
            APP_URL,
            true,
        )
        .command("test:fixture-index")
        .await
        .assert_failed();
        let mut owner = app
            .scope(async || db::default_connection()?.begin().await)
            .await
            .unwrap();
        let identity = format!(
            "db-a35a0020-6b68-4cf9-8516-c3ce3350cc03.eu-central-1.db.laravel.cloud:3306/{DATABASE}"
        );
        use sha2::{Digest, Sha256};
        let lock = format!(
            "freek-copy:{}",
            &hex::encode(Sha256::digest(identity.as_bytes()))[..40]
        );
        assert_eq!(
            owner
                .query("SELECT GET_LOCK(?,0)")
                .bind(&lock)
                .scalar::<i64>()
                .await
                .unwrap(),
            Some(1)
        );
        app.command("test:fixture-index").await.assert_failed();
        owner
            .query("SELECT RELEASE_LOCK(?)")
            .bind(&lock)
            .scalar::<i64>()
            .await
            .unwrap();
        owner.commit().await.unwrap();
        let bad = application(&url, responses(true), APP_URL, true);
        bad.command("test:fixture-index").await.assert_failed();
        app.scope(async || {
            assert_eq!(db::table("site_search_pages").count().await?, 0);
            Ok::<_, laravel::Error>(())
        })
        .await
        .unwrap();
        app.command("test:fixture-index").await.assert_successful();
        // A later failed refresh must preserve an already-populated index, not merely leave it empty.
        bad.command("test:fixture-index").await.assert_failed();
        app.scope(async || {
            let connection = db::default_connection()?;
            let search = SiteSearch::new(connection.clone(), "freek")?;
            assert_eq!(search.driver().document_count("freek").await?, 3);
            let hits = search.query("Laravel application", 10).await?;
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].url, format!("{APP_URL}/1-fixture-1"));
            assert!(search.query("unfindable-93841", 10).await?.is_empty());
            let failed: laravel::Result<()> = connection
                .transaction(async |_tx| {
                    search.driver().replace("freek", &[]).await?;
                    Err(laravel::Error::msg(
                        "Late failure must roll back SDK savepoint",
                    ))
                })
                .await;
            assert!(failed.is_err());
            assert_eq!(search.query("Laravel application", 10).await?, hits);
            let after = connection
                .transaction(async |tx| {
                    snapshot(tx, &TABLES.split_whitespace().map(String::from).collect()).await
                })
                .await?;
            assert_eq!(before, after);
            Ok::<_, laravel::Error>(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn bounded_fetch_does_not_follow_external_links_or_assets() {
        let fetcher = responses(false);
        let pages = fetch_posts(&fetcher).await.unwrap();
        assert_eq!(pages.len(), 3);
        let urls: Vec<_> = fetcher
            .requests()
            .into_iter()
            .map(|request| request.url.to_string())
            .collect();
        assert_eq!(
            urls,
            (1..=3)
                .map(|id| format!("{APP_URL}/{id}-fixture-{id}"))
                .collect::<Vec<_>>()
        );
        assert!(fetch_posts(&responses(true)).await.is_err());
    }
}
