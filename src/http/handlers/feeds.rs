use laravel::http::{Request, Response};
use laravel::time::tz::TimeZone;
use spatie_feed::{Feed, FeedItem};
use spatie_tags::{TagQuery, Tags};

use crate::{models::Post, services::content};

pub async fn show(request: Request) -> laravel::Result<Response> {
    let (title, description) = match request.path() {
        "/feed/php" => ("all PHP blogposts", "All PHP blogposts on freek.dev"),
        "/feed/originals" => (
            "all originally written blogposts",
            "All originally written blogposts on freek.dev",
        ),
        _ => ("all blogposts", "All blogposts on freek.dev"),
    };
    let mut query = Post::query()
        .filter(Post::published.eq(true))
        .filter(Post::archived.eq(false));
    if request.path() == "/feed/originals" {
        query = query.filter(Post::original_content.eq(true));
    }
    if request.path() == "/feed/php" {
        let Some(tag) = Tags::new("en")?.find("php", None).await? else {
            return response(request.path(), title, description, Vec::new());
        };
        query = query.with_any_tags(&[tag.id]);
    }
    let posts = query
        .order_by(Post::publish_date.desc())
        .order_by(Post::id.desc())
        .limit(20)
        .get()
        .await?;
    let config = laravel::config();
    let base = config.app.url.trim_end_matches('/');
    let mut items = Vec::with_capacity(posts.len());
    for post in posts {
        let Some(date) = post.publication_time()? else {
            continue;
        };
        let title = format!(
            "{}{}",
            if post.original_content { "★ " } else { "" },
            post.title
        );
        items.push(
            FeedItem::new(
                post.id.to_string(),
                title,
                date,
                format!("{base}{}", post.path()),
                content::full_html(&post),
                "Freek Van der Herten",
            )
            .author_email("freek@spatie.be"),
        );
    }
    response(request.path(), title, description, items)
}

fn response(
    path: &str,
    title: &str,
    description: &str,
    items: Vec<FeedItem>,
) -> laravel::Result<Response> {
    let mut feed = Feed::new(
        format!("freek.dev - {title}"),
        &format!(
            "{}{}",
            laravel::config().app.url.trim_end_matches('/'),
            path
        ),
    )?;
    feed.description = description.to_owned();
    feed.language = "en-US".to_owned();
    feed.updated = Some(laravel::time::Timestamp::now().to_zoned_datetime(TimeZone::UTC));
    let xml = feed.items(items).render()?.replacen(
        "?>",
        "?>\n<?xml-stylesheet href=\"/vendor/feed/atom.xsl\" type=\"text/xsl\"?>",
        1,
    );
    Ok(Response::new(xml).with_header("content-type", "application/xml;charset=UTF-8"))
}
