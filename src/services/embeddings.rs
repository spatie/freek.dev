use std::sync::LazyLock;

use laravel::{
    db::{self, col, values},
    http::client,
    stream::TryStreamExt,
    time::ToSpan,
};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::config::services::EmbeddingConfig;

pub async fn generate(
    force: bool,
    limit: Option<u64>,
    dry_run: bool,
) -> laravel::Result<(u64, u64)> {
    crate::preview::copy_preview::require_writable()?;
    let mut query = db::table("posts")
        .select(["id", "title", "text"])
        .filter(col("published").eq(true))
        .filter(col("archived").eq(false));
    if !force {
        query = query.filter(col("embedding").is_null());
    }
    if let Some(limit) = limit {
        query = query.limit(limit);
    }
    if dry_run {
        return Ok((query.select(["id"]).get::<(i64,)>().await?.len() as u64, 0));
    }
    let config = laravel::config();
    let settings = config.section::<EmbeddingConfig>();
    if !settings.enabled || settings.openai_key.is_empty() {
        return Err(laravel::Error::msg(
            "Embedding generation requires BLOG_EMBEDDINGS_ENABLED=true and OPENAI_API_KEY; use --dry-run to inspect selection without API calls",
        ));
    }
    let mut batches = query.chunk_by_id::<(i64, String, Option<String>)>(100, "id");
    let mut count = 0;
    let mut input_tokens = 0;
    while let Some(posts) = batches.try_next().await? {
        for (id, title, text) in posts {
            let (embedding, tokens) =
                generate_embedding(&title, text.as_deref().unwrap_or_default(), settings).await?;
            tracing::info!(
                post_id = id,
                input_tokens = tokens,
                "OpenAI embedding usage"
            );
            input_tokens += tokens;
            db::table("posts")
                .filter(col("id").eq(id))
                .update(values! { embedding: json!(embedding) })
                .await?;
            count += 1;
        }
    }
    Ok((count, input_tokens))
}

async fn generate_embedding(
    title: &str,
    text: &str,
    settings: &EmbeddingConfig,
) -> laravel::Result<(Vec<f64>, u64)> {
    static TAGS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?s)<!--.*?-->|<(?:"[^"]*"|'[^']*'|[^'">])*>"#)
            .expect("static PHP strip_tags regex")
    });
    let text = TAGS.replace_all(text, "");
    let input: String = format!("{title}\n\n{text}").chars().take(32000).collect();
    #[derive(Deserialize)]
    struct Output {
        data: Vec<Embedding>,
        usage: Usage,
    }
    #[derive(Deserialize)]
    struct Usage {
        prompt_tokens: u64,
    }
    #[derive(Deserialize)]
    struct Embedding {
        embedding: Vec<f64>,
    }
    let mut output: Output = client::post("https://api.openai.com/v1/embeddings")
        .token(&settings.openai_key)
        .timeout(60.seconds())
        .json(json!({
            "model": "text-embedding-3-small", "dimensions": 1536,
            "input": [input], "encoding_format": "float",
        }))
        .ensure_successful()
        .await?
        .json()?;
    if output.data.len() != 1 {
        return Err(laravel::Error::msg("OpenAI returned no unique embedding"));
    }
    let embedding = output.data.remove(0).embedding;
    if embedding.len() != 1536 || embedding.iter().any(|value| !value.is_finite()) {
        return Err(laravel::Error::msg("OpenAI returned an invalid embedding"));
    }
    Ok((embedding, output.usage.prompt_tokens))
}

pub async fn compute_related() -> laravel::Result<usize> {
    crate::preview::copy_preview::require_writable()?;
    let rows = db::table("posts")
        .select(["id", "embedding"])
        .filter(col("published").eq(true))
        .filter(col("archived").eq(false))
        .filter(col("embedding").is_not_null())
        .order_by(col("publish_date").desc())
        .order_by(col("id").desc())
        .get::<(i64, Value)>()
        .await?;
    let mut posts = Vec::with_capacity(rows.len());
    let mut dimensions = None;
    for (id, value) in rows {
        let vector: Vec<f64> = serde_json::from_value(value)?;
        if (!vector.is_empty() && *dimensions.get_or_insert(vector.len()) != vector.len())
            || vector.iter().any(|value| !value.is_finite())
        {
            return Err(laravel::Error::msg(format!(
                "Post {id} has an incompatible embedding; regenerate with the same model and dimensions before computing related posts",
            )));
        }
        let magnitude = vector.iter().map(|value| value * value).sum::<f64>().sqrt();
        if !magnitude.is_finite() {
            return Err(laravel::Error::msg(format!(
                "Post {id} has an invalid embedding"
            )));
        }
        let normalized = vector
            .into_iter()
            .map(|value| {
                if magnitude == 0.0 {
                    0.0
                } else {
                    value / magnitude
                }
            })
            .collect::<Vec<_>>();
        posts.push((id, normalized));
    }
    db::transaction(async |_| {
        for (id, vector) in &posts {
            let mut related = posts
                .iter()
                .filter(|(other, candidate)| {
                    other != id && !vector.is_empty() && !candidate.is_empty()
                })
                .map(|(other, candidate)| {
                    let similarity = vector
                        .iter()
                        .zip(candidate)
                        .map(|(a, b)| a * b)
                        .sum::<f64>();
                    (*other, similarity)
                })
                .collect::<Vec<_>>();
            related.sort_by(|a, b| b.1.total_cmp(&a.1));
            let ids: Vec<_> = related.into_iter().take(5).map(|(id, _)| id).collect();
            db::table("posts")
                .filter(col("id").eq(*id))
                .update(values! { related_post_ids: json!(ids) })
                .await?;
        }
        if !posts.is_empty() {
            crate::services::publication::invalidate().await?;
        }
        Ok(())
    })
    .await?;
    Ok(posts.len())
}
