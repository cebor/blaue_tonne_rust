use std::path::PathBuf;
use std::time::Duration;

use blaue_tonne_rust::config::{
    ConfigError, DEFAULT_CACHE_TTL, cache_dir_from, healthcheck_url, load_plans, parse_cache_ttl,
    parse_forwarded_allow_ips,
};

mod common;

// --- Helpers ---
/// Write `content` to a uniquely-named temp file and return its path.
fn write_temp(name: &str, content: &str) -> PathBuf {
    let path = common::unique_temp_path(name);
    std::fs::write(&path, content).expect("write temp file");
    path
}

// --- load_plans ---
#[test]
fn test_load_plans_success() {
    let yaml = r#"
landkreis:
  - "https://example.test/a.pdf"
stadt:
  - "https://example.test/b.pdf"
"#;
    let path = write_temp("plans_ok", yaml);
    let plans = load_plans(&path).expect("should parse");
    std::fs::remove_file(&path).ok();

    assert_eq!(plans.landkreis, ["https://example.test/a.pdf"]);
    assert_eq!(plans.stadt, ["https://example.test/b.pdf"]);
}

#[test]
fn test_load_plans_missing_file_errors() {
    let path = PathBuf::from("/nonexistent/path/does_not_exist_plans.yaml");
    assert!(matches!(load_plans(&path), Err(ConfigError::Read(_))));
}

#[test]
fn test_load_plans_invalid_yaml_errors() {
    let path = write_temp("plans_bad", "this: is: not: valid: yaml: [[[");
    let result = load_plans(&path);
    std::fs::remove_file(&path).ok();
    assert!(matches!(result, Err(ConfigError::Yaml(_))), "{result:?}");
}

#[test]
fn test_load_plans_rejects_the_former_single_list() {
    let path = write_temp(
        "plans_former",
        "plans:\n  - \"https://example.test/a.pdf\"\n",
    );
    let result = load_plans(&path);
    std::fs::remove_file(&path).ok();
    assert!(matches!(result, Err(ConfigError::Yaml(_))), "{result:?}");
}

#[test]
fn test_load_plans_requires_both_areas() {
    let path = write_temp(
        "plans_one_area",
        "landkreis:\n  - \"https://example.test/a.pdf\"\n",
    );
    let result = load_plans(&path);
    std::fs::remove_file(&path).ok();
    assert!(matches!(result, Err(ConfigError::Yaml(_))), "{result:?}");
}

#[test]
fn test_load_plans_rejects_a_top_level_key_the_service_does_not_read() {
    // Refused rather than ignored, so a setting cannot sit in the file looking
    // like it has an effect.
    let yaml = "landkreis: []\nstadt: []\nlog_level: debug\n";
    let path = write_temp("plans_extra_key", yaml);
    let result = load_plans(&path);
    std::fs::remove_file(&path).ok();
    let error = result.expect_err("an unknown top-level key must fail at load time");
    assert!(
        error.to_string().contains("log_level"),
        "the message must name the unknown key, got: {error}"
    );
}

#[test]
fn test_load_plans_rejects_a_plan_written_as_a_mapping() {
    // A plan is a URL string; a mapping in its place is refused rather than
    // half-read, so a config written to the wrong shape fails at startup.
    let yaml = "landkreis:\n  - url: \"https://example.test/schedule.pdf\"\nstadt: []\n";
    let path = write_temp("plans_mapping", yaml);
    let result = load_plans(&path);
    std::fs::remove_file(&path).ok();
    result.expect_err("a mapping in place of a URL must fail at load time");
}

// --- Plan URL validation ---
#[test]
fn test_load_plans_rejects_non_pdf_url() {
    let yaml = r#"
landkreis: []
stadt:
  - "https://example.test/schedule.html"
"#;
    let path = write_temp("plans_not_pdf", yaml);
    let result = load_plans(&path);
    std::fs::remove_file(&path).ok();
    assert!(
        matches!(result, Err(ConfigError::NotAPdf { .. })),
        "a non-.pdf plan URL must fail at load time: {result:?}"
    );
}

#[test]
fn test_load_plans_rejects_non_http_scheme() {
    let yaml = r#"
landkreis:
  - "file:///etc/schedule.pdf"
stadt: []
"#;
    let path = write_temp("plans_bad_scheme", yaml);
    let result = load_plans(&path);
    std::fs::remove_file(&path).ok();
    assert!(
        matches!(result, Err(ConfigError::UnsupportedScheme { .. })),
        "{result:?}"
    );
}

#[test]
fn test_load_plans_rejects_unparseable_url() {
    let yaml = r#"
landkreis:
  - "not a url at all.pdf"
stadt: []
"#;
    let path = write_temp("plans_unparseable", yaml);
    let result = load_plans(&path);
    std::fs::remove_file(&path).ok();
    assert!(
        matches!(result, Err(ConfigError::UnparseableUrl { .. })),
        "{result:?}"
    );
}

#[test]
fn test_load_plans_accepts_pdf_url_with_query() {
    // The check is on the path, so a cache-busting query is not a config error.
    let yaml = r#"
landkreis:
  - "https://example.test/Abfuhrplan_2027.PDF?v=2#page=3"
stadt: []
"#;
    let path = write_temp("plans_query", yaml);
    let plans = load_plans(&path).expect("a query string must not disqualify the URL");
    std::fs::remove_file(&path).ok();
    assert_eq!(plans.landkreis.len(), 1);
}

// --- parse_forwarded_allow_ips ---
#[test]
fn test_parse_allow_ips_empty() {
    assert!(parse_forwarded_allow_ips("").is_empty());
    assert!(parse_forwarded_allow_ips("   ").is_empty());
    assert!(parse_forwarded_allow_ips(",,").is_empty());
}

#[test]
fn test_parse_allow_ips_single_ip() {
    let nets = parse_forwarded_allow_ips("127.0.0.1");
    assert_eq!(nets.len(), 1);
    assert!(nets[0].contains(&"127.0.0.1".parse::<std::net::IpAddr>().unwrap()));
}

#[test]
fn test_parse_allow_ips_cidr() {
    let nets = parse_forwarded_allow_ips("10.0.0.0/8");
    assert_eq!(nets.len(), 1);
    assert!(nets[0].contains(&"10.1.2.3".parse::<std::net::IpAddr>().unwrap()));
    assert!(!nets[0].contains(&"11.0.0.1".parse::<std::net::IpAddr>().unwrap()));
}

#[test]
fn test_parse_allow_ips_mixed_with_whitespace() {
    let nets = parse_forwarded_allow_ips(" 127.0.0.1 , 10.0.0.0/8 ,, 192.168.1.5 ");
    assert_eq!(nets.len(), 3);
}

#[test]
fn test_parse_allow_ips_skips_invalid_entries() {
    // Invalid entries are logged and skipped; valid ones remain.
    let nets = parse_forwarded_allow_ips("127.0.0.1, not-an-ip, 10.0.0.0/8");
    assert_eq!(nets.len(), 2);
}

#[test]
fn test_parse_allow_ips_star_trusts_every_peer() {
    for raw in ["*", " * ", "127.0.0.1, *", "*, not-an-ip"] {
        let nets = parse_forwarded_allow_ips(raw);
        // The two default routes, not the entries written alongside the `*`.
        assert_eq!(
            nets.len(),
            2,
            "{raw:?} should expand to both default routes"
        );
        for probe in ["1.2.3.4", "127.0.0.1", "::1", "2001:db8::1"] {
            let ip = probe.parse::<std::net::IpAddr>().unwrap();
            assert!(
                nets.iter().any(|net| net.contains(&ip)),
                "{raw:?} must trust {probe}"
            );
        }
    }
}

#[test]
fn test_parse_allow_ips_ipv6() {
    let nets = parse_forwarded_allow_ips("::1");
    assert_eq!(nets.len(), 1);
    assert!(nets[0].contains(&"::1".parse::<std::net::IpAddr>().unwrap()));
}

// --- The healthcheck URL ---

#[test]
fn test_healthcheck_url_turns_an_unspecified_bind_into_loopback() {
    assert_eq!(
        healthcheck_url("0.0.0.0:8080"),
        "http://127.0.0.1:8080/health"
    );
    // Display brackets the IPv6 host, which a `replace` on the string would not.
    assert_eq!(healthcheck_url("[::]:8080"), "http://[::1]:8080/health");
}

#[test]
fn test_healthcheck_url_keeps_an_address_that_can_be_connected_to() {
    assert_eq!(
        healthcheck_url("127.0.0.1:9090"),
        "http://127.0.0.1:9090/health"
    );
    assert_eq!(healthcheck_url("[::1]:9090"), "http://[::1]:9090/health");
}

#[test]
fn test_healthcheck_url_passes_a_hostname_through() {
    assert_eq!(
        healthcheck_url("localhost:8080"),
        "http://localhost:8080/health"
    );
}

// --- parse_cache_ttl ---
#[test]
fn test_parse_cache_ttl_accepts_every_suffix() {
    assert_eq!(parse_cache_ttl("45s"), Duration::from_secs(45));
    assert_eq!(parse_cache_ttl("90m"), Duration::from_secs(90 * 60));
    assert_eq!(parse_cache_ttl("12h"), Duration::from_secs(12 * 3600));
    assert_eq!(parse_cache_ttl("30d"), Duration::from_secs(30 * 86_400));
    assert_eq!(parse_cache_ttl(" 7d "), Duration::from_secs(7 * 86_400));
}

#[test]
fn test_parse_cache_ttl_treats_a_bare_number_as_seconds() {
    assert_eq!(parse_cache_ttl("3600"), Duration::from_secs(3600));
}

#[test]
fn test_parse_cache_ttl_zero_is_legal() {
    // Zero means "never fresh", which still writes the cache.
    assert_eq!(parse_cache_ttl("0"), Duration::ZERO);
    assert_eq!(parse_cache_ttl("0d"), Duration::ZERO);
}

#[test]
fn test_parse_cache_ttl_falls_back_on_nonsense() {
    // A typo in a cache knob must not keep the service from starting.
    for raw in [
        "",
        "   ",
        "soon",
        "1w",
        "-5",
        "5.5h",
        "99999999999999999999d",
    ] {
        assert_eq!(
            parse_cache_ttl(raw),
            DEFAULT_CACHE_TTL,
            "{raw:?} should have fallen back"
        );
    }
}

// --- cache_dir_from ---
#[test]
fn test_cache_dir_prefers_an_explicit_path() {
    assert_eq!(
        cache_dir_from(Some("/var/cache/x"), Some("/xdg"), Some("/home/u")),
        Some(PathBuf::from("/var/cache/x"))
    );
}

#[test]
fn test_an_empty_cache_dir_switches_the_cache_off() {
    // *Unset* means the default location, *set but empty* means off.
    assert_eq!(
        cache_dir_from(Some(""), Some("/xdg"), Some("/home/u")),
        None
    );
    assert_eq!(cache_dir_from(Some("  "), None, None), None);
    assert!(cache_dir_from(None, Some("/xdg"), Some("/home/u")).is_some());
}

#[test]
fn test_cache_dir_falls_back_xdg_then_home_then_temp() {
    assert_eq!(
        cache_dir_from(None, Some("/xdg"), Some("/home/u")),
        Some(PathBuf::from("/xdg/blaue_tonne_rust"))
    );
    assert_eq!(
        cache_dir_from(None, None, Some("/home/u")),
        Some(PathBuf::from("/home/u/.cache/blaue_tonne_rust"))
    );
    assert_eq!(
        cache_dir_from(None, Some(""), Some("")),
        Some(std::env::temp_dir().join("blaue_tonne_rust"))
    );
}
