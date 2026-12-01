use laravel::prelude::*;
use laravel::{console::Console, model::create};
use spatie_mailcoach_sdk::{ListOptions, Mailcoach};

use crate::{models::NewsletterCampaign, services::newsletter::edition_number};

#[laravel::console::command("newsletter:sync-campaigns")]
pub async fn sync_campaigns(
    console: &mut Console,
    client: Inject<Mailcoach>,
) -> laravel::Result<()> {
    crate::preview::copy_preview::require_writable()?;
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
                // Eloquent persists the provider's wall clock, without normalizing its offset.
                let sent = laravel::time::fmt::temporal::DateTimeParser::new()
                    .parse_pieces(campaign.sent_at.as_deref().or_abort(502)?)?;
                let sent_at = sent.date().to_datetime(sent.time().or_abort(502)?);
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
        crate::jobs::edge_cache::PurgeEdgeCache.dispatch().await?;
    }
    result?;
    console.info(format!(
        "Done! Imported {imported} campaigns, skipped {skipped} already existing."
    ));
    Ok(())
}
