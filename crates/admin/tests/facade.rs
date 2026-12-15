//! Integration tests for the unstable Rust facade: unified `AdminApi::execute`, read-only
//! `ShopView`, and `AdminOptions.control_routes`.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{TimeZone, Utc};
#[cfg(feature = "rc-version")]
use lsf_admin::Served;
use lsf_admin::{
    AdminApi, AdminClock, AdminError, AdminOptions, ApiVersion, ExecuteError, HttpRequest, OpAuth,
    OpCause, OpContext, OutboxChannel, ThrottleSetting,
};
use lsf_core::Store;
use serde_json::{Map, Value, json};

fn frozen_api(control_routes: bool, throttle: ThrottleSetting) -> AdminApi {
    let store = Store::demo();
    let clock = AdminClock::frozen(Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap());
    AdminApi::new(
        &store,
        AdminOptions {
            client_secret: "test-secret".to_string(),
            throttle,
            token_seed: Some(7),
            id_seed: Some(42),
            clock: Some(clock),
            control_routes,
            ..AdminOptions::default()
        },
    )
}

fn http_graphql(api: &AdminApi, token: &str, body: &Value, cost_debug: bool) -> Value {
    let mut headers: HashMap<String, String> = [
        ("content-type".to_string(), "application/json".to_string()),
        ("x-shopify-access-token".to_string(), token.to_string()),
    ]
    .into();
    if cost_debug {
        headers.insert("shopify-graphql-cost-debug".to_string(), "1".to_string());
    }
    let response = api
        .handle(&HttpRequest {
            method: "POST".to_string(),
            path: api.graphql_path(),
            headers,
            body: serde_json::to_vec(body).unwrap(),
            ..HttpRequest::default()
        })
        .expect("graphql path is handled");
    assert_eq!(
        response.status,
        200,
        "{}",
        String::from_utf8_lossy(&response.body)
    );
    serde_json::from_slice(&response.body).unwrap()
}

#[test]
fn execute_matches_http_graphql_output_and_cost_debug() {
    let http_api = frozen_api(true, ThrottleSetting::Store);
    let inproc_api = frozen_api(true, ThrottleSetting::Store);
    let shop = http_api.default_shop();
    let token = http_api.token(&shop);

    let doc = r#"
        query ShopAndProducts($first: Int!) {
            shop { name myshopifyDomain }
            products(first: $first) { nodes { id title handle } }
        }
    "#;
    let vars = json!({ "first": 3 }).as_object().unwrap().clone();

    let http_body = http_graphql(
        &http_api,
        &token,
        &json!({
            "query": doc,
            "operationName": "ShopAndProducts",
            "variables": vars,
        }),
        true,
    );
    let exec_res = inproc_api
        .execute_operation(
            &OpContext::with_token(&token).with_cost_debug(true),
            doc,
            Some("ShopAndProducts"),
            vars,
        )
        .expect("execute succeeds");

    assert_eq!(exec_res.api_version, ApiVersion::default());
    assert!(!exec_res.has_errors());
    assert_eq!(exec_res.body, http_body);
    assert!(
        exec_res.body["extensions"]["cost"]["fields"].is_array(),
        "cost debug breakdown should be present: {}",
        exec_res.body
    );
}

#[test]
fn execute_enforces_scopes_tokens_shops_and_versions() {
    let api = frozen_api(true, ThrottleSetting::Off);
    let default_shop = api.default_shop();
    let token = api.token(&default_shop);
    let (other_shop, other_token) = api.create_shop("other").unwrap();

    let create_doc = r#"
        mutation Create($input: ProductCreateInput!) {
            productCreate(product: $input) {
                product { id title }
                userErrors { field message }
            }
        }
    "#;
    let vars = json!({ "input": { "title": "Scoped Widget" } })
        .as_object()
        .unwrap()
        .clone();

    // Explicit read-only scopes refuse mutations with ACCESS_DENIED.
    let denied = api
        .execute(
            &OpContext::with_scopes(["read_products"]),
            create_doc,
            vars.clone(),
        )
        .expect("GraphQL ACCESS_DENIED is returned inside envelope");
    assert!(
        denied.has_errors(),
        "expected ACCESS_DENIED: {}",
        denied.body
    );
    assert_eq!(
        denied.errors().unwrap()[0]["extensions"]["code"],
        "ACCESS_DENIED"
    );

    // Explicit write_products scope succeeds.
    let allowed = api
        .execute(
            &OpContext::with_scopes(["write_products"]),
            create_doc,
            vars.clone(),
        )
        .expect("write_products allows productCreate");
    assert!(!allowed.has_errors(), "{}", allowed.body);
    assert_eq!(
        allowed.data().unwrap()["productCreate"]["product"]["title"],
        "Scoped Widget"
    );

    // Causal lineage metadata can be constructed and attached to OpContext.
    let root = OpCause::root("chain-1");
    assert_eq!(root.depth, 0);
    assert_eq!(root.parent_seq, None);
    let child = root.child(42);
    assert_eq!(child.chain_id, "chain-1");
    assert_eq!(child.depth, 1);
    assert_eq!(child.parent_seq, Some(42));
    let reactive = api
        .execute(
            &OpContext::all_scopes().with_cause(child),
            "{ shop { name } }",
            Map::new(),
        )
        .expect("context with cause executes");
    assert!(!reactive.has_errors());

    // Wrong token, empty token, and mismatched shop token return Unauthorized.
    assert!(matches!(
        api.execute(&OpContext::with_token(""), "{ shop { name } }", Map::new()),
        Err(ExecuteError::Unauthorized(_))
    ));
    assert!(matches!(
        api.execute(
            &OpContext::with_token("not-a-token"),
            "{ shop { name } }",
            Map::new()
        ),
        Err(ExecuteError::Unauthorized(_))
    ));
    assert!(matches!(
        api.execute(
            &OpContext::with_token(&token).with_shop(&other_shop),
            "{ shop { name } }",
            Map::new()
        ),
        Err(ExecuteError::Unauthorized(_))
    ));

    // Token for the second shop routes cleanly to that shop.
    let second = api
        .execute(
            &OpContext::with_token(&other_token),
            "{ shop { myshopifyDomain } }",
            Map::new(),
        )
        .expect("second shop token succeeds");
    assert_eq!(
        second.data().unwrap()["shop"]["myshopifyDomain"],
        other_shop
    );

    // Unknown shop returns ShopNotFound.
    assert_eq!(
        api.execute(
            &OpContext::all_scopes().with_shop("missing.myshopify.com"),
            "{ shop { name } }",
            Map::new(),
        ),
        Err(ExecuteError::ShopNotFound(
            "missing.myshopify.com".to_string()
        ))
    );

    // Unserved API version returns UnsupportedVersion.
    #[cfg(feature = "rc-version")]
    {
        let single_version =
            frozen_api(true, ThrottleSetting::Off).with_versions(Served::parse("2026-10").unwrap());
        let unserved = ApiVersion::all()
            .find(|v| !single_version.versions().serves(*v))
            .expect("workspace knows at least two API versions");
        assert_eq!(
            single_version.execute(
                &OpContext::all_scopes().with_version(unserved),
                "{ shop { name } }",
                Map::new(),
            ),
            Err(ExecuteError::UnsupportedVersion(unserved))
        );
    }
}

#[test]
fn execute_respects_throttle_toggle_and_updates_store_sync() {
    let store = Arc::new(Store::demo());
    let clock = AdminClock::frozen(Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap());
    let api = AdminApi::new(
        &store,
        AdminOptions {
            throttle: ThrottleSetting::Store,
            clock: Some(clock),
            ..AdminOptions::default()
        },
    );
    api.sync_store(Arc::clone(&store));
    let before_changes = api.store_changes();

    // Unthrottled call does not drain the bucket.
    let unthrottled = api
        .execute(
            &OpContext::all_scopes().with_throttle(false),
            "{ shop { name } }",
            Map::new(),
        )
        .unwrap();
    let max = unthrottled.body["extensions"]["cost"]["throttleStatus"]["maximumAvailable"]
        .as_f64()
        .unwrap();
    let available_unthrottled =
        unthrottled.body["extensions"]["cost"]["throttleStatus"]["currentlyAvailable"]
            .as_f64()
            .unwrap();
    assert_eq!(available_unthrottled, max);

    // Throttled mutation drains the bucket and bumps store_changes.
    let throttled = api
        .execute(
            &OpContext::all_scopes().with_throttle(true),
            r#"mutation { productCreate(product: { title: "Synced" }) { product { id } } }"#,
            Map::new(),
        )
        .unwrap();
    let throttled_max = throttled.body["extensions"]["cost"]["throttleStatus"]["maximumAvailable"]
        .as_f64()
        .unwrap();
    let available_after =
        throttled.body["extensions"]["cost"]["throttleStatus"]["currentlyAvailable"]
            .as_f64()
            .unwrap();
    assert!(
        available_after < throttled_max,
        "throttled call should spend bucket points: {}",
        throttled.body
    );
    assert!(
        api.store_changes() > before_changes,
        "mutation through execute() must bump store sync"
    );
}

#[test]
fn shop_view_provides_lock_free_read_only_access_and_rejects_mutations() {
    let api = frozen_api(true, ThrottleSetting::Off);
    let view = api.view(None).expect("default shop view");

    assert_eq!(view.domain(), api.default_shop());
    assert_eq!(
        view.now(),
        Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap()
    );
    assert!(view.shop_gid().is_some());
    assert!(view.record_count() > 0);
    assert!(view.types().iter().any(|t| t == "Product"));

    let before_products = view.count("Product");
    assert_eq!(view.list("Product").len(), before_products);

    // Holding `view` while executing a mutation does not deadlock.
    let created = api
        .execute(
            &OpContext::all_scopes(),
            r#"mutation { productCreate(product: { title: "View Visible" }) { product { id title } } }"#,
            Map::new(),
        )
        .unwrap();
    let gid = created.data().unwrap()["productCreate"]["product"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    assert_eq!(view.count("Product"), before_products + 1);
    assert!(view.contains(&gid));
    let record = view.get(&gid).expect("new product is visible via ShopView");
    assert_eq!(record["title"], "View Visible");

    // Outbox is readable through ShopView.
    assert!(view.outbox(None).is_empty());
    let draft = api
        .execute(
            &OpContext::all_scopes(),
            r#"mutation { draftOrderCreate(input: { email: "buyer@example.com", lineItems: [{ title: "Custom", originalUnitPrice: "10.00", quantity: 1 }] }) { draftOrder { id } userErrors { message } } }"#,
            Map::new(),
        )
        .unwrap();
    let draft_id = draft.data().unwrap()["draftOrderCreate"]["draftOrder"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let sent = api
        .execute(
            &OpContext::all_scopes(),
            r#"mutation($id: ID!) { draftOrderInvoiceSend(id: $id) { draftOrder { id } userErrors { message } } }"#,
            json!({ "id": draft_id }).as_object().unwrap().clone(),
        )
        .unwrap();
    assert!(!sent.has_errors(), "{}", sent.body);
    assert_eq!(view.outbox(Some(OutboxChannel::Email)).len(), 1);
    assert!(view.outbox(Some(OutboxChannel::Flow)).is_empty());

    // Read-only GraphQL query succeeds through ShopView.
    let queried = view
        .query(
            r#"query($id: ID!) { product(id: $id) { title } }"#,
            json!({ "id": gid }).as_object().unwrap().clone(),
        )
        .expect("read-only query succeeds");
    assert_eq!(queried["data"]["product"]["title"], "View Visible");

    // Mutations are rejected by ShopView::query and ShopView::query_operation.
    assert_eq!(
        view.query(
            r#"mutation { productCreate(product: { title: "Nope" }) { product { id } } }"#,
            Map::new(),
        ),
        Err(ExecuteError::MutationNotAllowed)
    );
    let multi = r#"
        query ReadShop { shop { name } }
        mutation MutateShop { productCreate(product: { title: "Nope" }) { product { id } } }
    "#;
    assert!(
        view.query_operation(multi, Some("ReadShop"), Map::new())
            .is_ok()
    );
    assert_eq!(
        view.query_operation(multi, Some("MutateShop"), Map::new()),
        Err(ExecuteError::MutationNotAllowed)
    );
    assert_eq!(
        view.count("Product"),
        before_products + 1,
        "rejected mutations must not alter state"
    );

    // Unknown shop returns AdminError::ShopNotFound.
    assert!(matches!(
        api.view(Some("missing.myshopify.com")),
        Err(AdminError::ShopNotFound(domain)) if domain == "missing.myshopify.com"
    ));
}

#[test]
fn control_routes_option_gates_lsf_endpoints_while_preserving_shopify_protocol() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/platform-app");
    let app = lsf_admin::AdminApp::load(&root).expect("platform fixture loads");
    let store = Store::demo();
    let clock = AdminClock::frozen(Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap());
    let build = |control_routes: bool| {
        AdminApi::new(
            &store,
            AdminOptions {
                app: Some(app.clone()),
                client_secret: "test-secret".to_string(),
                app_url: Some("http://localhost:3000".to_string()),
                throttle: ThrottleSetting::Off,
                token_seed: Some(7),
                id_seed: Some(42),
                clock: Some(clock.clone()),
                control_routes,
                ..AdminOptions::default()
            },
        )
    };
    let enabled = build(true);
    let disabled = build(false);
    assert!(enabled.control_routes());
    assert!(!disabled.control_routes());

    let control_paths = [
        ("GET", "/admin"),
        ("GET", "/admin/apps"),
        ("GET", "/admin/apps/platform-fixtures"),
        ("GET", "/admin/apps/platform-fixtures/settings"),
        ("GET", "/__lsf/admin"),
        ("DELETE", "/__lsf/admin"),
        ("GET", "/__lsf/admin/events"),
        ("POST", "/__lsf/admin/shops"),
        ("POST", "/__lsf/admin/install"),
        ("POST", "/__lsf/admin/uninstall"),
        ("POST", "/__lsf/admin/session-token"),
        ("GET", "/__lsf/admin/launch"),
        ("GET", "/__lsf/admin/app-bridge.js"),
        ("GET", "/__lsf/admin/resources"),
        ("GET", "/__lsf/admin/warnings"),
        #[cfg(feature = "webhooks")]
        ("GET", "/__lsf/webhooks"),
        #[cfg(feature = "webhooks")]
        ("POST", "/__lsf/webhooks/trigger"),
        ("GET", "/__lsf/graphiql"),
    ];
    for (method, path) in control_paths {
        let req = HttpRequest {
            method: method.to_string(),
            path: path.to_string(),
            ..HttpRequest::default()
        };
        let enabled_res = enabled.handle(&req);
        assert!(
            enabled_res.is_some(),
            "control_routes=true should serve {method} {path}"
        );
        if path == "/admin" {
            assert_eq!(enabled_res.unwrap().status, 302);
        } else if path == "/admin/apps/platform-fixtures" {
            #[cfg(feature = "embedded-ui")]
            assert_eq!(enabled_res.unwrap().status, 200);
        }
        assert!(
            disabled.handle(&req).is_none(),
            "control_routes=false must return None for {method} {path}"
        );
    }

    // Standard Shopify protocol endpoints remain active when control_routes is false.
    let shop = disabled.default_shop();
    let token = disabled.token(&shop);

    let gql = http_graphql(
        &disabled,
        &token,
        &json!({ "query": "{ shop { myshopifyDomain } }" }),
        false,
    );
    assert_eq!(gql["data"]["shop"]["myshopifyDomain"], shop);

    let scopes = disabled
        .handle(&HttpRequest {
            method: "GET".to_string(),
            path: "/admin/oauth/access_scopes.json".to_string(),
            headers: [("x-shopify-access-token".to_string(), token)].into(),
            ..HttpRequest::default()
        })
        .expect("access_scopes.json stays served");
    assert_eq!(scopes.status, 200);

    let oauth_authorize = disabled
        .handle(&HttpRequest {
            method: "GET".to_string(),
            path: "/admin/oauth/authorize".to_string(),
            ..HttpRequest::default()
        })
        .expect("OAuth authorize endpoint stays served");
    assert_ne!(oauth_authorize.status, 404);

    let partner_id = lsf_admin::partner::partner_id(disabled.client_id());
    let partner_token = lsf_admin::partner::token(disabled.client_id());
    let partner = disabled
        .handle(&HttpRequest {
            method: "POST".to_string(),
            path: format!("/{partner_id}/api/2026-10/graphql.json"),
            headers: [
                ("content-type".to_string(), "application/json".to_string()),
                ("x-shopify-access-token".to_string(), partner_token),
            ]
            .into(),
            body: serde_json::to_vec(&json!({ "query": "{ __typename }" })).unwrap(),
            ..HttpRequest::default()
        })
        .expect("Partner API stays served");
    assert_eq!(partner.status, 200);

    // In-process OpContext + ShopView also work when HTTP control routes are disabled.
    let res = disabled
        .execute(&OpContext::all_scopes(), "{ shop { name } }", Map::new())
        .unwrap();
    assert!(!res.has_errors());
    assert_eq!(disabled.view(None).unwrap().domain(), shop);
}

#[test]
fn shop_view_query_is_strictly_read_only_without_tick_or_throttle_side_effects() {
    let store = Arc::new(Store::demo());
    let clock = AdminClock::frozen(Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap());
    let api = AdminApi::new(
        &store,
        AdminOptions {
            client_secret: "test-secret".to_string(),
            throttle: ThrottleSetting::Store,
            token_seed: Some(7),
            id_seed: Some(42),
            clock: Some(clock.clone()),
            ..AdminOptions::default()
        },
    );
    api.sync_store(Arc::clone(&store));
    let view = api.view(None).expect("default shop view");

    let customer_id = view
        .list("Customer")
        .into_iter()
        .find(|customer| customer["email"].is_string())
        .and_then(|customer| customer["id"].as_str().map(str::to_string))
        .expect("demo store has a customer with an email");

    // Request data erasure (becomes due after 10 days).
    let requested = api
        .execute(
            &OpContext::all_scopes().with_throttle(false),
            "mutation($id: ID!) { customerRequestDataErasure(customerId: $id) { customerId userErrors { message } } }",
            json!({ "id": customer_id }).as_object().unwrap().clone(),
        )
        .expect("erasure request executes");
    assert_eq!(
        requested.data().unwrap()["customerRequestDataErasure"]["userErrors"],
        json!([]),
        "{}",
        requested.body
    );

    // Advance the clock 11 days so a tick would process the erasure.
    clock.advance(chrono::Duration::days(11));
    let changes_before = api.store_changes();
    let throttle_key = lsf_admin::throttle::key(view.domain(), api.client_id());
    let bucket_before = api.throttle().status(&throttle_key);

    // ShopView::query must not run tick(), emit outbox entries, bump store sync, or drain throttle.
    let queried = view
        .query("{ shop { name } }", Map::new())
        .expect("read-only query succeeds");
    assert!(queried["data"]["shop"]["name"].is_string());
    let throttle_status = &queried["extensions"]["cost"]["throttleStatus"];
    assert_eq!(
        throttle_status["currentlyAvailable"].as_f64().unwrap(),
        throttle_status["maximumAvailable"].as_f64().unwrap()
    );
    assert_eq!(
        api.throttle().status(&throttle_key),
        bucket_before,
        "ShopView::query must not mutate the throttle bucket"
    );
    assert_eq!(
        api.store_changes(),
        changes_before,
        "ShopView::query must not bump store sync"
    );
    assert!(
        view.get(&customer_id).unwrap()["email"].is_string(),
        "ShopView::query must not trigger due data erasure tick"
    );
    let outbox_before: Vec<String> = view
        .outbox(Some(OutboxChannel::DataErasure))
        .into_iter()
        .filter_map(|entry| entry["what"].as_str().map(str::to_string))
        .collect();
    assert_eq!(outbox_before, ["data_erasure_requested"]);

    // Confirm a normal execute() call does run tick() and processes the due erasure.
    api.execute(&OpContext::all_scopes(), "{ shop { name } }", Map::new())
        .expect("normal execute succeeds");
    assert_eq!(view.get(&customer_id).unwrap()["email"], Value::Null);
    let outbox_after: Vec<String> = view
        .outbox(Some(OutboxChannel::DataErasure))
        .into_iter()
        .filter_map(|entry| entry["what"].as_str().map(str::to_string))
        .collect();
    assert_eq!(
        outbox_after,
        ["data_erasure_requested", "customer_data_erased"]
    );
}

#[test]
fn shop_view_stays_consistent_across_delete_and_recreate_of_same_domain() {
    let api = frozen_api(true, ThrottleSetting::Off);
    let (domain, _) = api.create_shop("ephemeral").expect("create ephemeral shop");
    let view = api.view(Some(&domain)).expect("view ephemeral shop");
    let seeded_products = view.count("Product");

    let created = api
        .execute(
            &OpContext::all_scopes().with_shop(&domain),
            r#"mutation { productCreate(product: { title: "First Incarnation" }) { product { id title } } }"#,
            Map::new(),
        )
        .expect("create product in first shop");
    let first_gid = created.data().unwrap()["productCreate"]["product"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(view.contains(&first_gid));
    assert_eq!(view.count("Product"), seeded_products + 1);

    // Deleting the shop makes every accessor gracefully observe its absence.
    api.delete_shop(&domain).expect("delete ephemeral shop");
    assert_eq!(view.shop_gid(), None);
    assert_eq!(view.get(&first_gid), None);
    assert!(!view.contains(&first_gid));
    assert!(view.list("Product").is_empty());
    assert_eq!(view.count("Product"), 0);
    assert_eq!(view.record_count(), 0);
    assert!(view.types().is_empty());
    assert!(view.outbox(None).is_empty());
    assert_eq!(
        view.query("{ shop { name } }", Map::new()),
        Err(ExecuteError::ShopNotFound(domain.clone()))
    );

    // Recreating a shop with the same domain makes the existing ShopView read the new shop
    // consistently across get/list/count and query.
    let (recreated_domain, _) = api
        .create_shop("ephemeral")
        .expect("recreate ephemeral shop");
    assert_eq!(recreated_domain, domain);
    assert!(view.shop_gid().is_some());
    assert!(!view.contains(&first_gid));
    assert_eq!(view.count("Product"), seeded_products);

    let recreated = api
        .execute(
            &OpContext::all_scopes().with_shop(&domain),
            r#"mutation { productCreate(product: { title: "Second Incarnation" }) { product { id title } } }"#,
            Map::new(),
        )
        .expect("create product in recreated shop");
    let second_gid = recreated.data().unwrap()["productCreate"]["product"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    assert_eq!(
        view.get(&second_gid).expect("new product visible via get")["title"],
        "Second Incarnation"
    );
    assert!(
        view.list("Product")
            .iter()
            .any(|product| product["title"] == "Second Incarnation")
    );
    assert!(
        !view
            .list("Product")
            .iter()
            .any(|product| product["title"] == "First Incarnation")
    );
    let queried = view
        .query(
            r#"query($id: ID!) { product(id: $id) { title } }"#,
            json!({ "id": second_gid }).as_object().unwrap().clone(),
        )
        .expect("query reads recreated shop");
    assert_eq!(queried["data"]["product"]["title"], "Second Incarnation");
}

#[test]
fn execute_auth_effects_revoke_token_cleanly() {
    let api = frozen_api(true, ThrottleSetting::Off);
    let shop = api.default_shop();
    let token = api.token(&shop);

    let uninstalled = api
        .execute(
            &OpContext {
                auth: OpAuth::Token(token.clone()),
                ..OpContext::all_scopes()
            },
            "mutation { appUninstall { userErrors { message } } }",
            Map::new(),
        )
        .expect("appUninstall runs");
    assert!(!uninstalled.has_errors(), "{}", uninstalled.body);

    // Subsequent call with the same token is immediately refused.
    let after = api.execute(
        &OpContext::with_token(&token),
        "{ shop { name } }",
        Map::new(),
    );
    assert!(matches!(after, Err(ExecuteError::Unauthorized(_))));
}
