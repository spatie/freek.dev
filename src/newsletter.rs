use laravel::prelude::*;
use laravel::view::View;

use crate::models::NewsletterCampaign;

#[derive(Clone, Debug)]
pub struct NewsletterConfig {
    pub email_list_uuid: String,
}

pub async fn archive() -> laravel::Result<View> {
    let campaigns = NewsletterCampaign::query()
        .order_by(NewsletterCampaign::sent_at.desc())
        .get()
        .await?;
    Ok(view("blog::newsletter-archive", data! { campaigns }))
}

pub async fn campaign(Params(slug): Params<String>) -> laravel::Result<View> {
    let campaign = NewsletterCampaign::query()
        .filter(NewsletterCampaign::slug.eq(slug))
        .first()
        .await?
        .or_abort(404)?;
    Ok(view("blog::newsletter-campaign", data! { campaign }))
}
