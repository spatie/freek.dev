use std::{
    io::Write,
    sync::{Arc, LazyLock, Mutex, OnceLock},
};

use laravel::{
    config::{Env, database::ConnectionConfig},
    testing::{TestResponse, prelude::*},
};

const PATH: &str = "/oh-dear-health-check-results";
const SECRET: &str = "standalone-oh-dear-fixture-secret";

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl Write for Logs {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn application(
    secret: Option<&str>,
    debug: bool,
    environment: &str,
    broken_db: bool,
    cloud: bool,
) -> (Application, Logs) {
    static LOGS: LazyLock<Logs> = LazyLock::new(Logs::default);
    static LOGGER: OnceLock<laravel::foundation::LogGuard> = OnceLock::new();
    let logs = LOGS.clone();
    let writer = logs.clone();
    let mut builder = app::testing::configure()
        .unwrap()
        .replace_env(Env::default())
        .with_env("APP_ENV", environment)
        .with_env("LARAVEL_CLOUD", if cloud { "1" } else { "0" })
        .with_env("APP_DEBUG", debug.to_string())
        .with_env("CACHE_STORE", "database")
        .with_env("SESSION_DRIVER", "database")
        .with_logging(move |logging, _| {
            logging.layer(
                tracing_subscriber::fmt::layer()
                    .without_time()
                    .with_ansi(false)
                    .with_writer(move || writer.clone()),
            );
        })
        .with_config(move |config, _| {
            config.app.url = "http://localhost".into();
            config.app.key = Some("base64:eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHg=".into());
            let mut connection = ConnectionConfig::new(if broken_db {
                "sqlite:/private-dsn-marker/no-such-directory/database.sqlite?mode=ro"
            } else {
                "sqlite::memory:"
            });
            connection.max_connections = 1;
            config.database.default = "test".into();
            config.database.add_connection("test", connection);
        });
    if let Some(secret) = secret {
        builder = builder.with_env("OH_DEAR_HEALTH_CHECK_SECRET", secret);
    }
    let app = builder.create();
    LOGGER.get_or_init(|| app.init_logging().unwrap());
    (app, logs)
}

fn status(response: &TestResponse, name: &str) -> String {
    response.json()["checkResults"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["name"] == name)
        .unwrap()["status"]
        .as_str()
        .unwrap()
        .into()
}

fn assert_private(response: &TestResponse) {
    response
        .assert_header("content-type", "application/json")
        .assert_header("cache-control", "no-store, no-cache, must-revalidate")
        .assert_header_missing("set-cookie");
    let text = format!("{} {:?}", response.text(), response.headers());
    for marker in [SECRET, "wrong-fixture-secret", "private-dsn-marker"] {
        assert!(!text.contains(marker));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_empty_or_wrong_secret_fails_closed_even_when_database_is_unavailable() {
    for configured in [None, Some(""), Some(SECRET)] {
        let (app, logs) = application(configured, false, "production", true, true);
        let missing = app.get(PATH).await;
        missing.assert_status(403);
        assert_eq!(missing.json(), serde_json::json!({"error": "Forbidden"}));
        assert_private(&missing);
        let wrong = app
            .get(PATH)
            .header("oh-dear-health-check-secret", "wrong-fixture-secret")
            .await;
        wrong.assert_status(403);
        assert_private(&wrong);
        let query = app.get(format!("{PATH}?fresh=1")).await;
        query.assert_status(403);
        assert_private(&query);
        if configured != Some(SECRET) {
            let supplied = app
                .get(PATH)
                .header("oh-dear-health-check-secret", SECRET)
                .await;
            supplied.assert_status(403);
            assert_private(&supplied);
        }
        let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
        assert!(!logs.contains(SECRET));
        assert!(!logs.contains("wrong-fixture-secret"));
        assert!(!logs.contains("private-dsn-marker"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authorized_package_json_is_fresh_stateless_and_tracks_real_database_loss_and_recovery() {
    let (app, logs) = application(Some(SECRET), false, "production", false, true);
    for expected in ["ok", "failed", "ok"] {
        let response = app
            .get(PATH)
            .header("OH-DEAR-HEALTH-CHECK-SECRET", SECRET)
            .await;
        response.assert_status(200);
        assert_private(&response);
        let json = response.json();
        let mut keys = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>();
        keys.sort_unstable();
        assert_eq!(keys, ["checkResults", "finishedAt"]);
        assert!(json["finishedAt"].as_u64().unwrap() > 0);
        let checks = json["checkResults"].as_array().unwrap();
        assert_eq!(
            checks
                .iter()
                .map(|check| check["name"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["Database", "DebugMode", "Environment"]
        );
        for check in checks {
            let mut keys = check
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>();
            keys.sort_unstable();
            assert_eq!(
                keys,
                [
                    "label",
                    "meta",
                    "name",
                    "notificationMessage",
                    "shortSummary",
                    "status"
                ]
            );
        }
        assert_eq!(status(&response, "Database"), expected);
        assert_eq!(status(&response, "DebugMode"), "ok");
        assert_eq!(status(&response, "Environment"), "ok");
        app.scope(async || {
            let connection = laravel::db::default_connection().unwrap();
            if expected == "failed" {
                connection.disconnect();
            } else {
                let count: i64 = connection
                    .query("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'")
                    .scalar()
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    count, 0,
                    "health must not create cache, session or result tables"
                );
                connection.close().await;
            }
        })
        .await;
    }
    let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(!logs.contains(SECRET));
    assert!(!logs.is_empty(), "capture actual application logs");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn debug_and_nonproduction_environment_are_failed_not_fake_green() {
    let (app, _) = application(Some(SECRET), true, "local", false, true);
    let response = app
        .get(PATH)
        .header("oh-dear-health-check-secret", SECRET)
        .await;
    response.assert_status(200);
    assert_private(&response);
    assert_eq!(status(&response, "Database"), "ok");
    assert_eq!(status(&response, "DebugMode"), "failed");
    assert_eq!(status(&response, "Environment"), "failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unavailable_database_is_a_sanitized_failed_check_not_an_error_page() {
    let (app, logs) = application(Some(SECRET), false, "production", true, true);
    let response = app
        .get(PATH)
        .header("oh-dear-health-check-secret", SECRET)
        .await;
    response.assert_status(200);
    assert_private(&response);
    assert_eq!(status(&response, "Database"), "failed");
    assert!(
        response
            .text()
            .contains("Could not connect to the database")
    );
    app.command("health:check")
        .await
        .assert_failed()
        .assert_output_contains("Could not connect to the database")
        .assert_output_missing("private-dsn-marker");
    let logs = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(!logs.contains(SECRET));
    assert!(!logs.contains("private-dsn-marker"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_existing_nonempty_short_secret_is_accepted_without_rotation() {
    let (app, _) = application(Some("x"), false, "production", false, true);
    let response = app
        .get(PATH)
        .header("oh-dear-health-check-secret", "x")
        .await;
    response.assert_status(200);
    assert_eq!(status(&response, "Database"), "ok");
    assert_eq!(response.json()["checkResults"].as_array().unwrap().len(), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disk_space_is_checked_only_off_cloud_in_both_http_and_direct_command() {
    for cloud in [false, true] {
        let (app, _) = application(Some(SECRET), false, "production", false, cloud);
        let response = app
            .get(PATH)
            .header("oh-dear-health-check-secret", SECRET)
            .await;
        response.assert_ok();
        let names: Vec<_> = response.json()["checkResults"]
            .as_array()
            .unwrap()
            .iter()
            .map(|check| check["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(names.contains(&"UsedDiskSpace".into()), !cloud);
        if !cloud {
            assert_eq!(status(&response, "UsedDiskSpace"), "ok");
        }
        let command = app.command("health:check").await;
        command
            .assert_successful()
            .assert_output_contains("Database");
        if cloud {
            command.assert_output_missing("UsedDiskSpace");
        } else {
            command.assert_output_contains("UsedDiskSpace");
        }
    }
}
