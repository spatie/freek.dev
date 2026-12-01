use laravel::db::{self, Values, col};
use laravel::prelude::{OrAbort, Str};
use laravel::time::{Timestamp, ToSpan, civil::DateTime};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use spatie_tags::{Taggable, Tags};

use crate::models::{MonitoredFeed, Post, SeenFeedItem};

pub fn catalog() -> laravel::Result<Vec<Value>> {
    Ok(serde_json::from_str(include_str!(
        "../../resources/mcp-tools.json"
    ))?)
}

pub async fn call(name: &str, input: &Value, schema: &Value) -> laravel::Result<Value> {
    validate(input, schema, "arguments")?;
    match name {
        "list-posts" => return list_posts(input).await,
        "get-post" => {
            return Ok(json!({"post":post_resource(&post(integer(input, "id")).await?).await?}));
        }
        "list-monitored-feeds" => return list_feeds(input).await,
        "list-seen-feed-items" => return list_items(input).await,
        _ => {}
    }
    let mut output = Value::Null;
    let committed = db::transaction(async |_| {
        output = Box::pin(async {
            match name {
                "create-post" => save_post(input, None).await,
                "update-post" => save_post(input, Some(integer(input, "id"))).await,
                "delete-post" => {
                    crate::preview::copy_preview::require_writable()?;
                    let id = post(integer(input, "id")).await?.id;
                    Taggable::new("App\\Models\\Post", id).detach_all().await?;
                    db::table("posts").filter(col("id").eq(id)).delete().await?;
                    db::after_commit(async || crate::services::publication::invalidate().await)
                        .await?;
                    Ok(json!({"deleted_post_id":id}))
                }
                "save-monitored-feed" => save_feed(input).await,
                "record-feed-check" => record_check(input).await,
                _ => Err(invalid("tool", "Unknown tool")),
            }
        })
        .await?;
        Ok(())
    })
    .await;
    if let Err(error) = committed {
        if !error.is::<db::AfterCommitError>() {
            return Err(error);
        }
        // The payload was built before commit; failed follow-up jobs must not invite duplicate writes.
        laravel::report(error);
    }
    Ok(output)
}

fn invalid(field: &str, message: &str) -> laravel::Error {
    laravel::abort_with(422, format!("{field}: {message}"))
}

// The advertised PHP schemas also validate nested batches before any writes begin.
fn validate(value: &Value, schema: &Value, path: &str) -> laravel::Result<()> {
    let kind = if value.is_null() {
        "null"
    } else if value.is_boolean() {
        "boolean"
    } else if value.is_i64() {
        "integer"
    } else if value.is_string() {
        "string"
    } else if value.is_array() {
        "array"
    } else if value.is_object() {
        "object"
    } else {
        "number"
    };
    let allowed = &schema["type"];
    if allowed != kind
        && !allowed
            .as_array()
            .is_some_and(|types| types.iter().any(|v| v == kind))
        && !(allowed == "object" && value == &json!([]))
    {
        return Err(invalid(path, &format!("Expected {allowed}.")));
    }
    if let Some(choices) = schema["enum"].as_array()
        && !choices.contains(value)
    {
        return Err(invalid(path, "Invalid choice."));
    }
    if let Some(text) = value.as_str()
        && schema["maxLength"]
            .as_u64()
            .is_some_and(|max| text.chars().count() as u64 > max)
    {
        return Err(invalid(path, "Exceeds the length limit."));
    }
    if let Some(number) = value.as_i64()
        && (schema["minimum"].as_i64().is_some_and(|min| number < min)
            || schema["maximum"].as_i64().is_some_and(|max| number > max))
    {
        return Err(invalid(path, "Outside the permitted range."));
    }
    if let Some(items) = value.as_array().filter(|_| allowed == "array") {
        if schema["maxItems"]
            .as_u64()
            .is_some_and(|max| items.len() as u64 > max)
        {
            return Err(invalid(path, "Too many items."));
        }
        for (index, item) in items.iter().enumerate() {
            validate(item, &schema["items"], &format!("{path}.{index}"))?;
        }
    }
    if allowed == "object" {
        if let Some(required) = schema["required"].as_array() {
            for field in required.iter().filter_map(Value::as_str) {
                if value.get(field).is_none_or(|value| {
                    value.is_null() || value.as_str().is_some_and(|text| text.trim().is_empty())
                }) {
                    return Err(invalid(
                        &format!("{path}.{field}"),
                        "This field is required.",
                    ));
                }
            }
        }
        if let Some(object) = value.as_object() {
            for (key, value) in object {
                if let Some(property) = schema["properties"].get(key) {
                    validate(value, property, &format!("{path}.{key}"))?;
                } else if schema["additionalProperties"] == false {
                    return Err(invalid(path, "Unknown item field."));
                }
            }
        }
    }
    Ok(())
}

fn integer(input: &Value, name: &str) -> i64 {
    input[name].as_i64().unwrap_or_default()
}

fn timestamp(input: &Value, name: &str, strict: bool) -> laravel::Result<Option<Timestamp>> {
    let Some(text) = input[name].as_str() else {
        return Ok(None);
    };
    if strict
        && !regex::Regex::new(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}[+-]\d{2}:\d{2}$")?
            .is_match(text)
    {
        return Err(invalid(
            name,
            "Use ISO 8601 with seconds and a timezone offset.",
        ));
    }
    text.parse()
        .map(Some)
        .map_err(|_| invalid(name, "Invalid date."))
}

fn http_url(input: &Value, name: &str) -> laravel::Result<()> {
    if let Some(text) = input[name].as_str()
        && !url::Url::parse(text)
            .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
    {
        return Err(invalid(name, "Use an HTTP(S) URL."));
    }
    Ok(())
}

async fn post(id: i64) -> laravel::Result<Post> {
    Post::query()
        .find(id)
        .await?
        .ok_or_else(|| invalid("id", "The selected post does not exist."))
}

async fn list_posts(input: &Value) -> laravel::Result<Value> {
    let mut query = Post::query();
    if let Some(value) = input["published"].as_bool() {
        query = query.filter(Post::published.eq(value));
    }
    if let Some(value) = input["original_content"].as_bool() {
        query = query.filter(Post::original_content.eq(value));
    }
    if let Some(value) = input["search"].as_str() {
        query = query.filter(Post::title.like(format!("%{value}%")));
    }
    if let Some(value) = input["tag"].as_str() {
        use spatie_tags::TagQuery;
        query = query.with_any_tag_names(&Tags::new("en")?, &[value], None);
    }
    let total = query.clone().count().await?;
    let (page, per_page) = pagination(input, 15);
    let records = query
        .order_by(Post::publish_date.desc())
        .order_by(Post::id.desc())
        .offset((page - 1).saturating_mul(per_page))
        .limit(per_page)
        .get()
        .await?;
    let mut posts = Vec::new();
    for post in records {
        posts.push(post_resource(&post).await?);
    }
    Ok(
        json!({"posts":posts,"current_page":page,"last_page":total.div_ceil(per_page).max(1),"total":total}),
    )
}

fn pagination(input: &Value, default: u64) -> (u64, u64) {
    (
        input["page"].as_u64().unwrap_or(1),
        input["per_page"].as_u64().unwrap_or(default),
    )
}

fn local_iso(date: Option<DateTime>) -> laravel::Result<Option<String>> {
    date.map(|date| {
        Ok(laravel::time::tz::TimeZone::get("Europe/Brussels")?
            .to_ambiguous_zoned_datetime(date)
            .later()?
            .strftime("%Y-%m-%dT%H:%M:%S%:z")
            .to_string())
    })
    .transpose()
}

async fn post_resource(post: &Post) -> laravel::Result<Value> {
    let tags = Taggable::new("App\\Models\\Post", post.id)
        .tags()
        .get()
        .await?;
    let names: Vec<_> = tags
        .iter()
        .map(|tag| tag.name.0["en"].as_str().unwrap_or_default())
        .collect();
    let kind = if post
        .shared_tweet_url
        .as_deref()
        .is_some_and(|url| !url.is_empty())
        || names.contains(&"tweet")
    {
        "tweet"
    } else if post.original_content {
        "originalPost"
    } else {
        "link"
    };
    let row = db::table("posts")
        .filter(col("id").eq(post.id))
        .into_query()
        .select()
        .await?
        .into_iter()
        .next()
        .or_abort(404)?;
    let url = format!(
        "{}{}",
        laravel::config().app.url.trim_end_matches('/'),
        post.path()
    );
    Ok(json!({
        "id":post.id,"title":post.title,"slug":post.slug,"text":post.text,"html":post.html,
        "publish_date":local_iso(post.publish_date)?,"published":post.published,"original_content":post.original_content,
        "external_url":post.external_url,"type":kind,"shared_tweet_url":post.shared_tweet_url,
        "shared_tweet_author":post.shared_tweet_author,"shared_tweet_text":post.shared_tweet_text,
        "series_slug":post.series_slug,"author_twitter_handle":post.author_twitter_handle,
        "send_automated_tweet":post.send_automated_tweet,"tags":names,"url":url,
        "preview_url":format!("{url}?preview_secret={}", post.preview_secret),
        "created_at":local_iso(row.try_get("created_at")?)?,"updated_at":local_iso(row.try_get("updated_at")?)?,
    }))
}

async fn save_post(input: &Value, id: Option<i64>) -> laravel::Result<Value> {
    crate::preview::copy_preview::require_writable()?;
    http_url(input, "external_url")?;
    let previous = if let Some(id) = id {
        Some(post(id).await?)
    } else {
        None
    };
    let previous_attributes = previous
        .as_ref()
        .map(serde_json::to_value)
        .transpose()?
        .unwrap_or_else(|| json!({}));
    let mut effective = previous_attributes.clone();
    for field in catalog()?[2]["inputSchema"]["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(field, _)| field)
    {
        if let Some(value) = input.get(field) {
            effective[field] = value.clone();
        }
    }
    if (id.is_none() || input.get("title").is_some())
        && input["title"]
            .as_str()
            .is_none_or(|title| title.trim().is_empty())
    {
        return Err(invalid("title", "This field is required."));
    }
    if let Some(url) = effective["shared_tweet_url"]
        .as_str()
        .filter(|url| !url.is_empty())
    {
        if !regex::Regex::new(r"^https://(?:www\.)?(?:x|twitter)\.com/[a-zA-Z0-9_]{1,15}/status/[0-9]+(?:[/?#][^\s]*)?$")?.is_match(url) {
            return Err(invalid("shared_tweet_url", "Use a tweet URL such as https://x.com/username/status/123."));
        }
        if previous
            .as_ref()
            .and_then(|post| post.shared_tweet_url.as_deref())
            != Some(url)
            && (input["shared_tweet_author"]
                .as_str()
                .is_none_or(str::is_empty)
                || input["shared_tweet_text"]
                    .as_str()
                    .is_none_or(str::is_empty))
        {
            let snapshot = fetch_tweet(url).await?;
            for field in ["shared_tweet_author", "shared_tweet_text"] {
                if input[field].is_null() {
                    effective[field] = snapshot[field].clone();
                }
            }
        }
        for field in ["shared_tweet_author", "shared_tweet_text"] {
            if effective[field]
                .as_str()
                .is_none_or(|v| v.trim().is_empty())
            {
                return Err(invalid(field, "Tweet author and text are required."));
            }
        }
        if effective["shared_tweet_text"]
            .as_str()
            .is_some_and(|v| v.chars().count() > 20_000)
            || effective["shared_tweet_author"]
                .as_str()
                .is_some_and(|v| v.chars().count() > 255)
        {
            return Err(invalid(
                "shared_tweet_text",
                "Tweet snapshot exceeds the length limit.",
            ));
        }
        effective["original_content"] = json!(false);
        if effective["text"].is_null() {
            effective["text"] = json!("");
        }
    } else if effective["text"]
        .as_str()
        .is_none_or(|text| text.trim().is_empty())
    {
        return Err(invalid("text", "Text is required for a regular post."));
    }
    let mut values = Values::new();
    for field in [
        "title",
        "text",
        "shared_tweet_url",
        "shared_tweet_author",
        "shared_tweet_text",
        "external_url",
        "author_twitter_handle",
        "series_slug",
    ] {
        if effective.get(field).is_some()
            && (id.is_none()
                || input.get(field).is_some()
                || effective[field] != previous_attributes[field])
        {
            values = values.set(field, effective[field].as_str());
        }
    }
    for field in ["published", "original_content", "send_automated_tweet"] {
        if id.is_none()
            || input.get(field).is_some()
            || effective[field] != previous_attributes[field]
        {
            values = values.set(field, effective[field].as_bool().unwrap_or(false));
        }
    }
    values = values.set(
        "slug",
        effective["title"].as_str().unwrap_or_default().slug(),
    );
    if input.get("publish_date").is_some() {
        values = values.set(
            "publish_date",
            timestamp(input, "publish_date", false)?
                .map(|date| date.in_tz("Europe/Brussels").map(|date| date.datetime()))
                .transpose()?,
        );
    }
    let now = laravel::now().in_tz("Europe/Brussels")?.datetime();
    values = values.set("updated_at", now);
    let id = db::transaction(async |_| {
        let id = if let Some(id) = id {
            db::table("posts")
                .filter(col("id").eq(id))
                .update(values)
                .await?;
            id
        } else {
            db::table("posts")
                .insert_get_id(
                    values
                        .set("created_at", now)
                        .set("preview_secret", laravel::str::random(10))
                        .set("archived", false),
                    "id",
                )
                .await?
        };
        if let Some(tags) = input["tags"].as_array() {
            let names: Vec<_> = tags.iter().filter_map(Value::as_str).collect();
            Taggable::new("App\\Models\\Post", id)
                .sync_names(&Tags::new("en")?, &names, None)
                .await?;
        }
        crate::services::publication::post_saved(id).await?;
        Ok(id)
    })
    .await?;
    Ok(json!({"post":post_resource(&post(id).await?).await?}))
}

async fn fetch_tweet(url: &str) -> laravel::Result<Value> {
    let response = laravel::http::client::get("https://publish.x.com/oembed")
        .query([("url", url), ("omit_script", "true")])
        .timeout(10.seconds())
        .send()
        .await
        .map_err(|_| {
            invalid(
                "shared_tweet_url",
                "X could not load this tweet. Enter the author and tweet text.",
            )
        })?;
    if !response.successful() {
        return Err(invalid(
            "shared_tweet_url",
            "X could not load this tweet. Enter the author and tweet text.",
        ));
    }
    let snapshot: Value = response.json().map_err(|_| {
        invalid(
            "shared_tweet_url",
            "X returned no tweet text. Enter the author and tweet text.",
        )
    })?;
    let author = snapshot["author_name"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| invalid("shared_tweet_url", "X returned no tweet author."))?;
    let html = snapshot["html"]
        .as_str()
        .unwrap_or_default()
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n");
    let document = scraper::Html::parse_fragment(&html);
    let selector = scraper::Selector::parse("blockquote p")
        .map_err(|_| laravel::Error::msg("Invalid tweet selector"))?;
    let text = document
        .select(&selector)
        .next()
        .ok_or_else(|| invalid("shared_tweet_url", "X returned no tweet text."))?
        .text()
        .collect::<String>();
    Ok(json!({"shared_tweet_author":author,"shared_tweet_text":text.trim()}))
}

async fn feed(id: i64) -> laravel::Result<MonitoredFeed> {
    MonitoredFeed::query()
        .find(id)
        .await?
        .ok_or_else(|| invalid("feed_id", "The selected feed does not exist."))
}

pub(crate) fn stored_timestamp(date: DateTime) -> laravel::Result<Timestamp> {
    Ok(laravel::time::tz::TimeZone::get("Europe/Brussels")?
        .to_ambiguous_zoned_datetime(date)
        .later()?
        .timestamp())
}

fn utc_json(date: Option<DateTime>) -> laravel::Result<Option<String>> {
    date.map(|date| {
        Ok(stored_timestamp(date)?
            .strftime("%Y-%m-%dT%H:%M:%S.000000Z")
            .to_string())
    })
    .transpose()
}

fn feed_resource(feed: &MonitoredFeed) -> laravel::Result<Value> {
    Ok(
        json!({"id":feed.id,"name":feed.name,"url":feed.url,"type":feed.r#type,"enabled":feed.enabled,
        "baseline_before":utc_json(feed.baseline_before)?,"last_checked_at":utc_json(feed.last_checked_at)?,
        "last_error":feed.last_error,"created_at":utc_json(feed.created_on)?,"updated_at":utc_json(feed.updated_on)?}),
    )
}

fn item_resource(item: &SeenFeedItem) -> laravel::Result<Value> {
    Ok(
        json!({"id":item.id,"monitored_feed_id":item.monitored_feed_id,"identifier":item.identifier,
        "url":item.url,"title":item.title,"published_at":utc_json(item.published_at)?,"seen_at":utc_json(Some(item.seen_at))?,
        "created_at":utc_json(item.created_on)?,"updated_at":utc_json(item.updated_on)?}),
    )
}

async fn list_feeds(input: &Value) -> laravel::Result<Value> {
    let mut query = MonitoredFeed::query();
    if let Some(enabled) = input["enabled"].as_bool() {
        query = query.filter(MonitoredFeed::enabled.eq(enabled));
    }
    if let Some(kind) = input["type"].as_str() {
        query = query.filter(MonitoredFeed::r#type.eq(kind));
    }
    let mut feeds = Vec::new();
    for feed in query.order_by(MonitoredFeed::id.asc()).get().await? {
        let mut resource = feed_resource(&feed)?;
        resource["seen_items_count"] = json!(
            SeenFeedItem::query()
                .filter(SeenFeedItem::monitored_feed_id.eq(feed.id))
                .count()
                .await?
        );
        feeds.push(resource);
    }
    Ok(json!({"feeds":feeds}))
}

async fn save_feed(input: &Value) -> laravel::Result<Value> {
    crate::preview::copy_preview::require_writable()?;
    http_url(input, "url")?;
    let previous = if input.get("id").is_some() {
        Some(feed(integer(input, "id")).await?)
    } else {
        let url = input["url"]
            .as_str()
            .ok_or_else(|| invalid("url", "URL is required without id."))?;
        MonitoredFeed::query()
            .filter(MonitoredFeed::url_hash.eq(hex::encode(Sha256::digest(url))))
            .first()
            .await?
    };
    let mut values = Values::new();
    for field in ["name", "url", "type"] {
        if let Some(value) = input[field].as_str() {
            if previous.is_none() && value.trim().is_empty() {
                return Err(invalid(field, "This field is required for a new source."));
            }
            values = values.set(field, value);
        } else if previous.is_none() {
            return Err(invalid(field, "This field is required for a new source."));
        }
    }
    if let Some(url) = input["url"].as_str() {
        let hash = hex::encode(Sha256::digest(url));
        if MonitoredFeed::query()
            .filter(MonitoredFeed::url_hash.eq(&hash))
            .filter(MonitoredFeed::id.ne(previous.as_ref().map_or(0, |feed| feed.id)))
            .exists()
            .await?
        {
            return Err(invalid(
                "url",
                "This URL already belongs to another monitored feed. Use list-monitored-feeds to find it.",
            ));
        }
        values = values.set("url_hash", hash);
    }
    if let Some(enabled) = input["enabled"].as_bool() {
        values = values.set("enabled", enabled);
    }
    if input.get("baseline_before").is_some() {
        if previous.is_some() {
            return Err(invalid("baseline_before", "The baseline is creation-only."));
        }
        let baseline = timestamp(input, "baseline_before", true)?;
        if baseline.is_some_and(|baseline| baseline > laravel::now().timestamp()) {
            return Err(invalid("baseline_before", "Must not be in the future."));
        }
        values = values.set(
            "baseline_before",
            baseline
                .map(|date| date.in_tz("Europe/Brussels").map(|date| date.datetime()))
                .transpose()?,
        );
    }
    let now = laravel::now().in_tz("Europe/Brussels")?.datetime();
    values = values.set("updated_at", now);
    let id = if let Some(previous) = previous {
        db::table("monitored_feeds")
            .filter(col("id").eq(previous.id))
            .update(values)
            .await?;
        previous.id
    } else {
        db::table("monitored_feeds")
            .insert_get_id(values.set("created_at", now), "id")
            .await?
    };
    Ok(json!({"feed":feed_resource(&feed(id).await?)?}))
}

async fn list_items(input: &Value) -> laravel::Result<Value> {
    let feed = feed(integer(input, "feed_id")).await?;
    let query = SeenFeedItem::query().filter(SeenFeedItem::monitored_feed_id.eq(feed.id));
    let total = query.clone().count().await?;
    let (page, per_page) = pagination(input, 50);
    let items: Vec<_> = query
        .order_by(SeenFeedItem::id.desc())
        .offset((page - 1).saturating_mul(per_page))
        .limit(per_page)
        .get()
        .await?
        .iter()
        .map(item_resource)
        .collect::<laravel::Result<_>>()?;
    Ok(
        json!({"items":items,"current_page":page,"last_page":total.div_ceil(per_page).max(1),"total":total}),
    )
}

async fn record_check(input: &Value) -> laravel::Result<Value> {
    crate::preview::copy_preview::require_writable()?;
    if input.get("error").is_some() == input.get("items").is_some() {
        return Err(invalid("items", "Send either items or error, not both."));
    }
    if input["error"]
        .as_str()
        .is_some_and(|error| error.trim().is_empty())
    {
        return Err(invalid("error", "This field is required without items."));
    }
    if let Some(items) = input["items"].as_array() {
        for item in items {
            http_url(item, "url")?;
            timestamp(item, "published_at", true)?;
        }
    }
    db::transaction(async |_| {
        let feed = MonitoredFeed::query().filter(MonitoredFeed::id.eq(integer(input, "feed_id")))
            .lock_for_update().first().await?.ok_or_else(|| invalid("feed_id", "The selected feed does not exist."))?;
        let now = laravel::now().in_tz("Europe/Brussels")?.datetime();
        let values = Values::new().set("last_checked_at", now).set("updated_at", now);
        if let Some(error) = input["error"].as_str() {
            db::table("monitored_feeds").filter(col("id").eq(feed.id)).update(values.set("last_error", error)).await?;
            return Ok(json!({"feed":feed_resource(&self::feed(feed.id).await?)?,"new_items":[]}));
        }
        let initializing = feed.baseline_before.is_none();
        let mut new_items = Vec::new();
        let items = input["items"].as_array().ok_or_else(|| invalid("items", "An array is required."))?;
        for item in items {
            let identifier = item["identifier"].as_str().unwrap_or_default();
            let url = item["url"].as_str().unwrap_or_default();
            let identifier_hash = hex::encode(Sha256::digest(identifier));
            let url_hash = hex::encode(Sha256::digest(url));
            if SeenFeedItem::query().filter(SeenFeedItem::monitored_feed_id.eq(feed.id))
                .filter(db::any([col("identifier_hash").eq(&identifier_hash), col("url_hash").eq(&url_hash)]))
                .exists().await? { continue; }
            let published = timestamp(item, "published_at", true)?;
            let id = db::table("seen_feed_items").insert_get_id(Values::new()
                .set("monitored_feed_id", feed.id).set("identifier", identifier).set("url", url)
                .set("identifier_hash", identifier_hash).set("url_hash", url_hash)
                .set("title", item["title"].as_str()).set("published_at", published.map(|date| date.in_tz("Europe/Brussels").map(|date| date.datetime())).transpose()?)
                .set("seen_at", now).set("created_at", now).set("updated_at", now), "id").await?;
            let baseline = feed.baseline_before.map(stored_timestamp).transpose()?;
            if !initializing && published.is_none_or(|date| baseline.is_some_and(|baseline| date > baseline)) {
                new_items.push(item_resource(&SeenFeedItem::query().find(id).await?.or_abort(404)?)?);
            }
        }
        let initialized = initializing && !items.is_empty();
        let mut values = values.set("last_error", None::<String>);
        if initialized { values = values.set("baseline_before", now); }
        db::table("monitored_feeds").filter(col("id").eq(feed.id)).update(values).await?;
        Ok(json!({"feed":feed_resource(&self::feed(feed.id).await?)?,"initialized":initialized,"new_items":new_items}))
    }).await
}
