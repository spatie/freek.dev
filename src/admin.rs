mod analytics;
mod resources;

use std::collections::BTreeMap;

use laravel::db::{self, AnyRow, Values, col};
use laravel::http::Next;
use laravel::prelude::*;
use laravel::time::civil::{Date, DateTime};
use laravel::view::View;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use spatie_tags::{Tag, Taggable, Tags};

use crate::{
    content,
    models::{Post, User},
};
use resources::{RESOURCES, Resource, resource};

type Form = BTreeMap<String, Option<String>>;

#[laravel::http::middleware]
pub async fn authorize(request: Request, next: Next) -> laravel::Result<Response> {
    let Some(user) = request.user::<User>().await? else {
        return Ok(Redirect::to("/login").into_response());
    };
    laravel::abort_unless(user.email == "freek@spatie.be", 403)?;
    Ok(next
        .run(request)
        .await
        .with_header("cache-control", "private, no-store"))
}

pub fn routes(route: &mut Router) {
    route.middleware(authorize).group(|route| {
        route.get("/admin", || async { Redirect::to("/admin/posts") });
        route.get("/admin/dashboard", analytics::dashboard);
        route.get("/admin/analytics", analytics::index);
        route.get("/admin/generate-newsletter", newsletter);
        route.post("/admin/generate-newsletter", generate_newsletter);
        route.post("/admin/load-tweet", load_tweet);
        route.post("/admin/markdown-preview", markdown_preview);
        route.post("/admin/attachments", upload);
        route.get("/admin/search", search);
        route.get("/admin/{resource}", index);
        route.get("/admin/{resource}/create", create);
        route.post("/admin/{resource}", store);
        route.post("/admin/{resource}/bulk-delete", bulk_delete);
        route.get("/admin/{resource}/{id}/edit", edit);
        route.post("/admin/{resource}/{id}", update);
        route.post("/admin/{resource}/{id}/{action}", action);
    });
}

#[laravel::query]
#[derive(Default, Serialize)]
pub struct Listing {
    #[serde(default)]
    q: String,
    sort: Option<String>,
    direction: Option<String>,
    page: Option<u32>,
    per_page: Option<u32>,
}

fn query(resource: Resource, listing: &Listing) -> db::Builder {
    let mut query = db::table(resource.table);
    if !listing.q.trim().is_empty() && !resource.searchable.is_empty() {
        query = query.filter(db::any(
            resource
                .searchable
                .iter()
                .map(|field| col(*field).like(format!("%{}%", listing.q.trim()))),
        ));
    }
    query
}

pub async fn index(
    Params(slug): Params<String>,
    Query(listing): Query<Listing>,
) -> laravel::Result<View> {
    let resource = resource(&slug)?;
    let per_page = match listing.per_page {
        Some(10 | 25 | 50 | 100) => listing.per_page.unwrap_or(50),
        _ => 50,
    };
    let page = listing.page.unwrap_or(1).clamp(1, 100_000);
    let count = query(resource, &listing).count().await?;
    let sort = listing
        .sort
        .as_deref()
        .filter(|sort| {
            resource.columns.contains(sort) && !matches!(*sort, "formatted_type" | "avatar_url")
        })
        .unwrap_or(resource.sort);
    let descending = listing
        .direction
        .as_deref()
        .map_or(resource.descending, |direction| direction == "desc");
    let mut records = query(resource, &listing);
    if resource.slug == "posts" && sort == "publish_date" {
        records =
            records.order_by(db::raw!("CASE WHEN publish_date IS NULL THEN 0 ELSE 1 END").asc());
    }
    records = records
        .order_by(if descending {
            col(sort).desc()
        } else {
            col(sort).asc()
        })
        .order_by(col("id").desc());
    let rows = records
        .offset(u64::from(page - 1) * u64::from(per_page))
        .limit(u64::from(per_page))
        .into_query()
        .select()
        .await?;
    let mut items = Vec::new();
    for row in rows {
        items.push(table_row(resource, &row).await?);
    }
    let columns: Vec<_> = resource
        .columns
        .iter()
        .map(|name| json!({"name":name,"label":resources::label(name)}))
        .collect();
    let suffix = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("q", &listing.q)
        .append_pair("sort", sort)
        .append_pair("direction", if descending { "desc" } else { "asc" })
        .append_pair("per_page", &per_page.to_string())
        .finish();
    Ok(view(
        "blog::admin.index",
        data! { resource, resources => RESOURCES, items, columns, count, page, per_page, listing, suffix, descending, sort, has_more => u64::from(page) * u64::from(per_page) < count },
    ))
}

async fn table_row(resource: Resource, row: &AnyRow) -> laravel::Result<Value> {
    let id: i64 = row.try_get("id")?;
    let mut cells = Vec::new();
    for name in resource.columns {
        let value = match *name {
            "published" | "original_content" | "is_active" => json!(row.try_get::<bool>(*name)?),
            "external_url" => json!(
                row.try_get::<Option<String>>(*name)?
                    .is_some_and(|url| !url.is_empty())
            ),
            "sort_order" => json!(row.try_get::<i64>(*name)?),
            "name" if resource.slug == "tags" => {
                row.try_get::<db::Json<Value>>("name")?.0["en"].clone()
            }
            "formatted_type" => {
                let tweet = row
                    .try_get::<Option<String>>("shared_tweet_url")?
                    .is_some_and(|url| !url.is_empty())
                    || Taggable::new("App\\Models\\Post", id)
                        .tags()
                        .get()
                        .await?
                        .iter()
                        .any(|tag| tag.name.0["en"] == "tweet");
                json!(if tweet {
                    "Tweet"
                } else if row.try_get::<bool>("original_content")? {
                    "Original"
                } else {
                    "Link"
                })
            }
            "starts_at" | "ends_at" => {
                let date: Option<Date> = row.try_get(*name)?;
                json!(
                    date.map(|date| date.strftime("%b %-d, %Y").to_string())
                        .unwrap_or_default()
                )
            }
            "publish_date" | "created_at" | "presented_at" => {
                let date: Option<DateTime> = row.try_get(*name)?;
                json!(
                    date.map(|date| date
                        .strftime(if *name == "publish_date" {
                            "%b %-d, %Y %H:%M"
                        } else {
                            "%b %-d, %Y"
                        })
                        .to_string())
                        .unwrap_or_else(|| if *name == "publish_date" {
                            "Not scheduled".into()
                        } else {
                            "—".into()
                        })
                )
            }
            _ => json!(row.try_get::<Option<String>>(*name)?.unwrap_or_default()),
        };
        cells.push(json!({"name":name,"value":value}));
    }
    let preview = if resource.slug == "posts" {
        let path = format!("/{}-{}", id, row.try_get::<String>("slug")?);
        if row.try_get::<bool>("published")? {
            path
        } else {
            format!(
                "{path}?preview_secret={}",
                row.try_get::<String>("preview_secret")?
            )
        }
    } else if resource.slug == "links" {
        safe_url(&row.try_get::<String>("url")?).unwrap_or_default()
    } else {
        String::new()
    };
    Ok(json!({"id":id,"cells":cells,"preview":preview}))
}

pub async fn create(Params(slug): Params<String>) -> laravel::Result<Response> {
    let resource = resource(&slug)?;
    let values: serde_json::Map<String, Value> = resource
        .fields
        .iter()
        .map(|field| {
            (
                field.name.to_owned(),
                match field.name {
                    "send_automated_tweet" | "is_active" => json!(true),
                    "sort_order" => json!(0),
                    "status" => json!("pending"),
                    _ if field.kind == "checkbox" => json!(false),
                    _ => json!(""),
                },
            )
        })
        .collect();
    form(resource, None, values.into(), BTreeMap::new(), 200).await
}

pub async fn edit(Params((slug, id)): Params<(String, i64)>) -> laravel::Result<Response> {
    let resource = resource(&slug)?;
    let values = record(resource, id).await?;
    form(resource, Some(id), values, BTreeMap::new(), 200).await
}

async fn record(resource: Resource, id: i64) -> laravel::Result<Value> {
    let row = db::table(resource.table)
        .filter(col("id").eq(id))
        .limit(1)
        .into_query()
        .select()
        .await?
        .into_iter()
        .next()
        .or_abort(404)?;
    let mut values = serde_json::Map::new();
    for field in resource.fields {
        let value = match field.kind {
            "tags" => json!(
                Taggable::new("App\\Models\\Post", id)
                    .tags()
                    .get()
                    .await?
                    .iter()
                    .filter_map(|tag| tag.name.0["en"].as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            "checkbox" => json!(row.try_get::<bool>(field.name)?),
            "number" | "user" => json!(
                row.try_get::<Option<i64>>(field.name)?
                    .map(|value| value.to_string())
                    .unwrap_or_default()
            ),
            "date" if resource.slug == "ads" => json!(
                row.try_get::<Option<Date>>(field.name)?
                    .map(|date| date.to_string())
                    .unwrap_or_default()
            ),
            "date" | "datetime-local" => json!(
                row.try_get::<Option<DateTime>>(field.name)?
                    .map(|date| if field.kind == "date" {
                        date.date().to_string()
                    } else {
                        date.strftime("%Y-%m-%dT%H:%M:%S").to_string()
                    })
                    .unwrap_or_default()
            ),
            _ if resource.slug == "tags" => row.try_get::<db::Json<Value>>("name")?.0["en"].clone(),
            _ => json!(
                row.try_get::<Option<String>>(field.name)?
                    .unwrap_or_default()
            ),
        };
        values.insert(field.name.into(), value);
    }
    if resource.slug == "posts" {
        values.insert(
            "preview".into(),
            table_row(resource, &row).await?["preview"].clone(),
        );
    }
    Ok(values.into())
}

async fn form(
    resource: Resource,
    id: Option<i64>,
    values: Value,
    errors: BTreeMap<String, String>,
    status: u16,
) -> laravel::Result<Response> {
    let users = if resource.slug == "posts" {
        User::query().order_by(User::name.asc()).get().await?
    } else {
        Vec::new()
    };
    let sections: Vec<_> = resource.fields.iter().map(|field| field.section).fold(
        Vec::new(),
        |mut sections, section| {
            if !sections.contains(&section) {
                sections.push(section);
            }
            sections
        },
    );
    Ok(view(
        "blog::admin.form",
        data! { resource, resources => RESOURCES, id, values, errors, users, sections },
    )
    .into_response()
    .with_status(status))
}

pub async fn store(Params(slug): Params<String>, request: Request) -> laravel::Result<Response> {
    save(resource(&slug)?, None, request).await
}

pub async fn update(
    Params((slug, id)): Params<(String, i64)>,
    request: Request,
) -> laravel::Result<Response> {
    let resource = resource(&slug)?;
    record(resource, id).await?;
    save(resource, Some(id), request).await
}

fn text<'a>(form: &'a Form, key: &str) -> &'a str {
    form.get(key)
        .and_then(|value| value.as_deref())
        .unwrap_or_default()
        .trim()
}
fn checked(form: &Form, key: &str) -> bool {
    matches!(text(form, key), "true" | "1" | "on")
}

fn safe_url(value: &str) -> Option<String> {
    url::Url::parse(value)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .map(|_| value.to_owned())
}

fn valid_tweet_url(value: &str) -> bool {
    regex::Regex::new(
        r"^https://(?:www\.)?(?:x|twitter)\.com/[a-zA-Z0-9_]{1,15}/status/[0-9]+(?:[/?#][^\s]*)?$",
    )
    .is_ok_and(|regex| regex.is_match(value))
}

async fn save(resource: Resource, id: Option<i64>, request: Request) -> laravel::Result<Response> {
    crate::copy_preview::require_writable()?;
    let input: Form = request.parse()?;
    let mut errors = BTreeMap::new();
    let mut values = Values::new();
    let mut displayed = serde_json::Map::new();
    for field in resource.fields {
        let value = text(&input, field.name);
        displayed.insert(
            field.name.into(),
            if field.kind == "checkbox" {
                json!(checked(&input, field.name))
            } else {
                json!(value)
            },
        );
        if field.kind == "readonly" || field.kind == "tags" {
            continue;
        }
        if field.required && value.is_empty() {
            errors.insert(field.name.into(), format!("{} is required.", field.label));
        }
        if matches!(field.kind, "text" | "email" | "url") && value.chars().count() > 255 {
            errors.insert(field.name.into(), "Use at most 255 characters.".into());
        }
        if field.kind == "url" && !value.is_empty() && safe_url(value).is_none() {
            errors.insert(field.name.into(), "Use an HTTP or HTTPS URL.".into());
        }
        if field.kind == "email"
            && (!value.contains('@')
                || value
                    .split('@')
                    .next_back()
                    .is_none_or(|domain| !domain.contains('.')))
        {
            errors.insert(field.name.into(), "Enter a valid email address.".into());
        }
        values = match field.kind {
            "checkbox" => values.set(field.name, checked(&input, field.name)),
            "number" | "user" => {
                let number = if value.is_empty() {
                    None
                } else {
                    value.parse::<i64>().ok()
                };
                if !value.is_empty() && number.is_none() {
                    errors.insert(field.name.into(), "Enter a whole number.".into());
                }
                if field.name == "sort_order" && number.is_some_and(|number| number < 0) {
                    errors.insert(field.name.into(), "Use zero or a positive number.".into());
                }
                if field.kind == "user"
                    && let Some(number) = number
                    && !User::query().filter(User::id.eq(number)).exists().await?
                {
                    errors.insert(field.name.into(), "Choose an existing user.".into());
                }
                values.set(
                    field.name,
                    if field.kind == "number" {
                        Some(number.unwrap_or(0))
                    } else {
                        number
                    },
                )
            }
            "date" if resource.slug == "ads" => {
                let date = value.parse::<Date>().ok();
                if date.is_none() {
                    errors.insert(field.name.into(), "Enter a valid date.".into());
                }
                values.set(field.name, date)
            }
            "date" | "datetime-local" => {
                let date = if value.is_empty() {
                    None
                } else if field.kind == "date" {
                    value.parse::<Date>().ok().map(|date| date.at(0, 0, 0, 0))
                } else {
                    value.parse::<DateTime>().ok()
                };
                if !value.is_empty() && date.is_none() {
                    errors.insert(field.name.into(), "Enter a valid date.".into());
                }
                values.set(field.name, date)
            }
            _ => values.set(
                field.name,
                if field.required || matches!(field.name, "title" | "url" | "text") {
                    Some(value)
                } else {
                    (!value.is_empty()).then_some(value)
                },
            ),
        };
    }
    if resource.slug == "users"
        && db::table("users")
            .filter(col("email").eq(text(&input, "email")))
            .filter(col("id").ne(id.unwrap_or(0)))
            .exists()
            .await?
    {
        errors.insert(
            "email".into(),
            "This email address is already in use.".into(),
        );
    }
    if resource.slug == "posts" {
        let tweet = text(&input, "shared_tweet_url");
        if tweet.is_empty() && text(&input, "text").is_empty() {
            errors.insert("text".into(), "Text is required for a regular post.".into());
        }
        if !tweet.is_empty() {
            if !valid_tweet_url(tweet) {
                errors.insert(
                    "shared_tweet_url".into(),
                    "Use a tweet URL such as https://x.com/username/status/123.".into(),
                );
            }
            for name in ["shared_tweet_author", "shared_tweet_text"] {
                if text(&input, name).is_empty() {
                    errors.insert(
                        name.into(),
                        "Load the tweet or enter its author and text.".into(),
                    );
                }
            }
            if text(&input, "shared_tweet_text").chars().count() > 20_000 {
                errors.insert(
                    "shared_tweet_text".into(),
                    "Use at most 20,000 characters.".into(),
                );
            }
            if let Some(id) = id {
                let previous = record(resource, id).await?;
                if previous["shared_tweet_url"].as_str().unwrap_or_default() != tweet
                    && previous["shared_tweet_author"] == displayed["shared_tweet_author"]
                    && previous["shared_tweet_text"] == displayed["shared_tweet_text"]
                {
                    errors.insert(
                        "shared_tweet_text".into(),
                        "The URL changed. Load the new tweet or replace its snapshot.".into(),
                    );
                }
            }
            values = values.set("original_content", false);
        }
        values = values.set("slug", text(&input, "title").slug());
        if text(&input, "intent") == "schedule" {
            values = values.set(
                "publish_date",
                crate::community::next_free_publish_date().await?,
            );
        }
        if id.is_none() {
            values = values
                .set("preview_secret", laravel::str::random(32))
                .set("archived", false);
        }
    }
    if matches!(resource.slug, "ads" | "videos") {
        values = values.set("html", content::editorial(text(&input, "text"))?);
    }
    if !errors.is_empty() {
        return form(resource, id, displayed.into(), errors, 422).await;
    }
    let id = db::transaction(async |_| {
        let id = if resource.slug == "tags" {
            let tags = Tags::new("en")?;
            if let Some(id) = id {
                let mut tag = Tag::query().find(id).await?.or_abort(404)?;
                tags.rename(&mut tag, text(&input, "name")).await?;
                id
            } else {
                tags.find_or_create(text(&input, "name"), None).await?.id
            }
        } else {
            values = values.set("updated_at", laravel::time::Timestamp::now());
            if let Some(id) = id {
                db::table(resource.table)
                    .filter(col("id").eq(id))
                    .update(values)
                    .await?;
                id
            } else {
                values = values.set("created_at", laravel::time::Timestamp::now());
                if resource.slug == "users" {
                    values = values
                        .set(
                            "password",
                            laravel::hash::make(&laravel::hash::Password::from(
                                laravel::str::random(64),
                            ))
                            .await?
                            .0,
                        )
                        .set("admin", false);
                }
                if resource.slug == "links" {
                    values = values
                        .set("user_id", request.user::<User>().await?.or_abort(403)?.id)
                        .set("slug", text(&input, "title").slug())
                        .set("status", "pending");
                }
                db::table(resource.table)
                    .insert_get_id(values, "id")
                    .await?
            }
        };
        if resource.slug == "posts" {
            let names: Vec<_> = text(&input, "tags")
                .split(',')
                .map(str::trim)
                .filter(|tag| !tag.is_empty())
                .collect();
            Taggable::new("App\\Models\\Post", id)
                .sync_names(&Tags::new("en")?, &names, None)
                .await?;
            crate::publication::post_saved(id).await?;
        }
        Ok(id)
    })
    .await?;
    if resource.slug != "posts" {
        invalidate().await?;
    }
    Ok(Redirect::to(format!("/admin/{}/{id}/edit", resource.slug))
        .with("status", "Saved successfully.")
        .into_response())
}

async fn invalidate() -> laravel::Result<()> {
    spatie_responsecache::ResponseCache::new(&laravel::config().cache.default, "blog")
        .clear()
        .await?;
    crate::edge_cache::PurgeEdgeCache.dispatch().await?;
    Ok(())
}

pub async fn action(
    Params((slug, id, action)): Params<(String, i64, String)>,
) -> laravel::Result<Redirect> {
    crate::copy_preview::require_writable()?;
    let resource = resource(&slug)?;
    record(resource, id).await?;
    match (resource.slug, action.as_str()) {
        (_, "delete") => {
            delete(resource, &[id]).await?;
            return Ok(Redirect::to(format!("/admin/{}", resource.slug))
                .with("status", "Deleted successfully."));
        }
        ("posts", "schedule") => {
            db::transaction(async |_| {
                if Post::query()
                    .find(id)
                    .await?
                    .or_abort(404)?
                    .publish_date
                    .is_none()
                {
                    let date = crate::community::next_free_publish_date().await?;
                    Post::query()
                        .filter(Post::id.eq(id))
                        .update()
                        .publish_date(date)
                        .await?;
                    crate::publication::post_saved(id).await?;
                }
                Ok(())
            })
            .await?;
        }
        ("links", "approve") => {
            crate::community::approve_link(id).await?;
        }
        ("links", "reject") => {
            crate::community::reject_link(id).await?;
        }
        ("links", "approve-and-create-post") => {
            crate::community::approve_link_and_create_post(id).await?;
        }
        _ => return Err(laravel::abort(404)),
    }
    Ok(Redirect::to(format!("/admin/{}/{id}/edit", resource.slug))
        .with("status", "Action completed."))
}

async fn delete(resource: Resource, ids: &[i64]) -> laravel::Result<()> {
    db::transaction(async |_| {
        if resource.slug == "posts" {
            for id in ids {
                Taggable::new("App\\Models\\Post", *id).detach_all().await?;
            }
        }
        if resource.slug == "tags" {
            db::table("taggables")
                .filter(col("tag_id").is_in(ids))
                .delete()
                .await?;
        }
        db::table(resource.table)
            .filter(col("id").is_in(ids))
            .delete()
            .await?;
        Ok(())
    })
    .await?;
    invalidate().await
}

#[derive(Deserialize)]
pub struct Selection {
    #[serde(default)]
    ids: Vec<i64>,
}

pub async fn bulk_delete(
    Params(slug): Params<String>,
    request: Request,
) -> laravel::Result<Redirect> {
    crate::copy_preview::require_writable()?;
    let resource = resource(&slug)?;
    let selection: Selection = request.parse()?;
    laravel::abort_unless(selection.ids.len() <= 100, 422)?;
    delete(resource, &selection.ids).await?;
    Ok(Redirect::to(format!("/admin/{}", resource.slug))
        .with("status", "Selected records deleted."))
}

pub async fn search(Query(listing): Query<Listing>) -> laravel::Result<View> {
    let mut results = Vec::new();
    if !listing.q.trim().is_empty() {
        for resource in RESOURCES
            .iter()
            .filter(|resource| !resource.searchable.is_empty())
        {
            for row in query(*resource, &listing)
                .limit(10)
                .into_query()
                .select()
                .await?
            {
                let title = if resource.slug == "tags" {
                    row.try_get::<db::Json<Value>>("name")?.0["en"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned()
                } else {
                    row.try_get::<String>(resource.searchable[0])?
                };
                results.push(json!({"title":title,"resource":resource.label,"url":format!("/admin/{}/{}/edit",resource.slug,row.try_get::<i64>("id")?)}));
            }
        }
    }
    Ok(view(
        "blog::admin.search",
        data! { resources => RESOURCES, listing, results },
    ))
}

pub async fn newsletter() -> View {
    view("blog::admin.newsletter", data! { resources => RESOURCES })
}

pub async fn generate_newsletter() -> laravel::Result<Response> {
    crate::copy_preview::require_writable()?;
    let result = async {
        let client = laravel::container::resolve::<spatie_mailcoach_sdk::Mailcoach>().await?;
        crate::newsletter_draft::create_campaign(&client).await
    }
    .await;
    match result {
        Ok(result) => Ok(view(
            "blog::admin.newsletter",
            data! { resources => RESOURCES, result },
        )
        .into_response()),
        Err(error) => {
            laravel::report(error);
            Ok(view("blog::admin.newsletter",data! { resources => RESOURCES, failure => "The newsletter could not be created. Check Mailcoach configuration and try again." }).into_response().with_status(502))
        }
    }
}

pub async fn markdown_preview(request: Request) -> laravel::Result<Json<Value>> {
    let input: Form = request.parse()?;
    Ok(Json(
        json!({"html":content::editorial(text(&input,"text"))?}),
    ))
}

#[derive(Deserialize, laravel::validation::Validate)]
#[validate(anyone)]
struct Attachment {
    #[validate(
        required,
        mimes("png", "jpg", "gif", "webp", "pdf"),
        max_kilobytes = 10240
    )]
    file: laravel::http::UploadedFile,
}

pub async fn upload(request: Request) -> laravel::Result<Json<Value>> {
    crate::copy_preview::require_writable()?;
    let attachment = request.validate::<Attachment>().await?;
    let config = laravel::config();
    let disk = if config.filesystems.default == "local" {
        "public"
    } else {
        &config.filesystems.default
    };
    let path = attachment.file.store("uploads").disk(disk).await?;
    let url = laravel::storage::disk(disk)?.url(&path).await?;
    Ok(Json(
        json!({"url":url,"image":attachment.file.content_type().is_some_and(|mime| mime.starts_with("image/"))}),
    ))
}

pub async fn load_tweet(request: Request) -> laravel::Result<Json<Value>> {
    crate::copy_preview::require_writable()?;
    let input: Form = request.parse()?;
    let url = text(&input, "shared_tweet_url");
    if !valid_tweet_url(url) {
        return Err(laravel::validation::InvalidInput::new()
            .with(
                "shared_tweet_url",
                "Use a tweet URL such as https://x.com/username/status/123.",
            )
            .into());
    }
    let response = laravel::http::client::get("https://publish.x.com/oembed")
        .query([("url", url), ("omit_script", "true")])
        .timeout(10.seconds())
        .send()
        .await?;
    laravel::abort_unless(response.successful(), 502)?;
    let snapshot: Value = response.json()?;
    let author = snapshot["author_name"]
        .as_str()
        .filter(|author| !author.is_empty())
        .or_abort(502)?;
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
        .or_abort(502)?
        .text()
        .collect::<String>();
    Ok(Json(
        json!({"shared_tweet_author":author,"shared_tweet_text":text.trim()}),
    ))
}
