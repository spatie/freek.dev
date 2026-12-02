use laravel::{
    http::client,
    queue::{Attempt, Queueable, job},
    time::ToSpan,
};
use serde::Deserialize;
use spatie_tags::{HasTags, Tags};

use crate::{config::services::TaggingConfig, models::Post};

#[derive(Queueable)]
pub struct GeneratePostTags {
    pub id: i64,
}

#[job(name = "blog.generate-post-tags", tries = 3, backoff = [60.seconds(), 10.minutes()])]
impl GeneratePostTags {
    async fn handle(self, attempt: &Attempt) -> laravel::Result<()> {
        crate::preview::copy_preview::require_writable()?;
        let config = laravel::config();
        let settings = config.section::<TaggingConfig>();
        if !settings.enabled {
            return Ok(());
        }
        let lock = laravel::cache::lock(&format!("blog:tag-post:{}", self.id), 2.minutes())?;
        if !lock.acquire().await? {
            attempt.release(5.seconds());
            return Ok(());
        }
        let result = generate(self.id, settings).await;
        lock.release().await?;
        result
    }
}

async fn generate(id: i64, config: &TaggingConfig) -> laravel::Result<()> {
    let Some(post) = Post::query().find(id).await? else {
        return Ok(());
    };
    if !post.published
        || !crate::http::handlers::topics::for_posts(&[id])
            .await?
            .remove(&id)
            .unwrap_or_default()
            .is_empty()
    {
        return Ok(());
    }
    let mut names = suggest(&post, config).await?;
    names.retain(|name| name != "tweet");
    names.truncate(5);
    // An editor may have supplied tags while the provider was responding.
    if !names.is_empty()
        && crate::http::handlers::topics::for_posts(&[id])
            .await?
            .remove(&id)
            .unwrap_or_default()
            .is_empty()
    {
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        post.taggable()
            .sync_names(&Tags::new("en")?, &names, None)
            .await?;
        crate::services::publication::invalidate().await?;
    }
    Ok(())
}

pub async fn suggest(post: &Post, config: &TaggingConfig) -> laravel::Result<Vec<String>> {
    if config.anthropic_key.is_empty() {
        return Err(laravel::Error::msg("Anthropic key is missing"));
    }
    let tags = Tags::<spatie_tags::Tag>::ordered()
        .get()
        .await?
        .into_iter()
        .filter_map(|tag| {
            tag.name
                .0
                .get("en")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .collect::<Vec<_>>()
        .join(", ");
    let instructions =
        include_str!("../../resources/post-tagger.txt").replace("{existing_tags}", &tags);
    let text = scraper::Html::parse_fragment(post.text.as_deref().unwrap_or_default())
        .root_element()
        .text()
        .collect::<String>();
    let input: String = format!("{}\n\n{text}", post.title)
        .chars()
        .take(8000)
        .collect();
    let response = client::post("https://api.anthropic.com/v1/messages")
        .header("x-api-key", &config.anthropic_key).header("anthropic-version", "2023-06-01")
        .timeout(60.seconds()).json(serde_json::json!({
            "model":"claude-haiku-4-5-20251001", "max_tokens":512, "system":instructions,
            "messages":[{"role":"user","content":input}],
            "tools":[{"name":"post_tags","description":"Return tags for this blog post","input_schema":{"type":"object","properties":{"tags":{"type":"array","items":{"type":"string"}}},"required":["tags"]}}],
            "tool_choice":{"type":"tool","name":"post_tags"}
        })).ensure_successful().await?;
    let response: serde_json::Value = response.json()?;
    let input = response["content"]
        .as_array()
        .and_then(|content| {
            content
                .iter()
                .find(|block| block["type"] == "tool_use" && block["name"] == "post_tags")
        })
        .and_then(|block| block.get("input"))
        .ok_or_else(|| laravel::Error::msg("Anthropic returned no post tags"))?;
    #[derive(Deserialize)]
    struct Output {
        tags: Vec<String>,
    }
    let output: Output = serde_json::from_value(input.clone())?;
    Ok(output
        .tags
        .iter()
        .map(|tag| tag.trim().to_lowercase())
        .filter(|tag| !tag.is_empty())
        .collect())
}
