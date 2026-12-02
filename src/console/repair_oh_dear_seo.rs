use laravel::{
    console::Console,
    db::{self, values},
};

use crate::models::Post;

const EXTERNAL_URLS: &[(i64, &str)] = &[
    (
        2981,
        "https://ma.ttias.be/catching-sql-performance-issues-in-phpunit-and-pest-as-part-of-your-test-infrastructure/",
    ),
    (
        1229,
        "https://ma.ttias.be/from-laravel-echo-server-to-laravel-websockets-to-reverb/",
    ),
    (
        1196,
        "https://ma.ttias.be/how-to-size-scale-your-laravel-queues/",
    ),
    (
        1233,
        "https://ma.ttias.be/our-gitlab-ci-pipeline-for-laravel-applications-oh-dear-blog/",
    ),
    (
        1850,
        "https://ma.ttias.be/how-we-added-a-favicons-to-our-site-list/",
    ),
    (
        2643,
        "https://ma.ttias.be/making-sure-laravels-debug-mode-is-always-disabled-in-production/",
    ),
    (
        2874,
        "https://ma.ttias.be/typehinting-laravel-validation-rules-using-phpstans-type-aliases/",
    ),
    (
        1895,
        "https://ma.ttias.be/making-our-laravel-test-suite-ready-for-parallel-testing/",
    ),
    (
        2953,
        "https://ma.ttias.be/the-effects-of-the-cloudflare-outage-on-oh-dear/",
    ),
    (2137, "https://ohdear.app/features/dns-monitoring"),
    (
        2419,
        "https://ohdear.app/features/lighthouse-seo-monitoring",
    ),
];
const ARCHIVED: [i64; 5] = [2157, 2231, 2242, 2319, 3043];

/// Apply the targeted PHP Oh Dear SEO repair without migrations or publication events.
#[laravel::console::command("app:repair-oh-dear-seo")]
pub async fn repair(#[arg(long)] dry_run: bool, console: &mut Console) -> laravel::Result<()> {
    crate::preview::copy_preview::require_writable()?;
    for (id, url) in EXTERNAL_URLS {
        console.line(format!("Post #{id}: external URL -> {url}"));
    }
    console.line(format!(
        "Archive {ARCHIVED:?}; remove their search entries; unlink redesign in #2343."
    ));
    if dry_run {
        console.info("Dry run, nothing will be saved.");
        return Ok(());
    }
    let connection = db::default_connection()?;
    let php_index = connection
        .schema()
        .has_table("site_search_documents")
        .await?;
    let native_index = connection.schema().has_table("site_search_pages").await?;
    let archived = Post::query().filter(Post::id.is_in(ARCHIVED)).get().await?;
    let redesign = Post::query().find(2343).await?;
    let base = laravel::config().app.url.trim_end_matches('/').to_owned();
    db::transaction(async |_| {
        for (id, url) in EXTERNAL_URLS {
            db::table("posts")
                .filter(db::col("id").eq(*id))
                .update(values! { external_url: *url })
                .await?;
        }
        db::table("posts")
            .filter(db::col("id").is_in(ARCHIVED))
            .update(values! { archived: true })
            .await?;
        for post in archived {
            let url = format!("{base}{}", post.path());
            if php_index {
                db::table("site_search_documents")
                    .filter(db::col("url").eq(&url))
                    .delete()
                    .await?;
            }
            if native_index {
                let ids: Vec<String> = db::table("site_search_pages")
                    .filter(db::col("url").eq(&url))
                    .select(["id"])
                    .get()
                    .await?;
                for id in ids {
                    db::table("site_search_terms")
                        .filter(db::col("page_id").eq(&id))
                        .delete()
                        .await?;
                    db::table("site_search_metadata")
                        .filter(db::col("id").eq(&id))
                        .delete()
                        .await?;
                    db::table("site_search_fulltext")
                        .filter(db::col("id").eq(&id))
                        .delete()
                        .await?;
                    db::table("site_search_pages")
                        .filter(db::col("id").eq(&id))
                        .delete()
                        .await?;
                }
            }
        }
        if let Some(post) = redesign {
            let dead = "https://ohdear.app/news-and-updates/a-fresh-new-look-for-oh-dear";
            let text = post.text.map(|text| {
                text.replace(
                    &format!("[first redesign of Oh Dear]({dead})"),
                    "first redesign of Oh Dear",
                )
            });
            let html = post.html.map(|html| {
                html.replace(
                    &format!("<a href=\"{dead}\">first redesign of Oh Dear</a>"),
                    "first redesign of Oh Dear",
                )
            });
            db::table("posts")
                .filter(db::col("id").eq(post.id))
                .update(values! { text: text, html: html })
                .await?;
        }
        Ok(())
    })
    .await?;
    console.info("SEO repair complete. Clear the response cache and purge the edge after reviewing the result.");
    Ok(())
}
