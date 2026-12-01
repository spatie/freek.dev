use laravel::{model::model, time::civil::DateTime};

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
