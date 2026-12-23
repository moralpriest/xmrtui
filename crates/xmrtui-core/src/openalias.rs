//! OpenAlias (`oa1:xmr`) recipient resolution over DNS-over-HTTPS (Tor-aware).
//!
//! Converts `donate@getmonero.org` -> `donate.getmonero.org`, queries TXT
//! records via DoH JSON (through `crate::tor::proxy_builder_result`), checks
//! the DNSSEC `AD` flag, and extracts `recipient_address` + `recipient_name`.

use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenAliasRecord {
    pub address: String,
    pub recipient_name: Option<String>,
    pub dnssec_verified: bool,
}

/// Whether `input` looks like an OpenAlias identifier (`user@domain.tld` or
/// `sub.domain.tld`) rather than a raw Monero base58 address.
pub fn looks_like_openalias(input: &str) -> bool {
    let s = input.trim();
    if s.is_empty() || s.len() >= 90 || s.contains(char::is_whitespace) {
        return false;
    }
    if s.contains("://") {
        return false;
    }
    let domain = if let Some((_, rhs)) = s.split_once('@') {
        rhs
    } else {
        s
    };
    let Some((left, tld)) = domain.rsplit_once('.') else {
        return false;
    };
    !left.is_empty() && tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())
}

/// Normalize `user@domain.tld` to `user.domain.tld` per the OpenAlias spec.
pub fn normalize_domain(input: &str) -> String {
    input
        .trim()
        .trim_end_matches('.')
        .replace('@', ".")
        .to_ascii_lowercase()
}

/// Parse an `oa1:xmr ...` DNS TXT record value.
pub fn parse_oa1_xmr(txt: &str, dnssec_verified: bool) -> Option<OpenAliasRecord> {
    let cleaned = txt.trim().trim_matches('"').replace("\" \"", "");
    let rest = cleaned.strip_prefix("oa1:xmr")?.trim();
    let mut address = None;
    let mut recipient_name = None;
    for part in rest.split(';') {
        let part = part.trim();
        if let Some(val) = part.strip_prefix("recipient_address=") {
            let v = val.trim().trim_matches('"');
            if !v.is_empty() {
                address = Some(v.to_string());
            }
        } else if let Some(val) = part.strip_prefix("recipient_name=") {
            let v = val.trim().trim_matches('"');
            if !v.is_empty() {
                recipient_name = Some(v.to_string());
            }
        }
    }
    Some(OpenAliasRecord {
        address: address?,
        recipient_name,
        dnssec_verified,
    })
}

/// Resolve an OpenAlias (`donate@getmonero.org`) via DNS-over-HTTPS.
pub async fn resolve(input: &str) -> Result<OpenAliasRecord, String> {
    if !looks_like_openalias(input) {
        return Err("invalid OpenAlias".to_string());
    }
    let domain = normalize_domain(input);
    if domain.is_empty() {
        return Err("empty OpenAlias".to_string());
    }
    let builder = crate::tor::proxy_builder_result(
        crate::tor::client_builder()
            .user_agent(concat!("xmrtui/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(10)),
    )?;
    let client = builder
        .build()
        .map_err(|e| format!("openalias client: {e}"))?;
    let body = client
        .get("https://cloudflare-dns.com/dns-query")
        .query(&[("name", domain.as_str()), ("type", "TXT")])
        .header("Accept", "application/dns-json")
        .send()
        .await
        .map_err(|e| format!("openalias dns: {e}"))?
        .error_for_status()
        .map_err(|e| format!("openalias dns: {e}"))?
        .text()
        .await
        .map_err(|e| format!("openalias dns: {e}"))?;

    let v: serde_json::Value =
        serde_json::from_str(&body).map_err(|e| format!("openalias json: {e}"))?;
    let dnssec_verified = v["AD"].as_bool().unwrap_or(false);
    if !dnssec_verified {
        return Err(format!("DNSSEC verification failed for {domain}"));
    }
    let answers = v["Answer"]
        .as_array()
        .ok_or_else(|| format!("no TXT records for {domain}"))?;
    for ans in answers {
        if let Some(data) = ans["data"].as_str() {
            if let Some(rec) = parse_oa1_xmr(data, dnssec_verified) {
                return Ok(rec);
            }
        }
    }
    Err(format!("no oa1:xmr OpenAlias record found for {domain}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openalias_detection_and_normalization() {
        assert!(looks_like_openalias("donate@getmonero.org"));
        assert!(looks_like_openalias("donate.getmonero.org"));
        assert!(!looks_like_openalias(
            "869qCzHTLkJEX4Q9B1KK8sdFroX1FQt1hWgojzVjSsAwDFrESZox3DeCGDNwcQTtR74jwawfAkKYh3WzHLPXT8C93XCtos6"
        ));
        assert!(!looks_like_openalias("notanaddress"));
        assert_eq!(
            normalize_domain("Donate@GetMonero.org"),
            "donate.getmonero.org"
        );
    }

    #[test]
    fn parses_oa1_xmr_txt_record() {
        let txt = "\"oa1:xmr recipient_address=888tNkZrPN6JsEgekjMnABU4TBzc2Dt29EPAvkRxbANsAnjyPbb3iQ1YBRk1UXcdRsiKc9dhwMVgN5S9cQUiyoogDavup3H; recipient_name=Monero Development;\"";
        let rec = parse_oa1_xmr(txt, true).expect("parses");
        assert_eq!(
            rec.address,
            "888tNkZrPN6JsEgekjMnABU4TBzc2Dt29EPAvkRxbANsAnjyPbb3iQ1YBRk1UXcdRsiKc9dhwMVgN5S9cQUiyoogDavup3H"
        );
        assert_eq!(rec.recipient_name.as_deref(), Some("Monero Development"));
        assert!(rec.dnssec_verified);
    }
}
