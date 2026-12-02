//! The REST client must keep honouring `HTTP_PROXY` when no proxy is saved in
//! the preferences.
//!
//! reqwest reads these variables itself, so trimming its default features (for
//! example `system-proxy`) could silently stop that working. This lives in its
//! own test binary so changing the process environment cannot affect the other
//! client tests that run in parallel.
use alpaca_trader_rs::{
    client::AlpacaClient,
    config::{AlpacaConfig, AlpacaEnv},
    prefs::ProxySection,
};
use serde_json::json;
use wiremock::{
    matchers::{method, path},
    Mock, MockServer, ResponseTemplate,
};

#[test]
fn rest_requests_use_the_http_proxy_environment_variable_when_none_is_saved() {
    let rt = tokio::runtime::Runtime::new().unwrap();

    // The proxy answers the account call; the target host does not exist, so the
    // request can only succeed if it was sent through the proxy.
    let proxy = rt.block_on(async {
        let proxy = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v2/account"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "status": "ACTIVE",
                "equity": "100000",
                "buying_power": "200000",
                "cash": "100000",
                "long_market_value": "0",
                "currency": "USD"
            })))
            .mount(&proxy)
            .await;
        proxy
    });

    // Clear every variant first and set HTTP_PROXY last. Windows environment
    // variable names are case-insensitive, so clearing `http_proxy` after setting
    // `HTTP_PROXY` would remove the one we just set.
    let env = [
        ("http_proxy", None),
        ("HTTPS_PROXY", None),
        ("https_proxy", None),
        ("ALL_PROXY", None),
        ("all_proxy", None),
        ("NO_PROXY", None),
        ("no_proxy", None),
        ("HTTP_PROXY", Some(proxy.uri())),
    ];
    temp_env::with_vars(env, || {
        rt.block_on(async {
            let config = AlpacaConfig {
                base_url: "http://alpaca.invalid/v2".into(),
                key: "k".into(),
                secret: "s".into(),
                env: AlpacaEnv::Paper,
                dry_run: false,
                data_feed: Default::default(),
            };
            let client = AlpacaClient::with_proxy(config, &ProxySection::default()).unwrap();
            assert_eq!(client.get_account().await.unwrap().status, "ACTIVE");
        });
    });

    let seen = rt.block_on(proxy.received_requests()).unwrap();
    assert_eq!(seen.len(), 1, "the request should have gone via HTTP_PROXY");
}
