use laravel::{model::model, time::civil::DateTime};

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
