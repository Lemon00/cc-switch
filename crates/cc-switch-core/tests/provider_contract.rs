use cc_switch_core::app::AppType;
use cc_switch_core::provider::Provider;
use serde_json::{json, Value};

#[test]
fn capabilities_match_the_frontend_fixture() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/app-capabilities.json"
    ))
    .unwrap();
    assert_eq!(fixture.as_object().unwrap().len(), AppType::SUPPORTED.len());
    for app in AppType::SUPPORTED {
        let expected = &fixture[app.as_str()];
        assert!(!expected.is_null(), "missing {}", app.as_str());
        for (key, actual) in [
            ("proxy", app.supports_local_proxy()),
            ("mode", app.has_route_mode()),
            ("stack", app.supports_stack()),
            ("additive", app.is_additive_mode()),
            ("mcp", app.supports_mcp()),
            ("skills", app.supports_skills()),
            ("nativeCatalog", app.has_native_provider_catalog()),
        ] {
            assert_eq!(expected[key], json!(actual), "{} {key}", app.as_str());
        }
    }
}

#[test]
fn routing_and_failover_match_the_frontend_fixture() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../../tests/fixtures/provider-routing.json"
    ))
    .unwrap();
    for entry in cases {
        let app: AppType = entry["app"].as_str().unwrap().parse().unwrap();
        let provider: Provider = serde_json::from_value(entry["provider"].clone()).unwrap();
        assert_eq!(
            json!(cc_switch_core::provider_routing::provider_needs_routing(
                &app, &provider
            )),
            entry["needsRouting"],
            "{}",
            entry["name"]
        );
        assert_eq!(
            json!(
                cc_switch_core::proxy::provider_router::provider_supports_failover(&app, &provider)
            ),
            entry["failover"],
            "{}",
            entry["name"]
        );
    }
}
