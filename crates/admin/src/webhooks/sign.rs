//! What makes a delivery Shopify's: the HMAC of its body, its headers, and its ids.
//!
//! The headers are those of the 2026-10 webhook reference
//! (<https://shopify.dev/docs/api/webhooks/2026-10#headers>), in the order of its example request.
//! `User-Agent: Shopify-Captain-Hook` is what Shopify's delivery service sends; Shopify's docs do
//! not name it (Cloudflare Radar's directory of verified bots does).

use chrono::{DateTime, Utc};

use crate::auth::signing::webhook_hmac;
pub use crate::runtime::IdGen;

/// The `User-Agent` of Shopify's webhook deliveries.
pub const USER_AGENT: &str = "Shopify-Captain-Hook";

/// What the headers of a delivery say.
#[derive(Clone, Debug)]
pub struct HeaderValues<'a> {
    pub topic: &'a str,
    pub shop: &'a str,
    pub api_version: &'a str,
    /// `X-Shopify-Webhook-Id`: one per delivery.
    pub webhook_id: &'a str,
    /// `X-Shopify-Event-Id`: shared by the deliveries of one change.
    pub event_id: &'a str,
    pub triggered_at: DateTime<Utc>,
    /// The `name` of the subscription, for `X-Shopify-Name`.
    pub name: Option<&'a str>,
}

/// The headers of a delivery of `body`, signed with `secret`, as Shopify writes their names.
pub fn headers(values: &HeaderValues, secret: &str, body: &[u8]) -> Vec<(String, String)> {
    let mut headers = vec![
        ("Content-Type", "application/json".to_string()),
        ("X-Shopify-Topic", values.topic.to_string()),
        ("X-Shopify-Hmac-Sha256", webhook_hmac(secret, body)),
        ("X-Shopify-Shop-Domain", values.shop.to_string()),
        ("X-Shopify-API-Version", values.api_version.to_string()),
        ("X-Shopify-Webhook-Id", values.webhook_id.to_string()),
        ("X-Shopify-Triggered-At", triggered_at(values.triggered_at)),
        ("X-Shopify-Event-Id", values.event_id.to_string()),
    ];
    if let Some(name) = values.name.filter(|name| !name.is_empty()) {
        headers.push(("X-Shopify-Name", name.to_string()));
    }
    headers.push(("User-Agent", USER_AGENT.to_string()));
    headers
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect()
}

/// `X-Shopify-Triggered-At`, as Shopify writes it: `2025-07-10T16:15:47.000000Z`.
pub fn triggered_at(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()
}

/// A new random id in the form of a UUID (version 4), for `X-Shopify-Webhook-Id` and
/// `X-Shopify-Event-Id`. Uses a fresh per-call [`IdGen::random`] with no global mutable state.
pub fn new_id() -> String {
    IdGen::random().next_id()
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;
    use crate::auth::signing::verify_webhook_hmac;

    #[test]
    fn the_signature_is_the_base64_hmac_sha256_of_the_body() {
        // Computed with Python's `hmac` and `hashlib`.
        let body = br#"{"id":788032119674292922,"title":"Example T-Shirt"}"#;
        assert_eq!(
            webhook_hmac("hush", body),
            "PChQV/s9qVvLuYZx4s3CvtPkNn5M2k1OrvTkc0qHHSM="
        );
        assert_eq!(
            webhook_hmac("lsf-local-client-secret", b"{}"),
            "2DlNECN0cNPkVdkdyVuKNhnEDE+ErFPfpA64hhUdIzs="
        );
        assert!(verify_webhook_hmac(
            "hush",
            body,
            "PChQV/s9qVvLuYZx4s3CvtPkNn5M2k1OrvTkc0qHHSM="
        ));
        assert!(!verify_webhook_hmac(
            "other",
            body,
            "PChQV/s9qVvLuYZx4s3CvtPkNn5M2k1OrvTkc0qHHSM="
        ));
        assert!(!verify_webhook_hmac("hush", body, "not base64!"));
    }

    #[test]
    fn the_headers_are_shopifys() {
        let at = Utc.with_ymd_and_hms(2025, 7, 10, 16, 15, 47).unwrap();
        let values = HeaderValues {
            topic: "products/update",
            shop: "snowdevil.myshopify.com",
            api_version: "2026-10",
            webhook_id: "545ebdd4-b7be-4d3d-b14e-54aa78e0e0f9",
            event_id: "59d6d79c-595f-4e7e-bc6f-72f5c3d0c66f",
            triggered_at: at,
            name: Some("product-sync"),
        };
        let headers = headers(&values, "hush", b"{}");
        let names: Vec<&str> = headers.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Content-Type",
                "X-Shopify-Topic",
                "X-Shopify-Hmac-Sha256",
                "X-Shopify-Shop-Domain",
                "X-Shopify-API-Version",
                "X-Shopify-Webhook-Id",
                "X-Shopify-Triggered-At",
                "X-Shopify-Event-Id",
                "X-Shopify-Name",
                "User-Agent",
            ]
        );
        let header = |name: &str| {
            headers
                .iter()
                .find(|(candidate, _)| candidate == name)
                .map(|(_, value)| value.as_str())
        };
        assert_eq!(
            header("X-Shopify-Triggered-At"),
            Some("2025-07-10T16:15:47.000000Z")
        );
        assert_eq!(header("User-Agent"), Some("Shopify-Captain-Hook"));
        assert_eq!(header("Content-Type"), Some("application/json"));
        // No name, no `X-Shopify-Name`.
        let unnamed = super::headers(
            &HeaderValues {
                name: None,
                ..values
            },
            "hush",
            b"{}",
        );
        assert!(unnamed.iter().all(|(name, _)| name != "X-Shopify-Name"));
    }

    #[test]
    fn ids_look_like_uuids_and_do_not_repeat() {
        let ids = IdGen::random();
        let first = ids.next_id();
        let second = ids.next_id();
        assert_ne!(first, second);
        assert_eq!(first.len(), 36);
        assert_eq!(first.matches('-').count(), 4);
        assert_eq!(&first[14..15], "4");
        assert!(matches!(&first[19..20], "8" | "9" | "a" | "b"));
    }

    #[test]
    fn seeded_id_gen_is_deterministic_and_isolated() {
        let a = IdGen::seeded(42);
        let b = IdGen::seeded(42);
        let c = IdGen::seeded(99);
        let seq_a: Vec<String> = (0..5).map(|_| a.next_id()).collect();
        let seq_b: Vec<String> = (0..5).map(|_| b.next_id()).collect();
        let seq_c: Vec<String> = (0..5).map(|_| c.next_id()).collect();
        assert_eq!(seq_a, seq_b);
        assert_ne!(seq_a, seq_c);
        for id in &seq_a {
            assert_eq!(id.len(), 36);
            assert_eq!(&id[14..15], "4");
            assert!(matches!(&id[19..20], "8" | "9" | "a" | "b"));
        }
    }
}
