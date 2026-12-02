use app::services::assets;
use laravel::config::Env;
use laravel::config::filesystems::DiskConfig;
use laravel::testing::MakesHttpRequests;
use serde_json::json;
use wiremock::matchers::{header, headers, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn attached_disks(endpoint: &str) -> String {
    json!([
        {"disk":"object-storage", "bucket":"assets", "endpoint":endpoint,
         "access_key_id":"asset-key", "access_key_secret":"asset-secret", "url":"https://attached.test"},
        {"disk":"backups", "bucket":"backups", "endpoint":endpoint,
         "access_key_id":"backup-key", "access_key_secret":"backup-secret", "is_default":true},
        {"disk":"og-images", "bucket":"existing", "endpoint":endpoint,
         "access_key_id":"og-key", "access_key_secret":"og-secret", "url":"https://existing.test"}
    ]).to_string()
}

#[tokio::test]
async fn attached_buckets_keep_connections_defaults_and_existing_og_image_keys()
-> laravel::Result<()> {
    let bucket = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/existing/storage/og-images/preview.png"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&bucket)
        .await;
    let app = app::testing::configure()?
        .replace_env(Env::default())
        .with_env("LARAVEL_CLOUD_DISK_CONFIG", attached_disks(&bucket.uri()))
        .with_env("ASSETS_ON_OBJECT_STORAGE", "true")
        .with_env("OBJECT_STORAGE_BUCKET", "ignored")
        .with_env("BACKUP_STORAGE_BUCKET", "ignored-too")
        .create();
    app.scope(async || {
        let config = laravel::config();
        assert_eq!(config.filesystems.default, "backups");
        for (name, bucket, key) in [
            ("object-storage", "assets", "asset-key"),
            ("backups", "backups", "backup-key"),
            ("og-images", "existing", "og-key"),
        ] {
            let DiskConfig::LaravelCloud(disk) = &config.filesystems.disks[name] else {
                panic!("attached {name} must retain the native Cloud driver");
            };
            assert_eq!(disk.bucket, bucket);
            assert_eq!(disk.credentials.access_key, key);
        }
        let disk = laravel::storage::disk("og-images")?;
        disk.put("storage/og-images/preview.png", "png").await?;
        assert_eq!(
            disk.url("storage/og-images/preview.png").await?,
            "https://existing.test/storage/og-images/preview.png"
        );
        Ok::<_, laravel::Error>(())
    })
    .await
}

#[tokio::test]
async fn remote_assets_use_scoped_keys_immutable_metadata_and_correct_public_urls()
-> laravel::Result<()> {
    let bucket = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/assets/fonts/font.woff2"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("font", "font/woff2"))
        .expect(2)
        .mount(&bucket)
        .await;
    for (_, segment) in assets::DISKS {
        Mock::given(method("PUT"))
            .and(path(format!("/assets/{segment}/nested/my%20image.png")))
            .and(headers(
                "cache-control",
                vec!["public", "max-age=31536000", "immutable"],
            ))
            .and(header("content-type", "image/png"))
            .respond_with(ResponseTemplate::new(200))
            .expect(2)
            .mount(&bucket)
            .await;
    }
    for public_url in ["", "https://cdn.test"] {
        let app = app::testing::configure()?
            .replace_env(Env::default())
            .with_env("APP_URL", "https://blog.test")
            .with_env("LARAVEL_CLOUD_DISK_CONFIG", attached_disks(&bucket.uri()))
            .with_env("ASSETS_ON_OBJECT_STORAGE", "true")
            .with_env("OBJECT_STORAGE_URL", public_url)
            .create();
        app.scope(async || {
            for (name, segment) in assets::DISKS {
                let disk = assets::disk(name)?;
                disk.put("nested/my image.png", "png".into(), "image/png")
                    .await?;
                let origin = if segment == "fonts" || public_url.is_empty() {
                    "https://blog.test"
                } else {
                    public_url
                };
                assert_eq!(
                    disk.url("nested/my image.png").await?,
                    format!("{origin}/{segment}/nested/my%20image.png")
                );
            }
            Ok::<_, laravel::Error>(())
        })
        .await?;
        app.get("/fonts/font.woff2")
            .await
            .assert_ok()
            .assert_header("content-type", "font/woff2")
            .assert_header_missing("location")
            .assert_see("font");
    }
    Ok(())
}

#[tokio::test]
async fn private_bucket_assets_stream_through_http_with_head_and_missing_files()
-> laravel::Result<()> {
    let bucket = MockServer::start().await;
    for (_, segment) in assets::DISKS {
        Mock::given(method("GET"))
            .and(path(format!("/assets/{segment}/my%20file.bin")))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_raw(b"\0\x01\x7ffile".as_slice(), "application/octet-stream"),
            )
            .expect(1)
            .mount(&bucket)
            .await;
        Mock::given(method("HEAD"))
            .and(path(format!("/assets/{segment}/my%20file.bin")))
            .respond_with(ResponseTemplate::new(200).insert_header("content-length", "7"))
            .expect(1)
            .mount(&bucket)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/assets/{segment}/missing.png")))
            .respond_with(
                ResponseTemplate::new(404).set_body_string("<Error><Code>NoSuchKey</Code></Error>"),
            )
            .expect(1)
            .mount(&bucket)
            .await;
    }
    let app = app::testing::configure()?
        .replace_env(Env::default())
        .with_env("LARAVEL_CLOUD_DISK_CONFIG", attached_disks(&bucket.uri()))
        .with_env("ASSETS_ON_OBJECT_STORAGE", "true")
        .create();
    for (_, segment) in assets::DISKS {
        let response = app.get(format!("/{segment}/my%20file.bin")).await;
        response
            .assert_ok()
            .assert_header_missing("location")
            .assert_header("cache-control", "public, max-age=2592000");
        assert_eq!(response.text().as_bytes(), b"\0\x01\x7ffile");
        app.request(
            laravel::http::Method::HEAD,
            format!("/{segment}/my%20file.bin"),
        )
        .await
        .assert_ok()
        .assert_header("content-length", "7");
        app.get(format!("/{segment}/missing.png"))
            .await
            .assert_not_found();
        app.get(format!("/{segment}/%252e%252e/.env"))
            .await
            .assert_not_found();
    }
    Ok(())
}

#[tokio::test]
async fn s3_connections_use_dedicated_credentials_and_assets_can_explicitly_remain_local()
-> laravel::Result<()> {
    let app = app::testing::configure()?
        .replace_env(Env::default())
        .with_env("APP_URL", "https://blog.test")
        .with_env("ASSETS_ON_OBJECT_STORAGE", "false")
        .with_env("OBJECT_STORAGE_URL", "https://ignored.test")
        .with_env("OBJECT_STORAGE_BUCKET", "assets")
        .with_env("OBJECT_STORAGE_ACCESS_KEY_ID", "asset-key")
        .with_env("OBJECT_STORAGE_SECRET_ACCESS_KEY", "asset-secret")
        .with_env("OBJECT_STORAGE_ENDPOINT", "https://objects.test")
        .with_env("BACKUP_STORAGE_BUCKET", "backups")
        .with_env("BACKUP_STORAGE_ACCESS_KEY_ID", "backup-key")
        .with_env("BACKUP_STORAGE_SECRET_ACCESS_KEY", "backup-secret")
        .with_env("AWS_ACCESS_KEY_ID", "unrelated-queue-key")
        .create();
    app.scope(async || {
        let config = laravel::config();
        for (name, bucket, key) in [
            ("object-storage", "assets", "asset-key"),
            ("backups", "backups", "backup-key"),
        ] {
            let DiskConfig::S3(disk) = &config.filesystems.disks[name] else {
                panic!("Expected S3");
            };
            assert_eq!(disk.bucket, bucket);
            assert_eq!(disk.region, "auto");
            assert!(!disk.path_style);
            assert_eq!(disk.credentials.as_ref().unwrap().access_key, key);
        }
        let fakes = assets::DISKS
            .iter()
            .map(|(name, _)| laravel::storage::fake(name))
            .collect::<laravel::Result<Vec<_>>>()?;
        for ((name, segment), fake) in assets::DISKS.iter().zip(&fakes) {
            assets::disk(name)?
                .put("local.png", "local".into(), "image/png")
                .await?;
            fake.assert_contents("local.png", "local").await;
            assert_eq!(
                assets::disk(name)?.url("local.png").await?,
                format!("https://blog.test/{segment}/local.png")
            );
        }
        Ok::<_, laravel::Error>(())
    })
    .await?;
    Ok(())
}

#[tokio::test]
async fn manual_s3_assets_write_through_the_native_driver_and_backup_failures_propagate()
-> laravel::Result<()> {
    let bucket = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/assets/avatars/photo.png"))
        .and(headers(
            "cache-control",
            vec!["public", "max-age=31536000", "immutable"],
        ))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&bucket)
        .await;
    Mock::given(method("PUT"))
        .and(wiremock::matchers::path_regex("^/backups/"))
        .respond_with(
            ResponseTemplate::new(403).set_body_string("<Error><Code>AccessDenied</Code></Error>"),
        )
        .mount(&bucket)
        .await;
    let app = app::testing::configure()?
        .replace_env(Env::default())
        .with_env("ASSETS_ON_OBJECT_STORAGE", "true")
        .with_env("OBJECT_STORAGE_BUCKET", "assets")
        .with_env("OBJECT_STORAGE_ENDPOINT", bucket.uri())
        .with_env("OBJECT_STORAGE_ACCESS_KEY_ID", "asset-key")
        .with_env("OBJECT_STORAGE_SECRET_ACCESS_KEY", "asset-secret")
        .with_env("BACKUP_STORAGE_BUCKET", "backups")
        .with_env("BACKUP_STORAGE_ENDPOINT", bucket.uri())
        .with_env("BACKUP_STORAGE_ACCESS_KEY_ID", "backup-key")
        .with_env("BACKUP_STORAGE_SECRET_ACCESS_KEY", "backup-secret")
        .with_config(|config, _| {
            // A loopback server cannot resolve virtual-hosted bucket names.
            for name in ["object-storage", "backups"] {
                let DiskConfig::S3(disk) = config.filesystems.disks.get_mut(name).unwrap() else {
                    panic!("Expected S3");
                };
                disk.path_style = true;
            }
        })
        .create();
    app.scope(async || {
        assets::disk("avatars")?
            .put("photo.png", "png".into(), "image/png")
            .await?;
        assert!(
            laravel::storage::disk("backups")?
                .put("archive.zip", "zip")
                .await
                .is_err()
        );
        Ok::<_, laravel::Error>(())
    })
    .await
}
