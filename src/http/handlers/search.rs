use std::collections::HashSet;

use laravel::{db, prelude::*, view::View};
use spatie_site_search::{SiteSearch, drivers::DatabaseDriver};

use crate::{config::services::CrawlConfig, http::handlers::posts, models::Post};

#[laravel::query]
pub struct SearchQuery {
    #[default]
    query: String,
}

pub async fn show(Query(query): Query<SearchQuery>) -> laravel::Result<View> {
    let mut seen = HashSet::new();
    let mut results = Vec::new();
    if !query.query.is_empty() {
        let urls = if laravel::config().section::<CrawlConfig>().use_php_index {
            php_index_urls(&query.query).await?
        } else {
            SiteSearch::with_driver(
                DatabaseDriver::new(db::default_connection()?).full_text(),
                "freek",
            )?
            .query(&query.query, 40)
            .await?
            .into_iter()
            .map(|hit| hit.url.clone())
            .collect()
        };
        for url in urls {
            let url = url::Url::parse(&url)?;
            let Some((id, _)) = url.path().trim_start_matches('/').split_once('-') else {
                continue;
            };
            let Ok(id) = id.parse::<i64>() else {
                continue;
            };
            if !seen.insert(id) {
                continue;
            }
            if let Some(post) = Post::query()
                .filter(Post::published.eq(true))
                .filter(Post::archived.eq(false))
                .find(id)
                .await?
            {
                results.push(post);
            }
        }
    }
    let posts = posts::articles(results).await?;
    Ok(view(
        "blog::search",
        data! { query => query.query, posts, path => "/search", hide_bio => true },
    ))
}

// Read the source application's index in place; selecting it never creates native SDK tables.
async fn php_index_urls(query: &str) -> laravel::Result<Vec<String>> {
    let config = db::table("site_search_configs")
        .filter(db::col("name").eq("freek"))
        .select(["index_name", "driver_class", "extra"])
        .first::<(String, Option<String>, Option<String>)>()
        .await?
        .ok_or_else(|| laravel::Error::msg("The PHP search index is not configured"))?;
    let extra: serde_json::Value = serde_json::from_str(config.2.as_deref().unwrap_or("{}"))?;
    if config
        .1
        .as_deref()
        .is_some_and(|driver| driver != "Spatie\\SiteSearch\\Drivers\\DatabaseDriver")
        || extra["database"]["connection"]
            .as_str()
            .is_some_and(|connection| !connection.is_empty())
    {
        return Err(laravel::Error::msg(
            "The PHP search index requires its default database driver",
        ));
    }
    let index = config.0;
    let query = query
        .split(|character: char| !character.is_alphanumeric())
        .filter(|term| !term.is_empty())
        .map(|term| format!("{term}*"))
        .collect::<Vec<_>>()
        .join(" ");
    if query.is_empty() {
        return Ok(Vec::new());
    }
    Ok(db::query!("SELECT url FROM site_search_documents WHERE index_name = {index} AND MATCH(entry,page_title,h1,description,url) AGAINST({query} IN BOOLEAN MODE) ORDER BY MATCH(entry,page_title,h1,description,url) AGAINST({query} IN BOOLEAN MODE) DESC LIMIT 40")
        .select_as::<(String,)>().await?.into_iter().map(|(url,)| url).collect())
}
