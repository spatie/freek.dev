use laravel::prelude::*;
use laravel::view::View;

use crate::models::NewsletterCampaign;

#[derive(Clone, Debug)]
pub struct NewsletterConfig {
    pub email_list_uuid: String,
}

pub async fn index() -> laravel::Result<View> {
    let latest_campaign = NewsletterCampaign::query()
        .order_by(NewsletterCampaign::sent_at.desc())
        .first()
        .await?;
    let campaign_date = latest_campaign.as_ref().map(campaign_date).transpose()?;
    Ok(view(
        "blog::newsletter",
        data! { latest_campaign, campaign_date, path => "/newsletter" },
    ))
}

pub async fn status(request: Request) -> laravel::Result<View> {
    let template = match request.path() {
        "/newsletter/confirm" => "blog::newsletter-confirm",
        "/newsletter/confirmed" => "blog::newsletter-confirmed",
        "/newsletter/already-subscribed" => "blog::newsletter-already-subscribed",
        "/newsletter/dislike" => "blog::newsletter-dislike",
        "/newsletter/recommend/thanks" => "blog::newsletter-testimonial-thanks",
        _ => return Err(laravel::abort(404)),
    };
    Ok(view(template, data! { path => request.path() }))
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
    let campaign_date = campaign_date(&campaign)?;
    Ok(view(
        "blog::newsletter-campaign",
        data! { campaign, campaign_date },
    ))
}

fn campaign_date(campaign: &NewsletterCampaign) -> laravel::Result<String> {
    Ok(campaign
        .sent_at
        .to_zoned_datetime(laravel::time::tz::TimeZone::get("Europe/Brussels")?)
        .strftime("%a, %b %-d, %Y at %-I:%M %p")
        .to_string())
}
