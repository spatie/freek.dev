use laravel::testing::prelude::*;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn framework_failures_and_panics_report_once_without_request_data() {
    let server = MockServer::start().await;
    Mock::given(matchers::method("POST"))
        .and(matchers::path("/v1/errors"))
        .respond_with(ResponseTemplate::new(201))
        .expect(2)
        .mount(&server)
        .await;
    let _flare = flareapp::init(
        flareapp::config!()
            .api_key("disposable-test-key")
            .endpoint(server.uri())
            .environment("testing")
            .traces_sample_rate(0.0),
    );
    let app = freek_dev::application()
        .unwrap()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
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
    assert!(flareapp::flush(std::time::Duration::from_secs(5)));
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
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
        assert_eq!(report["events"], serde_json::json!([]));
    }
}
