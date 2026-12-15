//! Verification tests for per-instance AdminRuntime, AdminClock, IdGen, and lazy webhook threads.

mod support;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use chrono::{TimeZone, Utc};
use lsf_app::admin::api::{
    AdminApi, AdminClock, AdminOptions, AdminRuntime, HttpRequest, ThrottleSetting,
};
use lsf_app::admin::app_config::{
    parse_app_config, parse_declared_definitions, resolve_config_file_with_store,
};
use lsf_app::admin::auth::dotenv_value;
use lsf_app::admin::throttle::Plan;
use lsf_app::admin::webhooks::{Deliveries, DeliveryFilter, DeliveryOptions, DeliveryState};
use serde_json::{Value, json};
use support::json_of;
use support::receiver::Receiver;

const SECRET: &str = "runtime-test-secret";

fn send(api: &AdminApi, method: &str, path: &str, body: Value) -> (u16, Value) {
    let body = if body.is_null() {
        Vec::new()
    } else {
        body.to_string().into_bytes()
    };
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let response = api
        .handle(&HttpRequest {
            method: method.to_string(),
            path: path.to_string(),
            query: form_urlencoded::parse(query.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect(),
            headers: HashMap::from([("content-type".to_string(), "application/json".to_string())]),
            body,
        })
        .expect("route handled by AdminApi");
    (response.status, json_of(&response))
}

#[cfg(target_os = "linux")]
fn webhook_os_threads() -> Vec<String> {
    let Ok(entries) = std::fs::read_dir("/proc/self/task") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| std::fs::read_to_string(entry.path().join("comm")).ok())
        .map(|name| name.trim().to_string())
        .filter(|name| name.starts_with("lsf-webhooks-"))
        .collect()
}

#[test]
fn constructing_and_dropping_admin_api_spawns_zero_webhook_threads() {
    let deliveries = Deliveries::new(DeliveryOptions::default());
    assert_eq!(deliveries.spawned_workers(), 0);
    assert_eq!(deliveries.active_workers(), 0);
    drop(deliveries);

    let store = support::demo_store();
    let api = AdminApi::new(
        &store,
        AdminOptions {
            client_secret: SECRET.to_string(),
            throttle: ThrottleSetting::Off,
            runtime: Some(Arc::new(AdminRuntime::new())),
            ..AdminOptions::default()
        },
    );
    assert_eq!(api.webhooks().deliveries().spawned_workers(), 0);
    assert_eq!(api.webhooks().deliveries().active_workers(), 0);
    #[cfg(target_os = "linux")]
    assert!(
        webhook_os_threads().is_empty(),
        "AdminApi::new must not spawn lsf-webhooks-* threads"
    );

    // Even subscribing and mutating logs the delivery as Pending without spawning any thread.
    let token = api.token(&api.default_shop());
    let sub = api
        .handle(&support::graphql_request(
            &token,
            "mutation { webhookSubscriptionCreate(topic: PRODUCTS_CREATE, webhookSubscription: {uri: \"http://127.0.0.1:9/hooks\"}) { userErrors { message } } }",
            json!({}),
        ))
        .unwrap();
    assert_eq!(sub.status, 200);
    let created = api
        .handle(&support::graphql_request(
            &token,
            "mutation { productCreate(product: {title: \"No Threads\"}) { product { id } userErrors { message } } }",
            json!({}),
        ))
        .unwrap();
    assert_eq!(created.status, 200);

    let logged = api.webhooks().deliveries().list(&DeliveryFilter::default());
    assert_eq!(logged.len(), 1);
    assert_eq!(logged[0].state, DeliveryState::Pending);
    assert_eq!(api.webhooks().deliveries().spawned_workers(), 0);
    assert_eq!(api.webhooks().deliveries().active_workers(), 0);

    drop(api);
}

#[test]
fn opt_in_webhook_dispatcher_delivers_and_shuts_down_cleanly_on_drop() {
    let receiver = Receiver::start(SECRET);
    let store = support::demo_store();
    let api = AdminApi::new(
        &store,
        AdminOptions {
            client_secret: SECRET.to_string(),
            throttle: ThrottleSetting::Off,
            delivery: DeliveryOptions {
                timeout: Duration::from_secs(3),
                retry_delays: Vec::new(),
                ..DeliveryOptions::default()
            },
            ..AdminOptions::default()
        },
    );
    assert_eq!(api.webhooks().deliveries().spawned_workers(), 0);

    let token = api.token(&api.default_shop());
    api.handle(&support::graphql_request(
        &token,
        "mutation($uri: String!) { webhookSubscriptionCreate(topic: PRODUCTS_CREATE, webhookSubscription: {uri: $uri}) { userErrors { message } } }",
        json!({"uri": format!("{}/hooks", receiver.url)}),
    ))
    .unwrap();
    api.handle(&support::graphql_request(
        &token,
        "mutation { productCreate(product: {title: \"Queued Before Start\"}) { product { id } userErrors { message } } }",
        json!({}),
    ))
    .unwrap();

    // Still pending with 0 workers until dispatcher is explicitly started.
    assert_eq!(api.webhooks().deliveries().spawned_workers(), 0);
    let dispatcher = api.start_webhook_dispatcher();
    assert_eq!(dispatcher.worker_count(), 1);
    assert_eq!(api.webhooks().deliveries().spawned_workers(), 1);
    assert_eq!(api.webhooks().deliveries().active_workers(), 1);

    let (headers, _body) = receiver.next_raw();
    assert_eq!(headers["x-shopify-topic"], "products/create");
    let (status, log) = send(
        &api,
        "GET",
        "/__lsf/webhooks?wait=1&topic=products/create",
        Value::Null,
    );
    assert_eq!(status, 200);
    assert_eq!(log["deliveries"][0]["state"], json!("delivered"));

    // Dropping the dispatcher stops and joins all worker threads cleanly.
    drop(dispatcher);
    assert_eq!(api.webhooks().deliveries().active_workers(), 0);
}

#[test]
fn identical_id_seed_and_fixed_clock_produce_identical_isolated_webhook_ids_and_timestamps() {
    let store = support::demo_store();
    let fixed = Utc.with_ymd_and_hms(2026, 7, 1, 12, 30, 45).unwrap();

    let make_api = |seed: u64, clock: AdminClock| {
        AdminApi::new(
            &store,
            AdminOptions {
                client_secret: SECRET.to_string(),
                throttle: ThrottleSetting::Off,
                id_seed: Some(seed),
                clock: Some(clock),
                runtime: Some(Arc::new(AdminRuntime::new())),
                ..AdminOptions::default()
            },
        )
    };

    let clock1 = AdminClock::frozen(fixed);
    let clock2 = AdminClock::frozen(fixed);
    let clock3 = AdminClock::frozen(fixed);

    let api1 = make_api(42, clock1.clone());
    let api2 = make_api(42, clock2.clone());
    let api3 = make_api(99, clock3);

    let run_flow = |api: &AdminApi| {
        let token = api.token(&api.default_shop());
        let sub_resp = api
            .handle(&support::graphql_request(
                &token,
                "mutation { webhookSubscriptionCreate(topic: PRODUCTS_CREATE, webhookSubscription: {uri: \"http://127.0.0.1:9/hooks\"}) { userErrors { message } } }",
                json!({}),
            ))
            .unwrap();
        let prod_resp = api
            .handle(&support::graphql_request(
                &token,
                "mutation { productCreate(product: {title: \"Deterministic Widget\"}) { product { id createdAt } userErrors { message } } }",
                json!({}),
            ))
            .unwrap();
        let req_id_1 = sub_resp
            .headers
            .iter()
            .find(|(k, _)| k == "x-request-id")
            .unwrap()
            .1
            .clone();
        let req_id_2 = prod_resp
            .headers
            .iter()
            .find(|(k, _)| k == "x-request-id")
            .unwrap()
            .1
            .clone();
        let deliveries = api.webhooks().deliveries().list(&DeliveryFilter::default());
        assert_eq!(deliveries.len(), 1);
        (req_id_1, req_id_2, deliveries[0].clone())
    };

    // Run api1 completely, mutate it an extra time to prove zero cross-instance leakage, then run api2.
    let (r1_a, r1_b, d1) = run_flow(&api1);
    clock1.advance(chrono::Duration::hours(2));
    let token1 = api1.token(&api1.default_shop());
    api1.handle(&support::graphql_request(
        &token1,
        "mutation { productCreate(product: {title: \"Extra On Api1\"}) { product { id } userErrors { message } } }",
        json!({}),
    ))
    .unwrap();

    let (r2_a, r2_b, d2) = run_flow(&api2);
    let (_r3_a, _r3_b, d3) = run_flow(&api3);

    assert_eq!(r1_a, r2_a, "x-request-id #1 must match identically");
    assert_eq!(r1_b, r2_b, "x-request-id #2 must match identically");
    assert_eq!(
        d1.webhook_id, d2.webhook_id,
        "X-Shopify-Webhook-Id must match"
    );
    assert_eq!(d1.event_id, d2.event_id, "X-Shopify-Event-Id must match");
    assert_eq!(d1.triggered_at, fixed);
    assert_eq!(d2.triggered_at, fixed);
    assert_eq!(
        d1.request, d2.request,
        "signed webhook headers and body must match identically"
    );

    // Different seed produces distinct IDs.
    assert_ne!(d1.webhook_id, d3.webhook_id);
    assert_ne!(d1.event_id, d3.event_id);

    // Extra event on api1 used api1's advanced clock without touching api2's clock.
    let extra = &api1
        .webhooks()
        .deliveries()
        .list(&DeliveryFilter::default())[1];
    assert_eq!(extra.triggered_at, fixed + chrono::Duration::hours(2));
    assert_eq!(clock2.now(), fixed);
}

#[test]
fn admin_clock_drives_throttle_refill_and_store_sync_staleness() {
    let start = Utc.with_ymd_and_hms(2026, 5, 1, 10, 0, 0).unwrap();
    let clock = AdminClock::frozen(start);
    let base = Arc::new(support::demo_store());
    let api = AdminApi::new(
        &base,
        AdminOptions {
            client_secret: SECRET.to_string(),
            throttle: ThrottleSetting::Plan(Plan::LEGACY),
            clock: Some(clock.clone()),
            ..AdminOptions::default()
        },
    );
    api.sync_store(Arc::clone(&base));

    // Empty the throttle bucket, verify refusal, then advance AdminClock to refill without sleeping.
    let key = lsf_app::admin::throttle::key(&api.default_shop(), api.client_id());
    api.throttle().admit(&key, 1000).unwrap();
    assert!(api.throttle().admit(&key, 50).is_err());
    clock.advance(chrono::Duration::seconds(2));
    assert_eq!(api.throttle().status(&key).currently_available, 100.0);
    assert!(api.throttle().admit(&key, 50).is_ok());

    // Insert an app discount that starts 10 minutes after the current clock.
    let shop = api.default_shop();
    let starts_at = (clock.now() + chrono::Duration::minutes(10))
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    api.change_shop(&shop, |state| {
        let id = state.new_gid("DiscountAutomaticNode");
        state.insert(lsf_app::admin::state::value::object(json!({
            "__typename": "DiscountAutomaticNode",
            "id": id,
            "automaticDiscount": {
                "__typename": "DiscountAutomaticApp",
                "title": "Future App Discount",
                "startsAt": starts_at,
                "appDiscountType": { "functionId": "fn-1" }
            }
        })));
    });
    let _synced = api.synced().unwrap();
    let before = api.store_changes();

    // Before start time: store_changes stays the same.
    clock.advance(chrono::Duration::minutes(5));
    assert_eq!(api.store_changes(), before);

    // Crossing startsAt: StoreSync sees AdminClock advance and increments store_changes.
    clock.advance(chrono::Duration::minutes(6));
    assert_eq!(api.store_changes(), before + 1);
}

#[test]
fn fresh_and_shared_runtimes_enforce_access_scopes_without_global_cache() {
    let store = support::demo_store();
    let mut app = support::fixture_app();
    app.config.scopes = vec!["read_products".to_string()];

    for runtime in [Arc::new(AdminRuntime::new()), AdminRuntime::shared()] {
        let api = AdminApi::new(
            &store,
            AdminOptions {
                app: Some(app.clone()),
                client_secret: SECRET.to_string(),
                throttle: ThrottleSetting::Off,
                runtime: Some(runtime),
                ..AdminOptions::default()
            },
        );
        let token = api.token(&api.default_shop());
        // Allowed by read_products:
        let ok = api
            .handle(&support::graphql_request(
                &token,
                "{ products(first: 1) { nodes { title } } }",
                json!({}),
            ))
            .unwrap();
        let ok_body = json_of(&ok);
        assert!(ok_body.get("errors").is_none(), "{ok_body}");

        // Denied: read_orders is not granted.
        let denied = api
            .handle(&support::graphql_request(
                &token,
                "{ orders(first: 1) { nodes { id } } }",
                json!({}),
            ))
            .unwrap();
        let denied_body = json_of(&denied);
        assert_eq!(
            denied_body["errors"][0]["extensions"]["code"],
            json!("ACCESS_DENIED"),
            "{denied_body}"
        );
    }
}

#[test]
fn pr5_config_and_auth_helpers_are_publicly_exported() {
    let table: toml::Table = toml::from_str(
        r#"
[access_scopes]
scopes = "read_products"

[order.metafields.app.gift_note]
type = "single_line_text_field"
"#,
    )
    .unwrap();
    let cfg = parse_app_config(&table, Some("shopify.app.toml".to_string()));
    assert_eq!(cfg.scopes, vec!["read_products"]);
    let (defs, warnings) = parse_declared_definitions(&table, "order", "shopify.app.toml");
    assert!(warnings.is_empty());
    assert_eq!(defs.len(), 1);
    assert_eq!(defs[0].namespace, "$app");
    assert_eq!(defs[0].key, "gift_note");

    let resolved = resolve_config_file_with_store(
        Path::new("/nonexistent"),
        Path::new("/nonexistent"),
        None,
        None,
    )
    .unwrap();
    assert_eq!(resolved, None);
    assert_eq!(
        dotenv_value(Path::new("/nonexistent/.env"), "SHOPIFY_API_SECRET"),
        None
    );
}
