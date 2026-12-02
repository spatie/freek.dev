#![cfg(feature = "fixtures")]

use app::{models::Post, services::content};
use laravel::config::database::ConnectionConfig;
use laravel::model::create;
use laravel::testing::prelude::*;

const CAMPAIGN: &str = "blogpost-1-my-post";
const QUERY: &str = "utm_source=freek.dev&utm_medium=referral&utm_campaign=blogpost-1-my-post";

fn tracked(path: &str) -> String {
    format!("https://{}{path}", concat!("oh", "dear", ".app"))
}

fn content_app() -> Application {
    app::testing::configure().unwrap().create()
}

#[tokio::test]
async fn configured_utm_domains_apply_to_all_channels_and_can_be_disabled() {
    for domains in [" SPATIE.BE, example.test, ,", ","] {
        let app = app::testing::configure()
            .unwrap()
            .replace_env(laravel::config::Env::default())
            .with_env("UTM_TRACKED_DOMAINS", domains)
            .create();
        app.scope(async || {
            for host in [
                "spatie.be",
                "www.spatie.be",
                "example.test",
                "docs.example.test",
                "notspatie.be",
                "spatie.be.evil.test",
                concat!("oh", "dear", ".app"),
            ] {
                let url = format!("https://{host}/docs?a=1#intro");
                let expected = domains != ","
                    && matches!(
                        host,
                        "spatie.be" | "www.spatie.be" | "example.test" | "docs.example.test"
                    );
                let tagged = content::tagged_url(&url, CAMPAIGN);
                assert_eq!(tagged.contains("utm_source=freek.dev"), expected, "{host}");
                assert!(tagged.ends_with("#intro"));
                assert_eq!(content::tagged_url(&tagged, CAMPAIGN), tagged);
                assert_eq!(
                    content::social_url(&url, "mastodon", CAMPAIGN).contains("utm_source=mastodon"),
                    expected,
                );
                assert_eq!(
                    content::newsletter_markdown(&format!("[Docs]({url})"), 12)
                        .contains("utm_source=newsletter"),
                    expected,
                );
                assert_eq!(
                    content::advertisement_html(&format!("<a href='{url}'>Docs</a>"), 12)
                        .contains("utm_medium=banner"),
                    expected,
                );
            }
        })
        .await;
    }
}

#[laravel::test(app = content_app)]
async fn tags_urls_on_the_tracked_domain_and_its_subdomains(_app: Application) {
    for url in [tracked("/pricing"), tracked("").replace("://", "://www.")] {
        assert_eq!(
            content::tagged_url(&url, CAMPAIGN),
            format!("{url}?{QUERY}")
        );
    }
}

#[laravel::test(app = content_app)]
async fn appends_parameters_after_existing_query_and_before_fragment(_app: Application) {
    for (path, expected) in [
        ("/docs?page=2", format!("/docs?page=2&{QUERY}")),
        ("/docs#installation", format!("/docs?{QUERY}#installation")),
        (
            "/docs?page=2#installation",
            format!("/docs?page=2&{QUERY}#installation"),
        ),
    ] {
        assert_eq!(
            content::tagged_url(&tracked(path), CAMPAIGN),
            tracked(&expected)
        );
    }
}

#[laravel::test(app = content_app)]
async fn does_not_retag_urls_with_an_existing_source(_app: Application) {
    let url = tracked("?utm_source=somewhere-else");
    assert_eq!(content::tagged_url(&url, CAMPAIGN), url);
    let tagged = content::tagged_url(&tracked(""), CAMPAIGN);
    assert_eq!(content::tagged_url(&tagged, "another-campaign"), tagged);
}

#[laravel::test(app = content_app)]
async fn leaves_untracked_relative_anchor_mail_and_empty_urls_unchanged(_app: Application) {
    for url in [
        "https://spatie.be/products".to_owned(),
        tracked("").replace("://", "://not"),
        format!("{}.evil.com", tracked("")),
        "/relative/path".to_owned(),
        "#anchor".to_owned(),
        "mailto:reader@example.test".to_owned(),
        String::new(),
    ] {
        assert_eq!(content::tagged_url(&url, CAMPAIGN), url);
    }
}

#[laravel::test(app = content_app)]
async fn tags_html_links_with_either_quote_style_without_changing_other_links(_app: Application) {
    for quote in ['\'', '"'] {
        let url = tracked("");
        let html = format!(
            "<p><a href={quote}{url}{quote}>Monitor</a> and <a href=\"https://spatie.be\">Spatie</a></p>"
        );
        let expected = format!(
            "<p><a href={quote}{url}?{}{quote}>Monitor</a> and <a href=\"https://spatie.be\">Spatie</a></p>",
            QUERY.replace('&', "&amp;")
        );
        assert_eq!(content::tagged_html_for_campaign(&html, CAMPAIGN), expected);
    }
}

#[laravel::test(app = content_app)]
async fn decodes_html_query_entities_before_tagging_without_double_escaping(_app: Application) {
    let html = format!("<a href=\"{}\">Monitor</a>", tracked("/docs?a=1&amp;b=2"));
    let expected = format!(
        "<a href=\"{}&amp;{}\">Monitor</a>",
        tracked("/docs?a=1&amp;b=2"),
        QUERY.replace('&', "&amp;")
    );
    assert_eq!(content::tagged_html_for_campaign(&html, CAMPAIGN), expected);
}

#[laravel::test(app = content_app)]
async fn leaves_already_tagged_html_links_unchanged(_app: Application) {
    let html = format!(
        "<a href='{}'>Monitor</a>",
        tracked("?utm_source=elsewhere&amp;x=1")
    );
    assert_eq!(content::tagged_html_for_campaign(&html, CAMPAIGN), html);
}

#[laravel::test(app = content_app)]
async fn tags_newsletter_markdown_links_and_preserves_titles_and_untracked_links(
    _app: Application,
) {
    for title in ["", " \"Uptime monitoring\""] {
        let url = tracked("");
        let markdown = format!("[Monitor]({url}{title}) and [Spatie](https://spatie.be)");
        assert_eq!(
            content::newsletter_markdown(&markdown, 351),
            format!(
                "[Monitor]({url}?utm_source=newsletter&utm_medium=email&utm_campaign=freek-dev-issue-351{title}) and [Spatie](https://spatie.be)"
            )
        );
    }
}

#[laravel::test(app = content_app)]
async fn social_urls_use_the_network_source_and_social_medium(_app: Application) {
    let url = tracked("/blog/some-article");
    for network in ["twitter", "mastodon"] {
        assert_eq!(
            content::social_url(&url, network, CAMPAIGN),
            format!("{url}?utm_source={network}&utm_medium=social&utm_campaign={CAMPAIGN}")
        );
    }
}

#[laravel::test(app = content_app)]
async fn social_urls_pointing_to_the_blog_are_not_tagged(_app: Application) {
    let url = "https://freek.dev/1-my-post";
    for network in ["twitter", "mastodon"] {
        assert_eq!(content::social_url(url, network, CAMPAIGN), url);
    }
}

#[test]
fn highlights_bash_alias_keywords_and_strings() {
    let html = content::editorial("```bash\nalias a=\"php artisan\"\n```").unwrap();
    assert!(html.contains("data-lang=\"bash\""));
    assert!(html.contains("hl-keyword"));
    assert!(html.contains("hl-value"));
}

#[test]
fn highlights_bash_function_and_control_flow_keywords() {
    let html = content::editorial(
        "```bash\nfunction p() {\n   if [ -f vendor/bin/pest ]; then\n      vendor/bin/pest \"$@\"\n   fi\n}\n```",
    )
    .unwrap();
    for keyword in ["function", "if", "then", "fi"] {
        assert!(html.contains(&format!("<span class=\"hl-keyword\">{keyword}</span>")));
    }
    assert!(html.contains("hl-value"));
}

#[test]
fn supports_sh_and_shell_as_bash_aliases() {
    for language in ["sh", "shell"] {
        let html = content::editorial(&format!("```{language}\nalias ls=\"eza\"\n```")).unwrap();
        assert!(html.contains("data-lang=\"bash\""));
        assert!(html.contains("hl-keyword"));
    }
}

async fn app() -> Application {
    let app = app::testing::configure()
        .unwrap()
        .with_config(|config, _| {
            config.app.url = "http://localhost".into();
            config.app.key = Some("base64:eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHg=".into());
            config.session.driver = laravel::config::session::Driver::Memory;
            config.cache.default = "memory".into();
            let mut connection = ConnectionConfig::new("sqlite::memory:");
            connection.max_connections = 1;
            config.database.default = "test".into();
            config.database.add_connection("test", connection);
        })
        .create();
    app.scope(app::preview::fixtures::schema).await.unwrap();
    app
}

async fn post() -> laravel::Result<Post> {
    let text = format!(
        "Try [Monitor]({}) and [Spatie](https://spatie.be).",
        tracked("")
    );
    create!(Post {
        title: "My post",
        slug: "my-post",
        html: content::editorial(&text)?,
        text,
        published: true,
        archived: false,
        original_content: false,
        publish_date: "2026-01-01T10:00:00".parse::<laravel::time::civil::DateTime>()?,
        preview_secret: "content-fixture-preview",
    })
    .await
}

#[tokio::test]
async fn post_body_links_are_tagged_on_the_public_post_page() -> laravel::Result<()> {
    let app = app().await;
    let post = app.scope(post).await?;
    app.get(post.path())
        .await
        .assert_ok()
        .assert_see_html(&format!(
            "utm_source=freek.dev&amp;utm_medium=referral&amp;utm_campaign=blogpost-{}-my-post",
            post.id
        ))
        .assert_see_html("href=\"https://spatie.be\"");
    Ok(())
}

#[tokio::test]
async fn curated_post_excerpt_links_are_tagged_on_the_homepage() -> laravel::Result<()> {
    let app = app().await;
    let post = app.scope(post).await?;
    app.get("/")
        .await
        .assert_ok()
        .assert_see_html(&format!(
            "utm_source=freek.dev&amp;utm_medium=referral&amp;utm_campaign=blogpost-{}-my-post",
            post.id
        ))
        .assert_see_html("href=\"https://spatie.be\"");
    Ok(())
}

#[tokio::test]
async fn external_post_urls_are_tagged_on_listing_pages() -> laravel::Result<()> {
    let app = app().await;
    let post = app
        .scope(async || {
            let post = post().await?;
            Post::query()
                .filter(Post::id.eq(post.id))
                .update()
                .html("<p>No body links</p>")
                .external_url(tracked("/blog/some-article"))
                .await?;
            Ok::<_, laravel::Error>(post)
        })
        .await?;
    app.get("/").await.assert_ok().assert_see(&format!(
        "{}?utm_source=freek.dev&utm_medium=referral&utm_campaign=blogpost-{}-my-post",
        tracked("/blog/some-article"),
        post.id
    ));
    Ok(())
}

#[tokio::test]
async fn feed_summaries_tag_body_and_external_read_more_links() -> laravel::Result<()> {
    let app = app().await;
    let post = app
        .scope(async || {
            let post = post().await?;
            Post::query()
                .filter(Post::id.eq(post.id))
                .update()
                .external_url(tracked("/blog/some-article"))
                .await?;
            Ok::<_, laravel::Error>(post)
        })
        .await?;
    let response = app.get("/feed").await;
    response.assert_ok().assert_see("Read more");
    let decoded = html_escape::decode_html_entities(&response.text()).into_owned();
    let decoded = html_escape::decode_html_entities(&decoded);
    let query = format!(
        "utm_source=freek.dev&utm_medium=referral&utm_campaign=blogpost-{}-my-post",
        post.id
    );
    assert!(decoded.contains(&format!("{}?{query}", tracked(""))));
    assert!(decoded.contains(&format!("{}?{query}", tracked("/blog/some-article"))));
    Ok(())
}

#[tokio::test]
async fn advertisements_use_banner_medium_on_public_pages() -> laravel::Result<()> {
    let app = app().await;
    let (ad_id,) = app
        .scope(async || {
            let text = format!("Monitor with [Monitor]({}).", tracked(""));
            let html = content::editorial(&text)?;
            laravel::db::table("ads")
                .insert(laravel::db::values! {
                    text: text, html: html, starts_at: "2000-01-01", ends_at: "2100-01-01",
                })
                .await?;
            Ok::<_, laravel::Error>(
                laravel::db::table("ads")
                    .select(["id"])
                    .first::<(i64,)>()
                    .await?
                    .unwrap(),
            )
        })
        .await?;
    app.get("/").await.assert_ok().assert_see_html(&format!(
        "utm_source=freek.dev&amp;utm_medium=banner&amp;utm_campaign=ad-{ad_id}"
    ));
    Ok(())
}

#[tokio::test]
async fn community_links_use_their_own_campaign_on_the_public_page() -> laravel::Result<()> {
    let app = app().await;
    let link = app
        .scope(async || {
            let user = create!(app::models::User {
                name: "Fixture Reader",
                email: "reader@example.test",
                password: laravel::hash::PasswordHash::from("unused-fixture-hash"),
                admin: false,
            })
            .await?;
            create!(app::models::Link {
                user_id: user.id,
                title: "Monitoring article",
                slug: "monitoring-article",
                url: tracked("/blog/some-article"),
                status: "approved",
                publish_date: laravel::now().timestamp(),
            })
            .await
        })
        .await?;
    app.get("/community").await.assert_ok().assert_see(&format!(
        "{}?utm_source=freek.dev&utm_medium=referral&utm_campaign=community-link-{}-monitoring-article",
        tracked("/blog/some-article"), link.id
    ));
    Ok(())
}

#[tokio::test]
async fn video_description_links_use_the_video_campaign_on_the_speaking_page() -> laravel::Result<()>
{
    let app = app().await;
    let video = app
        .scope(async || {
            let text = format!("We use [Monitor]({}).", tracked(""));
            create!(app::models::Video {
                title: "Monitoring your site",
                html: content::editorial(&text)?,
                text,
                embed: "<iframe src=\"https://youtube.com/embed/123\"></iframe>",
            })
            .await
        })
        .await?;
    app.get("/speaking").await.assert_ok().assert_see_html(&format!(
        "utm_source=freek.dev&amp;utm_medium=referral&amp;utm_campaign=video-{}-monitoring-your-site",
        video.id
    ));
    Ok(())
}
