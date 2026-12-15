//! End-to-end embedder tests for `lsf-admin`: explicit clock and `tick` helpers, silent
//! `load_fixture`, `reset`, and reactive cascade isolation from due clock ticks.

use std::sync::{Arc, Mutex};

use chrono::{Duration, TimeZone, Utc};
use lsf_admin::throttle::Plan;
#[cfg(feature = "webhooks")]
use lsf_admin::webhooks::DeliveryFilter;
use lsf_admin::{
    AdminApi, AdminClock, AdminError, AdminEvent, AdminOptions, EventFilter, EventOptions,
    ExecuteError, Fixture, HttpRequest, OpContext, OutboxChannel, ThrottleSetting,
};
use lsf_core::Store;
use serde_json::{Map, Value, json};

fn frozen_start() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap()
}

fn embedder_api(
    start: chrono::DateTime<Utc>,
    throttle: ThrottleSetting,
    events: EventOptions,
) -> (Arc<Store>, AdminClock, AdminApi) {
    let store = Arc::new(Store::demo());
    let clock = AdminClock::frozen(start);
    let api = AdminApi::new(
        &store,
        AdminOptions {
            client_secret: "embedder-secret".to_string(),
            throttle,
            token_seed: Some(7),
            id_seed: Some(42),
            clock: Some(clock.clone()),
            control_routes: false,
            events,
            ..AdminOptions::default()
        },
    );
    (store, clock, api)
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

fn numeric_gid(gid: &str) -> u64 {
    gid.rsplit('/')
        .next()
        .expect("GID has trailing numeric segment")
        .parse()
        .expect("GID segment is numeric")
}

#[test]
fn load_fixture_preserves_gids_and_timestamps_updates_indexes_refreshes_sync_and_emits_zero_events()
{
    let start = frozen_start();
    let (store, _clock, api) = embedder_api(start, ThrottleSetting::Off, EventOptions::default());
    api.sync_store(Arc::clone(&store));

    // Register a GraphQL webhook subscription so we also verify zero webhook deliveries.
    #[cfg(feature = "webhooks")]
    {
        let sub = api
            .execute(
                &OpContext::all_scopes(),
                r#"mutation {
                    webhookSubscriptionCreate(
                        topic: PRODUCTS_CREATE,
                        webhookSubscription: { uri: "http://127.0.0.1:9/hooks" }
                    ) {
                        webhookSubscription { id }
                        userErrors { message }
                    }
                }"#,
                Map::new(),
            )
            .expect("webhookSubscriptionCreate succeeds");
        assert!(!sub.has_errors(), "{}", sub.body);
    }

    let seen = Arc::new(Mutex::new(Vec::<AdminEvent>::new()));
    let seen_cb = Arc::clone(&seen);
    api.subscribe(move |ev| seen_cb.lock().unwrap().push(ev.clone()));

    let before_changes = api.store_changes();
    let before_last_seq = api.events_since(0, &EventFilter::default()).last_seq;
    let fixture_time = Utc.with_ymd_and_hms(2026, 8, 15, 9, 30, 0).unwrap();

    let report = api
        .load_fixture(
            None,
            Fixture::new(vec![json!({
                "__typename": "Product",
                "id": "gid://shopify/Product/999000",
                "title": "Fixture Jacket",
                "handle": "fixture-jacket",
                "status": "ACTIVE",
                "createdAt": "2020-01-02T03:04:05Z",
                "updatedAt": "2021-06-07T08:09:10Z",
            })])
            .with_clock(AdminClock::frozen(fixture_time)),
        )
        .expect("load_fixture succeeds");

    assert_eq!(report.loaded, 1);
    assert_eq!(report.now, fixture_time);
    assert_eq!(api.now(None).unwrap(), fixture_time);
    assert_eq!(api.clock().now(), fixture_time);

    // Exact GID, createdAt, and updatedAt are preserved verbatim.
    let view = api.view(None).unwrap();
    let loaded = view
        .get("gid://shopify/Product/999000")
        .expect("fixture product is stored under exact GID");
    assert_eq!(loaded["id"], "gid://shopify/Product/999000");
    assert_eq!(loaded["title"], "Fixture Jacket");
    assert_eq!(loaded["createdAt"], "2020-01-02T03:04:05Z");
    assert_eq!(loaded["updatedAt"], "2021-06-07T08:09:10Z");

    // Field indexes (handle lookup) reflect the loaded record immediately.
    let queried = view
        .query(
            r#"{
                productByIdentifier(identifier: { handle: "fixture-jacket" }) {
                    id
                    title
                    handle
                    createdAt
                    updatedAt
                }
            }"#,
            Map::new(),
        )
        .expect("handle query succeeds");
    assert_eq!(
        queried["data"]["productByIdentifier"],
        json!({
            "id": "gid://shopify/Product/999000",
            "title": "Fixture Jacket",
            "handle": "fixture-jacket",
            "createdAt": "2020-01-02T03:04:05Z",
            "updatedAt": "2021-06-07T08:09:10Z",
        })
    );

    // Zero events emitted to EventLog, subscribers, or webhooks.
    let page = api.events_since(0, &EventFilter::default());
    assert_eq!(page.last_seq, before_last_seq);
    assert!(page.events.is_empty());
    assert!(seen.lock().unwrap().is_empty());
    #[cfg(feature = "webhooks")]
    assert!(
        api.webhooks()
            .deliveries()
            .list(&DeliveryFilter::default())
            .is_empty()
    );

    // StoreSync counter incremented so storefront/checkout views see the fixture immediately.
    assert!(api.store_changes() > before_changes);
}

#[test]
fn load_fixture_rejects_malformed_records_atomically_without_partial_writes() {
    let start = frozen_start();
    let (store, _clock, api) = embedder_api(start, ThrottleSetting::Off, EventOptions::default());
    api.sync_store(Arc::clone(&store));

    let view = api.view(None).unwrap();
    let before_count = view.record_count();
    let before_changes = api.store_changes();

    let bad_cases = [
        // 3rd record missing __typename
        vec![
            json!({"__typename": "Product", "id": "gid://shopify/Product/777001", "title": "One"}),
            json!({"__typename": "Product", "id": "gid://shopify/Product/777002", "title": "Two"}),
            json!({"id": "gid://shopify/Product/777003", "title": "Missing Type"}),
        ],
        // 3rd record has empty id
        vec![
            json!({"__typename": "Product", "id": "gid://shopify/Product/777001", "title": "One"}),
            json!({"__typename": "Product", "id": "gid://shopify/Product/777002", "title": "Two"}),
            json!({"__typename": "Product", "id": "   ", "title": "Blank Id"}),
        ],
        // 3rd record is not a JSON object
        vec![
            json!({"__typename": "Product", "id": "gid://shopify/Product/777001", "title": "One"}),
            json!({"__typename": "Product", "id": "gid://shopify/Product/777002", "title": "Two"}),
            json!("not-an-object"),
        ],
        // 3rd record has an overflowing numeric GID suffix (u64::MAX)
        vec![
            json!({"__typename": "Product", "id": "gid://shopify/Product/777001", "title": "One"}),
            json!({"__typename": "Product", "id": "gid://shopify/Product/777002", "title": "Two"}),
            json!({
                "__typename": "Product",
                "id": "gid://shopify/Product/18446744073709551615",
                "title": "Max U64",
            }),
        ],
        // 3rd record has numeric GID suffix equal to 2^53 (at the rejection bound)
        vec![
            json!({"__typename": "Product", "id": "gid://shopify/Product/777001", "title": "One"}),
            json!({"__typename": "Product", "id": "gid://shopify/Product/777002", "title": "Two"}),
            json!({
                "__typename": "Product",
                "id": format!("gid://shopify/Product/{}", 1u64 << 53),
                "title": "At Bound",
            }),
        ],
        // 3rd record has numeric GID suffix exceeding u64::MAX
        vec![
            json!({"__typename": "Product", "id": "gid://shopify/Product/777001", "title": "One"}),
            json!({"__typename": "Product", "id": "gid://shopify/Product/777002", "title": "Two"}),
            json!({
                "__typename": "Product",
                "id": "gid://shopify/Product/18446744073709551616",
                "title": "Past U64",
            }),
        ],
        // Duplicate id within the same batch
        vec![
            json!({"__typename": "Product", "id": "gid://shopify/Product/777001", "title": "One"}),
            json!({"__typename": "Product", "id": "gid://shopify/Product/777002", "title": "Two"}),
            json!({"__typename": "Product", "id": "gid://shopify/Product/777001", "title": "Dup"}),
        ],
    ];

    for records in bad_cases {
        let err = api
            .load_fixture(
                None,
                Fixture::new(records).with_clock(AdminClock::frozen(start + Duration::days(5))),
            )
            .expect_err("malformed fixture must fail");
        assert!(matches!(err, AdminError::InvalidFixture(_)), "{err:?}");
        assert!(!view.contains("gid://shopify/Product/777001"));
        assert!(!view.contains("gid://shopify/Product/777002"));
        assert_eq!(view.record_count(), before_count);
        assert_eq!(api.now(None).unwrap(), start);
        assert_eq!(api.store_changes(), before_changes);
    }

    assert_eq!(
        api.load_fixture(Some("missing.myshopify.com"), Fixture::default()),
        Err(AdminError::ShopNotFound(
            "missing.myshopify.com".to_string()
        ))
    );
}

#[test]
fn product_create_after_load_fixture_advances_id_counters_without_collision() {
    let start = frozen_start();
    let (_store, _clock, api) = embedder_api(start, ThrottleSetting::Off, EventOptions::default());

    // First check a moderate fixture GID (999000) and a very large GID above 13-digit stable_id.
    let high_id = 9_999_999_999_000u64;
    api.load_fixture(
        None,
        Fixture::new(vec![
            json!({
                "__typename": "Product",
                "id": "gid://shopify/Product/999000",
                "title": "Fixture Low",
                "handle": "fixture-low",
                "status": "ACTIVE",
            }),
            json!({
                "__typename": "Product",
                "id": format!("gid://shopify/Product/{high_id}"),
                "title": "Fixture High",
                "handle": "fixture-high",
                "status": "ACTIVE",
            }),
        ]),
    )
    .expect("load_fixture succeeds");

    let created = api
        .execute(
            &OpContext::all_scopes(),
            create_product_doc(),
            json!({ "title": "Post Fixture Product" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("productCreate succeeds");
    assert!(!created.has_errors(), "{}", created.body);
    let new_gid = created.data().unwrap()["productCreate"]["product"]["id"]
        .as_str()
        .unwrap();
    let new_num = numeric_gid(new_gid);
    assert!(
        new_num > 999_000 && new_num > high_id,
        "generated ID {new_gid} must be strictly greater than loaded fixture GIDs"
    );
}

#[test]
fn clock_and_tick_helpers_fire_payment_schedules_due_and_customers_redact() {
    let start = frozen_start();
    let (store, _clock, api) = embedder_api(
        start,
        ThrottleSetting::Plan(Plan::LEGACY),
        EventOptions::default(),
    );
    api.sync_store(Arc::clone(&store));
    assert_eq!(api.now(None).unwrap(), start);

    // 1. Create a pending order with Net 30 payment terms (due at start + 30d).
    let draft = api
        .execute(
            &OpContext::all_scopes().with_throttle(false),
            r#"mutation {
                draftOrderCreate(input: {
                    email: "terms@example.com",
                    lineItems: [{ title: "Custom Crate", originalUnitPrice: "120.00", quantity: 1 }]
                }) {
                    draftOrder { id }
                    userErrors { message }
                }
            }"#,
            Map::new(),
        )
        .expect("draftOrderCreate succeeds");
    assert!(!draft.has_errors(), "{}", draft.body);
    let draft_id = draft.data().unwrap()["draftOrderCreate"]["draftOrder"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let completed = api
        .execute(
            &OpContext::all_scopes().with_throttle(false),
            r#"mutation($id: ID!) {
                draftOrderComplete(id: $id, paymentPending: true) {
                    draftOrder { order { id } }
                    userErrors { message }
                }
            }"#,
            json!({ "id": draft_id }).as_object().unwrap().clone(),
        )
        .expect("draftOrderComplete succeeds");
    assert!(!completed.has_errors(), "{}", completed.body);
    let order_id = completed.data().unwrap()["draftOrderComplete"]["draftOrder"]["order"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let terms = api
        .execute(
            &OpContext::all_scopes().with_throttle(false),
            r#"mutation($id: ID!) {
                paymentTermsCreate(
                    referenceId: $id,
                    paymentTermsAttributes: {
                        paymentTermsTemplateId: "gid://shopify/PaymentTermsTemplate/4"
                    }
                ) {
                    paymentTerms {
                        id
                        paymentSchedules(first: 1) { nodes { id dueAt } }
                    }
                    userErrors { field message }
                }
            }"#,
            json!({ "id": order_id }).as_object().unwrap().clone(),
        )
        .expect("paymentTermsCreate succeeds");
    assert!(!terms.has_errors(), "{}", terms.body);
    let schedule_id =
        terms.data().unwrap()["paymentTermsCreate"]["paymentTerms"]["paymentSchedules"]["nodes"][0]
            ["id"]
            .as_str()
            .unwrap()
            .to_string();

    // 2. Request data erasure for a customer with an email (due after 10 days).
    let customer_id = api
        .view(None)
        .unwrap()
        .list("Customer")
        .into_iter()
        .find(|customer| customer["email"].is_string())
        .and_then(|customer| customer["id"].as_str().map(str::to_string))
        .expect("demo store has a customer with an email");
    let erasure = api
        .execute(
            &OpContext::all_scopes().with_throttle(false),
            "mutation($id: ID!) { customerRequestDataErasure(customerId: $id) { customerId userErrors { message } } }",
            json!({ "id": customer_id }).as_object().unwrap().clone(),
        )
        .expect("customerRequestDataErasure succeeds");
    assert!(!erasure.has_errors(), "{}", erasure.body);

    // Subscribe to capture all tick events post-commit.
    let observed = Arc::new(Mutex::new(Vec::<AdminEvent>::new()));
    let observed_cb = Arc::clone(&observed);
    api.subscribe(move |ev| observed_cb.lock().unwrap().push(ev.clone()));

    let cursor_before_ticks = api.events_since(0, &EventFilter::default()).last_seq;

    // Drain throttle bucket to verify advance_clock refills it through synchronized AdminClock.
    let throttle_key = lsf_admin::throttle::key(&api.default_shop(), api.client_id());
    api.throttle().admit(&throttle_key, 1000).unwrap();
    assert!(api.throttle().admit(&throttle_key, 50).is_err());

    // Advance 5 days: neither erasure (10d) nor Net 30 payment schedule (30d) is due yet.
    let day5 = api
        .advance_clock(None, Duration::days(5))
        .expect("advance_clock 5d succeeds");
    assert_eq!(day5.now, start + Duration::days(5));
    assert!(day5.events.is_empty());
    assert!(day5.erased_customer_ids.is_empty());
    assert_eq!(day5.deleted_checkouts, 0);
    assert!(
        api.throttle().admit(&throttle_key, 50).is_ok(),
        "advancing default shop clock refills throttle bucket"
    );

    // Advance 6 more days (total 11d): customer data erasure fires customers/redact.
    let day11 = api
        .advance_clock(None, Duration::days(6))
        .expect("advance_clock 6d succeeds");
    assert_eq!(day11.now, start + Duration::days(11));
    assert_eq!(day11.erased_customer_ids, vec![customer_id.clone()]);
    assert!(
        day11.events.iter().any(|ev| ev.topic == "customers/redact"
            && ev.gid == customer_id
            && ev.cause.depth == 0),
        "expected customers/redact in TickReport: {:?}",
        day11.events
    );
    assert_eq!(
        api.view(None).unwrap().get(&customer_id).unwrap()["email"],
        Value::Null
    );

    // Set clock to start + 31 days: payment_schedules/due fires.
    let day31 = api
        .set_clock(None, start + Duration::days(31))
        .expect("set_clock 31d succeeds");
    assert_eq!(day31.now, start + Duration::days(31));
    assert_eq!(api.now(None).unwrap(), start + Duration::days(31));
    assert_eq!(api.clock().now(), start + Duration::days(31));
    assert!(
        day31.events.iter().any(|ev| {
            ev.topic == "payment_schedules/due" && ev.gid == schedule_id && ev.cause.depth == 0
        }),
        "expected payment_schedules/due in TickReport: {:?}",
        day31.events
    );

    // Explicit tick at the same instant is idempotent.
    let again = api.tick(None).expect("tick succeeds");
    assert_eq!(again.now, start + Duration::days(31));
    assert!(again.events.is_empty());
    assert!(again.erased_customer_ids.is_empty());
    assert_eq!(again.deleted_checkouts, 0);

    // Verify both events landed in EventLog and subscribers in monotonic seq order.
    let logged = api
        .events_since(cursor_before_ticks, &EventFilter::default())
        .events;
    let sub_events = observed.lock().unwrap().clone();
    assert_eq!(sub_events, logged);
    let topics: Vec<&str> = logged.iter().map(|ev| ev.topic.as_str()).collect();
    assert!(topics.contains(&"customers/redact"), "{topics:?}");
    assert!(topics.contains(&"payment_schedules/due"), "{topics:?}");

    // Secondary shop clock stays isolated from default shop and AdminClock.
    let (other_shop, _) = api.create_shop("isolated-clock").unwrap();
    let other_target = Utc.with_ymd_and_hms(2028, 1, 1, 0, 0, 0).unwrap();
    let other_report = api
        .set_clock(Some(&other_shop), other_target)
        .expect("secondary shop set_clock succeeds");
    assert_eq!(other_report.now, other_target);
    assert_eq!(api.now(Some(&other_shop)).unwrap(), other_target);
    assert_eq!(api.now(None).unwrap(), start + Duration::days(31));
    assert_eq!(api.clock().now(), start + Duration::days(31));

    // Unknown shop and out-of-range clock return clean errors.
    assert_eq!(
        api.now(Some("missing.myshopify.com")),
        Err(AdminError::ShopNotFound(
            "missing.myshopify.com".to_string()
        ))
    );
    assert!(matches!(
        api.advance_clock(None, Duration::days(4_000_000)),
        Err(AdminError::InvalidClock(_))
    ));
}

#[test]
fn due_clock_tick_before_reactive_execute_commits_as_root_without_consuming_cascade_budget() {
    let start = frozen_start();
    let (_store, clock, api) = embedder_api(
        start,
        ThrottleSetting::Off,
        EventOptions {
            max_cascade_depth: 8,
            max_cascade_events: 1,
            log_capacity: 100,
        },
    );

    let view = api.view(None).unwrap();
    let products = view.list("Product");
    let product_a = products[0]["id"].as_str().unwrap().to_string();
    let product_b = products[1]["id"].as_str().unwrap().to_string();
    let original_title_b = products[1]["title"].as_str().unwrap().to_string();

    let customers_with_email: Vec<String> = view
        .list("Customer")
        .into_iter()
        .filter(|customer| customer["email"].is_string())
        .filter_map(|customer| customer["id"].as_str().map(str::to_string))
        .collect();
    assert!(
        customers_with_email.len() >= 2,
        "demo store needs at least 2 customers with emails"
    );
    let customer_1 = customers_with_email[0].clone();
    let customer_2 = customers_with_email[1].clone();

    // Request data erasure on customer 1 (becomes due after 10 days).
    let req1 = api
        .execute(
            &OpContext::all_scopes(),
            "mutation($id: ID!) { customerRequestDataErasure(customerId: $id) { customerId userErrors { message } } }",
            json!({ "id": customer_1 }).as_object().unwrap().clone(),
        )
        .expect("erasure request 1 succeeds");
    assert!(!req1.has_errors(), "{}", req1.body);

    // Emit a root event to anchor a reactive chain with tight max_cascade_events = 1.
    let root = api
        .execute(
            &OpContext::all_scopes(),
            update_product_doc(),
            json!({ "id": product_a, "title": "Root Trigger" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("root update succeeds");
    assert_eq!(root.events.len(), 1);
    let root_ev = root.events[0].clone();

    let seen = Arc::new(Mutex::new(Vec::<AdminEvent>::new()));
    let seen_cb = Arc::clone(&seen);
    api.subscribe(move |ev| seen_cb.lock().unwrap().push(ev.clone()));

    // Move the clock 11 days forward without ticking so customer 1's erasure is due on the next
    // execute() call.
    clock.advance(Duration::days(11));

    // A 1-event reactive update MUST succeed: the due erasure commits first as a root batch
    // (cause depth 0) and must NOT be billed to the reactive chain's 1-event cascade budget.
    let reactive = api
        .execute(
            &OpContext::triggered_by(&root_ev),
            update_product_doc(),
            json!({ "id": product_a, "title": "Reactive Success" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("1-event reactive update must succeed even when a clock tick is due");
    assert!(!reactive.has_errors(), "{}", reactive.body);
    assert_eq!(reactive.events.len(), 1);
    assert_eq!(reactive.events[0].topic, "products/update");
    assert_eq!(reactive.events[0].cause.depth, 1);
    assert_eq!(reactive.events[0].cause.chain_id, root_ev.cause.chain_id);
    assert_eq!(view.get(&customer_1).unwrap()["email"], Value::Null);
    assert_eq!(view.get(&product_a).unwrap()["title"], "Reactive Success");

    let seen_after_ok = seen.lock().unwrap().clone();
    assert_eq!(seen_after_ok.len(), 3, "{seen_after_ok:?}");
    assert_eq!(seen_after_ok[0].topic, "customers/update");
    assert_eq!(seen_after_ok[0].gid, customer_1);
    assert_eq!(seen_after_ok[0].cause.depth, 0);
    assert_eq!(seen_after_ok[0].cause.parent_seq, None);
    assert_eq!(seen_after_ok[1].topic, "customers/redact");
    assert_eq!(seen_after_ok[1].gid, customer_1);
    assert_eq!(seen_after_ok[1].cause.depth, 0);
    assert_eq!(seen_after_ok[1].cause.parent_seq, None);
    assert_eq!(
        seen_after_ok[1].cause.chain_id,
        seen_after_ok[0].cause.chain_id
    );
    assert_eq!(seen_after_ok[2].topic, "products/update");
    assert_eq!(seen_after_ok[2].seq, seen_after_ok[1].seq + 1);
    assert_eq!(seen_after_ok[2].cause.depth, 1);
    assert_eq!(seen_after_ok[2].cause.chain_id, root_ev.cause.chain_id);

    // Part 2: When a reactive mutation overflows max_cascade_events and rolls back, a due clock
    // tick must NOT be rolled back and MUST still be drained to subscribers and EventLog.
    let req2 = api
        .execute(
            &OpContext::all_scopes(),
            "mutation($id: ID!) { customerRequestDataErasure(customerId: $id) { customerId userErrors { message } } }",
            json!({ "id": customer_2 }).as_object().unwrap().clone(),
        )
        .expect("erasure request 2 succeeds");
    assert!(!req2.has_errors(), "{}", req2.body);

    let root2 = api
        .execute(
            &OpContext::all_scopes(),
            update_product_doc(),
            json!({ "id": product_a, "title": "Second Root" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("second root update succeeds");
    let root2_ev = root2.events[0].clone();

    clock.advance(Duration::days(11));

    let two_updates = r#"
        mutation($a: ID!, $b: ID!) {
            a: productUpdate(product: { id: $a, title: "Rolled Back A" }) { product { id } }
            b: productUpdate(product: { id: $b, title: "Rolled Back B" }) { product { id } }
        }
    "#;
    let err = api
        .execute(
            &OpContext::triggered_by(&root2_ev),
            two_updates,
            json!({ "a": product_a, "b": product_b })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect_err("2-event reactive mutation must overflow budget 1");
    assert_eq!(
        err,
        ExecuteError::CascadeEventsExceeded { count: 2, limit: 1 }
    );

    // Reactive mutations rolled back, while the due erasure committed and drained immediately.
    assert_eq!(view.get(&product_a).unwrap()["title"], "Second Root");
    assert_eq!(view.get(&product_b).unwrap()["title"], original_title_b);
    assert_eq!(view.get(&customer_2).unwrap()["email"], Value::Null);
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .any(|ev| ev.topic == "customers/redact"
                && ev.gid == customer_2
                && ev.cause.depth == 0),
        "due tick event must still be delivered to subscribers when the reactive op rolls back"
    );
}

#[test]
fn reset_restores_seed_and_initial_clock_and_clears_buffer_with_monotonic_seq() {
    let start = frozen_start();
    let (store, _clock, api) = embedder_api(
        start,
        ThrottleSetting::Plan(Plan::LEGACY),
        EventOptions::default(),
    );
    api.sync_store(Arc::clone(&store));

    let seen = Arc::new(Mutex::new(Vec::<u64>::new()));
    let seen_cb = Arc::clone(&seen);
    api.subscribe(move |ev| seen_cb.lock().unwrap().push(ev.seq));

    let shop = api.default_shop();
    let view = api.view(None).unwrap();
    let seeded_products = view.count("Product");

    // Mutate state across clock, records, outbox, webhooks, throttle, and event log.
    api.advance_clock(None, Duration::days(15))
        .expect("advance_clock succeeds");
    assert_eq!(api.now(None).unwrap(), start + Duration::days(15));

    #[cfg(feature = "webhooks")]
    {
        let sub = api
            .execute(
                &OpContext::all_scopes().with_throttle(false),
                r#"mutation {
                    webhookSubscriptionCreate(
                        topic: PRODUCTS_CREATE,
                        webhookSubscription: { uri: "http://127.0.0.1:9/hooks" }
                    ) {
                        webhookSubscription { id }
                        userErrors { message }
                    }
                }"#,
                Map::new(),
            )
            .expect("webhook subscription created");
        assert!(!sub.has_errors(), "{}", sub.body);
    }

    let created = api
        .execute(
            &OpContext::all_scopes().with_throttle(true),
            create_product_doc(),
            json!({ "title": "Temporary Product" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("productCreate succeeds");
    let created_gid = created.data().unwrap()["productCreate"]["product"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(view.count("Product"), seeded_products + 1);

    // Populate outbox with a draft order invoice email.
    let draft = api
        .execute(
            &OpContext::all_scopes().with_throttle(false),
            r#"mutation {
                draftOrderCreate(input: {
                    email: "buyer@example.com",
                    lineItems: [{ title: "Test", originalUnitPrice: "10.00", quantity: 1 }]
                }) {
                    draftOrder { id }
                    userErrors { message }
                }
            }"#,
            Map::new(),
        )
        .expect("draftOrderCreate succeeds");
    let draft_id = draft.data().unwrap()["draftOrderCreate"]["draftOrder"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    api.execute(
        &OpContext::all_scopes().with_throttle(false),
        "mutation($id: ID!) { draftOrderInvoiceSend(id: $id) { draftOrder { id } userErrors { message } } }",
        json!({ "id": draft_id }).as_object().unwrap().clone(),
    )
    .expect("draftOrderInvoiceSend succeeds");
    assert_eq!(view.outbox(Some(OutboxChannel::Email)).len(), 1);

    // Drain throttle points.
    let throttle_key = lsf_admin::throttle::key(&shop, api.client_id());
    api.throttle().admit(&throttle_key, 500).unwrap();
    assert!(api.throttle().status(&throttle_key).currently_available < 1000.0);

    let seq_before_reset = api.events_since(0, &EventFilter::default()).last_seq;
    assert!(seq_before_reset > 0);
    let sync_before_reset = api.store_changes();

    // Reset restores everything while preserving monotonic seq and registered subscribers.
    let reset_shops = api.reset();
    assert_eq!(reset_shops, vec![shop.clone()]);
    assert_eq!(api.now(None).unwrap(), start);
    assert_eq!(api.clock().now(), start);
    assert_eq!(view.count("Product"), seeded_products);
    assert!(!view.contains(&created_gid));
    assert!(view.outbox(None).is_empty());
    #[cfg(feature = "webhooks")]
    assert!(api.webhooks().registry().list(&shop).is_empty());
    assert_eq!(
        api.throttle().status(&throttle_key).currently_available,
        1000.0
    );
    assert!(api.store_changes() > sync_before_reset);

    // Event buffer is cleared while last_seq remains strictly monotonic.
    let cleared_from_zero = api.events_since(0, &EventFilter::default());
    assert!(cleared_from_zero.events.is_empty());
    assert_eq!(cleared_from_zero.last_seq, seq_before_reset);
    assert!(cleared_from_zero.truncated);

    let cleared_from_cursor = api.events_since(seq_before_reset, &EventFilter::default());
    assert!(cleared_from_cursor.events.is_empty());
    assert_eq!(cleared_from_cursor.last_seq, seq_before_reset);
    assert!(!cleared_from_cursor.truncated);

    // Next mutation continues strictly after seq_before_reset and still notifies subscribers.
    let first_gid = view.list("Product")[0]["id"].as_str().unwrap().to_string();
    let after = api
        .execute(
            &OpContext::all_scopes(),
            update_product_doc(),
            json!({ "id": first_gid, "title": "After Reset" })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("productUpdate after reset succeeds");
    assert_eq!(after.events.len(), 1);
    assert_eq!(after.events[0].seq, seq_before_reset + 1);
    assert_eq!(
        seen.lock().unwrap().last().copied(),
        Some(seq_before_reset + 1)
    );
}

#[test]
fn system_clock_preserves_secondary_shop_isolation_and_throttle_refill_on_default_shop_clock_advance()
 {
    let store = Store::demo();
    assert!(
        store.now.is_none(),
        "demo store uses live system clock by default"
    );
    let api = AdminApi::new(
        &store,
        AdminOptions {
            throttle: ThrottleSetting::Plan(Plan::LEGACY),
            ..AdminOptions::default()
        },
    );
    assert!(!api.clock().is_frozen());

    let (secondary, _) = api
        .create_shop("secondary-isolation")
        .expect("secondary shop created");
    let secondary_before = api.now(Some(&secondary)).unwrap();

    // Drain the default shop's throttle bucket completely so we can verify real-time refill.
    let throttle_key = lsf_admin::throttle::key(&api.default_shop(), api.client_id());
    api.throttle().admit(&throttle_key, 1000).unwrap();
    assert!(api.throttle().admit(&throttle_key, 1).is_err());

    // Advance the default shop by 30 days through POST /__lsf/admin/clock.
    let response = api
        .handle(&HttpRequest {
            method: "POST".to_string(),
            path: "/__lsf/admin/clock".to_string(),
            query: Vec::new(),
            headers: std::collections::HashMap::from([(
                "content-type".to_string(),
                "application/json".to_string(),
            )]),
            body: br#"{"advance":"30d"}"#.to_vec(),
        })
        .expect("POST /__lsf/admin/clock is handled");
    assert_eq!(response.status, 200);
    let body: Value = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(body["ok"], true);
    assert_eq!(body["frozen"], true);

    // Default shop moved ~30 days ahead, while AdminClock stayed unfrozen (live system clock).
    let default_after = api.now(None).unwrap();
    assert!(
        default_after >= secondary_before + Duration::days(29),
        "default shop clock should advance ~30 days: before={secondary_before}, after={default_after}"
    );
    assert!(
        !api.clock().is_frozen(),
        "shared AdminClock must stay on live system time when advancing a shop under default system clock"
    );

    // Secondary shop stayed on live system time and did NOT jump 30 days forward.
    let secondary_after = api.now(Some(&secondary)).unwrap();
    assert!(
        secondary_after < secondary_before + Duration::minutes(1),
        "secondary shop clock must remain isolated from default shop advance: before={secondary_before}, after={secondary_after}"
    );

    // Throttle bucket still refills over real wall time because AdminClock stayed unfrozen.
    std::thread::sleep(std::time::Duration::from_millis(50));
    let available = api.throttle().status(&throttle_key).currently_available;
    assert!(
        available > 0.0,
        "throttle bucket must keep refilling over real time (available={available})"
    );

    // Loading a fixture with a frozen clock under default system AdminClock also stays per-shop.
    let fixture_time = Utc.with_ymd_and_hms(2027, 4, 1, 0, 0, 0).unwrap();
    let report = api
        .load_fixture(
            None,
            Fixture::default().with_clock(AdminClock::frozen(fixture_time)),
        )
        .expect("load_fixture with frozen clock succeeds");
    assert_eq!(report.now, fixture_time);
    assert_eq!(api.now(None).unwrap(), fixture_time);
    assert!(!api.clock().is_frozen());
    assert!(
        api.now(Some(&secondary)).unwrap() < secondary_before + Duration::minutes(1),
        "secondary shop must stay isolated after load_fixture with frozen clock"
    );

    // Reseed restores default shop to the store's live system clock without leaving AdminClock frozen.
    api.reseed(&store);
    assert!(!api.clock().is_frozen());
    let default_after_reseed = api.now(None).unwrap();
    assert!(
        default_after_reseed < secondary_before + Duration::minutes(1),
        "reseed must restore default shop clock to live system time: {default_after_reseed}"
    );
}

#[test]
fn explicit_frozen_clock_updates_default_shop_and_keeps_secondary_shop_isolated() {
    let start = frozen_start();
    let (store, _clock, api) = embedder_api(
        start,
        ThrottleSetting::Plan(Plan::LEGACY),
        EventOptions::default(),
    );
    assert!(api.clock().is_frozen());
    assert_eq!(api.now(None).unwrap(), start);

    // Create a secondary shop and assign it an explicit frozen clock.
    let (secondary, _) = api
        .create_shop("explicit-secondary")
        .expect("secondary shop created");
    let secondary_time = Utc.with_ymd_and_hms(2028, 3, 15, 0, 0, 0).unwrap();
    api.set_clock(Some(&secondary), secondary_time)
        .expect("secondary set_clock succeeds");
    assert_eq!(api.now(Some(&secondary)).unwrap(), secondary_time);
    assert_eq!(api.clock().now(), start);

    // Drain default shop throttle bucket, then advance the default shop clock by 10 days.
    let throttle_key = lsf_admin::throttle::key(&api.default_shop(), api.client_id());
    api.throttle().admit(&throttle_key, 1000).unwrap();
    assert!(api.throttle().admit(&throttle_key, 50).is_err());

    let report = api
        .advance_clock(None, Duration::days(10))
        .expect("advance_clock on frozen AdminClock succeeds");
    let expected = start + Duration::days(10);
    assert_eq!(report.now, expected);
    assert_eq!(api.now(None).unwrap(), expected);
    assert!(api.clock().is_frozen());
    assert_eq!(api.clock().now(), expected);
    assert!(
        api.throttle().admit(&throttle_key, 50).is_ok(),
        "advancing an explicit frozen AdminClock refills the throttle deterministically"
    );

    // Secondary shop with its own explicit clock remains completely isolated.
    assert_eq!(api.now(Some(&secondary)).unwrap(), secondary_time);

    // Reseed preserves the explicit frozen AdminClock and default shop time.
    api.reseed(&store);
    assert!(api.clock().is_frozen());
    assert_eq!(api.clock().now(), expected);
    assert_eq!(api.now(None).unwrap(), expected);

    // Reset restores the explicit frozen AdminClock back to its initial start instant.
    api.reset();
    assert!(api.clock().is_frozen());
    assert_eq!(api.clock().now(), start);
    assert_eq!(api.now(None).unwrap(), start);
}

#[test]
fn from_json_unchecked_seeds_admin_api_with_identical_ids_and_executes_mutations() {
    let fixture = json!({
        "shop": { "name": "Unchecked Embedder", "currency": "USD" },
        "products": [
            { "title": "Canvas Tote", "price": "24.00" }
        ]
    });
    let (checked_store, checked_diags) = Store::from_json(fixture.clone());
    let (unchecked_store, unchecked_diags) = Store::from_json_unchecked(fixture);
    assert!(!checked_diags.has_errors(), "{checked_diags}");
    assert!(!unchecked_diags.has_errors(), "{unchecked_diags}");

    let checked_api = AdminApi::new(&checked_store, AdminOptions::default());
    let unchecked_api = AdminApi::new(&unchecked_store, AdminOptions::default());

    let checked_products = checked_api.view(None).unwrap().list("Product");
    let unchecked_products = unchecked_api.view(None).unwrap().list("Product");
    assert_eq!(unchecked_products.len(), 1);
    assert_eq!(unchecked_products[0]["id"], checked_products[0]["id"]);

    let res = unchecked_api
        .execute(
            &OpContext::all_scopes(),
            r#"mutation($input: ProductCreateInput!) {
                productCreate(product: $input) {
                    product { id title handle }
                    userErrors { message }
                }
            }"#,
            json!({ "input": { "title": "Travel Mug" } })
                .as_object()
                .unwrap()
                .clone(),
        )
        .expect("productCreate succeeds");
    assert!(!res.has_errors(), "{}", res.body);
    assert_eq!(res.events[0].topic, "products/create");
    assert_eq!(unchecked_api.view(None).unwrap().count("Product"), 2);
}
