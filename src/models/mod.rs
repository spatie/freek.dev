use laravel::auth::{Authenticatable, MustVerifyEmail, RememberToken};
use laravel::hash::PasswordHash;
use laravel::model::model;
use laravel::time::{Timestamp, ZonedDateTime, civil::DateTime, tz::TimeZone};

#[model(morph = "App\\Models\\Post")]
pub struct Post {
    pub id: i64,
    pub title: String,
    pub slug: String,
    pub text: Option<String>,
    pub html: Option<String>,
    #[default]
    pub author: String,
    pub publish_date: Option<DateTime>,
    pub published: bool,
    pub archived: bool,
    pub original_content: bool,
    pub external_url: Option<String>,
    pub submitted_by_user_id: Option<i64>,
    #[default]
    pub send_automated_tweet: bool,
    pub author_twitter_handle: Option<String>,
    #[default]
    pub tweet_sent: bool,
    #[default]
    pub toot_sent: bool,
    pub tweet_url: Option<String>,
    pub shared_tweet_url: Option<String>,
    pub shared_tweet_text: Option<String>,
    pub shared_tweet_author: Option<String>,
    pub series_slug: Option<String>,
    pub related_post_ids: Option<serde_json::Value>,
    #[serde(skip)]
    pub preview_secret: String,
}

impl spatie_tags::HasTags for Post {
    type Tag = spatie_tags::Tag;
}

impl Post {
    pub fn path(&self) -> String {
        format!("/{}-{}", self.id, self.slug)
    }

    pub fn publication_time(&self) -> laravel::Result<Option<ZonedDateTime>> {
        // PHP stores Brussels wall time in DATETIME and resolves both DST gaps and folds later.
        self.publish_date
            .map(|date| {
                Ok(TimeZone::get("Europe/Brussels")?
                    .to_ambiguous_zoned_datetime(date)
                    .later()?)
            })
            .transpose()
    }
}

#[model]
#[derive(Authenticatable, MustVerifyEmail)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub email: String,
    pub email_verified_at: Option<Timestamp>,
    pub admin: bool,
    pub twitter_handle: Option<String>,
    #[serde(skip)]
    pub password: PasswordHash,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
}

#[model]
pub struct Link {
    pub id: i64,
    pub user_id: i64,
    pub title: String,
    pub slug: String,
    pub text: Option<String>,
    pub url: String,
    pub status: String,
    pub publish_date: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
}

impl spatie_suspicious_login::LoginUser for User {
    fn suspicious_login_email(&self) -> Option<&str> {
        Some(&self.email)
    }
}

impl From<&User> for laravel::mail::Address {
    fn from(user: &User) -> Self {
        Self::new(&user.email)
    }
}

#[model]
pub struct NewsletterCampaign {
    pub id: i64,
    pub mailcoach_uuid: String,
    pub name: String,
    pub slug: String,
    pub web_view_html: String,
    pub sent_at: DateTime,
    pub edition_number: i64,
}

#[model]
pub struct NewsletterTestimonial {
    pub id: i64,
    pub author_name: String,
    pub author_title: Option<String>,
    pub author_url: Option<String>,
    pub text: String,
    pub is_active: bool,
    pub sort_order: i64,
    pub avatar_url: Option<String>,
}

#[model]
pub struct Talk {
    pub id: i64,
    pub title: String,
    pub location: String,
    pub presented_at: Timestamp,
    pub video_link: Option<String>,
    pub slides_link: Option<String>,
    pub joindin_link: Option<String>,
}

#[model]
pub struct Video {
    pub id: i64,
    pub title: String,
    pub text: String,
    pub embed: String,
    pub html: Option<String>,
    pub created_at: Option<Timestamp>,
}

#[model]
pub struct MonitoredFeed {
    pub id: i64,
    pub name: String,
    pub url: String,
    #[serde(skip)]
    pub url_hash: String,
    pub r#type: String,
    pub enabled: bool,
    pub baseline_before: Option<DateTime>,
    pub last_checked_at: Option<DateTime>,
    pub last_error: Option<String>,
    // PHP wall-clock timestamps are written explicitly, without the model's UTC stamping.
    #[column("created_at")]
    pub created_on: Option<DateTime>,
    #[column("updated_at")]
    pub updated_on: Option<DateTime>,
}

#[model]
pub struct SeenFeedItem {
    pub id: i64,
    pub monitored_feed_id: i64,
    pub identifier: String,
    #[serde(skip)]
    pub identifier_hash: String,
    pub url: String,
    #[serde(skip)]
    pub url_hash: String,
    pub title: Option<String>,
    pub published_at: Option<DateTime>,
    pub seen_at: DateTime,
    #[column("created_at")]
    pub created_on: Option<DateTime>,
    #[column("updated_at")]
    pub updated_on: Option<DateTime>,
}
