use laravel::model::model;
use laravel::time::{ZonedDateTime, civil::DateTime, tz::TimeZone};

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
