use std::{
    io::Write,
    sync::{Arc, Mutex},
};

use laravel::{config::Env, testing::prelude::*};
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn flare_sends_info_and_higher_logs_alongside_local_output_without_error_reports() {
    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/logs"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    let logs = Logs::default();
    let writer = logs.clone();
    let app = app::testing::configure()
        .unwrap()
        .replace_env(Env::default())
        .with_env("APP_ENV", "production")
        .with_env("FLARE_KEY", "disposable-log-test-key")
        .with_env("FLARE_ENDPOINT", server.uri())
        .with_env("FLARE_SEND_LOGS", "info")
        .with_env("FLARE_TRACES_SAMPLE_RATE", "0")
        .with_env("LOG_LEVEL", "debug")
        .with_logging(move |logging, _| {
            logging.layer(
                tracing_subscriber::fmt::layer()
                    .without_time()
                    .with_ansi(false)
                    .with_writer(move || writer.clone()),
            );
        })
        .with_routing(|routing, _| {
            routing.routes(|router| {
                router.get("/feed/test/logs", async || {
                    tracing::debug!("fixture-debug-log");
                    tracing::info!("fixture-info-log");
                    tracing::warn!("fixture-warning-log");
                    tracing::error!("fixture-error-log");
                    "Logged"
                });
            });
        })
        .create();
    let logger = app.init_logging().unwrap();
    app.get("/feed/test/logs").await.assert_ok();
    drop(logger);
    assert!(flareapp::flush(std::time::Duration::from_secs(5)));
    let local = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    for marker in [
        "fixture-debug-log",
        "fixture-info-log",
        "fixture-warning-log",
        "fixture-error-log",
    ] {
        assert!(local.contains(marker), "missing {marker}: {local}");
    }
    let requests = server.received_requests().await.unwrap();
    assert!(!requests.is_empty());
    assert!(
        requests
            .iter()
            .all(|request| request.url.path() == "/v1/logs")
    );
    let sent = requests
        .iter()
        .map(|request| String::from_utf8_lossy(&request.body))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(sent.contains("fixture-info-log"));
    assert!(sent.contains("fixture-warning-log"));
    assert!(sent.contains("fixture-error-log"));
    assert!(!sent.contains("fixture-debug-log"));
}
