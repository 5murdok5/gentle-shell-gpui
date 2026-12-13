//! What a provider's base URL says about where its requests land. A family
//! can sell the same models from unrelated endpoints and name them so that
//! only the host tells them apart: Z.AI's `open.bigmodel.cn` is China and
//! `api.z.ai` is international, which is how a coding-plan key ends up
//! stored under the China provider and every session fails with a Chinese
//! balance error.

/// The host a base URL sends its requests to:
/// `https://open.bigmodel.cn/api/coding/paas/v4` is `open.bigmodel.cn`.
/// `None` when there is no host.
pub fn host(base_url: &str) -> Option<&str> {
    let rest = base_url
        .split_once("://")
        .map_or(base_url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = if authority.starts_with('[') {
        authority
            .split_once(']')
            .map_or(authority, |(host, _)| host)
    } else {
        authority
            .split_once(':')
            .map_or(authority, |(host, _)| host)
    };
    (!host.is_empty()).then_some(host)
}

/// The region a host is in, where a family's name alone doesn't say it: a
/// `.cn` host is China, a `z.ai` host is international, and any other host
/// gets none. A locale key (`providers.region.*`).
pub fn region(host: &str) -> Option<&'static str> {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.ends_with(".cn") {
        Some("providers.region.china")
    } else if host == "z.ai" || host.ends_with(".z.ai") {
        Some("providers.region.international")
    } else {
        None
    }
}

/// Whether an upstream error is Z.AI's balance/resource-pack error (code
/// 1113): the endpoint answered, so the key simply carries no plan or
/// balance there — usually because the wrong endpoint was picked at sign-in.
pub fn is_balance_error(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    error.contains("1113")
        && (error.contains("余额不足")
            || lower.contains("insufficient balance")
            || lower.contains("resource package"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_is_the_url_s_authority() {
        assert_eq!(
            host("https://open.bigmodel.cn/api/coding/paas/v4"),
            Some("open.bigmodel.cn")
        );
        assert_eq!(
            host("https://api.z.ai/api/coding/paas/v4"),
            Some("api.z.ai")
        );
        assert_eq!(host("https://api.anthropic.com"), Some("api.anthropic.com"));
    }

    #[test]
    fn a_port_or_user_info_is_not_part_of_the_host() {
        assert_eq!(host("https://example.com:8443/v1"), Some("example.com"));
        assert_eq!(
            host("https://user:secret@example.com/v1"),
            Some("example.com")
        );
    }

    #[test]
    fn a_url_without_a_host_has_none() {
        assert_eq!(host(""), None);
        assert_eq!(host("https://"), None);
    }

    #[test]
    fn a_cn_host_is_china() {
        assert_eq!(region("open.bigmodel.cn"), Some("providers.region.china"));
    }

    #[test]
    fn a_z_ai_host_is_international() {
        assert_eq!(region("api.z.ai"), Some("providers.region.international"));
        assert_eq!(region("API.Z.AI"), Some("providers.region.international"));
    }

    #[test]
    fn other_hosts_get_no_region() {
        assert_eq!(region("api.anthropic.com"), None);
        assert_eq!(region("api.minimaxi.com"), None);
        assert_eq!(region(""), None);
    }

    #[test]
    fn matching_ignores_case_and_a_final_dot() {
        assert_eq!(region("Open.BigModel.CN."), Some("providers.region.china"));
    }

    #[test]
    fn the_real_chinese_balance_error_is_recognized() {
        let error = r#"429: {"code":"1113","message":"余额不足或可用资源包,请充值。"}"#;
        assert!(is_balance_error(error));
    }

    #[test]
    fn the_real_english_balance_error_is_recognized() {
        let error = r#"{"error":{"code":"1113","message":"Insufficient balance or no resource package. Please recharge."}}"#;
        assert!(is_balance_error(error));
    }

    #[test]
    fn an_unrelated_error_is_not_a_balance_error() {
        assert!(!is_balance_error("rate limit exceeded, retry later"));
    }

    #[test]
    fn the_code_alone_is_not_enough() {
        assert!(!is_balance_error(
            r#"{"code":"1113","message":"something else"}"#
        ));
    }

    #[test]
    fn the_phrase_alone_is_not_enough() {
        assert!(!is_balance_error("insufficient balance in your wallet"));
    }
}
