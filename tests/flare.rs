use laravel::testing::prelude::*;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn official_provider_reports_once_redacts_secrets_and_disables_itself_in_testing() {
    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/errors"))
        .respond_with(ResponseTemplate::new(201))
        .expect(3)
        .mount(&server)
        .await;
    for environment in [
        laravel::config::app::Environment::Testing,
        laravel::config::app::Environment::Production,
    ] {
        let testing = environment == laravel::config::app::Environment::Testing;
        let endpoint = server.uri();
        let app = app::testing::configure()
            .unwrap()
            .with_config(move |config, _| {
                config.app.env = environment;
                let flare = config.section_mut::<flareapp::laravel::Flare>();
                flare.key = Some("disposable-test-key".into());
                flare.endpoint = Some(endpoint.clone());
                flare.environment = Some("fixture".into());
                flare.traces_sample_rate = Some(0.0);
            })
            .with_routing(|routing, _| {
                // Feed paths bypass the unrelated advertisement/testimonial database lookups.
                routing.routes(|router| {
                    router.get("/feed/test/flare-error", async || -> laravel::Result<()> {
                        Err(std::io::Error::other("Disposable framework failure").into())
                    });
                    router.get("/feed/test/flare-panic", async || -> &'static str {
                        panic!("Disposable caught framework panic");
                    });
                    router.get("/feed/test/flare-client-error", async || {
                        laravel::abort(403)
                    });
                    router.get("/feed/test/flare-handled", async || {
                        laravel::report(std::io::Error::other("Disposable handled failure"));
                        "Handled"
                    });
                });
            })
            .create();
        for path in ["/feed/test/flare-error", "/feed/test/flare-panic"] {
            app.get(format!("{path}?token=private-query-marker"))
                .header("authorization", "Bearer private-header-marker")
                .header("cookie", "private-cookie-marker")
                .await
                .assert_status(500);
        }
        app.get("/feed/test/flare-client-error")
            .await
            .assert_status(403);
        app.get("/feed/test/flare-handled").await.assert_ok();
        if testing {
            assert!(server.received_requests().await.unwrap().is_empty());
        } else {
            assert!(flareapp::flush(std::time::Duration::from_secs(5)));
        }
    }
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 3);
    let reports: Vec<serde_json::Value> = requests
        .iter()
        .map(|request| {
            assert_eq!(request.url.path(), "/v1/errors");
            let body = String::from_utf8_lossy(&request.body);
            for private in [
                "private-query-marker",
                "private-header-marker",
                "private-cookie-marker",
            ] {
                assert!(!body.contains(private));
            }
            serde_json::from_slice(&request.body).unwrap()
        })
        .collect();
    for message in [
        "Disposable framework failure",
        "Disposable caught framework panic",
    ] {
        let report = reports
            .iter()
            .find(|report| report["message"].as_str().unwrap().contains(message))
            .unwrap();
        assert_eq!(report["handled"], false);
        assert!(!report["stacktrace"].as_array().unwrap().is_empty());
    }
    let handled = reports
        .iter()
        .find(|report| {
            report["message"]
                .as_str()
                .unwrap()
                .contains("Disposable handled failure")
        })
        .unwrap();
    assert_eq!(handled["handled"], true);
}
