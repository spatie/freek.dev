use laravel::{model::model, time::civil::DateTime};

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
