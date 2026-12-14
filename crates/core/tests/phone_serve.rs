use gentle_core::phone_serve::verified_https_url;

const TARGET: &str = "http://127.0.0.1:8765/test-prefix";

#[test]
fn diagnoses_current_route_without_guessing() {
    use gentle_core::phone_serve::{ServeError, diagnose_current_https_url as diagnose};
    let node = r#"{"BackendState":"Running","Self":{"DNSName":"studio.example.ts.net."}}"#;
    assert_eq!(
        diagnose(&status().to_string(), TARGET, node),
        Ok("https://studio.example.ts.net/".into())
    );
    assert_eq!(diagnose("{}", TARGET, node), Err(ServeError::NoRoute));
    let mut old = status();
    old["Web"]["old.example.ts.net:443"] = old["Web"]["studio.example.ts.net:443"].take();
    old["Web"]
        .as_object_mut()
        .unwrap()
        .remove("studio.example.ts.net:443");
    assert_eq!(
        diagnose(&old.to_string(), TARGET, node),
        Err(ServeError::NoRoute)
    );
    old["Foreground"] = serde_json::json!({"active": {}});
    assert_eq!(
        diagnose(&old.to_string(), TARGET, node),
        Err(ServeError::Unsafe)
    );
    assert_eq!(
        diagnose(
            &status().to_string(),
            TARGET,
            r#"{"BackendState":"Stopped"}"#
        ),
        Err(ServeError::Unavailable)
    );
    assert_eq!(diagnose("not json", TARGET, node), Err(ServeError::Unsafe));
    let mut funnel = status();
    funnel["AllowFunnel"] = serde_json::json!({"studio.example.ts.net:443": true});
    assert_eq!(
        diagnose(&funnel.to_string(), TARGET, node),
        Err(ServeError::Unsafe)
    );
    assert_eq!(
        diagnose(&status().to_string(), "wrong", node),
        Err(ServeError::Unsafe)
    );
    assert_eq!(diagnose("{}", TARGET, "{}"), Err(ServeError::Unsafe));
}

#[test]
fn malformed_unrelated_routes_are_not_reported_as_missing() {
    use gentle_core::phone_serve::{ServeError, diagnose_current_https_url as diagnose};
    let node = r#"{"BackendState":"Running","Self":{"DNSName":"studio.example.ts.net."}}"#;
    for config in [
        r#"{"TCP":{"443":"invalid"}}"#,
        r#"{"Web":{"old.example.ts.net:443":{"Handlers":"invalid"}}}"#,
    ] {
        assert_eq!(
            diagnose(config, TARGET, node),
            Err(ServeError::Unsafe),
            "{config}"
        );
    }
    assert_eq!(diagnose("{}", TARGET, node), Err(ServeError::NoRoute));
    assert_eq!(
        diagnose(r#"{"TCP":{},"Web":{}}"#, TARGET, node),
        Err(ServeError::NoRoute)
    );
}

fn status() -> serde_json::Value {
    serde_json::json!({
        "TCP": {"443": {"HTTPS": true}},
        "Web": {"studio.example.ts.net:443": {"Handlers": {"/": {"Proxy": TARGET}}}}
    })
}

#[test]
fn returns_only_the_public_facing_private_https_url() {
    assert_eq!(
        verified_https_url(&status().to_string(), TARGET).as_deref(),
        Some("https://studio.example.ts.net/")
    );
}

#[test]
fn does_not_verify_funnel_or_foreground_overlays() {
    let mut funnel = status();
    funnel["AllowFunnel"] = serde_json::json!({"studio.example.ts.net:443": true});
    let mut foreground = status();
    foreground["Foreground"] = serde_json::json!({"session": funnel.clone()});
    for config in [funnel, foreground] {
        assert_eq!(verified_https_url(&config.to_string(), TARGET), None);
    }
}

#[test]
fn does_not_verify_a_stale_ambiguous_or_invalid_config() {
    let mut duplicate = status();
    duplicate["Web"]["other.example.ts.net:443"] =
        duplicate["Web"]["studio.example.ts.net:443"].clone();
    assert_eq!(verified_https_url(&duplicate.to_string(), TARGET), None);
    assert_eq!(
        verified_https_url(&status().to_string(), "http://127.0.0.1:8765/new-prefix"),
        None
    );
    assert_eq!(verified_https_url("not json", TARGET), None);
}

#[test]
fn selects_current_name_after_device_rename() {
    let mut config = status();
    config["Web"]["old.example.ts.net:443"] = config["Web"]["studio.example.ts.net:443"].clone();
    let current = r#"{"BackendState":"Running","Self":{"DNSName":"studio.example.ts.net."}}"#;
    assert_eq!(
        gentle_core::phone_serve::verified_current_https_url(&config.to_string(), TARGET, current)
            .as_deref(),
        Some("https://studio.example.ts.net/")
    );
}

#[test]
fn current_name_requires_connected_valid_and_unambiguous_private_route() {
    use gentle_core::phone_serve::verified_current_https_url as verify;
    let current = r#"{"BackendState":"Running","Self":{"DNSName":"studio.example.ts.net."}}"#;
    for node in [
        "{}",
        "bad",
        r#"{"BackendState":"Stopped","Self":{"DNSName":"studio.example.ts.net."}}"#,
        r#"{"BackendState":"Running","Self":{"DNSName":"evil.example.com."}}"#,
        r#"{"BackendState":"Running","Self":{"DNSName":"studio.example.ts.net"}}"#,
    ] {
        assert_eq!(verify(&status().to_string(), TARGET, node), None);
    }
    let mut duplicate = status();
    duplicate["Web"]["studio.example.ts.net:8443"] =
        duplicate["Web"]["studio.example.ts.net:443"].clone();
    assert_eq!(verify(&duplicate.to_string(), TARGET, current), None);
    let mut funnel = status();
    funnel["AllowFunnel"] = serde_json::json!({"studio.example.ts.net:443": true});
    assert_eq!(verify(&funnel.to_string(), TARGET, current), None);
    assert_eq!(verify(&status().to_string(), "other", current), None);
}

#[test]
fn current_route_rejects_invalid_ports_and_extra_handlers() {
    use gentle_core::phone_serve::verified_current_https_url as verify;
    let node = r#"{"BackendState":"Running","Self":{"DNSName":"studio.example.ts.net."}}"#;
    for port in ["0", "0443", "65536", "invalid"] {
        let mut config = status();
        let route = config["Web"]["studio.example.ts.net:443"].take();
        config["Web"] = serde_json::json!({ format!("studio.example.ts.net:{port}"): route });
        assert_eq!(verify(&config.to_string(), TARGET, node), None, "{port}");
    }
    let mut config = status();
    config["Web"]["studio.example.ts.net:443"]["Handlers"]["/other"] =
        serde_json::json!({"Proxy": TARGET});
    assert_eq!(verify(&config.to_string(), TARGET, node), None);
}

fn named_service() -> serde_json::Value {
    serde_json::json!({
        "svc:files": {
            "TCP": {"443": {"HTTPS": true}},
            "Web": {"files.example.ts.net:443": {"Handlers": {"/": {"Proxy": TARGET}}}}
        }
    })
}

#[test]
fn keeps_the_node_url_when_a_named_service_also_exists() {
    let mut config = status();
    config["Services"] = named_service();
    assert_eq!(
        verified_https_url(&config.to_string(), TARGET).as_deref(),
        Some("https://studio.example.ts.net/")
    );
}

#[test]
fn does_not_use_a_named_service_in_place_of_a_node_route() {
    let config = serde_json::json!({"Services": named_service()});
    assert_eq!(verified_https_url(&config.to_string(), TARGET), None);
}

#[test]
fn does_not_verify_an_invalid_services_container() {
    let mut config = status();
    config["Services"] = serde_json::json!([]);
    assert_eq!(verified_https_url(&config.to_string(), TARGET), None);
}
