use std::collections::HashMap;

use laravel::db::{self, col};
use laravel::prelude::*;
use laravel::view::View;
use serde::Serialize;
use spatie_tags::{Tag, TagQuery, Tags};

use crate::{http::handlers::posts, models::Post};

#[derive(Clone, Serialize)]
pub struct Topic {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub count: i64,
}

impl From<Tag> for Topic {
    fn from(tag: Tag) -> Self {
        Self {
            id: tag.id,
            name: tag.name.0["en"].as_str().unwrap_or_default().to_owned(),
            slug: tag.slug.0["en"].as_str().unwrap_or_default().to_owned(),
            count: 0,
        }
    }
}

pub async fn for_posts(ids: &[i64]) -> laravel::Result<HashMap<i64, Vec<Topic>>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let pivots = db::table("taggables")
        .select(["taggable_id", "tag_id"])
        .filter(col("taggable_type").eq("App\\Models\\Post"))
        .filter(col("taggable_id").is_in(ids))
        .get::<(i64, i64)>()
        .await?;
    let tag_ids: Vec<i64> = pivots.iter().map(|(_, tag_id)| *tag_id).collect();
    if tag_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let tags: HashMap<i64, Topic> = Tags::<Tag>::ordered()
        .filter(Tag::id.is_in(&tag_ids))
        .get()
        .await?
        .into_iter()
        .map(|tag| (tag.id, Topic::from(tag)))
        .collect();
    let mut result: HashMap<i64, Vec<Topic>> = HashMap::new();
    for (post_id, tag_id) in pivots {
        if let Some(tag) = tags.get(&tag_id) {
            result.entry(post_id).or_default().push(tag.clone());
        }
    }
    for tags in result.values_mut() {
        tags.sort_by(|a, b| a.name.cmp(&b.name));
    }
    Ok(result)
}

async fn visible() -> laravel::Result<Vec<Topic>> {
    let morph = "App\\Models\\Post";
    let counts = db::query!("SELECT taggables.tag_id, COUNT(*) AS count FROM taggables JOIN posts ON posts.id = taggables.taggable_id WHERE taggables.taggable_type = {morph} AND posts.published = TRUE AND posts.archived = FALSE AND posts.publish_date IS NOT NULL GROUP BY taggables.tag_id")
        .select().await?;
    let mut counts_by_id = HashMap::new();
    for row in counts {
        counts_by_id.insert(row.try_get::<i64>("tag_id")?, row.try_get::<i64>("count")?);
    }
    let mut topics: Vec<Topic> = Tags::<Tag>::ordered()
        .get()
        .await?
        .into_iter()
        .filter_map(|tag| {
            let count = counts_by_id.get(&tag.id).copied()?;
            let mut topic = Topic::from(tag);
            topic.count = count;
            Some(topic)
        })
        .collect();
    topics.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(topics)
}

pub async fn top() -> laravel::Result<Vec<Topic>> {
    let priority = [
        "laravel",
        "php",
        "ai",
        "testing",
        "performance",
        "architecture",
    ];
    let mut topics = visible().await?;
    topics.sort_by(|a, b| {
        let a_priority = priority.iter().position(|name| *name == a.name);
        let b_priority = priority.iter().position(|name| *name == b.name);
        match (a_priority, b_priority) {
            (Some(a), Some(b)) => a.cmp(&b),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => b.count.cmp(&a.count).then_with(|| a.id.cmp(&b.id)),
        }
    });
    topics.truncate(10);
    Ok(topics)
}

pub async fn index() -> laravel::Result<View> {
    let mut topics = visible().await?;
    topics.retain(|topic| topic.count > 20);
    topics.sort_by_key(|topic| std::cmp::Reverse(topic.count));
    let topics: Vec<_> = topics.into_iter().map(|topic| {
        let digits = topic.count.to_string();
        let formatted_count: String = digits.chars().enumerate().flat_map(|(index, digit)| {
            let separator = index > 0 && (digits.len() - index).is_multiple_of(3);
            separator.then_some(' ').into_iter().chain(std::iter::once(digit))
        }).collect();
        serde_json::json!({"name": topic.name, "slug": topic.slug, "count": topic.count, "formatted_count": formatted_count})
    }).collect();
    Ok(view("blog::topics", data! { topics, path => "/topics" }))
}

pub async fn show(
    Params(slug): Params<String>,
    Query(query): Query<posts::Listing>,
    request: Request,
) -> laravel::Result<View> {
    let tag = Tags::new("en")?.find(&slug, None).await?.or_abort(404)?;
    let page = query.page.unwrap_or(1).clamp(1, 100_000);
    let tagged = request.path().starts_with("/tags/");
    let id = tag.id;
    let morph = "App\\Models\\Post";
    let counts = db::query!("SELECT COUNT(*) AS total, COUNT(CASE WHEN posts.original_content = TRUE THEN 1 END) AS originals FROM posts JOIN taggables ON posts.id = taggables.taggable_id WHERE taggables.tag_id = {id} AND taggables.taggable_type = {morph} AND posts.published = TRUE AND posts.archived = FALSE").select().await?;
    let total_count = counts[0].try_get::<i64>("total")?;
    let original_count = counts[0].try_get::<i64>("originals")?;
    let mut records = Post::query()
        .with_any_tags(&[tag.id])
        .filter(Post::published.eq(true))
        .filter(Post::archived.eq(false))
        .order_by(Post::publish_date.desc())
        .order_by(Post::id.desc())
        .offset(u64::from(page - 1) * 20)
        .limit(21)
        .get()
        .await?;
    let has_more = records.len() > 20;
    records.truncate(20);
    let posts = posts::articles(records).await?;
    let mut related_topics = Vec::new();
    if !tagged {
        let id = tag.id;
        let morph = "App\\Models\\Post";
        let rows = db::query!("SELECT t1.tag_id, COUNT(*) AS overlap_count FROM taggables t1 JOIN taggables t2 ON t1.taggable_id = t2.taggable_id WHERE t2.tag_id = {id} AND t1.tag_id != {id} AND t1.taggable_type = {morph} AND t2.taggable_type = {morph} GROUP BY t1.tag_id ORDER BY overlap_count DESC LIMIT 5").select().await?;
        for row in rows {
            if let Some(related) = Tag::query().find(row.try_get::<i64>("tag_id")?).await? {
                related_topics.push(Topic::from(related));
            }
        }
    }
    Ok(view(
        "blog::home",
        data! { posts, topic => Topic::from(tag), page, has_more, originals => false, tagged, related_topics, total_count, original_count, path => if tagged { "/tags" } else { "/topics" } },
    ))
}
