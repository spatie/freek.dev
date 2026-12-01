use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use laravel::db::sqlx::AssertSqlSafe;
use laravel::{console::Console, db};
use spatie_crawler::{FetchRequest, Fetcher, HttpFetcher, ResponseBodyPolicy};
use spatie_site_search::{DefaultIndexer, Hit, SearchConfig, SiteSearch, drivers::Driver};

use crate::preview::fixture_reopen::{APP_URL, require};

const DATABASE: &str = "freek_migration_test_rust";
const MAX_POSTS: usize = 3500;
const MAX_BODY: usize = 2 * 1024 * 1024;
const MAX_DOCUMENT: usize = 512 * 1024;
const MAX_INDEX_BYTES: usize = 96 * 1024 * 1024;
const MAX_FETCH_BYTES: usize = 256 * 1024 * 1024;

#[laravel::console::command("copy:index-imported")]
pub async fn run(console: &mut Console) -> laravel::Result<()> {
    let fetcher = HttpFetcher::builder().max_redirects(0).build()?;
    // Dropping the future on timeout also drops the outer database transaction.
    tokio::time::timeout(Duration::from_secs(1200), index(console, &fetcher))
        .await
        .map_err(|_| {
            laravel::Error::msg("Imported index deadline exceeded; inspect index before retrying")
        })?
        .map_err(|_| {
            laravel::Error::msg(
                "Imported indexing rejected; inspect last check and index before retrying",
            )
        })?;
    console.info("Imported public-post index committed; non-index rows and readiness unchanged.");
    Ok(())
}

async fn index(console: &mut Console, fetcher: &impl Fetcher) -> laravel::Result<()> {
    let config = laravel::config();
    require(
        crate::preview::copy_preview::enabled() && config.app.url == APP_URL,
        "Not the isolated copy",
    )?;
    crate::preview::copy_preview::validate(&config)?;
    let connection = db::default_connection()?;
    require(connection.driver_name() == "MySQL", "MySQL required")?;
    connection.transaction(async |tx| {
        require(tx.query("SELECT DATABASE()").scalar::<String>().await?.as_deref() == Some(DATABASE), "Imported target required")?;
        // Shared with public readers, exclusive against import/reopen. The importer takes this
        // row before recording its transfer or writing any content.
        require(tx.query("SELECT ready FROM rust_copy_preview_state WHERE id=1 LOCK IN SHARE MODE").scalar::<bool>().await? == Some(true), "Copy must be ready")?;
        require(tx.query("SELECT COUNT(*) FROM rust_copy_preview_state").scalar::<i64>().await? == Some(1), "Ambiguous readiness")?;
        let transfers = tx.query("SELECT id FROM rust_copy_transfers FOR UPDATE").select_as::<String>().await?;
        require(transfers.len() == 1 && transfers[0].len() == 36, "Imported transfer required")?;
        for sql in [
            "SELECT COUNT(*) FROM information_schema.triggers WHERE trigger_schema=DATABASE()",
            "SELECT COUNT(*) FROM information_schema.routines WHERE routine_schema=DATABASE()",
            "SELECT COUNT(*) FROM information_schema.events WHERE event_schema=DATABASE()",
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema=DATABASE() AND (table_type<>'BASE TABLE' OR engine<>'InnoDB')",
            "SELECT COUNT(*) FROM information_schema.key_column_usage WHERE table_schema=DATABASE() AND referenced_table_schema<>DATABASE()",
        ] {
            require(tx.query(sql).scalar::<i64>().await? == Some(0), "Unexpected executable or nontransactional schema")?;
        }
        let tables: BTreeSet<String> = tx.query("SELECT table_name FROM information_schema.tables WHERE table_schema=DATABASE()").select_as::<String>().await?.into_iter().collect();
        let before = snapshot(tx, &tables).await?;
        let posts = tx.query("SELECT id,slug,title,original_content FROM posts WHERE published=TRUE AND archived=FALSE ORDER BY id LIMIT 3501").select().await?;
        require(!posts.is_empty() && posts.len() <= MAX_POSTS, "Public document count out of bounds")?;
        let mut targets = Vec::with_capacity(posts.len());
        for post in posts {
            let id = post.try_get::<i64>("id")?;
            let slug = post.try_get::<String>("slug")?;
            let title = post.try_get::<String>("title")?;
            let original = post.try_get::<bool>("original_content")?;
            require(id > 0 && !slug.is_empty() && slug.len() <= 255 && slug.chars().all(|c| c.is_alphanumeric() || c == '-'), "Invalid public post path")?;
            let url = url::Url::parse(&format!("{APP_URL}/{id}-{slug}"))?;
            require(url.origin().ascii_serialization() == APP_URL && url.query().is_none() && url.fragment().is_none(), "Non-own-host target")?;
            targets.push((id, url, title, original));
        }
        // No discovery, script execution or assets: exactly the DB-selected request URLs.
        // Private preview robots/noindex remains intact; only this explicit internal extraction
        // bypasses it, just as the previous synthetic-only operator did.
        let extraction = SearchConfig::new(APP_URL)?.strip_title_suffixes([" - Freek Van der Herten's blog"]);
        let mut pages = Vec::with_capacity(targets.len());
        let mut fetched_bytes = 0;
        let mut indexed_bytes = 0;
        for pair in targets.chunks(2) {
            let first = fetch_post(fetcher, &pair[0], &extraction);
            let second = async {
                match pair.get(1) {
                    Some(target) => fetch_post(fetcher, target, &extraction).await.map(Some),
                    None => Ok(None),
                }
            };
            let (first, second) = tokio::try_join!(first, second)?;
            for (page, bytes) in std::iter::once(first).chain(second) {
                fetched_bytes += bytes;
                indexed_bytes += serde_json::to_vec(&page.document)?.len();
                require(fetched_bytes <= MAX_FETCH_BYTES && indexed_bytes <= MAX_INDEX_BYTES, "Aggregate size limit exceeded")?;
                pages.push(page);
            }
            if pages.len() % 100 == 0 {
                console.info(format!("Verified {}/{} own-host public documents.", pages.len(), targets.len()));
            }
        }
        let search = SiteSearch::new(connection.clone(), "freek")?;
        // SDK replacement joins the outer transaction through a savepoint. Public requests
        // keep seeing the old committed index until every invariant below has passed.
        search.driver().replace("freek", &pages).await?;
        require(search.driver().document_count("freek").await? == pages.len(), "Incomplete replacement")?;
        require(snapshot(tx, &tables).await? == before, "Non-index state changed")?;
        console.info(format!("Verified replacement: documents={}, fetched_bytes={fetched_bytes}, indexed_bytes={indexed_bytes}; request_concurrency<=2, redirects=0.", pages.len()));
        Ok(())
    }).await
}

async fn fetch_post(
    fetcher: &impl Fetcher,
    (id, url, title, original): &(i64, url::Url, String, bool),
    config: &SearchConfig,
) -> laravel::Result<(Hit, usize)> {
    let response = fetcher
        .fetch(FetchRequest {
            url: url.clone(),
            headers: Default::default(),
            max_bytes: MAX_BODY,
            body_policy: ResponseBodyPolicy::Reject,
            timeout: Duration::from_secs(15),
            redirect_policy: Arc::new(|_: &url::Url| false),
        })
        .await?;
    require(
        response.status == 200 && response.final_url == *url && response.redirects.is_empty(),
        "Fetch failed or redirected",
    )?;
    require(
        response.content_type().starts_with("text/html"),
        "Non-HTML response",
    )?;
    let document = DefaultIndexer.html(url.as_str(), &response.text(), config)?;
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let heading = if *original {
        format!("{title} original")
    } else {
        title.clone()
    };
    require(
        document.url == url.as_str()
            && document.title == title
            && document.h1.as_deref() == Some(heading.as_str()),
        "Served public post identity differs",
    )?;
    require(
        serde_json::to_vec(&document)?.len() <= MAX_DOCUMENT,
        "Extracted document too large",
    )?;
    Ok((
        Hit {
            id: format!("imported-post-{id}"),
            document,
            score: 0.0,
        },
        response.body.len(),
    ))
}

async fn snapshot(
    tx: &mut db::AnyTransaction<'_>,
    tables: &BTreeSet<String>,
) -> laravel::Result<BTreeMap<String, Vec<String>>> {
    let mut snapshot = BTreeMap::new();
    for table in tables.iter().filter(|t| {
        ![
            "site_search_pages",
            "site_search_terms",
            "site_search_metadata",
            "site_search_fulltext",
        ]
        .contains(&t.as_str())
    }) {
        let columns = tx.query("SELECT column_name FROM information_schema.columns WHERE table_schema=DATABASE() AND table_name=? ORDER BY ordinal_position").bind(table).select_as::<String>().await?;
        let columns = columns
            .iter()
            .map(|c| format!("HEX(`{}`)", c.replace('`', "``")))
            .collect::<Vec<_>>()
            .join(",");
        // Readiness is already share-locked; keep it compatible with public readers.
        let lock = if table == "rust_copy_preview_state" {
            ""
        } else {
            " FOR UPDATE"
        };
        let mut rows = tx
            .query(AssertSqlSafe(format!(
                "SELECT SHA2(JSON_ARRAY({columns}),256) FROM `{}`{lock}",
                table.replace('`', "``")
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

    #[laravel::console::command("test:imported-index")]
    async fn fake_command(console: &mut Console) -> laravel::Result<()> {
        let fetcher = laravel::container::resolve::<FakeFetcher>().await?;
        index(console, &*fetcher).await
    }

    fn application(url: &str, fetcher: FakeFetcher) -> laravel::Application {
        let url = url.to_owned();
        crate::configure()
            .unwrap()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_env("BLOG_READONLY_COPY", "1")
            .with_config(move |config, _| {
                config.app.url = APP_URL.into();
                config.database.default = "imported-index-test".into();
                config
                    .database
                    .add_connection("imported-index-test", ConnectionConfig::new(&url));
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
    #[ignore = "invoked by disposable original-DDL imported-index test with prepared local MySQL"]
    async fn indexes_public_imported_posts_and_preserves_existing_index_on_failure() {
        let url = std::env::var("BLOG_IMPORTED_INDEX_TEST_MYSQL_URL").unwrap();
        let parsed = url::Url::parse(&url).unwrap();
        assert_eq!(parsed.host_str(), Some("127.0.0.1"));
        assert_eq!(parsed.path(), format!("/{DATABASE}"));
        let renderer = application(&url, FakeFetcher::new());
        let mut served = FakeFetcher::new();
        for path in ["/81-public-title", "/83-asymmetric-title"] {
            let response = renderer.get(path).await;
            response.assert_ok();
            served = served.route(
                format!("{APP_URL}{path}"),
                FakeResponse::html(response.text()),
            );
        }
        let observed = served.clone();
        let app = application(&url, served);
        let tables = app
            .scope(async || {
                db::default_connection()?
                    .query("SHOW TABLES")
                    .select_as::<String>()
                    .await
            })
            .await
            .unwrap()
            .into_iter()
            .collect();
        let before = app
            .scope(async || {
                db::default_connection()?
                    .transaction(async |tx| snapshot(tx, &tables).await)
                    .await
            })
            .await
            .unwrap();
        for (change, undo) in [
            (
                "UPDATE rust_copy_preview_state SET ready=FALSE",
                "UPDATE rust_copy_preview_state SET ready=TRUE",
            ),
            (
                "UPDATE rust_copy_transfers SET id='not-imported'",
                "UPDATE rust_copy_transfers SET id='9f3ea693-0e5a-3b85-1609-de27249ccfc4'",
            ),
            (
                "UPDATE posts SET slug='public-title?preview_secret=private' WHERE id=81",
                "UPDATE posts SET slug='public-title' WHERE id=81",
            ),
        ] {
            app.scope(async || db::default_connection()?.query(change).statement().await)
                .await
                .unwrap();
            app.command("test:imported-index").await.assert_failed();
            app.scope(async || db::default_connection()?.query(undo).statement().await)
                .await
                .unwrap();
        }
        assert!(
            observed.requests().is_empty(),
            "Rejected targets must not make requests"
        );
        app.command("test:imported-index").await.assert_successful();
        let urls: BTreeSet<_> = observed
            .requests()
            .into_iter()
            .map(|r| r.url.to_string())
            .collect();
        assert_eq!(
            urls,
            [
                format!("{APP_URL}/81-public-title"),
                format!("{APP_URL}/83-asymmetric-title")
            ]
            .into_iter()
            .collect()
        );
        let expected = app
            .scope(async || {
                let search = SiteSearch::new(db::default_connection()?, "freek")?;
                assert_eq!(search.driver().document_count("freek").await?, 2);
                let hits = search.query("asymmetric", 10).await?;
                assert_eq!(hits.len(), 1);
                assert_eq!(hits[0].url, format!("{APP_URL}/83-asymmetric-title"));
                assert!(search.query("private-draft-word", 10).await?.is_empty());
                assert!(search.query("archived-sentinel", 10).await?.is_empty());
                Ok::<_, laravel::Error>(hits)
            })
            .await
            .unwrap();
        for response in [
            FakeResponse::html("redirect")
                .status(302)
                .header("location", "https://freek.dev/")
                .unwrap(),
            FakeResponse::html("<title>wrong public post</title><h1>wrong</h1>"),
            FakeResponse::html("x".repeat(MAX_BODY + 1)),
        ] {
            let bad = FakeFetcher::new().route(format!("{APP_URL}/81-public-title"), response);
            application(&url, bad)
                .command("test:imported-index")
                .await
                .assert_failed();
        }
        // Fail inside SDK replacement, after its DELETE and first INSERT, not just during fetch.
        app.scope(async || {
            let connection = db::default_connection()?;
            for sql in [
                "UPDATE site_search_pages SET id='legacy-post-83' WHERE id='imported-post-83'",
                "UPDATE site_search_metadata SET id='legacy-post-83' WHERE id='imported-post-83'",
                "UPDATE site_search_terms SET page_id='legacy-post-83' WHERE page_id='imported-post-83'",
                "UPDATE site_search_fulltext SET id='legacy-post-83' WHERE id='imported-post-83'",
                "ALTER TABLE site_search_pages ADD CONSTRAINT reject_second_import CHECK (id <> 'imported-post-83')",
            ] { connection.query(sql).statement().await?; }
            Ok::<_, laravel::Error>(())
        }).await.unwrap();
        app.command("test:imported-index").await.assert_failed();
        app.scope(async || {
            db::default_connection()?
                .query("ALTER TABLE site_search_pages DROP CHECK reject_second_import")
                .statement()
                .await
        })
        .await
        .unwrap();
        // Both prior documents remain, including the legacy ID, despite deletion/reinsertion.
        app.scope(async || {
            let search = SiteSearch::new(db::default_connection()?, "freek")?;
            assert_eq!(search.driver().document_count("freek").await?, 2);
            assert_eq!(
                search.query("asymmetric", 10).await?[0].id,
                "legacy-post-83"
            );
            assert_eq!(search.query("public", 10).await?.len(), 1);
            Ok::<_, laravel::Error>(())
        })
        .await
        .unwrap();
        app.command("test:imported-index").await.assert_successful();
        app.scope(async || {
            let connection = db::default_connection()?;
            assert_eq!(
                SiteSearch::new(connection.clone(), "freek")?
                    .query("asymmetric", 10)
                    .await?,
                expected
            );
            assert_eq!(
                connection
                    .transaction(async |tx| snapshot(tx, &tables).await)
                    .await?,
                before
            );
            Ok::<_, laravel::Error>(())
        })
        .await
        .unwrap();
    }
}
