//! Recognize the private, background root proxy created by the manual setup.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServeError {
    NoRoute,
    Unavailable,
    Unsafe,
}

pub fn diagnose_current_https_url(
    status: &str,
    target: &str,
    node_status: &str,
) -> Result<String, ServeError> {
    let node: Value = serde_json::from_str(node_status).map_err(|_| ServeError::Unsafe)?;
    match node.get("BackendState").and_then(Value::as_str) {
        Some("Stopped" | "NeedsLogin" | "NeedsMachineAuth") => return Err(ServeError::Unavailable),
        Some("Running") => {}
        _ => return Err(ServeError::Unsafe),
    }
    let host = node
        .pointer("/Self/DNSName")
        .and_then(Value::as_str)
        .and_then(|name| name.strip_suffix('.'))
        .filter(|host| valid_host(host))
        .ok_or(ServeError::Unsafe)?;
    if let Some(url) = verified_url(status, target, Some(host)) {
        return Ok(url);
    }
    let config: Value = serde_json::from_str(status).map_err(|_| ServeError::Unsafe)?;
    let config = config.as_object().ok_or(ServeError::Unsafe)?;
    if config.keys().any(|key| {
        !matches!(
            key.as_str(),
            "TCP" | "Web" | "AllowFunnel" | "Foreground" | "Services"
        )
    }) || ["TCP", "Services"]
        .into_iter()
        .any(|key| config.get(key).is_some_and(|v| !v.is_object()))
        || config
            .get("Foreground")
            .is_some_and(|v| v.as_object().is_none_or(|v| !v.is_empty()))
        || config.get("AllowFunnel").is_some_and(|v| {
            v.as_object()
                .is_none_or(|v| v.values().any(|v| !v.is_boolean()))
        })
    {
        return Err(ServeError::Unsafe);
    }
    if let Some(tcp) = config.get("TCP") {
        let tcp = tcp.as_object().ok_or(ServeError::Unsafe)?;
        if tcp.values().any(|entry| !entry.is_object()) {
            return Err(ServeError::Unsafe);
        }
    }
    if let Some(web) = config.get("Web") {
        let web = web.as_object().ok_or(ServeError::Unsafe)?;
        for (name, server) in web {
            let (route_host, port) = name.rsplit_once(':').ok_or(ServeError::Unsafe)?;
            let number = port.parse::<u16>().map_err(|_| ServeError::Unsafe)?;
            if !valid_host(route_host)
                || number == 0
                || number.to_string() != port
                || !server.is_object()
                || server.get("Handlers").is_some_and(|handlers| {
                    handlers.as_object().is_none_or(|handlers| {
                        handlers.values().any(|handler| !handler.is_object())
                    })
                })
                || route_host.eq_ignore_ascii_case(host)
            {
                return Err(ServeError::Unsafe);
            }
        }
    }
    Err(ServeError::NoRoute)
}

/// Return the browser URL, never the upstream target. `target` must come from
/// the current phone listener, and status from a successful local CLI probe.
/// A result describes configuration, not reachability from a phone.
pub fn verified_https_url(status: &str, target: &str) -> Option<String> {
    verified_url(status, target, None)
}

/// Verify the route against the connected node's current DNS name.
pub fn verified_current_https_url(status: &str, target: &str, node_status: &str) -> Option<String> {
    let node: Value = serde_json::from_str(node_status).ok()?;
    if node.get("BackendState")?.as_str()? != "Running" {
        return None;
    }
    let host = node.pointer("/Self/DNSName")?.as_str()?.strip_suffix('.')?;
    if !valid_host(host) {
        return None;
    }
    verified_url(status, target, Some(host))
}

fn verified_url(status: &str, target: &str, current_host: Option<&str>) -> Option<String> {
    let status: Value = serde_json::from_str(status).ok()?;
    let config = status.as_object()?;
    if config.keys().any(|key| {
        !matches!(
            key.as_str(),
            "TCP" | "Web" | "AllowFunnel" | "Foreground" | "Services"
        )
    }) {
        return None;
    }
    // Named services have their own TCP/Web tables. This probe selects only
    // the node's top-level route; valid service entries are not candidates.
    if let Some(services) = config.get("Services") {
        services.as_object()?;
    }
    // The daemon can merge foreground configurations into its effective config.
    if let Some(foreground) = config.get("Foreground")
        && !foreground.as_object()?.is_empty()
    {
        return None;
    }
    let web = config.get("Web")?.as_object()?;
    let mut matching = web.iter().filter(|(name, server)| {
        if let Some(host) = current_host {
            name.rsplit_once(':')
                .is_some_and(|(name, _)| name.eq_ignore_ascii_case(host))
        } else {
            server.pointer("/Handlers/~1/Proxy").and_then(Value::as_str) == Some(target)
        }
    });
    let (host_port, server) = matching.next()?;
    if matching.next().is_some() || server.get("Handlers")?.as_object()?.len() != 1 {
        return None;
    }
    let handler = server.pointer("/Handlers/~1")?.as_object()?;
    if handler.len() != 1 || handler.get("Proxy")?.as_str()? != target {
        return None;
    }
    let (host, port) = host_port.rsplit_once(':')?;
    let number = port.parse::<u16>().ok()?;
    if number == 0
        || port != number.to_string()
        || !valid_host(host)
        || current_host.is_some_and(|current| host != current)
    {
        return None;
    }
    let tcp = config.get("TCP")?.get(port)?.as_object()?;
    if tcp.len() != 1 || tcp.get("HTTPS")?.as_bool() != Some(true) {
        return None;
    }
    // Empty maps are omitted by the documented Go ServeConfig JSON encoding.
    if let Some(funnel) = config.get("AllowFunnel") {
        let funnel = funnel.as_object()?;
        if funnel.values().any(|value| !value.is_boolean())
            || funnel.iter().any(|(name, value)| {
                name.eq_ignore_ascii_case(host_port) && value.as_bool() == Some(true)
            })
        {
            return None;
        }
    }
    Some(if number == 443 {
        format!("https://{host}/")
    } else {
        format!("https://{host_port}/")
    })
}

fn valid_host(host: &str) -> bool {
    let Some(name) = host.strip_suffix(".ts.net") else {
        return false;
    };
    name.contains('.')
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        })
}
