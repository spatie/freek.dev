use base64::{Engine, engine::general_purpose::STANDARD};
use hmac::{Hmac, KeyInit, Mac};
use laravel::{
    cache,
    db::{self, values},
    http::client,
    queue::{Attempt, Queueable, job},
    time::ToSpan,
};

use crate::models::{Post, User};

#[derive(Clone, Default)]
pub struct SocialConfig {
    pub enabled: bool,
    pub twitter_consumer_key: String,
    pub twitter_consumer_secret: String,
    pub twitter_access_token: String,
    pub twitter_access_token_secret: String,
    pub mastodon_token: String,
}

pub fn enabled() -> bool {
    !crate::copy_preview::enabled() && laravel::config().section::<SocialConfig>().enabled
}

#[derive(Queueable)]
pub struct TweetPost {
    pub id: i64,
}

#[job(name = "blog.tweet-post", tries = 1)]
impl TweetPost {
    async fn handle(self, attempt: &Attempt) -> laravel::Result<()> {
        share(self.id, true, attempt).await
    }
}

#[derive(Queueable)]
pub struct TootPost {
    pub id: i64,
}

#[job(name = "blog.toot-post", tries = 3, backoff = [60.seconds(), 10.minutes()])]
impl TootPost {
    async fn handle(self, attempt: &Attempt) -> laravel::Result<()> {
        share(self.id, false, attempt).await
    }
}

async fn share(id: i64, twitter: bool, attempt: &Attempt) -> laravel::Result<()> {
    crate::copy_preview::require_writable()?;
    if !enabled() {
        return Ok(());
    }
    let network = if twitter { "twitter" } else { "mastodon" };
    let lock = cache::lock(&format!("blog:social:{network}:{id}"), 2.minutes())?;
    if !lock.acquire().await? {
        attempt.release(5.seconds());
        return Ok(());
    }
    let result = send(id, twitter, network).await;
    lock.release().await?;
    result
}

async fn send(id: i64, twitter: bool, network: &str) -> laravel::Result<()> {
    let Some(post) = Post::query().find(id).await? else {
        return Ok(());
    };
    if !post.published
        || !post.send_automated_tweet
        || (if twitter {
            post.tweet_sent
        } else {
            post.toot_sent
        })
    {
        return Ok(());
    }
    let tags = crate::topics::for_posts(&[id])
        .await?
        .remove(&id)
        .unwrap_or_default();
    if post
        .shared_tweet_url
        .as_deref()
        .is_some_and(|url| !url.is_empty())
        || tags.iter().any(|tag| tag.name == "tweet")
    {
        return Ok(());
    }
    let config = laravel::config();
    let settings = config.section::<SocialConfig>();
    let promotional_url = post
        .external_url
        .as_deref()
        .filter(|url| !url.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{}{}", config.app.url.trim_end_matches('/'), post.path()));
    let promotional_url = crate::content::social_url(
        &promotional_url,
        network,
        &format!("blogpost-{}-{}", id, post.slug),
    );
    let handle = if twitter {
        match post
            .author_twitter_handle
            .as_deref()
            .filter(|handle| !handle.is_empty())
        {
            Some(handle) => Some(handle.to_owned()),
            None => {
                if let Some(user) = post.submitted_by_user_id {
                    User::query()
                        .find(user)
                        .await?
                        .and_then(|user| user.twitter_handle)
                } else {
                    None
                }
            }
        }
    } else {
        None
    };
    let by = handle
        .filter(|handle| !handle.is_empty())
        .map(|handle| format!(" (by @{handle})"))
        .unwrap_or_default();
    let hashtags = tags
        .iter()
        .map(|tag| format!("#{}", tag.name.replace(' ', "")))
        .collect::<Vec<_>>()
        .join(" ");
    let text = format!(
        "{} {}{by}\n{promotional_url}\n{hashtags}",
        if post.original_content {
            "🌟"
        } else {
            "🔗"
        },
        post.title
    );
    if twitter {
        // Twitter has no idempotency key: ambiguous network failures require manual reconciliation.
        let endpoint = "https://api.twitter.com/2/tweets";
        let authorization = authorization(
            settings,
            endpoint,
            &laravel::str::random(32),
            laravel::now().timestamp().as_second(),
        )?;
        let response = client::post(endpoint)
            .header("authorization", authorization)
            .json(serde_json::json!({"text":text}))
            .timeout(10.seconds())
            .ensure_successful()
            .await?;
        let response: serde_json::Value = response.json()?;
        let tweet_id = response["data"]["id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
            .ok_or_else(|| laravel::Error::msg("Twitter response has no status ID"))?;
        db::table("posts").filter(db::col("id").eq(id)).update(values! {
            tweet_sent: true, tweet_url: format!("https://twitter.com/freekmurze/status/{tweet_id}"),
        }).await?;
    } else {
        if settings.mastodon_token.is_empty() {
            return Err(laravel::Error::msg("Mastodon token is missing"));
        }
        client::post("https://phpc.social/api/v1/statuses")
            .token(&settings.mastodon_token)
            .header("Idempotency-Key", format!("freek-dev-post-{id}"))
            .json(serde_json::json!({"status":text}))
            .timeout(10.seconds())
            .ensure_successful()
            .await?;
        db::table("posts")
            .filter(db::col("id").eq(id))
            .update(values! {toot_sent: true})
            .await?;
    }
    Ok(())
}

fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

fn authorization(
    config: &SocialConfig,
    endpoint: &str,
    nonce: &str,
    timestamp: i64,
) -> laravel::Result<String> {
    if [
        &config.twitter_consumer_key,
        &config.twitter_consumer_secret,
        &config.twitter_access_token,
        &config.twitter_access_token_secret,
    ]
    .iter()
    .any(|value| value.is_empty())
    {
        return Err(laravel::Error::msg("Twitter OAuth credentials are missing"));
    }
    let timestamp = timestamp.to_string();
    let parameters = [
        ("oauth_consumer_key", config.twitter_consumer_key.as_str()),
        ("oauth_nonce", nonce),
        ("oauth_signature_method", "HMAC-SHA1"),
        ("oauth_timestamp", &timestamp),
        ("oauth_token", &config.twitter_access_token),
        ("oauth_version", "1.0"),
    ];
    let normalized = parameters
        .iter()
        .map(|(key, value)| format!("{}={}", encode(key), encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    let base = format!("POST&{}&{}", encode(endpoint), encode(&normalized));
    let key = format!(
        "{}&{}",
        encode(&config.twitter_consumer_secret),
        encode(&config.twitter_access_token_secret)
    );
    let mut mac = Hmac::<sha1::Sha1>::new_from_slice(key.as_bytes())
        .map_err(|_| laravel::Error::msg("Invalid OAuth signing key"))?;
    mac.update(base.as_bytes());
    let signature = STANDARD.encode(mac.finalize().into_bytes());
    let fields = parameters
        .iter()
        .map(|(key, value)| format!("{key}=\"{}\"", encode(value)))
        .chain(std::iter::once(format!(
            "oauth_signature=\"{}\"",
            encode(&signature)
        )))
        .collect::<Vec<_>>()
        .join(", ");
    Ok(format!("OAuth {fields}"))
}
