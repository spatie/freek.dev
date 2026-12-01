use laravel::console::Console;
use laravel::db::col;
use laravel::prelude::*;
use laravel::time::{
    ToSpan,
    civil::{Date, DateTime},
    fmt::temporal::DateTimeParser,
    tz::TimeZone,
};
use serde::Serialize;
use spatie_mailcoach_sdk::{CreateCampaign, ListOptions, Mailcoach, MailcoachConfig};

use crate::{
    content,
    models::{Link, Post, User},
    newsletter::NewsletterConfig,
    topics,
};

#[derive(Serialize)]
struct NewsletterPost {
    title: String,
    url: String,
    excerpt: String,
    original: bool,
    tweet_url: Option<String>,
    tweet_author: Option<String>,
    tweet_handle: String,
    tweet_lines: Vec<String>,
    has_comment: bool,
}

impl NewsletterPost {
    fn new(post: Post) -> Self {
        let excerpt = content::automatic_excerpt(&post);
        let excerpt =
            scraper::Html::parse_fragment(excerpt.split("<blockquote>").next().unwrap_or_default())
                .root_element()
                .text()
                .collect::<String>()
                .trim()
                .to_owned();
        let url = post
            .shared_tweet_url
            .as_ref()
            .filter(|url| !url.is_empty())
            .or_else(|| post.external_url.as_ref().filter(|url| !url.is_empty()))
            .cloned()
            .unwrap_or_else(|| {
                format!(
                    "{}{}",
                    laravel::config().app.url.trim_end_matches('/'),
                    post.path()
                )
            });
        let tweet_handle = post
            .shared_tweet_url
            .as_deref()
            .and_then(|url| url::Url::parse(url).ok())
            .and_then(|url| url.path_segments()?.next().map(str::to_owned))
            .unwrap_or_default();
        Self {
            title: html_escape::decode_html_entities(&post.title).into_owned(),
            url,
            excerpt,
            original: post.original_content,
            tweet_url: post.shared_tweet_url,
            tweet_author: post.shared_tweet_author,
            tweet_handle,
            tweet_lines: post
                .shared_tweet_text
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect(),
            has_comment: post.text.is_some_and(|text| !text.trim().is_empty()),
        }
    }
}

#[laravel::console::command("newsletter:generate")]
pub async fn generate(console: &mut Console, client: Inject<Mailcoach>) -> laravel::Result<()> {
    let result = create_campaign(&client).await?;
    console.info(format!(
        "freek.dev newsletter #{} has been created with posts from {} until {}!",
        result.edition, result.start, result.end
    ));
    console.info(format!("Mailcoach URL: {}", result.url));
    Ok(())
}

#[derive(Serialize)]
pub struct GeneratedNewsletter {
    pub edition: i64,
    pub start: String,
    pub end: String,
    pub url: String,
}

pub async fn create_campaign(client: &Mailcoach) -> laravel::Result<GeneratedNewsletter> {
    crate::copy_preview::require_writable()?;
    let page = client
        .campaigns(&ListOptions::default())
        .await
        .map_err(|error| laravel::Error::new(502, error))?;
    // The source selects the first matching campaign in Mailcoach's default ordering, including drafts.
    let latest = page
        .data
        .into_iter()
        .find(|campaign| campaign.name.starts_with("freek.dev newsletter"))
        .ok_or_else(|| laravel::Error::msg("Could not find a freek.dev campaign"))?;
    let edition = crate::newsletter::edition_number(&latest.name) + 1;
    let zone = TimeZone::get("Europe/Brussels")?;
    // Carbon keeps the campaign timestamp's calendar date/offset, rather than converting to Brussels.
    let created =
        DateTimeParser::new().parse_pieces(latest.created_at.as_deref().or_abort(502)?)?;
    let start = created.date().checked_add(1.day())?.at(0, 0, 0, 0);
    let now = laravel::now().with_time_zone(zone);
    let end = now.date().at(23, 59, 59, 999_999_999);
    let (recent_posts, recent_tweets) = posts(start, end).await?;
    // Carbon's subYear overflows February 29 into March 1 instead of clamping to February 28.
    let old_end = Date::new(now.year() - 1, now.month(), 1)?.checked_add((now.day() - 1).days())?;
    let (old_posts, _) = posts(
        old_end.checked_sub(2.weeks())?.at(0, 0, 0, 0),
        old_end.at(23, 59, 59, 999_999_999),
    )
    .await?;
    let links = Link::query()
        .filter(Link::status.eq("approved"))
        .filter(col("publish_date").ge(start))
        .filter(col("publish_date").le(end))
        .get()
        .await?;
    let urls: Vec<_> = links.iter().map(|link| link.url.clone()).collect();
    let existing: std::collections::HashSet<_> = Post::query()
        .filter(Post::external_url.is_in(&urls))
        .get()
        .await?
        .into_iter()
        .filter_map(|post| post.external_url)
        .collect();
    let mut community_links = Vec::new();
    for link in links
        .into_iter()
        .filter(|link| !existing.contains(&link.url))
    {
        let user = User::query().find(link.user_id).await?.or_abort(500)?;
        community_links.push(serde_json::json!({"title":html_escape::decode_html_entities(&link.title),"url":link.url,"author":user.name}));
    }
    let suffix = match edition % 100 {
        11..=13 => "th",
        _ => match edition % 10 {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        },
    };
    let markdown = view("blog::newsletter-template", data! {
        recent_posts, recent_tweets, community_links, old_posts, edition_number => format!("{edition}{suffix}")
    }).render()?.to_string();
    let title = format!("freek.dev newsletter #{edition}");
    let config = laravel::config();
    let campaign = client
        .create_campaign(&CreateCampaign {
            name: title.clone(),
            subject: Some(title.clone()),
            email_list_uuid: config.section::<NewsletterConfig>().email_list_uuid.clone(),
            from_email: Some("freek@spatie.be".into()),
            from_name: Some("Freek Van der Herten".into()),
            template_uuid: Some("86232043-4924-40a1-a0c6-6c9568c4e540".into()),
            fields: [
                ("title".into(), title.into()),
                (
                    "content".into(),
                    content::newsletter_markdown(&markdown, edition).into(),
                ),
            ]
            .into(),
            ..Default::default()
        })
        .await
        .map_err(|error| laravel::Error::new(502, error))?;
    let url = format!(
        "{}/campaigns/{}",
        config
            .section::<MailcoachConfig>()
            .endpoint
            .trim_end_matches('/'),
        campaign.uuid
    );
    Ok(GeneratedNewsletter {
        edition,
        start: start.date().to_string(),
        end: now.date().to_string(),
        url,
    })
}

async fn posts(
    start: DateTime,
    end: DateTime,
) -> laravel::Result<(Vec<NewsletterPost>, Vec<NewsletterPost>)> {
    let mut posts = Post::query()
        .filter(Post::published.eq(true))
        .filter(Post::archived.eq(false))
        .filter(Post::publish_date.ge(start))
        .filter(Post::publish_date.le(end))
        .order_by(Post::publish_date.desc())
        .order_by(Post::id.desc())
        .get()
        .await?;
    let ids: Vec<_> = posts.iter().map(|post| post.id).collect();
    let tags = topics::for_posts(&ids).await?;
    let has_tag = |id, name| {
        tags.get(&id)
            .is_some_and(|tags| tags.iter().any(|tag| tag.name == name))
    };
    // Preserve the source's original-first, non-PHP-before-PHP stable ordering.
    posts.sort_by_key(|post| (!post.original_content, has_tag(post.id, "php")));
    let mut articles = Vec::new();
    let mut tweets = Vec::new();
    for post in posts {
        let is_tweet = post
            .shared_tweet_url
            .as_ref()
            .is_some_and(|url| !url.is_empty())
            || has_tag(post.id, "tweet");
        if is_tweet {
            tweets.push(NewsletterPost::new(post));
        } else {
            articles.push(NewsletterPost::new(post));
        }
    }
    Ok((articles, tweets))
}
