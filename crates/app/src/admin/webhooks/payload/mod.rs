//! The bodies of webhooks. Shopify's webhook payloads are the REST representation of the resource,
//! not its GraphQL one: a numeric `id` with the GID in `admin_graphql_api_id`, snake_case keys,
//! prices as strings with two decimals, enums in lowercase, tags as one comma-separated string.
//! Each builder turns a record, in the shape of its GraphQL type (see "The state of a shop" in
//! `crates/app/docs/admin/design.md`), into that representation, in the key order of the example
//! payload of the topic in Shopify's webhook reference of the records' version
//! ([`crate::admin::version::DEFAULT`]: <https://shopify.dev/docs/api/webhooks/2026-10>). A version whose
//! payload of a topic differs says how in its adapters (`crate::admin::version::Adapter::Payload`),
//! applied when a delivery is built in it.
//!
//! The builders read the state through a [`Lookup`] only: the records a record refers to by GID
//! (the variants of a product, the line items of an order) and the shop. A reference may also be
//! embedded as an object, and a connection may be an array of GIDs or of objects, or
//! `{"nodes": […]}`: what a builder reads it does not need to know.
//!
//! A topic without a builder has no payload: [`payload`] answers `None`, and the delivery says it
//! is not built rather than sending a body made up for it.

mod catalog;
mod checkouts;
mod content;
mod customers;
mod feeds;
mod logistics;
mod marketing;
mod markets;
mod orders;
mod payments;
mod platform;
mod shop;
mod subscriptions;

pub use logistics::LOGISTICS_EVENT;
pub use orders::{
    EDIT_ADDITIONS, EDIT_COMMITTED_AT, EDIT_NOTIFY_CUSTOMER, EDIT_REMOVALS, EDIT_STAFF_NOTE,
    FULFILLMENT_ORDER_EVENT,
};

use std::collections::HashMap;

use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use crate::admin::state::{Record, gid_type, parse_gid};

/// What a payload builder reads from the state, besides the record it is given.
pub trait Lookup {
    /// The record of a GID, `None` when there is none.
    fn record(&self, gid: &str) -> Option<Record>;

    /// The `Shop` record of the shop the webhook is about: the payloads that name the shop
    /// (`shop/update`, the compliance topics, `app/scopes_update`) read its id, its domain, its
    /// currency. `None` leaves those fields `null`.
    fn shop(&self) -> Option<Record> {
        None
    }
}

impl<F> Lookup for F
where
    F: Fn(&str) -> Option<Record>,
{
    fn record(&self, gid: &str) -> Option<Record> {
        self(gid)
    }
}

/// Records in memory, by GID, and the shop: a [`Lookup`] for the tests and for the sample records
/// of `lsf app webhook trigger`.
#[derive(Clone, Debug, Default)]
pub struct Records {
    pub records: HashMap<String, Record>,
    pub shop: Option<Record>,
}

impl Records {
    /// The records of a list, each under its `id`.
    pub fn of(records: impl IntoIterator<Item = Record>, shop: Option<Record>) -> Records {
        Records {
            records: records
                .into_iter()
                .filter_map(|record| Some((record.get("id")?.as_str()?.to_string(), record)))
                .collect(),
            shop,
        }
    }
}

impl Lookup for Records {
    fn record(&self, gid: &str) -> Option<Record> {
        self.records.get(gid).cloned()
    }

    fn shop(&self) -> Option<Record> {
        self.shop.clone()
    }
}

/// The record field a `…/delete` payload reads its date of deletion from (`discounts/delete`):
/// the webhooks set it to the time of the event on the record they build the payload from.
pub const DELETED_AT: &str = "deletedAt";

/// The record field `app/scopes_update` reads the scopes the app had before from: the webhooks
/// set it from the event's snapshot, the installation as it was.
pub const PREVIOUS_ACCESS_SCOPES: &str = "previousAccessScopes";

/// The record field the builders of a topic that says what changed read the record before the
/// change from (`customer.tags_added`: the tags it did not have): the webhooks set it from the
/// event's snapshot ([`crate::admin::state::ShopState::emit_with`]). Without it, the payload reports
/// the record as it is (the tags it has), as a webhook triggered on demand does.
pub const PREVIOUS: &str = "__previous";

/// The topics lsf builds a payload for.
pub const BUILT_TOPICS: &[&str] = &[
    "app/scopes_update",
    "app/uninstalled",
    "app_purchases_one_time/update",
    "app_subscriptions/approaching_capped_amount",
    "app_subscriptions/update",
    "audit_events/admin_api_activity",
    "bulk_operations/finish",
    "carts/create",
    "carts/update",
    "channels/delete",
    "checkouts/create",
    "checkouts/delete",
    "checkouts/update",
    "collection_listings/add",
    "collection_listings/remove",
    "collection_listings/update",
    "collection_publications/create",
    "collection_publications/delete",
    "collection_publications/update",
    "collections/create",
    "collections/delete",
    "collections/update",
    "companies/create",
    "companies/delete",
    "companies/update",
    "company_contact_roles/assign",
    "company_contact_roles/revoke",
    "company_contacts/create",
    "company_contacts/delete",
    "company_contacts/update",
    "company_locations/create",
    "company_locations/delete",
    "company_locations/update",
    "customer.joined_segment",
    "customer.left_segment",
    "customer.tags_added",
    "customer.tags_removed",
    "customer_account_settings/update",
    "customer_groups/create",
    "customer_groups/delete",
    "customer_groups/update",
    "customer_payment_methods/create",
    "customer_payment_methods/revoke",
    "customer_payment_methods/update",
    "customers/create",
    "customers/data_request",
    "customers/delete",
    "customers/disable",
    "customers/enable",
    "customers/merge",
    "customers/purchasing_summary",
    "customers/redact",
    "customers/update",
    "customers_email_marketing_consent/update",
    "customers_marketing_consent/update",
    "customers_whats_app_marketing_consent/update",
    "delivery_promise_settings/update",
    "discounts/create",
    "discounts/delete",
    "discounts/redeemcode_added",
    "discounts/redeemcode_removed",
    "discounts/update",
    "disputes/create",
    "disputes/update",
    "domains/create",
    "domains/destroy",
    "domains/update",
    "draft_orders/create",
    "draft_orders/delete",
    "draft_orders/update",
    "finance_app_staff_member/delete",
    "finance_app_staff_member/grant",
    "finance_app_staff_member/revoke",
    "finance_app_staff_member/update",
    "finance_kyc_information/update",
    "fulfillment_events/create",
    "fulfillment_events/delete",
    "fulfillment_holds/added",
    "fulfillment_holds/released",
    "fulfillment_orders/cancellation_request_accepted",
    "fulfillment_orders/cancellation_request_rejected",
    "fulfillment_orders/cancellation_request_submitted",
    "fulfillment_orders/cancelled",
    "fulfillment_orders/fulfillment_request_accepted",
    "fulfillment_orders/fulfillment_request_rejected",
    "fulfillment_orders/fulfillment_request_submitted",
    "fulfillment_orders/fulfillment_service_failed_to_complete",
    "fulfillment_orders/hold_released",
    "fulfillment_orders/line_items_prepared_for_local_delivery",
    "fulfillment_orders/line_items_prepared_for_pickup",
    "fulfillment_orders/manually_reported_progress_stopped",
    "fulfillment_orders/merged",
    "fulfillment_orders/moved",
    "fulfillment_orders/order_routing_complete",
    "fulfillment_orders/placed_on_hold",
    "fulfillment_orders/progress_reported",
    "fulfillment_orders/rescheduled",
    "fulfillment_orders/scheduled_fulfillment_order_ready",
    "fulfillment_orders/split",
    "fulfillments/create",
    "fulfillments/update",
    "inventory_items/create",
    "inventory_items/delete",
    "inventory_items/update",
    "inventory_levels/connect",
    "inventory_levels/disconnect",
    "inventory_levels/update",
    "inventory_shipments/add_items",
    "inventory_shipments/create",
    "inventory_shipments/delete",
    "inventory_shipments/mark_in_transit",
    "inventory_shipments/receive_items",
    "inventory_shipments/remove_items",
    "inventory_shipments/update_item_quantities",
    "inventory_shipments/update_tracking",
    "inventory_transfers/add_items",
    "inventory_transfers/cancel",
    "inventory_transfers/complete",
    "inventory_transfers/ready_to_ship",
    "inventory_transfers/remove_items",
    "inventory_transfers/update_item_quantities",
    "inventory_transfers/updated",
    "locales/create",
    "locales/destroy",
    "locales/update",
    "locations/activate",
    "locations/create",
    "locations/deactivate",
    "locations/delete",
    "locations/update",
    "markets/create",
    "markets/delete",
    "markets/update",
    "markets_backup_region/update",
    "metafield_definitions/create",
    "metafield_definitions/delete",
    "metafield_definitions/update",
    "metaobjects/create",
    "metaobjects/delete",
    "metaobjects/update",
    "order_transactions/create",
    "orders/cancelled",
    "orders/create",
    "orders/delete",
    "orders/edited",
    "orders/fulfilled",
    "orders/link_requested",
    "orders/paid",
    "orders/partially_fulfilled",
    "orders/risk_assessment_changed",
    "orders/shopify_protect_eligibility_changed",
    "orders/updated",
    "payment_schedules/due",
    "payment_terms/create",
    "payment_terms/delete",
    "payment_terms/update",
    "product_feeds/create",
    "product_feeds/full_sync",
    "product_feeds/full_sync_finish",
    "product_feeds/incremental_sync",
    "product_feeds/update",
    "product_listings/add",
    "product_listings/remove",
    "product_listings/update",
    "product_publications/create",
    "product_publications/delete",
    "product_publications/update",
    "products/create",
    "products/delete",
    "products/update",
    "profiles/create",
    "profiles/delete",
    "profiles/update",
    "refunds/create",
    "requested_order_edit/created",
    "requested_order_edit/declined",
    "requested_order_edit/resolved",
    "returns/approve",
    "returns/cancel",
    "returns/close",
    "returns/decline",
    "returns/reopen",
    "returns/request",
    "returns/update",
    "reverse_deliveries/attach_deliverable",
    "reverse_fulfillment_orders/dispose",
    "rollouts/create",
    "rollouts/delete",
    "rollouts/resource_change_added",
    "rollouts/resource_change_removed",
    "rollouts/resource_change_updated",
    "rollouts/update",
    "scheduled_product_listings/add",
    "scheduled_product_listings/remove",
    "scheduled_product_listings/update",
    "segments/create",
    "segments/delete",
    "segments/update",
    "selling_plan_groups/create",
    "selling_plan_groups/delete",
    "selling_plan_groups/update",
    "shop/redact",
    "shop/update",
    "subscription_billing_attempts/challenged",
    "subscription_billing_attempts/failure",
    "subscription_billing_attempts/success",
    "subscription_billing_cycle_edits/create",
    "subscription_billing_cycle_edits/delete",
    "subscription_billing_cycle_edits/update",
    "subscription_billing_cycles/skip",
    "subscription_billing_cycles/unskip",
    "subscription_contracts/activate",
    "subscription_contracts/cancel",
    "subscription_contracts/create",
    "subscription_contracts/expire",
    "subscription_contracts/fail",
    "subscription_contracts/pause",
    "subscription_contracts/update",
    "tax_services/create",
    "tax_services/update",
    "tender_transactions/create",
    "themes/create",
    "themes/delete",
    "themes/publish",
    "themes/update",
    "variants/in_stock",
    "variants/out_of_stock",
];

/// Whether lsf builds the payload of a topic.
pub fn is_built(topic: &str) -> bool {
    BUILT_TOPICS.contains(&topic)
}

/// The payload of a webhook of `topic` about `record`, as Shopify sends it. `None` for a topic
/// lsf does not build (see [`BUILT_TOPICS`]).
///
/// For a `…/delete` topic, `record` is the record as it was before it was deleted; the payload is
/// what Shopify sends for it, often its id alone.
pub fn payload(topic: &str, record: &Record, lookup: &dyn Lookup) -> Option<Value> {
    Some(match topic {
        "products/create" | "products/update" => catalog::product(record, lookup),
        "products/delete"
        | "orders/delete"
        | "draft_orders/delete"
        | "locations/delete"
        | "segments/delete"
        | "customer_groups/delete"
        | "markets/delete"
        | "checkouts/delete"
        | "payment_terms/delete"
        | "themes/delete" => json!({ "id": id(record) }),
        "collections/create" | "collections/update" => catalog::collection(record),
        "collections/delete" => catalog::collection_deleted(record),
        "inventory_items/create" | "inventory_items/update" => catalog::inventory_item(record),
        "inventory_items/delete" => catalog::inventory_item_deleted(record),
        "inventory_levels/update" | "inventory_levels/connect" => catalog::inventory_level(record),
        "inventory_levels/disconnect" => catalog::inventory_level_disconnected(record),
        "locations/create" | "locations/update" | "locations/activate" | "locations/deactivate" => {
            catalog::location(record)
        }
        "variants/in_stock" | "variants/out_of_stock" => catalog::variant_stock(record),
        "product_publications/create" | "product_publications/update" => {
            catalog::resource_publication(record, "product")
        }
        "collection_publications/create" | "collection_publications/update" => {
            catalog::resource_publication(record, "collection")
        }
        "product_publications/delete" => catalog::product_publication_deleted(record),
        "collection_publications/delete" => json!({"id": null}),
        "selling_plan_groups/create" | "selling_plan_groups/update" => {
            catalog::selling_plan_group(record, lookup)
        }
        "selling_plan_groups/delete" => catalog::selling_plan_group_deleted(record),
        "customers/create" | "customers/update" | "customers/enable" | "customers/disable" => {
            customers::customer(record, lookup)
        }
        "customers/delete" => customers::deleted(record),
        "customer.tags_added" => customers::tags_changed(record, true),
        "customer.tags_removed" => customers::tags_changed(record, false),
        "customers_email_marketing_consent/update" => customers::email_consent_update(record),
        "customers_marketing_consent/update" => customers::sms_consent_update(record),
        "companies/create" | "companies/update" | "companies/delete" => customers::company(record),
        "company_locations/create" | "company_locations/update" | "company_locations/delete" => {
            customers::company_location(record, lookup)
        }
        "company_contacts/create" | "company_contacts/update" | "company_contacts/delete" => {
            customers::company_contact(record, lookup)
        }
        "company_contact_roles/assign" | "company_contact_roles/revoke" => {
            customers::role_assignment(record, lookup)
        }
        "orders/create"
        | "orders/updated"
        | "orders/paid"
        | "orders/cancelled"
        | "orders/fulfilled"
        | "orders/partially_fulfilled"
        | "orders/link_requested" => orders::order(record, lookup),
        "orders/risk_assessment_changed" => payments::risk_assessment(record, lookup),
        "orders/shopify_protect_eligibility_changed" => payments::protect_eligibility(record),
        "draft_orders/create" | "draft_orders/update" => orders::draft_order(record, lookup),
        "fulfillments/create" | "fulfillments/update" => orders::fulfillment(record, None, lookup),
        "refunds/create" => orders::refund(record, lookup),
        "order_transactions/create" => orders::order_transaction(record),
        "orders/edited" => orders::order_edit(record),
        "fulfillment_events/create" | "fulfillment_events/delete" => {
            orders::fulfillment_event(record, lookup)
        }
        "fulfillment_holds/added" | "fulfillment_holds/released" => {
            orders::fulfillment_hold(record)
        }
        "fulfillment_orders/cancellation_request_accepted"
        | "fulfillment_orders/cancellation_request_rejected"
        | "fulfillment_orders/cancellation_request_submitted"
        | "fulfillment_orders/cancelled"
        | "fulfillment_orders/fulfillment_request_accepted"
        | "fulfillment_orders/fulfillment_request_rejected"
        | "fulfillment_orders/fulfillment_request_submitted"
        | "fulfillment_orders/fulfillment_service_failed_to_complete"
        | "fulfillment_orders/hold_released"
        | "fulfillment_orders/moved"
        | "fulfillment_orders/placed_on_hold"
        | "fulfillment_orders/rescheduled"
        | "fulfillment_orders/scheduled_fulfillment_order_ready"
        | "fulfillment_orders/split" => orders::fulfillment_order_event(topic, record, lookup),
        "fulfillment_orders/line_items_prepared_for_local_delivery"
        | "fulfillment_orders/line_items_prepared_for_pickup"
        | "fulfillment_orders/manually_reported_progress_stopped"
        | "fulfillment_orders/merged"
        | "fulfillment_orders/order_routing_complete"
        | "fulfillment_orders/progress_reported" => logistics::fulfillment_order(topic, record),
        _ if topic.starts_with("inventory_transfers/") && is_built(topic) => {
            logistics::transfer(topic, record)
        }
        _ if topic.starts_with("inventory_shipments/") && is_built(topic) => {
            logistics::shipment(topic, record, lookup)
        }
        "profiles/create" | "profiles/update" | "profiles/delete" => {
            logistics::delivery_profile(record)
        }
        "delivery_promise_settings/update" => logistics::delivery_promise_settings(record, lookup),
        "payment_schedules/due" => payments::payment_schedule(record),
        "payment_terms/create" | "payment_terms/update" => payments::payment_terms(record, lookup),
        "tender_transactions/create" => payments::tender_transaction(record),
        "disputes/create" | "disputes/update" => payments::dispute(record),
        "tax_services/create" | "tax_services/update" => payments::tax_service(record),
        "requested_order_edit/created"
        | "requested_order_edit/declined"
        | "requested_order_edit/resolved" => payments::requested_order_edit(record, lookup),
        "returns/update" => payments::return_update(record),
        "reverse_deliveries/attach_deliverable" => payments::reverse_delivery(record, lookup),
        "reverse_fulfillment_orders/dispose" => payments::reverse_dispositions(record, lookup),
        "returns/approve" | "returns/cancel" | "returns/close" | "returns/decline"
        | "returns/reopen" | "returns/request" => orders::return_event(topic, record),
        "app/uninstalled" | "shop/update" => shop::shop(record, lookup),
        "app/scopes_update" => shop::scopes_update(record, lookup),
        "app_subscriptions/update" => shop::app_subscription(record, lookup),
        "app_subscriptions/approaching_capped_amount" => {
            shop::approaching_capped_amount(record, lookup)
        }
        "app_purchases_one_time/update" => shop::app_purchase_one_time(record, lookup),
        "discounts/redeemcode_added" | "discounts/redeemcode_removed" => shop::redeem_code(record),
        "bulk_operations/finish" => shop::bulk_operation(record),
        "metafield_definitions/create" | "metafield_definitions/update" => {
            content::metafield_definition(record, lookup)
        }
        "metafield_definitions/delete" => content::metafield_definition_deleted(record, lookup),
        "metaobjects/create" | "metaobjects/update" => shop::metaobject(record),
        "metaobjects/delete" => shop::metaobject_deleted(record),
        "discounts/create" | "discounts/update" => shop::discount(record, lookup),
        "discounts/delete" => shop::discount_deleted(record),
        "segments/create" | "segments/update" => marketing::segment(record),
        "customer.joined_segment" | "customer.left_segment" => {
            marketing::segment_membership(record, lookup)
        }
        "customer_groups/create" | "customer_groups/update" => marketing::customer_group(record),
        "customers/merge" => marketing::customer_merge(record),
        "customers/purchasing_summary" => marketing::purchasing_summary(record),
        "customers_whats_app_marketing_consent/update" => {
            marketing::whatsapp_consent_update(record)
        }
        "customer_account_settings/update" => marketing::customer_account_settings(record),
        "audit_events/admin_api_activity" => marketing::admin_api_activity(record),
        "carts/create" | "carts/update" => checkouts::cart(record),
        "checkouts/create" | "checkouts/update" => checkouts::checkout(record, lookup),
        "customers/data_request" => shop::customer_data_request(record, lookup),
        "customers/redact" => shop::customer_redact(record, lookup),
        "shop/redact" => shop::shop_redact(record, lookup),
        "markets/create" | "markets/update" => markets::market(record),
        "markets_backup_region/update" => markets::backup_region(record),
        "locales/create" | "locales/update" | "locales/destroy" => markets::locale(record),
        "domains/create" | "domains/update" | "domains/destroy" => markets::domain(record),
        "channels/delete" => markets::channel_deleted(record),
        "collection_listings/add" | "collection_listings/update" => {
            markets::collection_listing(record)
        }
        "collection_listings/remove" => markets::collection_listing_removed(record),
        "product_listings/add" | "product_listings/update" => {
            markets::product_listing(record, lookup, false)
        }
        "scheduled_product_listings/add" | "scheduled_product_listings/update" => {
            markets::product_listing(record, lookup, true)
        }
        "product_listings/remove" => markets::product_listing_removed(record, false),
        "product_feeds/create" | "product_feeds/update" => feeds::feed(record),
        "product_feeds/full_sync" => feeds::full_sync(record, lookup),
        "product_feeds/incremental_sync" => feeds::incremental_sync(record, lookup),
        "product_feeds/full_sync_finish" => feeds::full_sync_finish(record, lookup),
        "scheduled_product_listings/remove" => markets::product_listing_removed(record, true),
        "subscription_contracts/activate"
        | "subscription_contracts/cancel"
        | "subscription_contracts/create"
        | "subscription_contracts/expire"
        | "subscription_contracts/fail"
        | "subscription_contracts/pause"
        | "subscription_contracts/update" => subscriptions::contract(record),
        "subscription_billing_cycles/skip"
        | "subscription_billing_cycles/unskip"
        | "subscription_billing_cycle_edits/create"
        | "subscription_billing_cycle_edits/delete"
        | "subscription_billing_cycle_edits/update" => subscriptions::billing_cycle(record, lookup),
        "subscription_billing_attempts/challenged"
        | "subscription_billing_attempts/failure"
        | "subscription_billing_attempts/success" => subscriptions::billing_attempt(record),
        "customer_payment_methods/create"
        | "customer_payment_methods/revoke"
        | "customer_payment_methods/update" => subscriptions::payment_method(record),
        "themes/create" | "themes/update" | "themes/publish" => platform::theme(record),
        "rollouts/create" | "rollouts/update" => platform::rollout(record),
        "rollouts/delete" => platform::rollout_deleted(record),
        "rollouts/resource_change_added"
        | "rollouts/resource_change_removed"
        | "rollouts/resource_change_updated" => platform::rollout_change(record),
        "finance_app_staff_member/delete"
        | "finance_app_staff_member/grant"
        | "finance_app_staff_member/revoke"
        | "finance_app_staff_member/update" => platform::finance_staff_member(record),
        "finance_kyc_information/update" => platform::finance_kyc_information(record),
        _ => return None,
    })
}

/// The payload with only the fields of `include_fields`: `id` keeps the field, `variants.price`
/// the field `price` of each variant. The fields keep the order of the payload. An empty list
/// keeps everything.
pub fn include_fields(payload: &Value, fields: &[String]) -> Value {
    if fields.is_empty() {
        return payload.clone();
    }
    let mut tree = Tree::default();
    for field in fields {
        let mut node = &mut tree;
        let mut named = false;
        for part in field
            .split('.')
            .map(str::trim)
            .filter(|part| !part.is_empty())
        {
            // Under a field kept whole, there is nothing more to keep.
            if node.whole {
                break;
            }
            node = node.children.entry(part.to_string()).or_default();
            named = true;
        }
        // `variants` after `variants.price` keeps all of `variants`.
        if named {
            node.whole = true;
            node.children.clear();
        }
    }
    project(payload, &tree)
}

/// The `metafields` of a payload whose subscription asks for some (`metafieldNamespaces`,
/// `metafields`): those of `owner` that `wanted` takes (its namespace and key), in the shape
/// of the REST Admin API's `Metafield`, which the payloads of webhooks follow. `None` when the
/// owner has no metafields at all (its type has none: an `inventory_levels/update`).
///
/// Shopify does not document the shape on shopify.dev; these are the fields of the REST
/// resource (`id`, `namespace`, `key`, `value`, `description`, `owner_id`, `created_at`,
/// `updated_at`, `owner_resource`, `type`, `admin_graphql_api_id`).
pub fn metafields(
    owner: &Record,
    lookup: &dyn Lookup,
    wanted: &dyn Fn(&str, &str) -> bool,
) -> Option<Value> {
    let ids = owner.get("metafields")?;
    let owner_type = owner
        .get("__typename")
        .and_then(Value::as_str)
        .or_else(|| owner.get("id").and_then(Value::as_str).and_then(gid_type))
        .unwrap_or_default();
    let owner_resource = match owner_type {
        "ProductVariant" => "variant".to_string(),
        other => snake(other),
    };
    let metafields = records(ids, lookup)
        .into_iter()
        .filter(|metafield| {
            wanted(
                metafield
                    .get("namespace")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
                metafield
                    .get("key")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            )
        })
        .map(|metafield| {
            json!({
                "id": id(&metafield),
                "namespace": text(&metafield, "namespace"),
                "key": text(&metafield, "key"),
                "value": text(&metafield, "value"),
                "description": text(&metafield, "description"),
                "owner_id": id(owner),
                "created_at": time(field(&metafield, "createdAt")),
                "updated_at": time(field(&metafield, "updatedAt")),
                "owner_resource": owner_resource,
                "type": text(&metafield, "type"),
                "admin_graphql_api_id": text(&metafield, "id"),
            })
        })
        .collect();
    Some(Value::Array(metafields))
}

/// `DraftOrder` → `draft_order`.
fn snake(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (index, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if index > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// The fields `include_fields` keeps, as a tree: a node keeps all of its value (`whole`) or the
/// fields of its children.
#[derive(Default)]
struct Tree {
    whole: bool,
    children: IndexMap<String, Tree>,
}

fn project(value: &Value, tree: &Tree) -> Value {
    if tree.whole {
        return value.clone();
    }
    match value {
        Value::Object(object) => Value::Object(
            object
                .iter()
                .filter_map(|(key, value)| {
                    let child = tree.children.get(key)?;
                    Some((key.clone(), project(value, child)))
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(|item| project(item, tree)).collect()),
        // `title.x` on a string: there is nothing under it.
        _ => value.clone(),
    }
}

// --- What the builders share ---

/// A field of a record or of a nested object, `Null` when absent.
fn field<'a>(value: &'a Map<String, Value>, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&Value::Null)
}

/// The first of several fields that is not null: an Admin field and the deprecated one it
/// replaced (`descriptionHtml`, `bodyHtml`).
fn first<'a>(value: &'a Map<String, Value>, keys: &[&str]) -> &'a Value {
    keys.iter()
        .map(|key| field(value, key))
        .find(|value| !value.is_null())
        .unwrap_or(&Value::Null)
}

/// A string field, as is, or `Null`.
fn text(value: &Map<String, Value>, key: &str) -> Value {
    match field(value, key) {
        Value::String(text) => Value::String(text.clone()),
        _ => Value::Null,
    }
}

/// A string field, or `fallback` when it has none.
fn text_or(value: &Map<String, Value>, key: &str, fallback: &str) -> Value {
    match field(value, key) {
        Value::String(text) => Value::String(text.clone()),
        _ => Value::String(fallback.to_string()),
    }
}

fn boolean(value: &Map<String, Value>, key: &str, fallback: bool) -> Value {
    Value::Bool(field(value, key).as_bool().unwrap_or(fallback))
}

/// An integer field (also from a string, as `UnsignedInt64` is written), or `fallback`.
fn integer(value: &Map<String, Value>, key: &str, fallback: Value) -> Value {
    match field(value, key) {
        Value::Number(number) => Value::Number(number.clone()),
        Value::String(text) => text.parse::<i64>().map_or(fallback, Value::from),
        _ => fallback,
    }
}

/// An enum value in lowercase, as REST writes it (`ACTIVE` is `active`), or `Null`.
fn lower(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(text.to_ascii_lowercase()),
        _ => Value::Null,
    }
}

/// An enum value in lowercase, or `fallback` when there is none.
fn lower_or(value: &Value, fallback: &str) -> Value {
    match lower(value) {
        Value::Null => Value::String(fallback.to_string()),
        lowered => lowered,
    }
}

/// The numeric id of a GID, `Null` when it is not one.
fn numeric(gid: &Value) -> Value {
    gid.as_str()
        .and_then(parse_gid)
        .map_or(Value::Null, |(_, id)| Value::from(id))
}

/// The numeric id of a record: from its GID, else its `legacyResourceId`.
fn id(record: &Map<String, Value>) -> Value {
    match numeric(field(record, "id")) {
        Value::Null => integer(record, "legacyResourceId", Value::Null),
        id => id,
    }
}

/// The numeric id a reference points to: a GID, or an embedded object with an `id`.
fn ref_id(reference: &Value) -> Value {
    match reference {
        Value::String(_) => numeric(reference),
        Value::Object(object) => id(object),
        _ => Value::Null,
    }
}

/// The GID a reference points to.
fn ref_gid(reference: &Value) -> Value {
    match reference {
        Value::String(gid) => Value::String(gid.clone()),
        Value::Object(object) => text(object, "id"),
        _ => Value::Null,
    }
}

/// The record a reference points to: looked up when it is a GID, the object itself when it is
/// embedded.
fn resolve(reference: &Value, lookup: &dyn Lookup) -> Option<Record> {
    match reference {
        Value::String(gid) => lookup.record(gid),
        Value::Object(object) => Some(object.clone()),
        _ => None,
    }
}

/// The items of a list or a connection, as they are: an array, or `{"nodes": […]}`, or
/// `{"edges": [{"node": …}]}`.
fn items(value: &Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items.clone(),
        Value::Object(connection) => match (connection.get("nodes"), connection.get("edges")) {
            (Some(Value::Array(nodes)), _) => nodes.clone(),
            (_, Some(Value::Array(edges))) => edges
                .iter()
                .filter_map(|edge| edge.get("node").cloned())
                .collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// The records of a list or a connection (see [`items`]), each a GID looked up or an embedded
/// object. The GIDs that resolve to nothing are left out.
fn records(value: &Value, lookup: &dyn Lookup) -> Vec<Record> {
    items(value)
        .iter()
        .filter_map(|item| resolve(item, lookup))
        .collect()
}

/// A list of strings: an array, or `Null` as an empty one.
fn strings(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(
            items
                .iter()
                .filter(|item| item.is_string())
                .cloned()
                .collect(),
        ),
        _ => Value::Array(Vec::new()),
    }
}

/// Tags as REST writes them: one string, `"a, b"`.
fn tags(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::String(
            items
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", "),
        ),
        Value::String(text) => Value::String(text.clone()),
        _ => Value::String(String::new()),
    }
}

/// A price as REST writes it: a string with two decimals at least (`19.0` is `"19.00"`), or
/// `Null`.
fn price(value: &Value) -> Value {
    match decimal_text(value) {
        Some(text) => Value::String(two_decimals(&text)),
        None => Value::Null,
    }
}

/// A price, `"0.00"` when there is none.
fn price_or_zero(value: &Value) -> Value {
    match price(value) {
        Value::Null => Value::String("0.00".to_string()),
        price => price,
    }
}

/// The text of a `Decimal` or `Money` value, written as a string or a number.
fn decimal_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.trim().is_empty() => Some(text.trim().to_string()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// `19` and `19.0` are `19.00`; `0.125` stays as it is.
fn two_decimals(text: &str) -> String {
    match text.split_once('.') {
        Some((whole, fraction)) if fraction.len() >= 2 => format!("{whole}.{fraction}"),
        Some((whole, fraction)) => format!("{whole}.{fraction:0<2}"),
        None => format!("{text}.00"),
    }
}

/// The amount of a `MoneyV2`, as a price.
fn money_amount(money: &Value) -> Value {
    price(money.get("amount").unwrap_or(&Value::Null))
}

/// The shop amount of a `MoneyBag`, as a price.
fn bag_amount(bag: &Value) -> Value {
    money_amount(bag.get("shopMoney").unwrap_or(&Value::Null))
}

/// A `MoneyBag` as REST writes it: `{"shop_money": {"amount", "currency_code"},
/// "presentment_money": …}`. A `MoneyV2` alone is both. `Null` when there is none.
fn money_set(bag: &Value) -> Value {
    let money = |money: &Value| {
        json!({
            "amount": price_or_zero(money.get("amount").unwrap_or(&Value::Null)),
            "currency_code": money.get("currencyCode").cloned().unwrap_or(Value::Null),
        })
    };
    match (bag.get("shopMoney"), bag.get("presentmentMoney")) {
        (Some(shop), presentment) => json!({
            "shop_money": money(shop),
            "presentment_money": money(presentment.unwrap_or(shop)),
        }),
        (None, _) if bag.get("amount").is_some() => json!({
            "shop_money": money(bag),
            "presentment_money": money(bag),
        }),
        _ => Value::Null,
    }
}

/// A `MoneyBag` of one price in one currency, its shop and presentment moneys the same.
fn amount_set(amount: &Value, currency: &Value) -> Value {
    let money = json!({"amount": price_or_zero(amount), "currency_code": currency});
    json!({"shop_money": money.clone(), "presentment_money": money})
}

/// A `MoneyBag` of zero in a currency: what REST gives for an amount the record does not have.
fn zero_set(currency: &Value) -> Value {
    amount_set(&Value::Null, currency)
}

/// The currency of a `MoneyBag`, for the zeros of the same order.
fn bag_currency(bag: &Value) -> Value {
    bag.pointer("/shopMoney/currencyCode")
        .or_else(|| bag.get("currencyCode"))
        .cloned()
        .unwrap_or(Value::Null)
}

/// A date as REST writes it: the record's, which is RFC 3339 already.
fn time(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(text.clone()),
        _ => Value::Null,
    }
}

/// A date with milliseconds in UTC, as `variant_gids` writes `updated_at`
/// (`2022-01-01T00:00:00.000Z`).
fn millis(value: &Value) -> Value {
    value
        .as_str()
        .and_then(crate::admin::state::value::parse_date_time)
        .map_or_else(
            || value.clone(),
            |at| json!(at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()),
        )
}

/// A weight in grams, from a `Weight` (`{"unit": "KILOGRAMS", "value": 0.2}`).
fn grams(weight: &Value) -> Value {
    let Some(value) = weight.get("value").and_then(Value::as_f64) else {
        return Value::from(0);
    };
    let factor = match weight.get("unit").and_then(Value::as_str) {
        Some("KILOGRAMS") => 1000.0,
        Some("POUNDS") => 453.592_37,
        Some("OUNCES") => 28.349_523_125,
        _ => 1.0,
    };
    Value::from((value * factor).round() as i64)
}

/// The `measurement.weight` of an `InventoryItem`, `Null` without one.
fn item_weight(item: &Map<String, Value>) -> Value {
    field(item, "measurement")
        .get("weight")
        .cloned()
        .unwrap_or(Value::Null)
}

/// A `WeightUnit` as REST abbreviates it.
fn weight_unit(unit: &Value) -> Value {
    Value::String(
        match unit.as_str() {
            Some("GRAMS") => "g",
            Some("POUNDS") => "lb",
            Some("OUNCES") => "oz",
            _ => "kg",
        }
        .to_string(),
    )
}

/// `customAttributes` (`[{key, value}]`) as REST's `properties` and `note_attributes`
/// (`[{name, value}]`).
fn attributes(value: &Value) -> Value {
    Value::Array(
        value
            .as_array()
            .into_iter()
            .flatten()
            .map(|attribute| {
                json!({
                    "name": attribute.get("key").cloned().unwrap_or(Value::Null),
                    "value": attribute.get("value").cloned().unwrap_or(Value::Null),
                })
            })
            .collect(),
    )
}

/// The fields of several objects, in order, in one.
fn merge<const N: usize>(parts: [Value; N]) -> Value {
    let mut all = Map::new();
    for part in parts {
        if let Value::Object(part) = part {
            all.extend(part);
        }
    }
    Value::Object(all)
}

/// A record as an object, for the builders that take the fields of a nested one.
fn object(value: &Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests;
