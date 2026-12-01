use laravel::config::{Config, Env};
use laravel::http::{Middleware, Next, Request, Response};

#[derive(Clone, Default)]
pub struct CopyPreview {
    pub enabled: bool,
    pub asset_origin: Option<String>,
}

pub fn configure(config: &mut Config, env: &Env) {
    let enabled = env.get("BLOG_READONLY_COPY").unwrap_or(false);
    config.set(CopyPreview {
        enabled,
        asset_origin: env
            .get::<String>("BLOG_COPY_ASSET_ORIGIN")
            .filter(|origin| !origin.is_empty()),
    });
    if enabled {
        config.app.debug = false;
        config.mail.default = "log".into();
        for mailer in config.mail.mailers.values_mut() {
            *mailer = laravel::config::mail::MailerConfig::Log;
        }
        config.session.driver = laravel::config::session::Driver::Memory;
        config.set(crate::config::services::EdgeCacheConfig::default());
        let mut monitoring = config.section::<spatie_suspicious_login::Config>().clone();
        monitoring.geolocation = spatie_suspicious_login::drivers::Geolocation::disabled();
        monitoring.reputation = spatie_suspicious_login::drivers::ReputationDriver::default();
        config.set(monitoring);
        config.set(spatie_mailcoach_sdk::MailcoachConfig {
            api_token: String::new(),
            endpoint: "http://127.0.0.1:9".into(),
        });
    }
}

pub fn enabled() -> bool {
    laravel::config().section::<CopyPreview>().enabled
}

pub fn require_writable() -> laravel::Result<()> {
    if enabled() {
        return Err(laravel::Error::msg(
            "This operation is disabled in the read-only database copy",
        ));
    }
    Ok(())
}

pub fn command_allowed(config: &Config, arguments: &[String]) -> bool {
    !config.section::<CopyPreview>().enabled
        || arguments.first().is_some_and(|command| command == "serve")
        || arguments == ["migrate", "--force"]
        || arguments == ["fixtures:reopen-preview"]
        || arguments == ["fixtures:reset-preview"]
        || (cfg!(feature = "fixtures") && arguments == ["fixtures:index-preview"])
        || (cfg!(feature = "fixtures") && arguments == ["copy:index-imported"])
        || (cfg!(feature = "fixtures") && arguments == ["flare:test-isolated"])
}

pub fn validate(config: &Config) -> laravel::Result<()> {
    if !config.section::<CopyPreview>().enabled {
        return Ok(());
    }
    let local = matches!(
        config.app.env,
        laravel::config::app::Environment::Local | laravel::config::app::Environment::Testing
    );
    let connection = config.database.connections.get(&config.database.default);
    let target_is_copy = connection.is_some_and(|connection| {
        matches!(&connection.source, laravel::config::database::Source::Url(value)
        if url::Url::parse(value).ok().is_some_and(|url| {
            if local {
                url.scheme() == "sqlite"
                    || (matches!(url.host_str(), Some("localhost" | "127.0.0.1"))
                        && url.path().starts_with("/freek_migration_test"))
            } else {
                url.scheme() == "mysql"
                    && (url.path() == "/freek_migration_test_cloud"
                        || (url.path() == "/freek_migration_test_rust"
                            && url.host_str() == Some("db-a2e4b5ec-f387-449e-a689-09bd199063af.eu-central-1.db.laravel.cloud")
                            && url.port().is_none_or(|port| port == 3306)
                            && url.username() == "rust_copy_rw_01a22dc0bc9671bc"
                            && url.password().is_some_and(|password| !password.is_empty())
                            && url.query().is_none()
                            && url.fragment().is_none()))
            }
        })) && connection.read.is_none()
            && connection.write.is_none()
    });
    let host_is_copy = local
        || url::Url::parse(&config.app.url).ok().is_some_and(|url| {
            url.scheme() == "https"
                && url.host_str()
                    == Some("freek-dev-rust-private-blog-checkpoint-rw3phi.laravel.cloud")
        });
    if !target_is_copy || !host_is_copy {
        return Err(laravel::Error::msg(
            "Read-only copy mode requires the isolated test host and database",
        ));
    }
    if let Some(origin) = &config.section::<CopyPreview>().asset_origin {
        let url = url::Url::parse(origin)?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
        {
            return Err(laravel::Error::msg(
                "BLOG_COPY_ASSET_ORIGIN must be a credential-free HTTPS origin",
            ));
        }
    }
    Ok(())
}

pub struct ReadOnlyCopy;

impl Middleware for ReadOnlyCopy {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        let segment = request.path().trim_start_matches('/').split('/').next();
        let blocked = !matches!(request.method().as_str(), "GET" | "HEAD")
            || matches!(
                segment,
                Some(
                    "login"
                        | "logout"
                        | "register"
                        | "password"
                        | "email"
                        | "links"
                        | "admin"
                        | "mcp"
                        | "api"
                        | "testimonial"
                        | "testimonials"
                )
            )
            || request.path().starts_with("/community/link/")
            || request.path().starts_with("/newsletter/recommend");
        laravel::view::share("readonly_copy", true);
        let config = laravel::config();
        let assets = config
            .section::<CopyPreview>()
            .asset_origin
            .as_deref()
            .unwrap_or("");
        let email =
            request.path() == "/newsletter" || request.path().starts_with("/newsletter/archive/");
        let (email_styles, email_fonts, email_images) = if email {
            (
                " https://fonts.googleapis.com",
                " https://fonts.gstatic.com",
                " https://freek.dev",
            )
        } else {
            ("", "", "")
        };
        let response = if blocked {
            Response::new("Unavailable in this read-only preview").with_status(403)
        } else if request.path() == "/up" {
            next.run(request).await
        } else if !assets.is_empty()
            && ["/uploads/", "/avatars/", "/storage/"]
                .iter()
                .any(|prefix| request.path().starts_with(prefix))
        {
            Response::new("").with_status(302).with_header(
                "location",
                format!("{}{}", assets.trim_end_matches('/'), request.path()),
            )
        } else {
            // The importer takes the exclusive row lock before replacing any tables.
            // Holding the shared lock through rendering drains readers before that update commits.
            laravel::db::transaction(async |_| {
                let ready = laravel::db::table("rust_copy_preview_state")
                    .filter(laravel::db::col("id").eq(1_i64))
                    .shared_lock()
                    .value::<bool>("ready")
                    .await?;
                if ready == Some(true) {
                    Ok(next.run(request).await)
                } else {
                    Ok(Response::new("Preview data is being refreshed").with_status(503))
                }
            })
            .await
            .unwrap_or_else(|_| {
                Response::new("Preview data is temporarily unavailable").with_status(503)
            })
        };
        Ok(response
            .with_header("x-robots-tag", "noindex, nofollow, noarchive")
            .with_header("cache-control", "private, no-store")
            .with_header("referrer-policy", "strict-origin")
            .with_header("content-security-policy", format!(
                "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline' https://cloud.typography.com https://freek.dev{email_styles}; font-src 'self' data:{email_fonts}; img-src 'self' data: {assets}{email_images}; connect-src 'none'; form-action 'none'; frame-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'"
            )))
    }
}
