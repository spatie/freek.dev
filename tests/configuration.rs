use base64::{Engine, engine::general_purpose::STANDARD};
use laravel::config::Env;

#[path = "../database/migrations/2026_11_30_000003_create_rust_cache.rs"]
mod native_cache;

#[tokio::test]
async fn database_cache_round_trips_non_utf8_and_all_byte_values_in_native_tables() {
    use laravel::{cache, config::database::ConnectionConfig, time::ToSpan};

    let app = app::testing::configure()
        .unwrap()
        .replace_env(Env::default())
        .with_config(|config, _| {
            let mut connection = ConnectionConfig::new("sqlite::memory:");
            connection.max_connections = 1;
            config.database.default = "test".into();
            config.database.add_connection("test", connection);
            config.cache.default = "database".into();
        })
        .create();
    app.scope(async || {
        let connection = laravel::db::default_connection()?;
        let mut transaction = connection.begin().await?;
        native_cache::migrate(&mut transaction).await?;
        transaction.commit().await?;

        let cache = cache::store("database")?;
        for bytes in [
            vec![0xD2, 0x01, 0x0A, b'v', 0x0A, b't'],
            (0..=255).collect(),
        ] {
            cache.put("binary-value", bytes.clone(), 1.hour()).await?;
            assert_eq!(cache.get::<Vec<u8>>("binary-value").await?, Some(bytes));
        }
        assert_eq!(laravel::db::table("rust_cache").count().await?, 1);
        assert!(!connection.schema().has_table("cache").await?);
        Ok::<_, laravel::Error>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn analytics_credentials_default_to_file_and_allow_environment_overrides() {
    use app::config::services::AnalyticsConfig;

    for cloud in ["0", "1"] {
        for (encoded, path) in [
            (None, None),
            (
                Some(STANDARD.encode(r#"{"type":"service_account"}"#)),
                Some("custom/analytics.json"),
            ),
        ] {
            let mut builder = app::testing::configure()
                .unwrap()
                .replace_env(Env::default())
                .with_env("LARAVEL_CLOUD", cloud)
                .with_env("ANALYTICS_PROPERTY_ID", "123456");
            if let Some(encoded) = &encoded {
                builder = builder.with_env("ANALYTICS_SERVICE_ACCOUNT_CREDENTIALS", encoded);
            }
            if let Some(path) = path {
                builder = builder.with_env("ANALYTICS_SERVICE_ACCOUNT_PATH", path);
            }
            let app = builder.create();
            app.scope(async || {
                let config = laravel::config();
                let analytics = config.section::<AnalyticsConfig>();
                assert_eq!(analytics.property_id, "123456");
                assert_eq!(analytics.credentials, encoded);
                assert_eq!(
                    analytics.credentials_path,
                    path.unwrap_or("storage/app/analytics/service-account-credentials.json")
                );
            })
            .await;
        }
    }
}
