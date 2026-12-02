use std::collections::HashMap;

use laravel::http::{IntoResponse, Query, Request, Response, StatusCode};
use laravel::prelude::OrAbort;
use laravel::routing::Params;
use laravel::task;
use laravel::view::{data, view};
use serde::Serialize;

use crate::{
    http::handlers::topics::{self, Topic},
    models::{Post, User},
    services::content,
};

#[laravel::query]
#[derive(Default)]
pub struct Listing {
    pub page: Option<u32>,
}

#[derive(Serialize)]
pub struct Article {
    id: i64,
    title: String,
    path: String,
    html: String,
    author: String,
    original: bool,
    date: String,
    search_date: String,
    external_url: Option<String>,
    external_host: Option<String>,
    tags: Vec<Topic>,
    theme: &'static str,
    reading_time: usize,
    description: String,
    published_at: Option<String>,
    is_tweet: bool,
    tweet: Option<Tweet>,
    submitted_by: Option<Submitter>,
}

#[derive(Clone, Serialize)]
struct Submitter {
    name: String,
    twitter_handle: Option<String>,
}

#[derive(Serialize)]
struct Tweet {
    url: String,
    author: String,
    initial: String,
    handle: String,
    text: String,
}

impl Article {
    fn new(
        post: Post,
        tags: Vec<Topic>,
        submitted_by: Option<Submitter>,
        full: bool,
    ) -> laravel::Result<Self> {
        let theme = if tags.iter().any(|tag| tag.name == "laravel") {
            "#f16563"
        } else if tags.iter().any(|tag| tag.name == "php") {
            "#7578ab"
        } else if tags.iter().any(|tag| tag.name == "javascript") {
            "#f7df1e"
        } else {
            "#cbd5e0"
        };
        let excerpt = content::excerpt(&post)?;
        let description = scraper::Html::parse_fragment(&excerpt)
            .root_element()
            .text()
            .collect();
        let html = if full {
            post.html.clone().unwrap_or_default()
        } else {
            excerpt
        };
        let html = content::tagged_html(&html, &post);
        let external_url = post
            .external_url
            .as_deref()
            .map(|url| content::tagged_url(url, &format!("blogpost-{}-{}", post.id, post.slug)));
        let external_host = post
            .external_url
            .as_deref()
            .and_then(|value| url::Url::parse(value).ok()?.host_str().map(str::to_owned));
        let reading_time = content::reading_time(post.text.as_deref().unwrap_or_default());
        let tweet = post
            .shared_tweet_url
            .as_ref()
            .filter(|url| !url.is_empty())
            .map(|url| {
                let author = post.shared_tweet_author.clone().unwrap_or_default();
                Tweet {
                    url: url.clone(),
                    initial: author.chars().take(1).collect(),
                    author,
                    handle: url::Url::parse(url)
                        .ok()
                        .and_then(|url| url.path_segments()?.next().map(str::to_owned))
                        .unwrap_or_default(),
                    text: post.shared_tweet_text.clone().unwrap_or_default(),
                }
            });
        let is_tweet = tweet.is_some() || tags.iter().any(|tag| tag.name == "tweet");
        let published_at = post
            .publication_time()?
            .map(|date| date.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string());
        Ok(Self {
            path: post.path(),
            search_date: post
                .publish_date
                .map(|date| date.strftime("%b %-d, %Y").to_string())
                .unwrap_or_default(),
            date: post
                .publish_date
                .map(|date| {
                    let day = date.day();
                    let suffix = match (day % 10, day % 100) {
                        (_, 11..=13) => "th",
                        (1, _) => "st",
                        (2, _) => "nd",
                        (3, _) => "rd",
                        _ => "th",
                    };
                    format!("{} {day}{suffix} {}", date.strftime("%b"), date.year())
                })
                .unwrap_or_default(),
            id: post.id,
            title: post.title,
            html,
            author: post.author,
            original: post.original_content && !is_tweet,
            external_url,
            external_host,
            tags,
            theme,
            reading_time,
            description,
            published_at,
            is_tweet,
            tweet,
            submitted_by,
        })
    }
}

pub async fn articles(posts: Vec<Post>) -> laravel::Result<Vec<Article>> {
    let ids: Vec<i64> = posts.iter().map(|post| post.id).collect();
    let mut tags = topics::for_posts(&ids).await?;
    let user_ids: Vec<i64> = posts
        .iter()
        .filter_map(|post| post.submitted_by_user_id)
        .collect();
    let submitters: HashMap<i64, Submitter> = if user_ids.is_empty() {
        HashMap::new()
    } else {
        User::query()
            .filter(User::id.is_in(&user_ids))
            .get()
            .await?
            .into_iter()
            .map(|user| {
                (
                    user.id,
                    Submitter {
                        name: user.name,
                        twitter_handle: user.twitter_handle,
                    },
                )
            })
            .collect()
    };
    posts
        .into_iter()
        .map(|post| {
            let post_tags = tags.remove(&post.id).unwrap_or_default();
            let submitter = post
                .submitted_by_user_id
                .and_then(|id| submitters.get(&id).cloned());
            Article::new(post, post_tags, submitter, false)
        })
        .collect()
}

pub async fn index(Query(query): Query<Listing>, request: Request) -> laravel::Result<Response> {
    let page = query.page.unwrap_or(1).clamp(1, 100_000);
    let originals = request.path() == "/originals";
    let page_size = if request.path() == "/demo" { 10 } else { 20 };
    let title = if request.path() == "/demo" {
        "Demo"
    } else {
        ""
    };
    let mut posts = Post::query()
        .filter(Post::published.eq(true))
        .filter(Post::archived.eq(false));
    if originals {
        posts = posts.filter(Post::original_content.eq(true));
    }
    let mut posts = posts
        .order_by(Post::publish_date.desc())
        .order_by(Post::id.desc())
        .offset(u64::from(page - 1) * page_size)
        .limit(page_size + 1)
        .get()
        .await?;
    let has_more = posts.len() > page_size as usize;
    posts.truncate(page_size as usize);
    let sidebar = async {
        if request.path() == "/" && page == 1 {
            task::try_join!(topics::top(), crate::services::popular::posts(8))
        } else {
            Ok((Vec::new(), Vec::new()))
        }
    };
    let (posts, (top_topics, popular_posts)) = task::try_join!(articles(posts), sidebar)?;
    let popular_posts: Vec<_> = popular_posts
        .into_iter()
        .map(|post| serde_json::json!({"title":post.title,"path":post.path()}))
        .collect();
    Ok(Response::new(
        view(
            "blog::home",
            data! { posts, popular_posts, top_topics, page, has_more, originals, title, path => request.path(), wide => request.path() == "/" && page > 1 },
        )
        .render()?,
    )
    .with_header("content-type", "text/html; charset=utf-8"))
}

#[laravel::query]
pub struct Preview {
    pub preview_secret: Option<String>,
}

pub async fn show(
    Params(slug): Params<String>,
    Query(preview): Query<Preview>,
) -> laravel::Result<Response> {
    let id = slug
        .split('-')
        .next()
        .and_then(|id| id.parse::<i64>().ok())
        .or_abort(404)?;
    let post = Post::query().find(id).await?.or_abort(404)?;
    // Published archived posts remain directly accessible, but never enter listings.
    if !post.published && preview.preview_secret.as_deref() != Some(post.preview_secret.as_str()) {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    render(post).await
}

pub async fn uses() -> laravel::Result<Response> {
    let Some(post) = Post::query().find(3006).await? else {
        return Ok(view("blog::uses-not-found", data! { path => "/uses" }).into_response());
    };
    // Like the PHP UsesController, this stable page directly selects its designated post.
    render(post).await
}

async fn render(post: Post) -> laravel::Result<Response> {
    if crate::preview::copy_preview::enabled() && !post.published {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let keep_reading = async {
        let related_ids: Vec<_> = post
            .related_post_ids
            .as_ref()
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .take(5)
            .filter_map(serde_json::Value::as_i64)
            .collect();
        let mut keep_reading = if related_ids.is_empty() {
            Vec::new()
        } else {
            let mut related = Post::query()
                .filter(Post::id.is_in(&related_ids))
                .filter(Post::published.eq(true))
                .filter(Post::archived.eq(false))
                .get()
                .await?;
            related.sort_by_key(|post| related_ids.iter().position(|id| *id == post.id));
            related
        };
        keep_reading.extend(
            crate::services::popular::posts(5)
                .await?
                .into_iter()
                .filter(|popular| popular.id != post.id && !related_ids.contains(&popular.id)),
        );
        keep_reading.truncate(5);
        articles(keep_reading).await
    };
    let navigation = async {
        let Some(date) = post.publish_date else {
            return Ok::<_, laravel::Error>((None, None));
        };
        let (previous, next) = task::try_join!(
            Post::query()
                .filter(Post::published.eq(true))
                .filter(Post::archived.eq(false))
                .filter(Post::publish_date.lt(date))
                .order_by(Post::publish_date.desc())
                .first(),
            Post::query()
                .filter(Post::published.eq(true))
                .filter(Post::archived.eq(false))
                .filter(Post::publish_date.gt(date))
                .order_by(Post::publish_date.asc())
                .first(),
        )?;
        let link = |post: Post| serde_json::json!({"title": post.title, "path": post.path()});
        Ok((previous.map(link), next.map(link)))
    };
    let submitter = async {
        let submitter = if let Some(id) = post.submitted_by_user_id {
            User::query().find(id).await?.map(|user| Submitter {
                name: user.name,
                twitter_handle: user.twitter_handle,
            })
        } else {
            None
        };
        Ok::<_, laravel::Error>(submitter)
    };
    let post_ids = [post.id];
    let (keep_reading, (previous, next), mut tags, submitter) = task::try_join!(
        keep_reading,
        navigation,
        topics::for_posts(&post_ids),
        submitter,
    )?;
    let tags = tags.remove(&post.id).unwrap_or_default();
    let canonical_path = if post.id == 3006 {
        "/uses".into()
    } else {
        post.path()
    };
    let canonical = if post.id == 3006 || post.id == 2918 || post.archived {
        format!(
            "{}{}",
            laravel::config().app.url.trim_end_matches('/'),
            canonical_path
        )
    } else {
        post.external_url.clone().unwrap_or_else(|| {
            format!(
                "{}{}",
                laravel::config().app.url.trim_end_matches('/'),
                canonical_path
            )
        })
    };
    let archived = post.archived;
    let published = post.published;
    let og_template = if crate::preview::copy_preview::enabled() {
        String::new()
    } else {
        crate::services::post_images::template(&post, &tags)?
    };
    let article = Article::new(post, tags, submitter, true)?;
    let share_url = format!(
        "{}{}",
        laravel::config().app.url.trim_end_matches('/'),
        article.path
    );
    let share_x = format!(
        "https://x.com/intent/tweet?{}",
        url::form_urlencoded::Serializer::new(String::new())
            .append_pair("url", &share_url)
            .append_pair("text", &article.title)
            .finish()
    );
    let share_linkedin = format!(
        "https://www.linkedin.com/sharing/share-offsite/?{}",
        url::form_urlencoded::Serializer::new(String::new())
            .append_pair("url", &share_url)
            .finish()
    );
    let mut response = view(
        "blog::post",
        data! { post => article, archived, previous, next, canonical, keep_reading, share_url, share_x, share_linkedin, og_template },
    )
    .into_response();
    if archived {
        response
            .headers_mut()
            .insert("site-search-do-not-index", "true".parse()?);
    }
    if !published {
        response
            .headers_mut()
            .insert("cache-control", "private, no-store".parse()?);
    }
    Ok(response)
}
