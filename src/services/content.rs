use std::sync::LazyLock;

use regex::Regex;
use scraper::Html;
use spatie_markdown::{MarkdownRenderer, RawHtml};

use crate::models::Post;

pub fn editorial(markdown: &str) -> laravel::Result<String> {
    Ok(MarkdownRenderer::new()
        .raw_html(RawHtml::Allow)
        .highlight_code(true)
        .to_html(markdown)?)
}

pub fn reading_time(text: &str) -> usize {
    static TAGS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?s)<!--.*?-->|<(?:"[^"]*"|'[^']*'|[^'">])*>"#)
            .expect("static HTML tag regex")
    });
    // The source counts ASCII words in raw Markdown after strip_tags, not rendered HTML.
    static WORDS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[a-zA-Z'-]+").expect("static PHP word regex"));
    let text = TAGS.replace_all(text, "");
    // PHP permits standalone hyphens/apostrophes, except these string-boundary characters.
    let text = text.strip_prefix(['-', '\'']).unwrap_or(text.as_ref());
    let text = text.strip_suffix('-').unwrap_or(text);
    WORDS.find_iter(text).count().div_ceil(200)
}

pub fn full_html(post: &Post) -> String {
    let mut html = tagged_html(post.html.as_deref().unwrap_or_default(), post);
    if let Some(tweet) = &post.shared_tweet_url {
        html.push_str(&format!("<figure class=\"tweet-card\"><p>{}</p><figcaption>{}</figcaption><a href=\"{}\" rel=\"noopener noreferrer\">Read on X ↗</a></figure>",
            html_escape::encode_text(post.shared_tweet_text.as_deref().unwrap_or_default()),
            html_escape::encode_text(post.shared_tweet_author.as_deref().unwrap_or_default()),
            html_escape::encode_quoted_attribute(tweet)));
    }
    if !post.archived
        && post.shared_tweet_url.is_none()
        && let Some(url) = &post.external_url
    {
        let tagged = tagged_url(url, &format!("blogpost-{}-{}", post.id, post.slug));
        html.push_str(&format!(
            "\n\n<a href=\"{}\">Read more</a>",
            html_escape::encode_quoted_attribute(&tagged)
        ));
    }
    html
}

pub fn excerpt(post: &Post) -> laravel::Result<String> {
    if let Some((before, _)) = post
        .text
        .as_deref()
        .unwrap_or_default()
        .split_once("<!--more-->")
    {
        return editorial(before);
    }
    Ok(automatic_excerpt(post))
}

pub fn automatic_excerpt(post: &Post) -> String {
    let html = post.html.as_deref().unwrap_or_default();
    if !post.original_content {
        return html.to_owned();
    }
    let html = html.split("<blockquote>").next().unwrap_or_default();
    let document = Html::parse_fragment(html);
    let text = document.root_element().text().collect::<String>();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut excerpt = String::new();
    for word in text.split_whitespace() {
        if !excerpt.is_empty() && excerpt.len() + 1 + word.len() > 300 {
            break;
        }
        if !excerpt.is_empty() {
            excerpt.push(' ');
        }
        excerpt.push_str(word);
    }
    if excerpt.len() < text.len() {
        excerpt.push('…');
    }
    format!("<p>{}</p>", html_escape::encode_text(&excerpt))
}

pub fn tagged_url(value: &str, campaign: &str) -> String {
    tagged_url_with(value, "freek.dev", "referral", campaign)
}

pub fn social_url(value: &str, network: &str, campaign: &str) -> String {
    tagged_url_with(value, network, "social", campaign)
}

fn tagged_url_with(value: &str, source: &str, medium: &str, campaign: &str) -> String {
    let Ok(url) = url::Url::parse(value) else {
        return value.to_owned();
    };
    let host = url.host_str().unwrap_or_default();
    let config = laravel::config();
    if !config
        .section::<crate::config::services::UtmConfig>()
        .tracked_domains
        .iter()
        .any(|domain| host == domain || host.ends_with(&format!(".{domain}")))
        || url.query_pairs().any(|(key, _)| key == "utm_source")
    {
        return value.to_owned();
    }
    let (before, fragment) = value
        .split_once('#')
        .map_or((value, None), |(before, fragment)| (before, Some(fragment)));
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("utm_source", source)
        .append_pair("utm_medium", medium)
        .append_pair("utm_campaign", campaign)
        .finish();
    format!(
        "{before}{}{query}{}",
        if before.contains('?') { '&' } else { '?' },
        fragment
            .map(|fragment| format!("#{fragment}"))
            .unwrap_or_default()
    )
}

pub fn tagged_html(html: &str, post: &Post) -> String {
    tagged_html_for_campaign(html, &format!("blogpost-{}-{}", post.id, post.slug))
}

pub fn tagged_html_for_campaign(html: &str, campaign: &str) -> String {
    tagged_html_with(html, "referral", campaign)
}

pub fn advertisement_html(html: &str, id: i64) -> String {
    tagged_html_with(html, "banner", &format!("ad-{id}"))
}

fn tagged_html_with(html: &str, medium: &str, campaign: &str) -> String {
    static LINKS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)href=(["'])(.*?)["']"#).expect("static href regex"));
    LINKS
        .replace_all(html, |captures: &regex::Captures<'_>| {
            let original = html_escape::decode_html_entities(&captures[2]);
            let tagged = tagged_url_with(&original, "freek.dev", medium, campaign);
            if tagged == original {
                return captures[0].to_owned();
            }
            format!(
                "href={}{}{}",
                &captures[1],
                html_escape::encode_quoted_attribute(&tagged),
                &captures[1]
            )
        })
        .into_owned()
}

pub fn newsletter_markdown(markdown: &str, edition: i64) -> String {
    static LINKS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\]\(([^)\s]+)((?:\s+[^)]*)?)\)").expect("static markdown link regex")
    });
    let campaign = format!("freek-dev-issue-{edition}");
    LINKS
        .replace_all(markdown, |captures: &regex::Captures<'_>| {
            format!(
                "]({}{})",
                tagged_url_with(&captures[1], "newsletter", "email", &campaign),
                &captures[2]
            )
        })
        .into_owned()
}
