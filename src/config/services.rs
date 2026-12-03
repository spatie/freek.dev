use laravel::config::{Config, Env};

#[derive(Clone, Default)]
pub(crate) struct CrawlConfig {
    pub allow_private_networks: bool,
    pub use_php_index: bool,
}

#[derive(Clone, Debug)]
pub struct NewsletterConfig {
    pub email_list_uuid: String,
}

#[derive(Clone)]
pub struct UtmConfig {
    pub tracked_domains: Vec<String>,
}

#[derive(Clone)]
pub struct AnalyticsConfig {
    pub property_id: String,
    pub credentials: Option<String>,
    pub credentials_path: String,
}

#[derive(Clone, Default)]
pub struct EdgeCacheConfig {
    pub cloud_token: String,
    pub cloud_environment: String,
    pub cloudflare_token: String,
    pub cloudflare_zone: String,
}

#[derive(Clone, Default)]
pub struct ImageConfig {
    pub enabled: bool,
    pub reconcile: bool,
    pub cloudflare_account: String,
    pub cloudflare_token: String,
}

#[derive(Clone, Default)]
pub struct SocialConfig {
    pub enabled: bool,
    pub twitter_consumer_key: String,
    pub twitter_consumer_secret: String,
    pub twitter_access_token: String,
    pub twitter_access_token_secret: String,
    pub mastodon_token: String,
}

#[derive(Clone, Default)]
pub struct TaggingConfig {
    pub enabled: bool,
    pub anthropic_key: String,
}

#[derive(Clone, Default)]
pub struct EmbeddingConfig {
    pub enabled: bool,
    pub openai_key: String,
}

pub fn configure(config: &mut Config, env: &Env) {
    config.set(EmbeddingConfig {
        enabled: env.get("BLOG_EMBEDDINGS_ENABLED").unwrap_or(false),
        openai_key: env.get("OPENAI_API_KEY").unwrap_or_default(),
    });
    config.set(CrawlConfig {
        allow_private_networks: env
            .get("SITE_SEARCH_ALLOW_PRIVATE_NETWORKS")
            .unwrap_or(false),
        use_php_index: env.get("SITE_SEARCH_USE_PHP_INDEX").unwrap_or(false),
    });
    config.set(UtmConfig {
        tracked_domains: env
            .get::<String>("UTM_TRACKED_DOMAINS")
            .unwrap_or_else(|| concat!("oh", "dear", ".app").into())
            .split(',')
            .map(|domain| domain.trim().to_ascii_lowercase())
            .filter(|domain| !domain.is_empty())
            .collect(),
    });
    config.set(spatie_site_search::Config {
        register_crawl_command: false,
        ..Default::default()
    });
    config.set(NewsletterConfig {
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
    config.set(AnalyticsConfig {
        property_id: env.get("ANALYTICS_PROPERTY_ID").unwrap_or_default(),
        credentials: env
            .get::<String>("ANALYTICS_SERVICE_ACCOUNT_CREDENTIALS")
            .filter(|value| !value.is_empty()),
        credentials_path: env
            .get("ANALYTICS_SERVICE_ACCOUNT_PATH")
            .unwrap_or_else(|| "storage/app/analytics/service-account-credentials.json".into()),
    });
    config.set(EdgeCacheConfig {
        cloud_token: env.get("LARAVEL_CLOUD_PURGE_TOKEN").unwrap_or_default(),
        cloud_environment: env
            .get("LARAVEL_CLOUD_ENVIRONMENT_ID")
            .or_else(|| env.get("LARAVEL_CLOUD_ENV_UUID"))
            .unwrap_or_default(),
        cloudflare_token: env.get("CLOUDFLARE_API_TOKEN").unwrap_or_default(),
        cloudflare_zone: env.get("CLOUDFLARE_ZONE_ID").unwrap_or_default(),
    });
    config.set(ImageConfig {
        enabled: env.get("BLOG_OG_CAPTURE_ENABLED").unwrap_or(false),
        reconcile: env.get("BLOG_OG_RECONCILE_ENABLED").unwrap_or(false),
        cloudflare_account: env.get("CLOUDFLARE_ACCOUNT_ID").unwrap_or_default(),
        cloudflare_token: env.get("CLOUDFLARE_API_TOKEN").unwrap_or_default(),
    });
    config.set(SocialConfig {
        enabled: env.get("BLOG_SOCIAL_ENABLED").unwrap_or(false),
        twitter_consumer_key: env.get("TWITTER_CONSUMER_KEY").unwrap_or_default(),
        twitter_consumer_secret: env.get("TWITTER_CONSUMER_SECRET").unwrap_or_default(),
        twitter_access_token: env.get("TWITTER_ACCESS_TOKEN").unwrap_or_default(),
        twitter_access_token_secret: env.get("TWITTER_ACCESS_TOKEN_SECRET").unwrap_or_default(),
        mastodon_token: env.get("MASTODON_TOKEN").unwrap_or_default(),
    });
    config.set(TaggingConfig {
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
}
