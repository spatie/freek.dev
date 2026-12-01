use laravel::{model::model, time::Timestamp};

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
