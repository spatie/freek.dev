#![cfg(feature = "fixtures")]

use app::models::Post;
use laravel::config::database::ConnectionConfig;
use laravel::model::create;
use laravel::testing::prelude::*;
use scraper::{Html, Selector};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

async fn app() -> Application {
    let app = app::testing::configure()
        .unwrap()
        .with_env("BLOG_READONLY_COPY", "false")
        .with_env("BLOG_OG_CAPTURE_ENABLED", "false")
        .with_config(|config, _| {
            config.app.url = "http://localhost".into();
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

async fn post(app: &Application, id: i64, title: &str, external_url: Option<&str>) -> Post {
    app.scope(async || {
        create!(Post {
            id,
            title,
            slug: format!("seo-{id}"),
            text: "A short and very recognisable excerpt.",
            html: "<p>A short and very recognisable excerpt.</p>",
            published: true,
            archived: false,
            original_content: external_url.is_none(),
            external_url: external_url.map(str::to_owned),
            publish_date: "2026-01-01T10:00:00".parse::<laravel::time::civil::DateTime>()?,
            preview_secret: "seo-preview"
        })
        .await
    })
    .await
    .unwrap()
}

fn attributes(html: &str, selector: &str, attribute: &str) -> Vec<String> {
    Html::parse_document(html)
        .select(&Selector::parse(selector).unwrap())
        .map(|element| element.value().attr(attribute).unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn static_pages_reference_existing_resized_webp_images() {
    let app = app().await;
    for (uri, status, image) in [
        ("/", 200, "avatar.webp"),
        ("/about", 200, "avatar-boxed.webp"),
        ("/this-page-does-not-exist", 404, "404.webp"),
    ] {
        let response = app.get(uri).await;
        response.assert_status(status);
        let images = attributes(&response.text(), "img[src]", "src");
        assert!(
            images.contains(&format!("/images/{image}")),
            "{uri}: {images:?}"
        );
        assert!(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("public/images")
                .join(image)
                .is_file()
        );
    }
}

#[tokio::test]
async fn link_posts_keep_their_external_canonical_without_tracking_parameters() {
    let app = app().await;
    let post = post(
        &app,
        1,
        "An external article",
        Some("https://example.com/some-article"),
    )
    .await;
    let response = app.get(format!("{}?utm_source=test", post.path())).await;
    response.assert_ok();
    assert_eq!(
        attributes(&response.text(), "link[rel=canonical]", "href"),
        ["https://example.com/some-article"]
    );
}

#[tokio::test]
async fn saloon_sdk_post_keeps_a_self_canonical_and_its_external_source_link() {
    let app = app().await;
    let source = concat!(
        "https://oh",
        "dear.app/news-and-updates/exploring-our-new-php-sdk-built-using-saloon"
    );
    let post = post(&app, 2918, "Exploring our SDK", Some(source)).await;
    let response = app.get(format!("{}?utm_source=test", post.path())).await;
    response.assert_ok();
    assert_eq!(
        attributes(&response.text(), "link[rel=canonical]", "href"),
        [format!("http://localhost{}", post.path())]
    );
    let expected = format!(
        "{source}?utm_source=freek.dev&utm_medium=referral&utm_campaign=blogpost-2918-seo-2918"
    );
    assert!(attributes(&response.text(), "a[href]", "href").contains(&expected));
}

#[tokio::test]
async fn post_meta_description_uses_the_plain_text_excerpt_once() {
    let app = app().await;
    let post = post(&app, 1, "A known excerpt", None).await;
    let response = app.get(post.path()).await;
    response.assert_ok();
    assert_eq!(
        attributes(&response.text(), "meta[name=description]", "content"),
        ["A short and very recognisable excerpt."]
    );
}

#[tokio::test]
async fn post_seo_retains_site_wide_open_graph_tags() {
    let app = app().await;
    let post = post(&app, 1, "A known excerpt", None).await;
    let response = app.get(post.path()).await;
    response.assert_ok();
    for (property, expected) in [
        ("og:site_name", "freek.dev"),
        ("og:locale", "en_US"),
        ("og:type", "article"),
    ] {
        assert_eq!(
            attributes(
                &response.text(),
                &format!("meta[property='{property}']"),
                "content"
            ),
            [expected],
            "{property}"
        );
    }
}

#[tokio::test]
async fn post_open_graph_description_and_url_are_not_missing_or_duplicated() {
    let app = app().await;
    let post = post(
        &app,
        1,
        "A known excerpt",
        Some("https://example.com/source"),
    )
    .await;
    let response = app.get(format!("{}?utm_source=test", post.path())).await;
    response.assert_ok();
    assert_eq!(
        attributes(
            &response.text(),
            "meta[property='og:description']",
            "content"
        ),
        ["A short and very recognisable excerpt."]
    );
    assert_eq!(
        attributes(&response.text(), "meta[property='og:url']", "content"),
        [format!("http://localhost{}", post.path())]
    );
}

#[tokio::test]
async fn home_falls_back_to_the_site_description_and_a_query_free_open_graph_url() {
    let app = app().await;
    for id in 1..=25 {
        post(&app, id, "Paginated article", None).await;
    }
    let response = app.get("/?page=2").await;
    response.assert_ok();
    assert_eq!(
        attributes(&response.text(), "meta[name=description]", "content"),
        [
            "Freek Van der Herten writes about Laravel, PHP and AI. Co-owner of Spatie, maintainer of 300+ open source packages with over 2 billion downloads."
        ]
    );
    assert_eq!(
        attributes(&response.text(), "meta[property='og:url']", "content"),
        ["http://localhost/"]
    );
}

#[tokio::test]
async fn nested_post_pages_use_a_root_relative_favicon() {
    let app = app().await;
    let post = post(&app, 1, "A known excerpt", None).await;
    let response = app.get(post.path()).await;
    response.assert_ok();
    assert_eq!(
        attributes(&response.text(), "link[rel=icon]", "href"),
        ["/favicon.ico"]
    );
}

#[tokio::test]
async fn post_titles_with_blade_syntax_are_rendered_as_text() {
    let app = app().await;
    let title = "Using @each and {{ $variable }} in Blade";
    let post = post(&app, 1, title, None).await;
    app.get(post.path()).await.assert_ok().assert_see(title);
}

#[tokio::test]
async fn og_previews_reduce_long_titles_without_shrinking_regular_titles() {
    let app = app().await;
    for (index, (title, size)) in [
        (
            "Introducing Inertia UI Notifications: Toasts, a notification center, and preferences for Laravel and Inertia.js",
            "56px",
        ),
        (
            "Bypassing iOS Safari's 60 FPS Limit to Build Web Applications That Feel Native",
            "72px",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let post = post(&app, index as i64 + 1, title, None).await;
        let response = app.get(format!("{}?ogimage", post.path())).await;
        response.assert_ok();
        let html = Html::parse_document(&response.text());
        let selector = Selector::parse("p").unwrap();
        let heading = html
            .select(&selector)
            .find(|element| element.text().collect::<String>() == title)
            .expect("The complete title must be present in the image preview");
        assert!(
            heading
                .value()
                .attr("style")
                .unwrap()
                .contains(&format!("font-size:{size};")),
            "Unexpected OG title size for {title}"
        );
    }
}

#[tokio::test]
async fn object_storage_redirects_are_cacheable_and_reject_disk_traversal() {
    let app = app::testing::configure()
        .unwrap()
        .with_env("OBJECT_STORAGE_URL", "https://bucket.test")
        .create();
    for segment in ["uploads", "admin-uploads", "avatars", "storage"] {
        app.get(format!("/{segment}/2024/my%20image.png"))
            .await
            .assert_status(301)
            .assert_redirect_to(format!("https://bucket.test/{segment}/2024/my%20image.png"))
            .assert_header("cache-control", "public, max-age=2592000");
        for traversal in ["../.env", "%252e%252e/.env", "%2e%2e/.env", "%5c.env"] {
            app.get(format!("/{segment}/{traversal}"))
                .await
                .assert_not_found()
                .assert_header_missing("location");
        }
    }
}

#[tokio::test]
async fn object_storage_fonts_stream_binary_contents_and_directories_return_not_found() {
    let bucket = MockServer::start().await;
    let bytes = b"wOF2\0\x01\x7f";
    Mock::given(method("GET"))
        .and(path("/fonts/884760/font.woff2"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(bytes.as_slice(), "font/woff2"))
        .expect(1)
        .mount(&bucket)
        .await;
    Mock::given(method("GET"))
        .and(path("/fonts/884760"))
        .respond_with(ResponseTemplate::new(404))
        .expect(1)
        .mount(&bucket)
        .await;
    let app = app::testing::configure()
        .unwrap()
        .with_env("OBJECT_STORAGE_URL", bucket.uri())
        .create();
    let response = app.get("/fonts/884760/font.woff2").await;
    response
        .assert_ok()
        .assert_header("content-type", "font/woff2")
        .assert_header_missing("location");
    assert_eq!(response.text().as_bytes(), bytes);
    app.get("/fonts/884760").await.assert_not_found();
}
