use laravel::auth::Authenticated;
use laravel::mail::{self, Message};
use laravel::model::create;
use laravel::prelude::*;
use laravel::str::Str;
use laravel::time::{Timestamp, ToSpan};
use laravel::validation::{Valid, Validate};
use laravel::view::View;
use serde::{Deserialize, Serialize};

use crate::{
    content,
    models::{Link, User},
    posts::Listing,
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
                .map(|date| date.strftime("%b %-d, %Y").to_string())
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
    #[serde(default)]
    text: String,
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
            text: form.text,
            status: "pending",
        })
        .await?;
        let existing = crate::models::Post::query()
            .filter(crate::models::Post::external_url.eq(&link.url))
            .first()
            .await?;
        let approve = laravel::url::temporary_signed_route(approve, 1.months(), link.id)?;
        let reject = laravel::url::temporary_signed_route(reject, 1.months(), link.id)?;
        mail::to("freek@spatie.be")
            .queue(Message::new().subject("A link was submitted").html(view(
                "blog::mail-link-submitted",
                data! { link, email => user.email, existing, approve, reject },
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
    let changed = laravel::db::transaction(async |_| {
        let link = Link::query().filter(Link::id.eq(id)).lock_for_update().first().await?.or_abort(404)?;
        if link.status == "approved" { return Ok(false); }
        let user = User::query().find(link.user_id).await?.or_abort(404)?;
        Link::query().filter(Link::id.eq(id)).update().status("approved").publish_date(Timestamp::now()).await?;
        mail::to(user.email).queue(Message::new().subject("Your link was approved")
            .html(view("blog::mail-link-approved", data! { link, community => format!("{}/community", laravel::config().app.url.trim_end_matches('/')) }))).await?;
        laravel::db::after_commit(async || {
            spatie_responsecache::ResponseCache::new(&laravel::config().cache.default, "blog").clear().await
        }).await?;
        Ok(true)
    }).await?;
    Ok(view(
        "blog::notice",
        data! { title => if changed { "Link approved" } else { "Link already approved" }, text => "You can view approved links on the community page." },
    ))
}

pub async fn reject(Params(id): Params<i64>) -> laravel::Result<View> {
    Link::query().find(id).await?.or_abort(404)?;
    Link::query()
        .filter(Link::id.eq(id))
        .update()
        .status("rejected")
        .await?;
    Ok(view(
        "blog::notice",
        data! { title => "Link rejected", text => "The link will not appear on the community page." },
    ))
}
