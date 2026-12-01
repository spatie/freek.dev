use laravel::model::model;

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
