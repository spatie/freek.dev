use laravel::prelude::*;
use laravel::view::View;

use crate::models::NewsletterCampaign;

pub async fn index() -> laravel::Result<View> {
    let latest_campaign = NewsletterCampaign::query()
        .order_by(NewsletterCampaign::sent_at.desc())
        .first()
        .await?;
    let campaign_date = latest_campaign.as_ref().map(campaign_date);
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
        "/newsletter/like" => "blog::newsletter-like",
        "/newsletter/recommend" => "blog::newsletter-recommend",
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
    let mut years = std::collections::BTreeMap::<i16, Vec<serde_json::Value>>::new();
    for campaign in campaigns {
        let sent = campaign.sent_at;
        years.entry(sent.year()).or_default().push(serde_json::json!({
            "slug": campaign.slug, "name": campaign.name, "edition_number": campaign.edition_number,
            "date": sent.strftime("%Y-%m-%d").to_string(), "short_date": sent.strftime("%b %-d").to_string(),
        }));
    }
    let campaign_years: Vec<_> = years
        .into_iter()
        .rev()
        .map(|(year, campaigns)| serde_json::json!({"year": year, "campaigns": campaigns}))
        .collect();
    Ok(view(
        "blog::newsletter-archive",
        data! { campaign_years, path => "/newsletter" },
    ))
}

pub async fn campaign(Params(slug): Params<String>) -> laravel::Result<View> {
    let campaign = NewsletterCampaign::query()
        .filter(NewsletterCampaign::slug.eq(slug))
        .first()
        .await?
        .or_abort(404)?;
    let campaign_date = campaign_date(&campaign);
    let og_template = if crate::preview::copy_preview::enabled() {
        String::new()
    } else {
        spatie_og_image::Template::view(view("blog::og-newsletter", data! {campaign => &campaign}))?
            .render()?
    };
    let campaign_month = campaign.sent_at.strftime("%B %Y").to_string();
    Ok(view(
        "blog::newsletter-campaign",
        data! { campaign, campaign_date, campaign_month, og_template, path => "/newsletter" },
    ))
}

fn campaign_date(campaign: &NewsletterCampaign) -> String {
    campaign
        .sent_at
        .strftime("%a, %b %-d, %Y at %-I:%M %p")
        .to_string()
}
