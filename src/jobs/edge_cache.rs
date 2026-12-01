use laravel::http::client::{self, Error};
use laravel::queue::{Queueable, job};
use laravel::time::ToSpan;

#[derive(Clone, Default)]
pub struct EdgeCacheConfig {
    pub cloud_token: String,
    pub cloud_environment: String,
    pub cloudflare_token: String,
    pub cloudflare_zone: String,
}

#[derive(Queueable)]
pub struct PurgeEdgeCache;

#[job]
impl PurgeEdgeCache {
    async fn handle(self) -> laravel::Result<()> {
        crate::copy_preview::require_writable()?;
        let config = laravel::config();
        let settings = config.section::<EdgeCacheConfig>();
        let mut targets = Vec::new();
        if !settings.cloud_token.is_empty() && !settings.cloud_environment.is_empty() {
            targets.push((
                format!(
                    "https://cloud.laravel.com/api/environments/{}/purge-edge-cache",
                    settings.cloud_environment
                ),
                &settings.cloud_token,
                serde_json::json!({}),
            ));
        }
        if !settings.cloudflare_token.is_empty() && !settings.cloudflare_zone.is_empty() {
            targets.push((
                format!(
                    "https://api.cloudflare.com/client/v4/zones/{}/purge_cache",
                    settings.cloudflare_zone
                ),
                &settings.cloudflare_token,
                serde_json::json!({"purge_everything": true}),
            ));
        }
        for (url, token, body) in targets {
            let result = client::post(url)
                .token(token)
                .accept_json()
                .json(body)
                .timeout(10.seconds())
                .retry(2, 1.seconds())
                .retry_when(|error, _| match error {
                    Error::Connection(_) => true,
                    Error::Status(response) => {
                        response.status().is_server_error() || response.status().as_u16() == 429
                    }
                    _ => false,
                })
                .send()
                .await;
            // Edge failures must be reported without undoing an otherwise successful publish/import.
            if let Err(error) = result {
                laravel::report(error);
            }
        }
        Ok(())
    }
}
