use laravel::{model::model, time::Timestamp};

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
