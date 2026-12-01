use laravel::{model::model, time::Timestamp};

#[model]
pub struct Video {
    pub id: i64,
    pub title: String,
    pub text: String,
    pub embed: String,
    pub html: Option<String>,
    pub created_at: Option<Timestamp>,
}
