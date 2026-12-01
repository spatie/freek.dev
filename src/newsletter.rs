use laravel::prelude::*;
use laravel::view::View;
use laravel::{console::Console, model::create};
use spatie_mailcoach_sdk::{ListOptions, Mailcoach};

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
    let og_template = if crate::copy_preview::enabled() {
        String::new()
    } else {
        spatie_og_image::Template::view(view("blog::og-newsletter", data! {campaign => &campaign}))?
            .render()?
    };
    Ok(view(
        "blog::newsletter-campaign",
        data! { campaign, campaign_date, og_template },
    ))
}

fn campaign_date(campaign: &NewsletterCampaign) -> laravel::Result<String> {
    Ok(campaign
        .sent_at
        .to_zoned_datetime(laravel::time::tz::TimeZone::get("Europe/Brussels")?)
        .strftime("%a, %b %-d, %Y at %-I:%M %p")
        .to_string())
}

#[laravel::console::command("newsletter:sync-campaigns")]
pub async fn sync_campaigns(
    console: &mut Console,
    client: Inject<Mailcoach>,
) -> laravel::Result<()> {
    crate::copy_preview::require_writable()?;
    let mut existing: std::collections::HashSet<_> = NewsletterCampaign::query()
        .get()
        .await?
        .into_iter()
        .map(|campaign| campaign.mailcoach_uuid)
        .collect();
    let mut imported = 0;
    let mut skipped = 0;
    let result: laravel::Result<()> = async {
        let mut page = client
            .campaigns(&ListOptions::default())
            .await
            .map_err(|error| laravel::Error::new(502, error))?;
        loop {
            for campaign in &page.data {
                if !campaign.name.starts_with("freek.dev newsletter") || campaign.status != "sent" {
                    continue;
                }
                if existing.contains(&campaign.uuid) {
                    skipped += 1;
                    continue;
                }
                let full = client
                    .campaign(&campaign.uuid)
                    .await
                    .map_err(|error| laravel::Error::new(502, error))?;
                let sent_at = campaign
                    .sent_at
                    .as_deref()
                    .or_abort(502)?
                    .parse::<laravel::time::Timestamp>()?;
                let edition_number = edition_number(&campaign.name);
                create!(NewsletterCampaign {
                    mailcoach_uuid: campaign.uuid.clone(),
                    name: campaign.name.clone(),
                    slug: campaign.name.slug(),
                    edition_number,
                    web_view_html: full.webview_html.unwrap_or_default(),
                    sent_at,
                })
                .await?;
                existing.insert(campaign.uuid.clone());
                imported += 1;
            }
            let Some(next) = client
                .next_page(&page)
                .await
                .map_err(|error| laravel::Error::new(502, error))?
            else {
                break;
            };
            page = next;
        }
        Ok(())
    }
    .await;
    if imported > 0 {
        // An upstream failure after a committed import must not leave the public cache stale.
        spatie_responsecache::ResponseCache::new(&laravel::config().cache.default, "blog")
            .clear()
            .await?;
        crate::edge_cache::PurgeEdgeCache.dispatch().await?;
    }
    result?;
    console.info(format!(
        "Done! Imported {imported} campaigns, skipped {skipped} already existing."
    ));
    Ok(())
}

pub fn edition_number(name: &str) -> i64 {
    name.split_once('#')
        .map(|(_, number)| {
            number
                .trim_start()
                .chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
        })
        .and_then(|number| number.parse().ok())
        .unwrap_or(0)
}
