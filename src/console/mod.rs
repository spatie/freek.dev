pub mod backup_assets;
pub mod clear_response_cache;
pub mod crawl_site_search;
pub mod embeddings;
pub mod generate_newsletter;
pub mod migrate_post_images;
pub mod preheat_og_images;
pub mod prune;
pub mod publish_scheduled_posts;
pub mod refresh_popular_posts;
pub mod repair_oh_dear_seo;
pub mod review_post_tags;
pub mod rewrite_asset_urls;
pub mod sync_newsletter_campaigns;
pub mod update_tweet_permalinks;

use laravel::{event::Event, foundation::ApplicationBuilder, schedule::TaskResult};
use spatie_schedule_monitor::{MonitoredTask, ScheduleMonitor};

use crate::jobs::edge_cache::PurgeEdgeCache;

pub fn install(builder: ApplicationBuilder) -> laravel::Result<ApplicationBuilder> {
    let crawl = MonitoredTask::new("site-search:crawl", "0 2 * * 1")?
        .timezone("Europe/Brussels")?
        .grace_minutes(10);
    let clear =
        MonitoredTask::new("responsecache:clear", "0 0 * * *")?.timezone("Europe/Brussels")?;
    let popular =
        MonitoredTask::new("popular-posts", "0 4,16 * * *")?.timezone("Europe/Brussels")?;
    let newsletter = MonitoredTask::new("newsletter:sync-campaigns", "0 * * * *")?
        .timezone("Europe/Brussels")?
        .grace_minutes(10);
    let publish = MonitoredTask::new("blog:publish-scheduled-posts", "*/10 * * * *")?
        .timezone("Europe/Brussels")?
        .grace_minutes(5);
    let monitor = ScheduleMonitor::new([
        crawl.clone(),
        clear.clone(),
        popular.clone(),
        newsletter.clone(),
        publish.clone(),
    ])?
    .table_names(
        "rust_monitored_scheduled_tasks",
        "rust_monitored_scheduled_task_log_items",
    )?;
    let cloud_monitor = ScheduleMonitor::new([
        crawl.clone().grace_minutes(45),
        clear.clone(),
        popular.clone(),
        newsletter.clone(),
        publish.clone(),
    ])?
    .table_names(
        "rust_monitored_scheduled_tasks",
        "rust_monitored_scheduled_task_log_items",
    )?;
    Ok(monitor
        .install(builder)
        .with_services(move |services| {
            if services.config().app.laravel_cloud {
                services.instance(cloud_monitor);
            }
        })
        .with_schedule(move |schedule, config| {
            if config
                .section::<crate::preview::copy_preview::CopyPreview>()
                .enabled
            {
                return;
            }
            // Register zoned gates before tasks that might block predicate evaluation.
            crawl
                .register(schedule.command(if config.app.laravel_cloud {
                    "site-search:crawl --sync"
                } else {
                    "site-search:crawl"
                }))
                .without_overlapping();
            clear
                .register(schedule.command("responsecache:clear"))
                .on_success(purge_after_clear);
            popular.register(schedule.command("analytics:refresh-popular"));
            newsletter.register(schedule.command("newsletter:sync-campaigns"));
            publish
                .register(schedule.command("blog:publish-scheduled-posts"))
                .without_overlapping();
        }))
}

async fn purge_after_clear(_: Event<TaskResult>) -> laravel::Result<()> {
    PurgeEdgeCache.dispatch_sync().await?;
    Ok(())
}
