use laravel::config::{Config, Env};

use crate::{
    copy_preview, edge_cache, newsletter, popular, post_images, redirects, search, social, tagging,
};

pub fn configure(config: &mut Config, env: &Env) {
    // PHP sessions are intentionally not imported; keep both payloads and cookies separate.
    config.session.cookie = "freekdev_rust_session".into();
    config.session.files = "storage/framework/rust-sessions".into();
    config.session.table = "rust_sessions".into();
    // Native cache values and expiration timestamps are not PHP cache records.
    for store in config.cache.stores.values_mut() {
        if let laravel::config::cache::StoreConfig::Database(store) = store {
            store.table = "rust_cache".into();
            store.lock_table = "rust_cache_locks".into();
        }
    }
    // PHP job payloads and integer dates are not native queue records.
    for connection in config.queue.connections.values_mut() {
        if let laravel::config::queue::ConnectionConfig::Database(connection) = connection {
            connection.table = "rust_jobs".into();
        }
    }
    if let laravel::config::queue::FailedJobs::Database(failed) = &mut config.queue.failed {
        failed.table = "rust_failed_jobs".into();
    }
    config.queue.batches.table = "rust_job_batches".into();
    config.queue.batches.jobs_table = "rust_job_batch_jobs".into();
    config.set(search::CrawlConfig {
        allow_private_networks: env
            .get("SITE_SEARCH_ALLOW_PRIVATE_NETWORKS")
            .unwrap_or(false),
        use_php_index: env.get("SITE_SEARCH_USE_PHP_INDEX").unwrap_or(false),
    });
    config.set(redirects::LegacyAssets {
        origin: env
            .get::<String>("OBJECT_STORAGE_URL")
            .filter(|value| !value.is_empty()),
    });
    config.set(spatie_site_search::Config {
        register_crawl_command: false,
        ..Default::default()
    });
    config.set(newsletter::NewsletterConfig {
        email_list_uuid: env.get("MAILCOACH_EMAIL_LIST_UUID").unwrap_or_default(),
    });
    let domain = env.get::<String>("MAILCOACH_DOMAIN").unwrap_or_default();
    let mut mailcoach = spatie_mailcoach_mailer::Mailcoach::new(
        &domain,
        env.get::<String>("MAILCOACH_TOKEN").unwrap_or_default(),
    );
    // The PHP app's domain setting accepts an origin, not only a hostname.
    if domain.starts_with("https://") || domain.starts_with("http://") {
        mailcoach = mailcoach.api_base_url(domain);
    }
    config.set(mailcoach.clone());
    config.mail.add_mailer("mailcoach", mailcoach);
    config.set(popular::AnalyticsConfig {
        property_id: env.get("ANALYTICS_PROPERTY_ID").unwrap_or_default(),
        credentials: env
            .get::<String>("ANALYTICS_SERVICE_ACCOUNT_CREDENTIALS")
            .filter(|value| !value.is_empty()),
        credentials_path: env
            .get("ANALYTICS_SERVICE_ACCOUNT_PATH")
            .unwrap_or_else(|| "storage/app/analytics/service-account-credentials.json".into()),
    });
    config.set(edge_cache::EdgeCacheConfig {
        cloud_token: env.get("LARAVEL_CLOUD_PURGE_TOKEN").unwrap_or_default(),
        cloud_environment: env
            .get("LARAVEL_CLOUD_ENVIRONMENT_ID")
            .or_else(|| env.get("LARAVEL_CLOUD_ENV_UUID"))
            .unwrap_or_default(),
        cloudflare_token: env.get("CLOUDFLARE_API_TOKEN").unwrap_or_default(),
        cloudflare_zone: env.get("CLOUDFLARE_ZONE_ID").unwrap_or_default(),
    });
    config.set(post_images::ImageConfig {
        enabled: env.get("BLOG_OG_CAPTURE_ENABLED").unwrap_or(false),
        cloudflare_account: env.get("CLOUDFLARE_ACCOUNT_ID").unwrap_or_default(),
        cloudflare_token: env.get("CLOUDFLARE_API_TOKEN").unwrap_or_default(),
    });
    config.set(social::SocialConfig {
        enabled: env.get("BLOG_SOCIAL_ENABLED").unwrap_or(false),
        twitter_consumer_key: env.get("TWITTER_CONSUMER_KEY").unwrap_or_default(),
        twitter_consumer_secret: env.get("TWITTER_CONSUMER_SECRET").unwrap_or_default(),
        twitter_access_token: env.get("TWITTER_ACCESS_TOKEN").unwrap_or_default(),
        twitter_access_token_secret: env.get("TWITTER_ACCESS_TOKEN_SECRET").unwrap_or_default(),
        mastodon_token: env.get("MASTODON_TOKEN").unwrap_or_default(),
    });
    config.set(tagging::TaggingConfig {
        enabled: env.get("BLOG_AI_TAGGING_ENABLED").unwrap_or(false),
        anthropic_key: env.get("ANTHROPIC_API_KEY").unwrap_or_default(),
    });
    let mut og = config.section::<spatie_og_image::Config>().clone();
    og.register_routes = false;
    // A full-blog preheat can take several days under the shared capture limit.
    og.metadata_ttl = std::time::Duration::from_secs(7 * 86400);
    og.rate_limit = Some((
        "screenshots:cloudflare".into(),
        laravel::rate_limit::Limit::per(1, std::time::Duration::from_secs(20)),
    ));
    config.set(og);
    let mut monitoring = config.section::<spatie_suspicious_login::Config>().clone();
    if env.get::<String>("SUSPICIOUS_LOGIN_GEOLOCATION").is_none() {
        monitoring.geolocation = spatie_suspicious_login::drivers::Geolocation::disabled();
    }
    monitoring.queue_connection = Some("database".into());
    config.set(monitoring);
    copy_preview::configure(config, env);
}
