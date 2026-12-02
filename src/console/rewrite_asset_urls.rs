use std::collections::HashSet;

use laravel::{console::Console, db, storage, stream::TryStreamExt};
use regex::{Captures, Regex};

use crate::http::middleware::redirects::LegacyAssets;

/// Rewrite existing assets in content to the public bucket without model events or timestamps.
#[laravel::console::command("app:rewrite-asset-urls")]
pub async fn rewrite(
    #[arg(long)] dry_run: bool,
    #[arg(long)] post: Option<i64>,
    console: &mut Console,
) -> laravel::Result<()> {
    crate::preview::copy_preview::require_writable()?;
    let config = laravel::config();
    let origin = config
        .section::<LegacyAssets>()
        .origin
        .as_deref()
        .ok_or_else(|| laravel::Error::msg("There is no object storage url configured."))?;
    let bucket = storage::disk("object-storage")?;
    let files: HashSet<String> = bucket.all_files("").try_collect().await?;
    let pattern = Regex::new(
        r#"(?P<prefix>(?:https?:)?//(?:www\.)?freek\.dev|^|[^\w.:/-])/(?P<segment>uploads|admin-uploads|avatars|storage)/(?P<path>[^\s\"'()<>\[\]?#]+)"#,
    )?;
    if dry_run {
        console.warn("Dry run, nothing will be saved.");
    }
    for (table, columns) in [
        ("posts", &["text", "html"][..]),
        ("ads", &["text", "html"][..]),
        ("videos", &["text", "html"][..]),
        ("newsletter_testimonials", &["avatar_url"][..]),
    ] {
        if post.is_some() && table != "posts" {
            continue;
        }
        for column in columns {
            let mut last_id = 0_i64;
            loop {
                let mut query = db::table(table)
                    .select(["id", *column])
                    .filter(db::col("id").gt(last_id))
                    .order_by(db::col("id").asc())
                    .limit(100);
                if let Some(id) = post {
                    query = query.filter(db::col("id").eq(id));
                }
                let rows = query.get::<(i64, Option<String>)>().await?;
                if rows.is_empty() {
                    break;
                }
                for (id, original) in rows {
                    last_id = id;
                    let Some(original) = original else {
                        continue;
                    };
                    let rewritten = pattern.replace_all(&original, |capture: &Captures<'_>| {
                        let path = capture["path"].trim_end_matches(['.', ',', ';', ':', '!']);
                        let key = format!("{}/{path}", &capture["segment"]);
                        let decoded = percent_decode(&key);
                        if !files.contains(&decoded) {
                            return capture[0].to_owned();
                        }
                        let prefix = &capture["prefix"];
                        let prefix = if prefix.ends_with("freek.dev") {
                            ""
                        } else {
                            prefix
                        };
                        let punctuation = &capture["path"][path.len()..];
                        format!(
                            "{prefix}{}/{key}{punctuation}",
                            origin.trim_end_matches('/')
                        )
                    });
                    if rewritten == original {
                        continue;
                    }
                    console.info(format!("Rewriting `{table}` #{id} ({column})..."));
                    if !dry_run {
                        db::table(table)
                            .filter(db::col("id").eq(id))
                            .update(db::Values::new().set(*column, rewritten.as_ref()))
                            .await?;
                    }
                }
            }
        }
    }
    console.info("All done!");
    Ok(())
}

fn percent_decode(path: &str) -> String {
    let mut bytes = Vec::with_capacity(path.len());
    let mut input = path.as_bytes().iter().copied();
    while let Some(byte) = input.next() {
        if byte == b'%' {
            let mut next = input.clone();
            if let (Some(a), Some(b)) = (next.next(), next.next())
                && let (Some(a), Some(b)) = ((a as char).to_digit(16), (b as char).to_digit(16))
            {
                bytes.push((a * 16 + b) as u8);
                input = next;
                continue;
            }
        }
        bytes.push(byte);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
