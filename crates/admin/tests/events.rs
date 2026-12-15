//! Integration tests for Shopify's Events (`[[events.subscription]]`) and `lsf-admin`'s
//! unified post-commit event log, structured deltas, cascade limits, `flow/trigger_received`,
//! and `GET /__lsf/admin/events`.

mod support;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
#[cfg(feature = "network")]
use std::time::Duration;

use chrono::{TimeZone, Utc};
#[cfg(feature = "webhooks")]
use lsf_admin::EventCause;
#[cfg(feature = "network")]
use lsf_admin::app_config::{AdminApp, AppConfig, EventSubscriptionConfig};
#[cfg(feature = "network")]
use lsf_admin::auth::signing::verify_webhook_hmac;
#[cfg(feature = "network")]
use lsf_admin::webhooks::DeliveryOptions;
#[cfg(feature = "webhooks")]
use lsf_admin::webhooks::{DeliveryFilter, DeliveryState};
use lsf_admin::{
    AdminApi, AdminClock, AdminEvent, AdminOptions, EventFilter, EventOptions, ExecuteError,
    HttpRequest, HttpResponse, OpContext, SubscriptionId, ThrottleSetting,
};
use lsf_core::Store;
use serde_json::{Map, Value, json};
#[cfg(feature = "network")]
use support::receiver::Receiver;
#[cfg(feature = "network")]
use support::{demo_store, graphql_request, json_of};

#[cfg(feature = "network")]
const SECRET: &str = "events-secret";

#[cfg(feature = "network")]
const QUERY: &str = r#"query product_variant_price_change($productId: ID!, $variantsId: ID!) {
  product(id: $productId) { id title status }
  productVariant(id: $variantsId) { id price }
}"#;

#[cfg(feature = "network")]
fn api(receiver: &Receiver, filter: Option<&str>) -> AdminApi {
    let app = AdminApp {
        client_id: Some("events-app".to_string()),
        config: AppConfig {
            scopes: vec!["write_products".to_string()],
            events_api_version: Some("2026-10".to_string()),
            event_subscriptions: vec![EventSubscriptionConfig {
                handle: "product-price-change".to_string(),
                topic: "Product".to_string(),
                actions: vec!["update".to_string()],
                triggers: vec!["product.variants.price".to_string()],
                uri: format!("{}/webhooks/products/update", receiver.url),
                query: Some(QUERY.to_string()),
                query_filter: filter.map(str::to_string),
            }],
            ..AppConfig::default()
        },
        ..AdminApp::default()
    };
    AdminApi::new(
        &demo_store(),
        AdminOptions {
            app: Some(app),
            client_secret: SECRET.to_string(),
            app_url: None,
            throttle: ThrottleSetting::Off,
            delivery: DeliveryOptions {
                timeout: Duration::from_secs(3),
                retry_delays: Vec::new(),
                ..DeliveryOptions::default()
            },
            token_seed: Some(7),
            ..AdminOptions::default()
        },
    )
    .with_webhook_dispatcher()
}

#[cfg(feature = "network")]
fn graphql(api: &AdminApi, query: &str, variables: Value) -> Value {
    let token = api.token(&api.default_shop());
    let answer = json_of(
        &api.handle(&graphql_request(&token, query, variables))
            .unwrap(),
    );
    assert!(answer.get("errors").is_none(), "{answer}");
    answer
}

/// The first product, its first variant and that variant's price.
#[cfg(feature = "network")]
fn first_variant(api: &AdminApi) -> (String, String, String) {
    let answer = graphql(
        api,
        "{ products(first: 1) { nodes { id variants(first: 1) { nodes { id price } } } } }",
        json!({}),
    );
    let product = &answer["data"]["products"]["nodes"][0];
    let variant = &product["variants"]["nodes"][0];
    (
        product["id"].as_str().unwrap().to_string(),
        variant["id"].as_str().unwrap().to_string(),
        variant["price"].as_str().unwrap().to_string(),
    )
}

#[cfg(feature = "network")]
fn set_price(api: &AdminApi, product: &str, variant: &str, price: &str) {
    let answer = graphql(
        api,
        "mutation($p: ID!, $v: [ProductVariantsBulkInput!]!) { productVariantsBulkUpdate(productId: $p, variants: $v) { userErrors { message } } }",
        json!({"p": product, "v": [{"id": variant, "price": price}]}),
    );
    assert_eq!(
        answer["data"]["productVariantsBulkUpdate"]["userErrors"],
        json!([])
    );
}

#[cfg(feature = "network")]
#[test]
fn a_price_change_is_an_event_with_the_answer_of_its_query() {
    let receiver = Receiver::start(SECRET);
    let api = api(&receiver, None);
    let (product, variant, _) = first_variant(&api);
    // A change no trigger names sends nothing.
    graphql(
        &api,
        "mutation($p: ProductUpdateInput!) { productUpdate(product: $p) { userErrors { message } } }",
        json!({"p": {"id": product, "title": "Renamed tote"}}),
    );
    set_price(&api, &product, &variant, "123.45");
    let (headers, body) = receiver.next_raw();
    assert!(verify_webhook_hmac(
        SECRET,
        &body,
        &headers["shopify-hmac-sha256"]
    ));
    assert_eq!(headers["shopify-topic"], "Product");
    assert_eq!(headers["shopify-action"], "update");
    assert_eq!(headers["shopify-handle"], "product-price-change");
    assert_eq!(headers["shopify-api-version"], "2026-10");
    assert_eq!(headers["shopify-shop-domain"], api.default_shop());
    assert!(headers.contains_key("shopify-webhook-id"));
    assert!(!headers.contains_key("x-shopify-topic"));
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["topic"], "Product");
    assert_eq!(body["action"], "update");
    assert_eq!(body["handle"], "product-price-change");
    assert_eq!(
        body["query_variables"],
        json!({"productId": product, "variantsId": variant})
    );
    assert_eq!(
        body["fields_changed"],
        json!({
            "added": [],
            "updated": [format!("product[id: '{product}'].variants[id: '{variant}'].price")],
            "removed": [],
        })
    );
    assert_eq!(body["data"]["productVariant"]["price"], "123.45");
    assert_eq!(body["data"]["product"]["title"], "Renamed tote");
    receiver.quiet();
}

#[cfg(feature = "network")]
#[test]
fn a_query_filter_that_does_not_match_sends_nothing() {
    let receiver = Receiver::start(SECRET);
    let api = api(&receiver, Some("product.status:'DRAFT'"));
    let (product, variant, _) = first_variant(&api);
    set_price(&api, &product, &variant, "99.00");
    receiver.quiet();
    let log = api.webhooks().deliveries().list(&Default::default());
    let event = log
        .iter()
        .find(|delivery| delivery.topic == "Product")
        .unwrap();
    assert!(format!("{event:?}").contains("does not match"), "{event:?}");
}

fn event_log_api(events: EventOptions, control_routes: bool) -> (Arc<Store>, AdminClock, AdminApi) {
    let store = Arc::new(Store::demo());
    let clock = AdminClock::frozen(Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap());
    let api = AdminApi::new(
        &store,
        AdminOptions {
            client_secret: "event-log-secret".to_string(),
            throttle: ThrottleSetting::Off,
            token_seed: Some(7),
            id_seed: Some(42),
            clock: Some(clock.clone()),
            control_routes,
            events,
            ..AdminOptions::default()
        },
    );
    (store, clock, api)
}

fn send_http(api: &AdminApi, method: &str, path: &str) -> Option<HttpResponse> {
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    api.handle(&HttpRequest {
        method: method.to_string(),
        path: path.to_string(),
        query: form_urlencoded::parse(query.as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect(),
        headers: HashMap::new(),
        body: Vec::new(),
    })
}

fn create_product_doc() -> &'static str {
    r#"
        mutation Create($title: String!) {
            productCreate(product: { title: $title }) {
                product { id title handle }
                userErrors { field message }
            }
        }
    "#
}

fn update_product_doc() -> &'static str {
    r#"
        mutation Update($id: ID!, $title: String!) {
            productUpdate(product: { id: $id, title: $title }) {
                product { id title }
                userErrors { field message }
            }
        }
    "#
}

fn delete_product_doc() -> &'static str {
    r#"
        mutation Delete($id: ID!) {
            productDelete(input: { id: $id }) {
                deletedProductId
                userErrors { field message }
            }
        }
    "#
}

#[test]
fn structured_deltas_capture_before_after_and_changed_fields_for_create_update_delete() {
    let (_store, _clock, api) = event_log_api(EventOptions::default(), true);
    #[cfg(feature = "webhooks")]
    assert_eq!(api.webhooks().deliveries().spawned_workers(), 0);

    // 1. Create (productCreate emits products/create plus default inventory item/level events)
    let created = api
        .execute(
            &OpContext::all_scopes(),
            create_product_doc(),
            json!({ "title": "Delta Mug" }).as_object().unwrap().clone(),
        )
        .expect("productCreate succeeds");
    assert!(!created.has_errors(), "{}", created.body);
    let gid = created.data().unwrap()["productCreate"]["product"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let create_ev = created
        .events
        .iter()
        .find(|ev| ev.topic == "products/create")
        .expect("products/create emitted");
    assert_eq!(create_ev.seq, 1);
    assert_eq!(create_ev.gid, gid);
    assert_eq!(create_ev.shop, api.default_shop());
    assert_eq!(create_ev.cause.depth, 0);
    assert_eq!(create_ev.cause.parent_seq, None);
    assert!(!create_ev.cause.chain_id.is_empty());
    assert!(
        created
            .events
            .windows(2)
            .all(|w| w[0].seq + 1 == w[1].seq && w[0].cause == w[1].cause)
    );
    assert_eq!(create_ev.delta.before, None);
    assert_eq!(
        create_ev.delta.after.as_ref().unwrap()["title"],
        json!("Delta Mug")
    );
    assert!(
        create_ev
            .delta
            .changed_fields
            .contains(&"title".to_string())
    );
    assert!(
        create_ev
            .delta
            .changed_fields
            .windows(2)
            .all(|w| w[0] <= w[1])
    );
    assert_eq!(create_ev.delta.payload, None);
    let create_json = serde_json::to_value(create_ev).unwrap();
    assert!(create_json["delta"].get("before").is_none());
    assert!(create_json["delta"].get("payload").is_none());
    assert!(create_json["cause"].get("parentSeq").is_none());
    let last_create_seq = created.events.last().unwrap().seq;

    // 2. Update (frozen clock keeps updatedAt identical, so only title changes)
    let updated = api
        .execute(
            &OpContext::all_scopes(),
            update_product_doc(),
            json!({ "id": gid, "title": "Delta Mug v2" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("productUpdate succeeds");
    assert!(!updated.has_errors(), "{}", updated.body);
    assert_eq!(updated.events.len(), 1);
    let update_ev = &updated.events[0];
    assert_eq!(update_ev.seq, last_create_seq + 1);
    assert_eq!(update_ev.topic, "products/update");
    assert_eq!(update_ev.gid, gid);
    assert_eq!(
        update_ev.delta.before.as_ref().unwrap()["title"],
        json!("Delta Mug")
    );
    assert_eq!(
        update_ev.delta.after.as_ref().unwrap()["title"],
        json!("Delta Mug v2")
    );
    assert!(
        update_ev
            .delta
            .changed_fields
            .contains(&"title".to_string())
    );
    assert!(!update_ev.delta.changed_fields.contains(&"id".to_string()));
    assert!(
        !update_ev
            .delta
            .changed_fields
            .contains(&"handle".to_string())
    );
    assert!(
        update_ev
            .delta
            .changed_fields
            .windows(2)
            .all(|w| w[0] <= w[1])
    );

    // 3. Delete
    let deleted = api
        .execute(
            &OpContext::all_scopes(),
            delete_product_doc(),
            json!({ "id": gid }).as_object().unwrap().clone(),
        )
        .expect("productDelete succeeds");
    assert!(!deleted.has_errors(), "{}", deleted.body);
    let delete_ev = deleted
        .events
        .iter()
        .find(|ev| ev.topic == "products/delete")
        .expect("products/delete emitted");
    assert!(delete_ev.seq > update_ev.seq);
    assert_eq!(delete_ev.gid, gid);
    assert_eq!(
        delete_ev.delta.before.as_ref().unwrap()["title"],
        json!("Delta Mug v2")
    );
    assert_eq!(delete_ev.delta.after, None);
    assert!(
        delete_ev
            .delta
            .changed_fields
            .contains(&"title".to_string())
    );
    assert!(
        delete_ev
            .delta
            .changed_fields
            .windows(2)
            .all(|w| w[0] <= w[1])
    );
    let delete_json = serde_json::to_value(delete_ev).unwrap();
    assert!(delete_json["delta"].get("after").is_none());
}

#[test]
fn reentrant_subscriber_calls_view_execute_subscribe_and_unsubscribe_without_deadlocking() {
    let (_store, _clock, api) = event_log_api(EventOptions::default(), true);
    let api = Arc::new(api);

    let observed = Arc::new(Mutex::new(Vec::<AdminEvent>::new()));
    let dynamic_observed = Arc::new(Mutex::new(Vec::<u64>::new()));
    let self_sub_id = Arc::new(Mutex::new(None::<SubscriptionId>));
    let dynamic_sub_id = Arc::new(Mutex::new(None::<SubscriptionId>));

    let api_for_sub = Arc::clone(&api);
    let observed_for_sub = Arc::clone(&observed);
    let dynamic_for_sub = Arc::clone(&dynamic_observed);
    let self_id_for_sub = Arc::clone(&self_sub_id);
    let dyn_id_for_sub = Arc::clone(&dynamic_sub_id);

    let id = api.subscribe(move |ev| {
        observed_for_sub.lock().unwrap().push(ev.clone());
        if ev.topic == "products/create" {
            // Re-entrant read via ShopView sees the already-committed record.
            let view = api_for_sub.view(Some(&ev.shop)).expect("view succeeds");
            let record = view.get(&ev.gid).expect("created product is committed");
            assert_eq!(record["title"], json!("Initial"));

            // Re-entrant subscribe + unsubscribe do not deadlock.
            let dyn_log = Arc::clone(&dynamic_for_sub);
            let dyn_id = api_for_sub.subscribe(move |nested| {
                dyn_log.lock().unwrap().push(nested.seq);
            });
            *dyn_id_for_sub.lock().unwrap() = Some(dyn_id);

            let my_id = self_id_for_sub.lock().unwrap().expect("id stored");
            assert!(api_for_sub.unsubscribe(my_id));
            assert!(!api_for_sub.unsubscribe(my_id));

            // Re-entrant reactive execute carries child causal lineage.
            let updated = api_for_sub
                .execute(
                    &OpContext::triggered_by(ev),
                    update_product_doc(),
                    json!({ "id": ev.gid, "title": "Enriched By Subscriber" })
                        .as_object()
                        .unwrap()
                        .clone(),
                )
                .expect("reactive update succeeds");
            assert!(!updated.has_errors(), "{}", updated.body);
        }
    });
    *self_sub_id.lock().unwrap() = Some(id);

    let created = api
        .execute(
            &OpContext::all_scopes(),
            create_product_doc(),
            json!({ "title": "Initial" }).as_object().unwrap().clone(),
        )
        .expect("root productCreate succeeds");
    let root_ev = created
        .events
        .iter()
        .find(|ev| ev.topic == "products/create")
        .expect("products/create emitted");
    let expected_nested_seq = created.events.last().unwrap().seq + 1;

    // The subscriber unsubscribed itself while handling seq 1, so it never saw later events.
    let seen = observed.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].seq, root_ev.seq);

    // The dynamically registered subscriber observed the nested products/update seq.
    let dyn_seen = dynamic_observed.lock().unwrap().clone();
    assert!(dyn_seen.contains(&expected_nested_seq), "{dyn_seen:?}");

    // Check causal lineage in the event log.
    let page = api.events_since(0, &EventFilter::default());
    let create_logged = page
        .events
        .iter()
        .find(|ev| ev.topic == "products/create")
        .expect("create event in log");
    let update_logged = page
        .events
        .iter()
        .find(|ev| ev.topic == "products/update")
        .expect("update event in log");
    assert_eq!(create_logged.cause.depth, 0);
    assert_eq!(create_logged.cause.parent_seq, None);
    assert_eq!(update_logged.seq, expected_nested_seq);
    assert_eq!(update_logged.cause.chain_id, create_logged.cause.chain_id);
    assert_eq!(update_logged.cause.depth, 1);
    assert_eq!(update_logged.cause.parent_seq, Some(create_logged.seq));
    assert_eq!(
        api.view(None).unwrap().get(&root_ev.gid).unwrap()["title"],
        json!("Enriched By Subscriber")
    );

    let dyn_id = dynamic_sub_id.lock().unwrap().unwrap();
    assert!(api.unsubscribe(dyn_id));
}

#[test]
fn cascade_depth_allows_depth_8_and_rejects_depth_9_without_mutating() {
    let (_store, _clock, api) = event_log_api(EventOptions::default(), true);
    let gid = api.view(None).unwrap().list("Product")[0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let root = api
        .execute(
            &OpContext::all_scopes(),
            update_product_doc(),
            json!({ "id": gid, "title": "Depth 0" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("depth 0 succeeds");
    assert_eq!(root.events.len(), 1);
    let chain_id = root.events[0].cause.chain_id.clone();
    let mut last_event = root.events[0].clone();
    assert_eq!(last_event.cause.depth, 0);

    for expected_depth in 1..=8u16 {
        let res = api
            .execute(
                &OpContext::triggered_by(&last_event),
                update_product_doc(),
                json!({ "id": gid, "title": format!("Depth {expected_depth}") })
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .unwrap_or_else(|err| panic!("depth {expected_depth} must succeed: {err}"));
        assert_eq!(res.events.len(), 1);
        let ev = &res.events[0];
        assert_eq!(ev.cause.chain_id, chain_id);
        assert_eq!(ev.cause.depth, expected_depth);
        assert_eq!(ev.cause.parent_seq, Some(last_event.seq));
        last_event = ev.clone();
    }

    // Depth 9 exceeds default limit 8 and is rejected before mutating state.
    let err = api
        .execute(
            &OpContext::triggered_by(&last_event),
            update_product_doc(),
            json!({ "id": gid, "title": "Depth 9 Must Not Apply" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect_err("depth 9 must fail");
    assert_eq!(
        err,
        ExecuteError::CascadeDepthExceeded { depth: 9, limit: 8 }
    );
    assert_eq!(
        api.view(None).unwrap().get(&gid).unwrap()["title"],
        json!("Depth 8")
    );
    let page = api.events_since(0, &EventFilter::default());
    assert_eq!(page.events.len(), 9);
    assert_eq!(page.last_seq, 9);
}

#[test]
fn cascade_event_limit_rolls_back_state_and_keeps_event_log_clean() {
    let (store, _clock, api) = event_log_api(
        EventOptions {
            max_cascade_depth: 8,
            max_cascade_events: 2,
            log_capacity: 100,
        },
        true,
    );
    api.sync_store(Arc::clone(&store));

    let products = api.view(None).unwrap().list("Product");
    let gid_a = products[0]["id"].as_str().unwrap().to_string();
    let gid_b = products[1]["id"].as_str().unwrap().to_string();
    let original_title_b = products[1]["title"].as_str().unwrap().to_string();

    let received = Arc::new(Mutex::new(Vec::<u64>::new()));
    let received_sub = Arc::clone(&received);
    api.subscribe(move |ev| {
        received_sub.lock().unwrap().push(ev.seq);
    });

    // Root operation emits 1 event (uncapped; reactive chain count remains 0 of 2).
    let root = api
        .execute(
            &OpContext::all_scopes(),
            update_product_doc(),
            json!({ "id": gid_a, "title": "Root Update" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("root mutation succeeds");
    assert_eq!(root.events.len(), 1);
    let root_ev = root.events[0].clone();

    // First reactive operation emits 1 event (reactive chain count = 1 of 2).
    let first_reactive = api
        .execute(
            &OpContext::triggered_by(&root_ev),
            update_product_doc(),
            json!({ "id": gid_a, "title": "First Reactive" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("first reactive mutation succeeds");
    assert_eq!(first_reactive.events.len(), 1);
    assert_eq!(first_reactive.events[0].seq, 2);
    let sync_before = api.store_changes();

    // Reactive operation emitting 2 events pushes reactive chain count to 3 > 2: must roll back completely!
    let two_updates = r#"
        mutation($a: ID!, $b: ID!) {
            a: productUpdate(product: { id: $a, title: "Rolled Back A" }) { product { id } }
            b: productUpdate(product: { id: $b, title: "Rolled Back B" }) { product { id } }
        }
    "#;
    let err = api
        .execute(
            &OpContext::triggered_by(&root_ev),
            two_updates,
            json!({ "a": gid_a, "b": gid_b })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect_err("exceeding max_cascade_events must roll back");
    assert_eq!(
        err,
        ExecuteError::CascadeEventsExceeded { count: 3, limit: 2 }
    );
    assert_eq!(
        api.view(None).unwrap().get(&gid_a).unwrap()["title"],
        json!("First Reactive"),
        "rolled-back update A must not remain in shop state"
    );
    assert_eq!(
        api.view(None).unwrap().get(&gid_b).unwrap()["title"],
        json!(original_title_b),
        "rolled-back update B must not remain in shop state"
    );
    assert_eq!(
        api.store_changes(),
        sync_before,
        "rolled-back operation must not increment StoreSync"
    );
    assert_eq!(
        api.events_since(0, &EventFilter::default()).events.len(),
        2,
        "rolled-back operation must not append events"
    );
    assert_eq!(*received.lock().unwrap(), vec![1, 2]);

    // A reactive operation emitting 1 event (1 + 1 = 2 <= 2) still succeeds.
    let second = api
        .execute(
            &OpContext::triggered_by(&root_ev),
            update_product_doc(),
            json!({ "id": gid_b, "title": "Second Allowed" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("reaching exact limit succeeds");
    assert_eq!(second.events.len(), 1);
    let second_ev = &second.events[0];
    assert_eq!(second_ev.seq, 3);
    assert_eq!(*received.lock().unwrap(), vec![1, 2, 3]);

    // Any further reactive call on the full chain is rejected on entry before mutating.
    let entry_err = api
        .execute(
            &OpContext::triggered_by(second_ev),
            update_product_doc(),
            json!({ "id": gid_b, "title": "Rejected On Entry" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect_err("full chain must fail on entry");
    assert_eq!(
        entry_err,
        ExecuteError::CascadeEventsExceeded { count: 2, limit: 2 }
    );
    assert_eq!(
        api.view(None).unwrap().get(&gid_b).unwrap()["title"],
        json!("Second Allowed")
    );
}

#[test]
fn ring_buffer_overflow_reports_truncated_and_monotonic_seq_survives_reset() {
    let (_store, _clock, api) = event_log_api(
        EventOptions {
            max_cascade_depth: 8,
            max_cascade_events: 256,
            log_capacity: 4,
        },
        true,
    );
    let gid = api.view(None).unwrap().list("Product")[0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    for i in 1..=7u64 {
        let res = api
            .execute(
                &OpContext::all_scopes(),
                update_product_doc(),
                json!({ "id": gid, "title": format!("Product {i}") })
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .expect("productUpdate succeeds");
        assert_eq!(res.events.len(), 1);
        assert_eq!(res.events[0].seq, i);
    }

    // Old cursors (0, 1, 2) missed evicted events 1..=3.
    let from_zero = api.events_since(0, &EventFilter::default());
    assert!(from_zero.truncated);
    assert_eq!(from_zero.last_seq, 7);
    assert_eq!(
        from_zero.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
        vec![4, 5, 6, 7]
    );

    let from_two = api.events_since(2, &EventFilter::default());
    assert!(from_two.truncated);
    assert_eq!(
        from_two.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
        vec![4, 5, 6, 7]
    );

    // Recent cursors (3, 5, 7) did not miss anything.
    let from_three = api.events_since(3, &EventFilter::default());
    assert!(!from_three.truncated);
    assert_eq!(from_three.last_seq, 7);
    assert_eq!(
        from_three.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
        vec![4, 5, 6, 7]
    );

    let from_five = api.events_since(5, &EventFilter::default());
    assert!(!from_five.truncated);
    assert_eq!(from_five.last_seq, 7);
    assert_eq!(
        from_five.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
        vec![6, 7]
    );

    // Sequence numbers are strictly monotonic and never reused across resets.
    api.reset();
    let after_reset = api
        .execute(
            &OpContext::all_scopes(),
            update_product_doc(),
            json!({ "id": gid, "title": "After Reset" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("productUpdate after reset succeeds");
    assert_eq!(after_reset.events.len(), 1);
    assert_eq!(after_reset.events[0].seq, 8);
}

#[test]
fn flow_trigger_receive_records_outbox_and_emits_unified_admin_event() {
    let app = lsf_admin::AdminApp::load(&support::fixture("platform-app"))
        .expect("platform fixture loads");
    let store = Store::demo();
    let clock = AdminClock::frozen(Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap());
    let api = AdminApi::new(
        &store,
        AdminOptions {
            app: Some(app),
            client_secret: "flow-secret".to_string(),
            throttle: ThrottleSetting::Off,
            clock: Some(clock),
            ..AdminOptions::default()
        },
    );

    let subscribed = Arc::new(Mutex::new(Vec::<AdminEvent>::new()));
    let sub_log = Arc::clone(&subscribed);
    api.subscribe(move |ev| {
        sub_log.lock().unwrap().push(ev.clone());
    });

    let customer_gid = api.view(None).unwrap().list("Customer")[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let customer_legacy_id: u64 = customer_gid.rsplit('/').next().unwrap().parse().unwrap();

    let res = api
        .execute(
            &OpContext::all_scopes(),
            "mutation($handle: String, $payload: JSON) { flowTriggerReceive(handle: $handle, payload: $payload) { userErrors { field message } } }",
            json!({
                "handle": "auction-bid-placed",
                "payload": { "Amount": "45", "customer_id": customer_legacy_id }
            })
            .as_object()
            .unwrap()
            .clone(),
        )
        .expect("flowTriggerReceive executes");
    assert_eq!(
        res.data().unwrap()["flowTriggerReceive"]["userErrors"],
        json!([]),
        "{}",
        res.body
    );

    // 1. Outbox compatibility preserved.
    let outbox_resp = send_http(&api, "GET", "/__lsf/admin/outbox?channel=flow").unwrap();
    assert_eq!(outbox_resp.status, 200);
    let outbox: Value = serde_json::from_slice(&outbox_resp.body).unwrap();
    assert_eq!(outbox["count"], 1, "{outbox}");
    assert_eq!(outbox["outbox"][0]["to"], "auction-bid-placed");
    assert_eq!(outbox["outbox"][0]["data"]["Amount"], "45");

    // 2. Unified AdminEvent in ExecuteResponse and subscriber callback.
    assert_eq!(res.events.len(), 1);
    let ev = &res.events[0];
    assert_eq!(ev.topic, "flow/trigger_received");
    assert_eq!(ev.gid, "flow_trigger/auction-bid-placed");
    assert_eq!(ev.delta.before, None);
    assert_eq!(ev.delta.after, None);
    assert!(ev.delta.changed_fields.is_empty());
    assert_eq!(
        ev.delta.payload,
        Some(json!({
            "handle": "auction-bid-placed",
            "payload": {
                "Amount": "45",
                "customer_id": customer_legacy_id,
            }
        }))
    );
    assert_eq!(
        subscribed.lock().unwrap().as_slice(),
        std::slice::from_ref(ev)
    );

    // 3. Exposed via GET /__lsf/admin/events?since=0.
    let http_events = send_http(&api, "GET", "/__lsf/admin/events?since=0").unwrap();
    assert_eq!(http_events.status, 200);
    let body: Value = serde_json::from_slice(&http_events.body).unwrap();
    assert_eq!(body["lastSeq"], 1);
    assert_eq!(body["truncated"], false);
    assert_eq!(body["events"].as_array().unwrap().len(), 1);
    assert_eq!(body["events"][0]["topic"], "flow/trigger_received");
    assert_eq!(body["events"][0]["gid"], "flow_trigger/auction-bid-placed");
    assert_eq!(
        body["events"][0]["delta"]["payload"]["handle"],
        "auction-bid-placed"
    );
    assert_eq!(
        body["events"][0]["delta"]["payload"]["payload"]["Amount"],
        "45"
    );
    assert!(body["events"][0]["delta"].get("changedFields").is_none());
}

#[test]
fn http_events_endpoint_supports_filters_validation_and_control_routes_gating() {
    let (_store, _clock, api) = event_log_api(EventOptions::default(), true);
    let (other_shop, _) = api.create_shop("second-shop").expect("create second shop");
    let default_product = api.view(None).unwrap().list("Product")[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let other_product = api.view(Some(&other_shop)).unwrap().list("Product")[0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Event 1: default shop products/update
    api.execute(
        &OpContext::all_scopes(),
        update_product_doc(),
        json!({ "id": default_product, "title": "Default Shop Product" })
            .as_object()
            .unwrap()
            .clone(),
    )
    .unwrap();

    // Event 2: second shop products/update
    api.execute(
        &OpContext::all_scopes().with_shop(&other_shop),
        update_product_doc(),
        json!({ "id": other_product, "title": "Second Shop Product" })
            .as_object()
            .unwrap()
            .clone(),
    )
    .unwrap();

    // Event 3: default shop collections/create
    api.execute(
        &OpContext::all_scopes(),
        r#"mutation { collectionCreate(input: { title: "Summer Drop" }) { collection { id } userErrors { message } } }"#,
        Map::new(),
    )
    .unwrap();

    // Filter by shop (short name normalizes to full myshopify.com domain).
    let by_shop = send_http(&api, "GET", "/__lsf/admin/events?since=0&shop=second-shop").unwrap();
    assert_eq!(by_shop.status, 200);
    let by_shop_json: Value = serde_json::from_slice(&by_shop.body).unwrap();
    assert_eq!(by_shop_json["events"].as_array().unwrap().len(), 1);
    assert_eq!(by_shop_json["events"][0]["seq"], 2);
    assert_eq!(by_shop_json["events"][0]["shop"], other_shop);

    // Filter by topic.
    let by_topic = send_http(
        &api,
        "GET",
        "/__lsf/admin/events?since=0&topic=collections%2Fcreate",
    )
    .unwrap();
    assert_eq!(by_topic.status, 200);
    let by_topic_json: Value = serde_json::from_slice(&by_topic.body).unwrap();
    assert_eq!(by_topic_json["events"].as_array().unwrap().len(), 1);
    assert_eq!(by_topic_json["events"][0]["seq"], 3);

    // Limit + since cursor pagination.
    let page1 = send_http(&api, "GET", "/__lsf/admin/events?since=0&limit=2").unwrap();
    assert_eq!(page1.status, 200);
    let page1_json: Value = serde_json::from_slice(&page1.body).unwrap();
    assert_eq!(page1_json["events"].as_array().unwrap().len(), 2);
    assert_eq!(page1_json["lastSeq"], 2);
    assert_eq!(page1_json["truncated"], false);

    let page2 = send_http(&api, "GET", "/__lsf/admin/events?since=2&limit=2").unwrap();
    assert_eq!(page2.status, 200);
    let page2_json: Value = serde_json::from_slice(&page2.body).unwrap();
    assert_eq!(page2_json["events"].as_array().unwrap().len(), 1);
    assert_eq!(page2_json["events"][0]["seq"], 3);
    assert_eq!(page2_json["lastSeq"], 3);

    // Invalid numeric query params return 400.
    for bad in [
        "/__lsf/admin/events?since=abc",
        "/__lsf/admin/events?since=-1",
        "/__lsf/admin/events?limit=notanumber",
        "/__lsf/admin/events?limit=-5",
    ] {
        let resp = send_http(&api, "GET", bad).unwrap();
        assert_eq!(resp.status, 400, "expected 400 for {bad}");
    }

    // Wrong HTTP method returns 405; weird sub-path returns 404.
    assert_eq!(
        send_http(&api, "POST", "/__lsf/admin/events")
            .unwrap()
            .status,
        405
    );
    assert_eq!(
        send_http(&api, "GET", "/__lsf/admin/events/extra")
            .unwrap()
            .status,
        404
    );

    // control_routes: false returns None for /__lsf/admin/events.
    let (_store, _clock, disabled) = event_log_api(EventOptions::default(), false);
    assert!(send_http(&disabled, "GET", "/__lsf/admin/events").is_none());
    assert!(send_http(&disabled, "GET", "/__lsf/admin/events?since=0").is_none());
    assert!(send_http(&disabled, "GET", "/__lsf/admin/events/").is_none());
}

#[cfg(feature = "webhooks")]
#[test]
fn webhook_queueing_and_store_sync_work_through_unified_event_stream_with_zero_threads() {
    let (store, _clock, api) = event_log_api(EventOptions::default(), true);
    api.sync_store(Arc::clone(&store));
    assert_eq!(api.webhooks().deliveries().spawned_workers(), 0);

    // Register a webhook subscription for PRODUCTS_CREATE.
    let sub = api
        .execute(
            &OpContext::all_scopes(),
            r#"mutation { webhookSubscriptionCreate(topic: PRODUCTS_CREATE, webhookSubscription: { uri: "http://127.0.0.1:9/hooks" }) { webhookSubscription { id } userErrors { message } } }"#,
            Map::new(),
        )
        .expect("webhookSubscriptionCreate succeeds");
    assert!(!sub.has_errors(), "{}", sub.body);

    let sync_before = api.store_changes();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_sub = Arc::clone(&seen);
    api.subscribe(move |ev| {
        seen_sub.lock().unwrap().push(ev.topic.clone());
    });

    let created = api
        .execute(
            &OpContext::all_scopes(),
            create_product_doc(),
            json!({ "title": "Webhook + EventLog" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("productCreate succeeds");
    let create_ev = created
        .events
        .iter()
        .find(|ev| ev.topic == "products/create")
        .expect("products/create emitted");
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .any(|topic| topic == "products/create")
    );
    assert!(api.store_changes() > sync_before);

    // Webhook delivery was enqueued through the post-commit stream with the same event ID and
    // zero background threads spawned.
    let deliveries = api.webhooks().deliveries().list(&DeliveryFilter::default());
    assert_eq!(deliveries.len(), 1);
    assert_eq!(deliveries[0].topic, "products/create");
    assert_eq!(deliveries[0].event_id, create_ev.id);
    assert_eq!(deliveries[0].state, DeliveryState::Pending);
    assert_eq!(api.webhooks().deliveries().spawned_workers(), 0);
    assert_eq!(api.webhooks().deliveries().active_workers(), 0);
    assert_eq!(EventCause::child_of(create_ev).depth, 1);
}

#[test]
fn root_bulk_mutation_exceeding_max_cascade_events_succeeds_and_reactive_followup_gets_full_budget()
{
    let bulk_create_doc = r#"
        mutation($id: ID!, $variants: [ProductVariantsBulkInput!]!) {
            productVariantsBulkCreate(productId: $id, variants: $variants) {
                productVariants { id }
                userErrors { field message code }
            }
        }
    "#;

    // 1. Default AdminOptions (max_cascade_events = 256): 300 variants emit > 600 events.
    let (_store, _clock, api) = event_log_api(EventOptions::default(), true);
    let mug_gid = api
        .view(None)
        .unwrap()
        .list("Product")
        .into_iter()
        .find(|product| product["handle"] == "ceramic-mug")
        .expect("demo store has ceramic-mug")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let variants_300: Vec<Value> = (0..300)
        .map(|i| {
            json!({
                "price": "24.00",
                "optionValues": [{ "optionName": "Glaze", "name": format!("Shade {i}") }],
            })
        })
        .collect();
    let bulk = api
        .execute(
            &OpContext::all_scopes(),
            bulk_create_doc,
            json!({ "id": mug_gid, "variants": variants_300 })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("root 300-variant bulk create must not be rejected by max_cascade_events");
    assert!(!bulk.has_errors(), "{}", bulk.body);
    assert_eq!(
        bulk.data().unwrap()["productVariantsBulkCreate"]["userErrors"],
        json!([])
    );
    assert!(
        bulk.events.len() > 256,
        "expected > 256 events from 300 variants, got {}",
        bulk.events.len()
    );
    assert!(bulk.events.iter().all(|ev| ev.cause.depth == 0));

    // A depth-1 reactive follow-up on one of the root bulk events still gets the full cascade
    // budget and succeeds.
    let followup = api
        .execute(
            &OpContext::triggered_by(&bulk.events[0]),
            update_product_doc(),
            json!({ "id": mug_gid, "title": "Post-Bulk Enriched Mug" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("depth-1 reactive follow-up after large root bulk import must succeed");
    assert_eq!(followup.events.len(), 1);
    assert_eq!(followup.events[0].cause.depth, 1);
    assert_eq!(
        followup.events[0].cause.chain_id,
        bulk.events[0].cause.chain_id
    );

    // 2. HTTP POST /admin/api/<version>/graphql.json with 300 variants under default AdminOptions
    //    returns HTTP 200 (not 429).
    let (_store2, _clock2, http_api) = event_log_api(EventOptions::default(), true);
    let mug_gid2 = http_api
        .view(None)
        .unwrap()
        .list("Product")
        .into_iter()
        .find(|product| product["handle"] == "ceramic-mug")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let token = http_api.token(&http_api.default_shop());
    let mut headers = HashMap::new();
    headers.insert("x-shopify-access-token".to_string(), token);
    headers.insert("content-type".to_string(), "application/json".to_string());
    let http_resp = http_api
        .handle(&HttpRequest {
            method: "POST".to_string(),
            path: http_api.graphql_path(),
            query: Vec::new(),
            headers,
            body: serde_json::to_vec(&json!({
                "query": bulk_create_doc,
                "variables": { "id": mug_gid2, "variants": variants_300 },
            }))
            .unwrap(),
        })
        .expect("graphql route handled");
    assert_eq!(http_resp.status, 200);
    let http_body: Value = serde_json::from_slice(&http_resp.body).unwrap();
    assert!(http_body.get("errors").is_none(), "{http_body}");
    assert_eq!(
        http_body["data"]["productVariantsBulkCreate"]["userErrors"],
        json!([])
    );

    // 3. Tight max_cascade_events (5): root batch exceeding 5 succeeds, depth-1 reactive calls
    //    get the full 5-event budget, and reactive overflow rolls back cleanly.
    let (_store3, _clock3, tight_api) = event_log_api(
        EventOptions {
            max_cascade_depth: 8,
            max_cascade_events: 5,
            log_capacity: 1_000,
        },
        true,
    );
    let mug_gid3 = tight_api
        .view(None)
        .unwrap()
        .list("Product")
        .into_iter()
        .find(|product| product["handle"] == "ceramic-mug")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let variants_5: Vec<Value> = (0..5)
        .map(|i| {
            json!({
                "price": "19.00",
                "optionValues": [{ "optionName": "Glaze", "name": format!("Tight {i}") }],
            })
        })
        .collect();
    let tight_root = tight_api
        .execute(
            &OpContext::all_scopes(),
            bulk_create_doc,
            json!({ "id": mug_gid3, "variants": variants_5 })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("root mutation emitting > 5 events succeeds");
    assert!(tight_root.events.len() > 5);

    // Full 5-event reactive budget is still available on that chain.
    let trigger = &tight_root.events[0];
    for step in 1..=5 {
        let res = tight_api
            .execute(
                &OpContext::triggered_by(trigger),
                update_product_doc(),
                json!({ "id": mug_gid3, "title": format!("Reactive Step {step}") })
                    .as_object()
                    .unwrap()
                    .clone(),
            )
            .unwrap_or_else(|err| panic!("reactive step {step} of 5 must succeed: {err}"));
        assert_eq!(res.events.len(), 1);
    }
    let overflow = tight_api
        .execute(
            &OpContext::triggered_by(trigger),
            update_product_doc(),
            json!({ "id": mug_gid3, "title": "Should Reject Step 6" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect_err("6th reactive event must fail");
    assert_eq!(
        overflow,
        ExecuteError::CascadeEventsExceeded { count: 5, limit: 5 }
    );
    assert_eq!(
        tight_api.view(None).unwrap().get(&mug_gid3).unwrap()["title"],
        json!("Reactive Step 5")
    );
}

#[test]
fn reentrant_subscriber_delivers_strictly_increasing_seq_to_all_subscribers_and_webhooks() {
    let (_store, _clock, api) = event_log_api(EventOptions::default(), true);
    let api = Arc::new(api);

    #[cfg(feature = "webhooks")]
    {
        let sub_resp = api
            .execute(
                &OpContext::all_scopes(),
                r#"mutation { webhookSubscriptionCreate(topic: PRODUCTS_UPDATE, webhookSubscription: { uri: "http://127.0.0.1:9/hooks" }) { webhookSubscription { id } userErrors { message } } }"#,
                Map::new(),
            )
            .expect("webhookSubscriptionCreate succeeds");
        assert!(!sub_resp.has_errors(), "{}", sub_resp.body);
    }

    let gid = api.view(None).unwrap().list("Product")[0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let seen_a = Arc::new(Mutex::new(Vec::<u64>::new()));
    let seen_b = Arc::new(Mutex::new(Vec::<u64>::new()));

    let api_a = Arc::clone(&api);
    let seen_a_cb = Arc::clone(&seen_a);
    api.subscribe(move |ev| {
        seen_a_cb.lock().unwrap().push(ev.seq);
        if ev.seq == 1 {
            let nested = api_a
                .execute(
                    &OpContext::triggered_by(ev),
                    update_product_doc(),
                    json!({ "id": ev.gid, "title": "Nested Update Seq 2" })
                        .as_object()
                        .unwrap()
                        .clone(),
                )
                .expect("re-entrant reactive execute succeeds");
            assert_eq!(nested.events.len(), 1);
            assert_eq!(nested.events[0].seq, 2);
        }
    });

    let seen_b_cb = Arc::clone(&seen_b);
    api.subscribe(move |ev| {
        seen_b_cb.lock().unwrap().push(ev.seq);
    });

    let root = api
        .execute(
            &OpContext::all_scopes(),
            update_product_doc(),
            json!({ "id": gid, "title": "Root Update Seq 1" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("root update succeeds");
    assert_eq!(root.events.len(), 1);
    assert_eq!(root.events[0].seq, 1);

    // Both subscribers must receive [1, 2] in exact order (never [2, 1]).
    assert_eq!(*seen_a.lock().unwrap(), vec![1, 2]);
    assert_eq!(*seen_b.lock().unwrap(), vec![1, 2]);

    // Webhooks must also be queued in exact [seq 1, seq 2] order.
    let logged = api.events_since(0, &EventFilter::default()).events;
    assert_eq!(logged.len(), 2);
    #[cfg(feature = "webhooks")]
    {
        let deliveries = api.webhooks().deliveries().list(&DeliveryFilter::default());
        assert_eq!(deliveries.len(), 2);
        assert_eq!(deliveries[0].event_id, logged[0].id);
        assert_eq!(deliveries[1].event_id, logged[1].id);
    }
}

#[test]
fn concurrent_mutations_deliver_strictly_increasing_seq_to_all_subscribers_and_webhooks() {
    use std::sync::Barrier;
    use std::time::Duration;

    let (_store, _clock, api) = event_log_api(EventOptions::default(), true);
    let api = Arc::new(api);

    #[cfg(feature = "webhooks")]
    {
        let sub_resp = api
            .execute(
                &OpContext::all_scopes(),
                r#"mutation { webhookSubscriptionCreate(topic: PRODUCTS_UPDATE, webhookSubscription: { uri: "http://127.0.0.1:9/hooks" }) { webhookSubscription { id } userErrors { message } } }"#,
                Map::new(),
            )
            .expect("webhookSubscriptionCreate succeeds");
        assert!(!sub_resp.has_errors(), "{}", sub_resp.body);
    }

    let products: Vec<String> = api
        .view(None)
        .unwrap()
        .list("Product")
        .into_iter()
        .map(|p| p["id"].as_str().unwrap().to_string())
        .collect();
    assert!(!products.is_empty());

    let seen_slow = Arc::new(Mutex::new(Vec::<u64>::new()));
    let seen_fast = Arc::new(Mutex::new(Vec::<u64>::new()));

    let slow_cb = Arc::clone(&seen_slow);
    api.subscribe(move |ev| {
        if ev.seq % 2 == 1 {
            std::thread::sleep(Duration::from_millis(1));
        }
        slow_cb.lock().unwrap().push(ev.seq);
    });

    let fast_cb = Arc::clone(&seen_fast);
    api.subscribe(move |ev| {
        fast_cb.lock().unwrap().push(ev.seq);
    });

    let threads = 4usize;
    let per_thread = 20usize;
    let total = (threads * per_thread) as u64;
    let barrier = Arc::new(Barrier::new(threads));
    let mut handles = Vec::with_capacity(threads);

    for t in 0..threads {
        let api = Arc::clone(&api);
        let barrier = Arc::clone(&barrier);
        let gid = products[t % products.len()].clone();
        handles.push(std::thread::spawn(move || {
            barrier.wait();
            for i in 0..per_thread {
                let res = api
                    .execute(
                        &OpContext::all_scopes(),
                        update_product_doc(),
                        json!({ "id": gid, "title": format!("T{t}-M{i}") })
                            .as_object()
                            .unwrap()
                            .clone(),
                    )
                    .expect("concurrent update succeeds");
                assert_eq!(res.events.len(), 1);
            }
        }));
    }

    for handle in handles {
        handle.join().expect("worker thread finished cleanly");
    }

    let expected: Vec<u64> = (1..=total).collect();
    assert_eq!(*seen_slow.lock().unwrap(), expected);
    assert_eq!(*seen_fast.lock().unwrap(), expected);

    // Webhook deliveries must also follow the exact monotonic event sequence with zero inversions.
    let logged = api.events_since(0, &EventFilter::default()).events;
    assert_eq!(logged.len(), total as usize);
    #[cfg(feature = "webhooks")]
    {
        let deliveries = api.webhooks().deliveries().list(&DeliveryFilter::default());
        assert_eq!(deliveries.len(), total as usize);
        for (delivery, event) in deliveries.iter().zip(&logged) {
            assert_eq!(delivery.event_id, event.id);
        }
    }
}

#[test]
fn concurrent_auth_effects_and_reentrant_subscribers_preserve_order_without_deadlock() {
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicBool, Ordering};

    let app = lsf_admin::AdminApp::load(&support::fixture("platform-app"))
        .expect("platform fixture loads");
    let store = Store::demo();
    let clock = AdminClock::frozen(Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap());
    let api = Arc::new(AdminApi::new(
        &store,
        AdminOptions {
            app: Some(app),
            client_secret: "auth-effect-secret".to_string(),
            throttle: ThrottleSetting::Off,
            token_seed: Some(7),
            id_seed: Some(99),
            clock: Some(clock),
            ..AdminOptions::default()
        },
    ));
    let mut install_headers = HashMap::new();
    install_headers.insert("content-type".to_string(), "application/json".to_string());
    let installed = api
        .handle(&HttpRequest {
            method: "POST".to_string(),
            path: "/__lsf/admin/install".to_string(),
            query: Vec::new(),
            headers: install_headers,
            body: br#"{"scopes": "read_products,write_products,write_customers,read_discounts"}"#
                .to_vec(),
        })
        .expect("install route handled");
    assert_eq!(installed.status, 200);

    let (other_shop, _) = api.create_shop("concurrent-other").expect("second shop");
    let other_gid = api.view(Some(&other_shop)).unwrap().list("Product")[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let default_token = api.token(&api.default_shop());

    let seq_before = api.events_since(0, &EventFilter::default()).last_seq;
    let seen = Arc::new(Mutex::new(Vec::<u64>::new()));
    let scopes_update_seen = Arc::new(AtomicBool::new(false));
    let seen_cb = Arc::clone(&seen);
    let scopes_flag_cb = Arc::clone(&scopes_update_seen);
    let api_cb = Arc::clone(&api);
    let token_cb = default_token.clone();
    api.subscribe(move |ev| {
        seen_cb.lock().unwrap().push(ev.seq);
        if ev.topic == "app/scopes_update" {
            scopes_flag_cb.store(true, Ordering::SeqCst);
            // Re-entrant token-authenticated query against the shop whose auth effect just
            // settled must not deadlock and must observe the settled tokens.
            let res = api_cb
                .execute(
                    &OpContext::with_token(&token_cb),
                    "{ currentAppInstallation { accessScopes { handle } } }",
                    Map::new(),
                )
                .expect("re-entrant query after auth effect succeeds");
            assert!(!res.has_errors(), "{}", res.body);
        }
    });

    let barrier = Arc::new(Barrier::new(2));
    let api1 = Arc::clone(&api);
    let b1 = Arc::clone(&barrier);
    let t1 = std::thread::spawn(move || {
        b1.wait();
        let res = api1
            .execute(
                &OpContext::with_token(&default_token),
                r#"mutation { appRevokeAccessScopes(scopes: ["write_customers"]) { revoked { handle } userErrors { message } } }"#,
                Map::new(),
            )
            .expect("appRevokeAccessScopes succeeds");
        assert!(!res.has_errors(), "{}", res.body);
        assert_eq!(
            res.data().unwrap()["appRevokeAccessScopes"]["userErrors"],
            json!([])
        );
        assert_eq!(
            res.data().unwrap()["appRevokeAccessScopes"]["revoked"],
            json!([{"handle": "write_customers"}])
        );
    });

    let api2 = Arc::clone(&api);
    let b2 = Arc::clone(&barrier);
    let other_shop_2 = other_shop.clone();
    let t2 = std::thread::spawn(move || {
        b2.wait();
        for i in 0..10 {
            let res = api2
                .execute(
                    &OpContext::all_scopes().with_shop(&other_shop_2),
                    update_product_doc(),
                    json!({ "id": other_gid, "title": format!("Other {i}") })
                        .as_object()
                        .unwrap()
                        .clone(),
                )
                .expect("concurrent second-shop update succeeds");
            assert_eq!(res.events.len(), 1);
        }
    });

    t1.join().expect("auth-effect thread finished");
    t2.join().expect("second-shop thread finished");

    assert!(
        scopes_update_seen.load(Ordering::SeqCst),
        "subscriber must have observed app/scopes_update"
    );
    let observed = seen.lock().unwrap().clone();
    let logged_seqs: Vec<u64> = api
        .events_since(seq_before, &EventFilter::default())
        .events
        .into_iter()
        .map(|ev| ev.seq)
        .collect();
    assert!(observed.len() >= 11, "{observed:?}");
    assert_eq!(observed, logged_seqs);
    assert!(
        observed.windows(2).all(|w| w[0] + 1 == w[1]),
        "{observed:?}"
    );
    let scopes = api
        .installed_scopes(&api.default_shop())
        .expect("app installed");
    assert!(!scopes.iter().any(|scope| scope == "write_customers"));
}

#[test]
fn panicking_subscriber_does_not_drop_webhooks_later_subscribers_or_subsequent_events() {
    let (_store, _clock, api) = event_log_api(EventOptions::default(), true);

    #[cfg(feature = "webhooks")]
    {
        let sub_resp = api
            .execute(
                &OpContext::all_scopes(),
                r#"mutation { webhookSubscriptionCreate(topic: PRODUCTS_UPDATE, webhookSubscription: { uri: "http://127.0.0.1:9/hooks" }) { webhookSubscription { id } userErrors { message } } }"#,
                Map::new(),
            )
            .expect("webhookSubscriptionCreate succeeds");
        assert!(!sub_resp.has_errors(), "{}", sub_resp.body);
    }

    let gid = api.view(None).unwrap().list("Product")[0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Subscriber A panics on seq 1.
    api.subscribe(|ev| {
        if ev.seq == 1 {
            panic!("simulated subscriber panic on seq 1");
        }
    });

    // Subscriber B must still receive both seq 1 and seq 2.
    let seen_b = Arc::new(Mutex::new(Vec::<u64>::new()));
    let seen_b_cb = Arc::clone(&seen_b);
    api.subscribe(move |ev| {
        seen_b_cb.lock().unwrap().push(ev.seq);
    });

    let first = api
        .execute(
            &OpContext::all_scopes(),
            update_product_doc(),
            json!({ "id": gid, "title": "Panic Test 1" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("first mutation succeeds despite panicking subscriber");
    assert_eq!(first.events.len(), 1);
    assert_eq!(first.events[0].seq, 1);

    let second = api
        .execute(
            &OpContext::all_scopes(),
            update_product_doc(),
            json!({ "id": gid, "title": "Panic Test 2" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("second mutation succeeds after earlier subscriber panic");
    assert_eq!(second.events.len(), 1);
    assert_eq!(second.events[0].seq, 2);

    assert_eq!(*seen_b.lock().unwrap(), vec![1, 2]);

    #[cfg(feature = "webhooks")]
    {
        let deliveries = api.webhooks().deliveries().list(&DeliveryFilter::default());
        assert_eq!(deliveries.len(), 2);
        assert_eq!(deliveries[0].event_id, first.events[0].id);
        assert_eq!(deliveries[1].event_id, second.events[0].id);
    }
}
