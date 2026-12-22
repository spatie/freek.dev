use laravel::auth::Authenticated;
use laravel::mail::{self, Message};
use laravel::model::create;
use laravel::prelude::*;
use laravel::str::Str;
use laravel::time::{ToSpan, Weekday, civil::DateTime};
use laravel::validation::{Valid, Validate};
use laravel::view::View;
use serde::{Deserialize, Serialize};

use crate::{
    http::handlers::posts::Listing,
    models::{Link, Post, User},
    services::content,
};

#[derive(Serialize)]
struct CommunityLink {
    title: String,
    url: String,
    text: String,
    host: String,
    date: String,
    author: String,
    twitter_handle: Option<String>,
}

pub async fn index(Query(query): Query<Listing>, request: Request) -> laravel::Result<View> {
    let page = query.page.unwrap_or(1).clamp(1, 100_000);
    let mut records = Link::query()
        .filter(Link::status.eq("approved"))
        .order_by(Link::created_at.desc())
        .offset(u64::from(page - 1) * 20)
        .limit(21)
        .get()
        .await?;
    let has_more = records.len() > 20;
    records.truncate(20);
    let mut links = Vec::new();
    for link in records {
        let author = User::query().find(link.user_id).await?.or_abort(500)?;
        links.push(CommunityLink {
            url: content::tagged_url(
                &link.url,
                &format!("community-link-{}-{}", link.id, link.slug),
            ),
            host: url::Url::parse(&link.url)?
                .host_str()
                .unwrap_or_default()
                .to_owned(),
            title: link.title,
            text: link.text.unwrap_or_default(),
            date: link
                .created_at
                .map(|date| {
                    let day = date
                        .to_zoned_datetime(laravel::time::tz::TimeZone::UTC)
                        .day();
                    let suffix = match (day % 10, day % 100) {
                        (_, 11..=13) => "th",
                        (1, _) => "st",
                        (2, _) => "nd",
                        (3, _) => "rd",
                        _ => "th",
                    };
                    date.strftime(&format!("%b %-d{suffix} %Y")).to_string()
                })
                .unwrap_or_default(),
            author: author.name,
            twitter_handle: author.twitter_handle,
        });
    }
    let user = request.user::<User>().await?;
    Ok(view(
        "blog::community",
        data! { links, page, has_more, user, path => "/community" },
    ))
}

pub async fn form() -> View {
    view("blog::link-form", data! {})
}

#[derive(Deserialize, Validate)]
#[validate(authenticated)]
pub struct Submission {
    #[validate(required, max_length = 255)]
    title: String,
    #[validate(required, url, unique("links"))]
    url: String,
    text: Option<String>,
}

pub async fn submit(
    user: Authenticated<User>,
    Valid(form): Valid<Submission>,
) -> laravel::Result<Redirect> {
    // Only HTTP(S) links are navigable public submissions, never javascript/data URLs.
    let parsed = url::Url::parse(&form.url)?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(laravel::validation::InvalidInput::new()
            .with("url", "Use an HTTP or HTTPS URL.")
            .into());
    }
    laravel::db::transaction(async |_| {
        let link = create!(Link {
            user_id: user.id,
            slug: form.title.slug(),
            title: form.title,
            url: form.url,
            text: form.text.unwrap_or_default(),
            status: "pending",
        })
        .await?;
        let existing = Post::query()
            .filter(Post::external_url.eq(&link.url))
            .first()
            .await?;
        let existing_url = existing.as_ref().map(|post| format!("{}{}", laravel::config().app.url.trim_end_matches('/'), post.path()));
        let existing_date = existing.as_ref().and_then(|post| post.publish_date)
            .map(|date| date.strftime("%b %-d, %Y").to_string());
        let description = spatie_markdown::MarkdownRenderer::new()
            .to_html(link.text.as_deref().unwrap_or_default())?;
        let approve = laravel::url::temporary_signed_route(approve, 1.months(), link.id)?;
        let approve_and_create_post =
            laravel::url::temporary_signed_route(approve_and_create_post, 1.months(), link.id)?;
        let reject = laravel::url::temporary_signed_route(reject, 1.months(), link.id)?;
        mail::to("freek@spatie.be")
            .send(Message::new().subject("A link was submitted").html(view(
                "blog::mail-link-submitted",
                data! { link, description, email => user.email, existing, existing_url, existing_date, approve, approve_and_create_post, reject },
            )))
            .await?;
        Ok(())
    })
    .await?;
    Ok(Redirect::to("/community/thanks"))
}

pub async fn thanks() -> View {
    view("blog::link-thanks", data! {})
}

pub async fn approve(Params(id): Params<i64>) -> laravel::Result<View> {
    if !Link::query().filter(Link::id.eq(id)).exists().await? {
        return Ok(missing_submission());
    }
    let changed = approve_link(id).await?;
    Ok(view(
        "blog::notice",
        data! { title => if changed { "Link approved" } else { "Link already approved" }, text => "You can view approved links on the community page." },
    ))
}

pub async fn reject(Params(id): Params<i64>) -> laravel::Result<View> {
    if !Link::query().filter(Link::id.eq(id)).exists().await? {
        return Ok(missing_submission());
    }
    reject_link(id).await?;
    Ok(view(
        "blog::notice",
        data! { title => "Link rejected", text => "The link will not appear on the community page." },
    ))
}

pub async fn approve_and_create_post(Params(id): Params<i64>) -> laravel::Result<View> {
    if !Link::query().filter(Link::id.eq(id)).exists().await? {
        return Ok(missing_submission());
    }
    let date = approve_link_and_create_post(id).await?;
    Ok(view(
        "blog::notice",
        data! {
            title => if date.is_some() { "Link approved and post created" } else { "Link already approved" },
            text => date.map(|date| format!("A draft post was scheduled for {} (Europe/Brussels).", date.strftime("%b %-d, %Y at %H:%M")))
                .unwrap_or_else(|| "You can view approved links on the community page.".into()),
        },
    ))
}

fn missing_submission() -> View {
    view(
        "blog::notice",
        data! { title => "This submission no longer exists", text => "No changes were made." },
    )
}

pub async fn approve_link(id: i64) -> laravel::Result<bool> {
    crate::preview::copy_preview::require_writable()?;
    laravel::db::transaction(async |_| {
        let link = Link::query()
            .filter(Link::id.eq(id))
            .lock_for_update()
            .first()
            .await?
            .or_abort(404)?;
        if link.status == "approved" {
            return Ok(false);
        }
        approve_record(&link).await?;
        Ok(true)
    })
    .await
}

async fn approve_record(link: &Link) -> laravel::Result<()> {
    let user = User::query().find(link.user_id).await?.or_abort(404)?;
    Link::query()
        .filter(Link::id.eq(link.id))
        .update()
        .status("approved")
        .publish_date(laravel::now().timestamp())
        .await?;
    mail::to(user.email).send(Message::new().subject("Your link was approved")
        .html(view("blog::mail-link-approved", data! { link, community => format!("{}/community", laravel::config().app.url.trim_end_matches('/')) }))).await?;
    laravel::db::after_commit(async || crate::services::publication::invalidate().await).await?;
    Ok(())
}

pub async fn reject_link(id: i64) -> laravel::Result<()> {
    crate::preview::copy_preview::require_writable()?;
    laravel::db::transaction(async |_| {
        Link::query()
            .filter(Link::id.eq(id))
            .lock_for_update()
            .first()
            .await?
            .or_abort(404)?;
        Link::query()
            .filter(Link::id.eq(id))
            .update()
            .status("rejected")
            .await?;
        laravel::db::after_commit(async || crate::services::publication::invalidate().await)
            .await?;
        Ok(())
    })
    .await
}

pub async fn approve_link_and_create_post(id: i64) -> laravel::Result<Option<DateTime>> {
    crate::preview::copy_preview::require_writable()?;
    laravel::db::transaction(async |_| {
        let link = Link::query()
            .filter(Link::id.eq(id))
            .lock_for_update()
            .first()
            .await?
            .or_abort(404)?;
        if link.status == "approved" {
            return Ok(None);
        }
        let publish_date = next_free_publish_date().await?;
        let text = link.text.as_deref().unwrap_or_default();
        let post = create!(Post {
            submitted_by_user_id: link.user_id,
            title: &link.title,
            slug: link.title.slug(),
            text,
            external_url: &link.url,
            published: false,
            archived: false,
            original_content: false,
            send_automated_tweet: true,
            publish_date,
            preview_secret: laravel::str::random(32),
        })
        .await?;
        crate::services::publication::post_saved(post.id).await?;
        approve_record(&link).await?;
        Ok(Some(publish_date))
    })
    .await
}

pub(crate) async fn next_free_publish_date() -> laravel::Result<DateTime> {
    // PHP changes only the hour, retaining minutes/seconds, even when today's 14:00 has passed.
    let mut date = laravel::now()
        .in_tz("Europe/Brussels")?
        .datetime()
        .with()
        .hour(14)
        .build()?;
    loop {
        let start = date.date().at(0, 0, 0, 0);
        let end = start.checked_add(1.days())?;
        if !matches!(date.weekday(), Weekday::Saturday | Weekday::Sunday)
            && !Post::query()
                .filter(Post::publish_date.ge(start))
                .filter(Post::publish_date.lt(end))
                .exists()
                .await?
        {
            return Ok(date);
        }
        date = date.checked_add(1.days())?;
    }
}
