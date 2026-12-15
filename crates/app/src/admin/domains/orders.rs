//! Orders: their line items, and what follows from their state: fulfillment orders, the
//! fulfillment of a fulfilled order, the transactions of a paid one, returns.
//!
//! The orders of the store data and the orders placed in the local checkout become records the
//! same way: each is first an [`OrderDraft`], which [`insert_order`] turns into records. The
//! records and their ids: the "Records" section of `crates/app/docs/admin/design.md`.
//!
//! What the Admin API does with them is in the submodules: [`model`] (what an order's records
//! derive from one another, the money and the inventory they move), [`queries`] (the search
//! filters, sort keys and resolvers of the family), and one module per group of mutations.

mod deprecated;
mod draft_extras;
mod drafts;
mod edit_extras;
mod edits;
mod fulfillments;
mod lifecycle;
pub mod model;
pub mod payments;
pub mod queries;
mod refunds;
mod requested_edits;
pub mod return_extras;
mod returns;
pub mod risk;
mod services;
pub mod shopify_payments;
mod store_credit;
pub mod tax;

#[cfg(test)]
mod extras_tests;
#[cfg(test)]
mod payments_tests;
#[cfg(test)]
mod tests;

use chrono::{DateTime, Utc};
use lsf_core::store::{Order, Product, Variant};
use lsf_core::util::stable_id;
use serde_json::{Value, json};

use super::catalog::{self, gids};
use super::customers;
use crate::admin::state::seed::Seed;
use crate::admin::state::value::{self, date_time, text};
use crate::admin::state::{ShopState, gid, gid_number};

/// An order about to become records.
#[derive(Clone, Debug, Default)]
pub struct OrderDraft {
    /// The GID of the order.
    pub id: String,
    /// `#1001`.
    pub name: String,
    /// `1001`: what the name is made of.
    pub number: u64,
    /// When it was placed (`createdAt`, `processedAt`).
    pub created_at: DateTime<Utc>,
    /// The GID of the customer.
    pub customer: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub accepts_marketing: bool,
    pub tax_exempt: bool,
    pub lines: Vec<LineDraft>,
    /// `MailingAddress`es, as [`value::mailing_address`] makes them.
    pub shipping_address: Option<Value>,
    pub billing_address: Option<Value>,
    pub shipping: Option<ShippingDraft>,
    /// The tax of the order, in cents.
    pub tax: i64,
    /// Optional explicit tax in the presentment currency, in cents (`orderCreate`).
    pub presentment_tax: Option<i64>,
    /// What the discounts of the order (not those of its lines) took off, in cents.
    pub order_discount: i64,
    /// Optional explicit order-level discount in the presentment currency, in cents (`orderCreate`).
    pub presentment_order_discount: Option<i64>,
    pub discount_codes: Vec<String>,
    pub note: Option<String>,
    pub attributes: Vec<(String, String)>,
    pub financial: FinancialStatus,
    pub fulfillment: FulfillmentState,
    pub cancelled: bool,
    /// What was paid at checkout, when the order is paid and that is not its whole price (the
    /// deposit of a pre-order): the total otherwise.
    pub paid: Option<i64>,
    /// The name of the payment gateway: what the checkout calls the payment method.
    pub gateway: Option<String>,
    /// `web` for an order of the checkout.
    pub source_name: Option<String>,
    /// The returns: their status (`requested`, `open`, `closed`) and the lines sent back, as
    /// `(index of the line, quantity)`.
    pub returns: Vec<(String, Vec<(usize, u32)>)>,
    /// The GID of the location that fulfills the order.
    pub location: Option<String>,
    /// The currency the order is presented in, when it is not the shop's: the amounts above
    /// are the shop's, converted to it at its rate ([`model::Presentment`]).
    pub presentment: Option<model::Presentment>,
    /// The shipments of an order whose lines ship from several locations (a split checkout):
    /// one fulfillment order and one shipping line each. Empty, or one, for an order with one
    /// fulfillment order at [`Self::location`] and the shipping line of [`Self::shipping`].
    pub shipments: Vec<ShipmentDraft>,
}

/// A shipment of an [`OrderDraft`]: a delivery group of the checkout.
#[derive(Clone, Debug, Default)]
pub struct ShipmentDraft {
    /// The positions of its lines in [`OrderDraft::lines`].
    pub lines: Vec<usize>,
    /// The GID of the location it ships from.
    pub location: Option<String>,
    /// The rate chosen for it.
    pub shipping: Option<ShippingDraft>,
}

/// `(key, lines, location, shipping)` of a fulfillment order [`insert_order`] makes: the key its
/// ids derive from, the positions of its lines, the GID of its location and its rate.
type PlannedFulfillmentOrder<'d> = (
    String,
    Vec<usize>,
    Option<&'d str>,
    Option<&'d ShippingDraft>,
);

/// A line of an [`OrderDraft`].
#[derive(Clone, Debug, Default)]
pub struct LineDraft {
    pub product: Option<String>,
    pub variant: Option<String>,
    pub inventory_item: Option<String>,
    /// The product title.
    pub title: String,
    /// The variant title, `None` for the default variant.
    pub variant_title: Option<String>,
    pub sku: Option<String>,
    pub vendor: Option<String>,
    pub quantity: u32,
    /// The price of one unit, before discounts, in cents.
    pub unit_price: i64,
    /// Optional explicit unit price in the presentment currency, in cents (`orderCreate`).
    pub presentment_unit_price: Option<i64>,
    /// What the discounts took off the line in all, in cents.
    pub discount: i64,
    /// Optional explicit line discount in the presentment currency, in cents (`orderCreate`).
    pub presentment_discount: Option<i64>,
    pub requires_shipping: bool,
    pub taxable: bool,
    pub gift_card: bool,
    /// An `Image`.
    pub image: Option<Value>,
    /// A `Weight`, and the weight of one unit in grams.
    pub weight: Option<Value>,
    pub grams: u64,
    pub attributes: Vec<(String, String)>,
    /// The `LineItemGroup` of the bundle the line is a component of.
    pub group: Option<String>,
}

/// The shipping line of an [`OrderDraft`].
#[derive(Clone, Debug, Default)]
pub struct ShippingDraft {
    pub title: String,
    /// The handle of the rate chosen, for an order of the checkout.
    pub handle: Option<String>,
    /// Before and after the shipping discounts, in cents.
    pub original: i64,
    pub discounted: i64,
    /// Optional explicit amounts in the presentment currency, in cents (`orderCreate`).
    pub presentment_original: Option<i64>,
    pub presentment_discounted: Option<i64>,
}

/// The financial status of an order, as the store data and Shopify's `OrderDisplayFinancialStatus`
/// name it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FinancialStatus {
    #[default]
    Paid,
    Pending,
    Authorized,
    PartiallyPaid,
    PartiallyRefunded,
    Refunded,
    Voided,
    Expired,
}

impl FinancialStatus {
    /// The status the store data writes (`paid`, `partially_refunded`, …); paid when unknown.
    pub fn parse(text: &str) -> FinancialStatus {
        match text.to_ascii_lowercase().replace('-', "_").as_str() {
            "pending" => FinancialStatus::Pending,
            "authorized" => FinancialStatus::Authorized,
            "partially_paid" => FinancialStatus::PartiallyPaid,
            "partially_refunded" => FinancialStatus::PartiallyRefunded,
            "refunded" => FinancialStatus::Refunded,
            "voided" => FinancialStatus::Voided,
            "expired" => FinancialStatus::Expired,
            _ => FinancialStatus::Paid,
        }
    }

    pub fn graphql(self) -> &'static str {
        match self {
            FinancialStatus::Paid => "PAID",
            FinancialStatus::Pending => "PENDING",
            FinancialStatus::Authorized => "AUTHORIZED",
            FinancialStatus::PartiallyPaid => "PARTIALLY_PAID",
            FinancialStatus::PartiallyRefunded => "PARTIALLY_REFUNDED",
            FinancialStatus::Refunded => "REFUNDED",
            FinancialStatus::Voided => "VOIDED",
            FinancialStatus::Expired => "EXPIRED",
        }
    }

    /// Whether the money was taken.
    fn captured(self) -> bool {
        matches!(
            self,
            FinancialStatus::Paid
                | FinancialStatus::PartiallyPaid
                | FinancialStatus::PartiallyRefunded
                | FinancialStatus::Refunded
        )
    }
}

/// How much of an order was fulfilled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FulfillmentState {
    #[default]
    Unfulfilled,
    /// Some of it: which lines the data does not say, so the first line is (or, for an order of
    /// one line, half of its units).
    Partial,
    Fulfilled,
}

impl FulfillmentState {
    /// The status the store data writes (`fulfilled`, `unfulfilled`, `partial`).
    pub fn parse(text: &str) -> FulfillmentState {
        match text.to_ascii_lowercase().as_str() {
            "fulfilled" | "shipped" => FulfillmentState::Fulfilled,
            "partial" | "partially_fulfilled" => FulfillmentState::Partial,
            _ => FulfillmentState::Unfulfilled,
        }
    }
}

pub fn order_gid(order: &Order) -> String {
    gid("Order", order.id)
}

/// A line item: from the order's id and the line's position, which lsf-core gives no id.
fn line_item_gid(order_id: u64, position: usize) -> String {
    gid(
        "LineItem",
        stable_id("line_item", &format!("{order_id}/{position}")),
    )
}

/// An id made of the order and a key, for the records an order implies.
fn derived(type_name: &str, kind: &str, order: &str, key: &str) -> String {
    gid(type_name, stable_id(kind, &format!("{order}/{key}")))
}

/// The setting of the shop that holds the checkout's tax rate, in basis points (2000 is 20 %):
/// draft orders compute their taxes with it.
pub const TAX_RATE_SETTING: &str = "taxRateBps";

/// The checkout's tax rate ([`TAX_RATE_SETTING`]), in basis points: 0 without one.
pub fn tax_rate_setting(state: &ShopState) -> i64 {
    state
        .setting(TAX_RATE_SETTING)
        .and_then(Value::as_i64)
        .unwrap_or(0)
}

/// The setting of the shop that holds the checkout's delivery rates (`checkout.shipping_rates`:
/// `[{handle, title, price (cents), description, kind}]`): what a draft order may be delivered
/// by.
pub const DELIVERY_RATES_SETTING: &str = "deliveryRates";

pub fn seed(seed: &mut Seed) {
    let store = seed.store;
    seed.state
        .set_setting(TAX_RATE_SETTING, json!(store.checkout.tax_rate_bps));
    // The checkout's delivery rates: what a draft order may be delivered by.
    let rates: Vec<Value> = store
        .checkout
        .shipping_rates
        .iter()
        .map(|rate| {
            json!({
                "handle": rate.handle,
                "title": rate.title,
                "price": rate.price,
                "description": rate.description,
                "kind": match rate.kind {
                    lsf_core::store::model::CheckoutDeliveryKind::Shipping => "SHIPPING",
                    lsf_core::store::model::CheckoutDeliveryKind::PickUp => "PICK_UP",
                    lsf_core::store::model::CheckoutDeliveryKind::Local => "LOCAL",
                },
            })
        })
        .collect();
    seed.state
        .set_setting(DELIVERY_RATES_SETTING, Value::Array(rates));
    payments::seed(&mut seed.state);
    shopify_payments::seed(&mut seed.state);
    let location = catalog::locations(store).first().map(catalog::location_gid);
    for customer in &store.customers {
        for order in &customer.orders {
            let lines = order
                .line_items
                .iter()
                .map(|line| {
                    let product = &store.products[line.variant.0];
                    let variant = &product.variants[line.variant.1];
                    line_draft(seed, product, variant, line.quantity)
                })
                .collect();
            // The rate of the checkout that costs what the order paid for shipping names it.
            let shipping =
                (order.shipping_price > 0 || order.shipping_address.is_some()).then(|| {
                    let rate = store
                        .checkout
                        .shipping_rates
                        .iter()
                        .find(|rate| rate.price == order.shipping_price);
                    ShippingDraft {
                        title: rate
                            .map_or_else(|| "Shipping".to_string(), |rate| rate.title.clone()),
                        handle: rate.map(|rate| rate.handle.clone()),
                        original: order.shipping_price,
                        discounted: order.shipping_price,
                        ..ShippingDraft::default()
                    }
                });
            let draft = OrderDraft {
                id: order_gid(order),
                name: order.name.clone(),
                number: order.order_number,
                created_at: order.created_at,
                customer: Some(customers::customer_gid(customer)),
                email: Some(customer.email.clone()).filter(|email| !email.is_empty()),
                phone: Some(customer.phone.clone()).filter(|phone| !phone.is_empty()),
                accepts_marketing: customer.accepts_marketing,
                tax_exempt: customer.tax_exempt,
                lines,
                shipping_address: order
                    .shipping_address
                    .as_ref()
                    .map(|address| value::mailing_address(address, "Address")),
                billing_address: order
                    .billing_address
                    .as_ref()
                    .map(|address| value::mailing_address(address, "Address")),
                shipping,
                tax: order.tax_price,
                order_discount: 0,
                discount_codes: Vec::new(),
                note: Some(order.note.clone()).filter(|note| !note.is_empty()),
                attributes: Vec::new(),
                financial: FinancialStatus::parse(&order.financial_status),
                fulfillment: FulfillmentState::parse(&order.fulfillment_status),
                cancelled: order.cancelled,
                paid: None,
                gateway: None,
                source_name: None,
                returns: order
                    .returns
                    .iter()
                    .map(|sent| (sent.status.clone(), sent.lines.clone()))
                    .collect(),
                location: location.clone(),
                presentment: None,
                shipments: Vec::new(),
                ..OrderDraft::default()
            };
            insert_order(&mut seed.state, &draft);
        }
    }
    for customer in &store.customers {
        customers::refresh_customer(&mut seed.state, &customers::customer_gid(customer));
    }
}

/// A line of an order for a variant of the store.
fn line_draft(seed: &Seed, product: &Product, variant: &Variant, quantity: u32) -> LineDraft {
    let image = variant
        .media_index
        .and_then(|index| product.media.get(index))
        .and_then(|media| media.preview.as_ref())
        .or_else(|| product.images().next())
        .map(|image| seed.image(image, "ImageSource"));
    LineDraft {
        group: None,
        product: Some(catalog::product_gid(product)),
        variant: Some(catalog::variant_gid(variant)),
        inventory_item: Some(catalog::inventory_item_gid(variant.id)),
        title: product.title.clone(),
        variant_title: (!product.has_only_default_variant()).then(|| variant.title.clone()),
        sku: Some(variant.sku.clone()).filter(|sku| !sku.is_empty()),
        vendor: Some(product.vendor.clone()).filter(|vendor| !vendor.is_empty()),
        quantity,
        unit_price: variant.price,
        discount: 0,
        requires_shipping: variant.requires_shipping,
        taxable: variant.taxable,
        gift_card: product.gift_card,
        image,
        weight: Some(json!({
            "unit": catalog::weight_unit(&variant.weight_unit),
            "value": lsf_core::store::weight_in_unit(variant.weight, &variant.weight_unit),
        })),
        grams: variant.weight,
        attributes: Vec::new(),
        ..LineDraft::default()
    }
}

/// The quantity of each line a fulfillment of the order holds.
fn fulfilled_quantities(draft: &OrderDraft) -> Vec<u32> {
    match draft.fulfillment {
        FulfillmentState::Unfulfilled => vec![0; draft.lines.len()],
        FulfillmentState::Fulfilled => draft.lines.iter().map(|line| line.quantity).collect(),
        FulfillmentState::Partial if draft.lines.len() == 1 => vec![draft.lines[0].quantity / 2],
        FulfillmentState::Partial => draft
            .lines
            .iter()
            .enumerate()
            .map(|(index, line)| if index == 0 { line.quantity } else { 0 })
            .collect(),
    }
}

/// Turns a draft into records: the order, its line items, its fulfillment order, its
/// fulfillment and transactions as its state implies, its returns. Updates the customer's
/// derived fields. Returns the GID of the order.
pub fn insert_order(state: &mut ShopState, draft: &OrderDraft) -> String {
    let currency = state.currency();
    let taxes_included = state
        .shop()
        .and_then(|shop| shop.get("taxesIncluded"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let presentment = draft.presentment.as_ref();
    let pres = |shop: i64, explicit: Option<i64>| match (presentment, explicit) {
        (Some(_), Some(cents)) => cents,
        (Some(p), None) => p.from_shop(shop),
        (None, _) => shop,
    };
    let bag = |shop: i64, presentment_cents: i64| match presentment {
        Some(p) => value::money_bag_in(shop, &currency, presentment_cents, &p.currency),
        None => value::money_bag(shop, &currency),
    };
    let order = draft.id.clone();
    let created = date_time(draft.created_at);
    let fulfilled = fulfilled_quantities(draft);
    let attributes = |attributes: &[(String, String)]| -> Vec<Value> {
        attributes
            .iter()
            .map(|(key, value)| json!({"key": key, "value": value}))
            .collect()
    };

    // The line items.
    let mut line_items = Vec::new();
    let mut subtotal = 0;
    let mut subtotal_p = 0;
    let mut line_discounts = 0;
    let mut line_discounts_p = 0;
    let mut quantity = 0;
    let mut grams: u64 = 0;
    let order_number = gid_number(&order);
    for (position, line) in draft.lines.iter().enumerate() {
        let id = line_item_gid(order_number, position);
        let unit_p = pres(line.unit_price, line.presentment_unit_price);
        let discount_p = pres(line.discount, line.presentment_discount);
        let discounted = line.unit_price * i64::from(line.quantity) - line.discount;
        let discounted_p = unit_p * i64::from(line.quantity) - discount_p;
        let unfulfilled = line.quantity - fulfilled[position];
        subtotal += discounted;
        subtotal_p += discounted_p;
        line_discounts += line.discount;
        line_discounts_p += discount_p;
        quantity += line.quantity;
        grams = line
            .grams
            .saturating_mul(u64::from(line.quantity))
            .saturating_add(grams);
        state.insert(line_item_record_with_presentment(
            &id,
            line,
            &currency,
            presentment,
            unfulfilled,
            draft.financial.captured(),
            &created,
        ));
        line_items.push(id);
    }
    let shipping_original = draft
        .shipping
        .as_ref()
        .map_or(0, |shipping| shipping.original);
    let shipping_original_p = draft.shipping.as_ref().map_or(0, |shipping| {
        pres(shipping.original, shipping.presentment_original)
    });
    let shipping_discounted = draft
        .shipping
        .as_ref()
        .map_or(0, |shipping| shipping.discounted);
    let shipping_discounted_p = draft.shipping.as_ref().map_or(0, |shipping| {
        pres(shipping.discounted, shipping.presentment_discounted)
    });
    let order_discount_p = pres(draft.order_discount, draft.presentment_order_discount);
    let tax_p = pres(draft.tax, draft.presentment_tax);
    let subtotal = subtotal - draft.order_discount;
    let subtotal_p = subtotal_p - order_discount_p;
    // The tax is on top, as the storefront's `order.total_price` and the checkout count it.
    let total = subtotal + shipping_discounted + draft.tax;
    let total_p = subtotal_p + shipping_discounted_p + tax_p;
    let discounts = line_discounts + draft.order_discount + shipping_original - shipping_discounted;
    let discounts_p =
        line_discounts_p + order_discount_p + shipping_original_p - shipping_discounted_p;
    let (paid, paid_p) = match draft.financial {
        FinancialStatus::Paid | FinancialStatus::PartiallyRefunded | FinancialStatus::Refunded => {
            match draft.paid {
                Some(paid) => (paid, pres(paid, None)),
                None => (total, total_p),
            }
        }
        FinancialStatus::PartiallyPaid => match draft.paid {
            Some(paid) => (paid, pres(paid, None)),
            None => (0, 0),
        },
        _ => (0, 0),
    };
    let (refunded, refunded_p) = if draft.financial == FinancialStatus::Refunded {
        (paid, paid_p)
    } else {
        (0, 0)
    };
    let fully_fulfilled = draft.fulfillment == FulfillmentState::Fulfilled;

    // The fulfillment order: every order has one, at the location that fulfills it; an order
    // whose lines ship from several locations has one per shipment, as Shopify splits the order
    // of a split cart.
    let location = draft
        .location
        .as_deref()
        .filter(|location| state.contains(location));
    let fulfillment_order = derived("FulfillmentOrder", "fulfillment_order", &order, "1");
    let fulfillment = derived("Fulfillment", "fulfillment", &order, "1");
    let has_fulfillment = fulfilled.iter().any(|quantity| *quantity > 0);
    let split = draft.shipments.len() > 1 && !has_fulfillment;
    let mut order_lines = Vec::new();
    let mut fulfillment_lines = Vec::new();
    for (position, line) in draft.lines.iter().enumerate() {
        let line_item = &line_items[position];
        let id = derived(
            "FulfillmentOrderLineItem",
            "fulfillment_order_line_item",
            &order,
            &position.to_string(),
        );
        state.insert(value::object(json!({
            "__typename": "FulfillmentOrderLineItem",
            "id": id,
            "lineItem": line_item,
            "totalQuantity": line.quantity,
            "remainingQuantity": line.quantity - fulfilled[position],
            "productTitle": line.title,
            "variantTitle": line.variant_title,
            "sku": line.sku,
            "vendor": line.vendor,
            "variant": line.variant,
            "inventoryItemId": line.inventory_item,
            "requiresShipping": line.requires_shipping,
            "image": line.image,
            "weight": line.weight,
            "warnings": [],
        })));
        order_lines.push(id);
        if fulfilled[position] > 0 {
            let id = derived(
                "FulfillmentLineItem",
                "fulfillment_line_item",
                &order,
                &position.to_string(),
            );
            let share = line.unit_price * i64::from(fulfilled[position]);
            let unit_p = pres(line.unit_price, line.presentment_unit_price);
            let discount_p = pres(line.discount, line.presentment_discount);
            let share_p = unit_p * i64::from(fulfilled[position]);
            let discounted = share
                - model::share(
                    line.discount,
                    i64::from(fulfilled[position]),
                    i64::from(line.quantity.max(1)),
                );
            let discounted_p = share_p
                - model::share(
                    discount_p,
                    i64::from(fulfilled[position]),
                    i64::from(line.quantity.max(1)),
                );
            state.insert(value::object(json!({
                "__typename": "FulfillmentLineItem",
                "id": id,
                "lineItem": line_item,
                "quantity": fulfilled[position],
                "originalTotalSet": bag(share, share_p),
                "discountedTotalSet": bag(discounted, discounted_p),
                "createdAt": created,
            })));
            fulfillment_lines.push((position, id));
        }
    }
    let status = if draft.cancelled {
        "CANCELLED"
    } else if fully_fulfilled {
        "CLOSED"
    } else if has_fulfillment {
        "IN_PROGRESS"
    } else {
        "OPEN"
    };
    let method = match draft.shipping.as_ref() {
        Some(_) => "SHIPPING",
        None if draft.lines.iter().any(|line| line.requires_shipping) => "SHIPPING",
        None => "NONE",
    };
    let shipments: Vec<PlannedFulfillmentOrder> = if split {
        let mut shipments: Vec<_> = draft
            .shipments
            .iter()
            .enumerate()
            .map(|(index, shipment)| {
                (
                    (index + 1).to_string(),
                    shipment.lines.clone(),
                    shipment
                        .location
                        .as_deref()
                        .filter(|location| state.contains(location))
                        .or(location),
                    shipment.shipping.as_ref(),
                )
            })
            .collect();
        // A line of no shipment (one that needs no shipping) is fulfilled with the first.
        let placed: Vec<usize> = draft
            .shipments
            .iter()
            .flat_map(|s| s.lines.clone())
            .collect();
        let rest = (0..draft.lines.len()).filter(|position| !placed.contains(position));
        shipments[0].1.extend(rest);
        shipments[0].1.sort_unstable();
        shipments
    } else {
        vec![(
            "1".to_string(),
            (0..draft.lines.len()).collect(),
            location,
            draft.shipping.as_ref(),
        )]
    };
    let mut fulfillment_orders = Vec::new();
    for (key, positions, location, shipping) in &shipments {
        let id = derived("FulfillmentOrder", "fulfillment_order", &order, key);
        let assigned = location.map_or(json!({"name": "", "countryCode": "US"}), |location| {
            model::assigned_location_value(state, location)
        });
        let destination = draft.shipping_address.as_ref().map(|address| {
            let id = derived(
                "FulfillmentOrderDestination",
                "fulfillment_order_destination",
                &order,
                key,
            );
            lifecycle::destination(address, json!(id), json!(draft.email))
        });
        state.insert(value::object(json!({
            "__typename": "FulfillmentOrder",
            "id": id,
            "order": order,
            "orderId": order,
            "orderName": draft.name,
            "orderProcessedAt": created,
            "status": status,
            "requestStatus": "UNSUBMITTED",
            "assignedLocation": assigned,
            "destination": destination,
            "deliveryMethod": {
                "id": derived("DeliveryMethod", "delivery_method", &order, key),
                "methodType": method,
                "presentedName": shipping.map(|shipping| shipping.title.clone()),
                "serviceCode": shipping.and_then(|shipping| shipping.handle.clone()),
            },
            "lineItems": positions.iter().map(|position| &order_lines[*position]).collect::<Vec<_>>(),
            "fulfillments": if has_fulfillment { vec![fulfillment.clone()] } else { Vec::new() },
            "fulfillmentHolds": [],
            "fulfillAt": created,
            "createdAt": created,
            "updatedAt": created,
        })));
        fulfillment_orders.push(id);
    }

    if has_fulfillment {
        state.insert(value::object(json!({
            "__typename": "Fulfillment",
            "id": fulfillment,
            "name": format!("{}-F1", draft.name),
            "order": order,
            "status": "SUCCESS",
            "displayStatus": "FULFILLED",
            "location": location,
            "fulfillmentLineItems": fulfillment_lines.iter().map(|(_, id)| id).collect::<Vec<_>>(),
            "fulfillmentOrders": [fulfillment_order],
            "totalQuantity": fulfilled.iter().sum::<u32>(),
            "requiresShipping": draft.lines.iter().any(|line| line.requires_shipping),
            "trackingInfo": [],
            "deliveredAt": null,
            "inTransitAt": null,
            "createdAt": created,
            "updatedAt": created,
        })));
    }

    // The transactions of the money the order took (or that is waiting to be captured).
    let mut transactions = Vec::new();
    let mut transaction =
        |state: &mut ShopState, kind: &str, amount: i64, amount_p: i64, parent: Option<&str>| {
            let id = derived(
                "OrderTransaction",
                "order_transaction",
                &order,
                &(transactions.len() + 1).to_string(),
            );
            state.insert(value::object(json!({
                "__typename": "OrderTransaction",
                "id": id,
                "kind": kind,
                "status": "SUCCESS",
                "amountSet": bag(amount, amount_p),
                "gateway": draft.gateway,
                "formattedGateway": draft.gateway,
                "order": order,
                "parentTransaction": parent,
                "test": false,
                "manuallyCapturable": kind == "AUTHORIZATION",
                "createdAt": created,
                "processedAt": created,
                "fees": [],
            })));
            transactions.push(id.clone());
            id
        };
    match draft.financial {
        FinancialStatus::Authorized => {
            transaction(state, "AUTHORIZATION", total, total_p, None);
        }
        status if status.captured() && paid > 0 => {
            let sale = transaction(state, "SALE", paid, paid_p, None);
            if status == FinancialStatus::Refunded {
                transaction(state, "REFUND", refunded, refunded_p, Some(&sale));
            }
        }
        _ => {}
    }
    // The tender transactions of the money they moved; the caller emits their events.
    for made in &transactions {
        payments::record_tender(state, made);
    }

    // The returns. A line that was fulfilled comes back as a `ReturnLineItem` of its
    // fulfillment; one that was not, as an `UnverifiedReturnLineItem`.
    let mut returns = Vec::new();
    let mut return_status = "NO_RETURN";
    for (index, (status, lines)) in draft.returns.iter().enumerate() {
        let id = derived("Return", "return", &order, &index.to_string());
        let status = match status.to_ascii_lowercase().as_str() {
            "requested" => "REQUESTED",
            "closed" => "CLOSED",
            "declined" => "DECLINED",
            "canceled" | "cancelled" => "CANCELED",
            _ => "OPEN",
        };
        return_status = match status {
            "REQUESTED" => "RETURN_REQUESTED",
            "OPEN" => "IN_PROGRESS",
            "CLOSED" => "RETURNED",
            _ => return_status,
        };
        let mut return_lines = Vec::new();
        for (rank, (position, quantity)) in lines.iter().enumerate() {
            let Some(line) = draft.lines.get(*position) else {
                continue;
            };
            let processed = if status == "CLOSED" { *quantity } else { 0 };
            let fulfillment_line = fulfillment_lines
                .iter()
                .find(|(fulfilled, _)| fulfilled == position)
                .map(|(_, id)| id.clone());
            let line_id = derived(
                if fulfillment_line.is_some() {
                    "ReturnLineItem"
                } else {
                    "UnverifiedReturnLineItem"
                },
                "return_line_item",
                &id,
                &rank.to_string(),
            );
            let mut record = value::object(json!({
                "__typename": crate::admin::state::gid_type(&line_id),
                "id": line_id,
                "quantity": quantity,
                "processedQuantity": processed,
                "unprocessedQuantity": quantity - processed,
                "processableQuantity": if status == "OPEN" { quantity - processed } else { 0 },
                "refundableQuantity": quantity,
                "refundedQuantity": 0,
                "returnReasonNote": "",
                "customerNote": null,
            }));
            match fulfillment_line {
                Some(fulfillment_line) => {
                    record.insert("fulfillmentLineItem".to_string(), json!(fulfillment_line));
                }
                None => {
                    record.insert(
                        "unitPrice".to_string(),
                        value::money_v2(line.unit_price, &currency),
                    );
                }
            }
            state.insert(record);
            return_lines.push(line_id);
        }
        state.insert(value::object(json!({
            "__typename": "Return",
            "id": id,
            "name": format!("{}-R{}", draft.name, index + 1),
            "status": status,
            "order": order,
            "returnLineItems": return_lines,
            "totalQuantity": lines.iter().map(|(_, quantity)| quantity).sum::<u32>(),
            "createdAt": created,
            "closedAt": if status == "CLOSED" { json!(created) } else { Value::Null },
            "exchangeLineItems": [],
            "returnShippingFees": [],
            "reverseFulfillmentOrders": [],
        })));
        // An open or closed return has its reverse fulfillment order.
        if matches!(status, "OPEN" | "CLOSED") {
            return_extras::open_reverse_fulfillment(state, &id);
            return_extras::follow_return(state, &id);
        }
        returns.push(id);
    }

    let shipping_line_of = |key: &str, shipping: &ShippingDraft| {
        let orig_p = pres(shipping.original, shipping.presentment_original);
        let disc_p = pres(shipping.discounted, shipping.presentment_discounted);
        json!({
            "id": derived("ShippingLine", "shipping_line", &order, key),
            "title": shipping.title,
            "code": shipping.handle.clone().unwrap_or_else(|| shipping.title.clone()),
            "shippingRateHandle": shipping.handle,
            "source": "shopify",
            "custom": false,
            "isRemoved": false,
            "originalPriceSet": bag(shipping.original, orig_p),
            "discountedPriceSet": bag(shipping.discounted, disc_p),
            "currentDiscountedPriceSet": bag(shipping.discounted, disc_p),
            "discountAllocations": [],
            "taxLines": [],
            "createdAt": created,
        })
    };
    let shipping_line = draft
        .shipping
        .as_ref()
        .map(|shipping| shipping_line_of("1", shipping));
    // One shipping line per shipment of a split order, each with the rate chosen for it.
    let shipping_lines: Vec<Value> = if split {
        shipments
            .iter()
            .filter_map(|(key, _, _, shipping)| Some(shipping_line_of(key, (*shipping)?)))
            .collect()
    } else {
        shipping_line.iter().cloned().collect()
    };
    let shipping_line = shipping_lines.first().cloned().or(shipping_line);
    let tax_lines: Vec<Value> = (draft.tax > 0 || tax_p > 0)
        .then(|| json!({"title": "Tax", "priceSet": bag(draft.tax, tax_p)}))
        .into_iter()
        .collect();
    let display_fulfillment = match draft.fulfillment {
        FulfillmentState::Fulfilled => "FULFILLED",
        FulfillmentState::Partial => "PARTIALLY_FULFILLED",
        FulfillmentState::Unfulfilled => "UNFULFILLED",
    };
    let financial = draft.financial;
    let mut record = value::object(json!({
        "__typename": "Order",
        "id": order,
        "name": draft.name,
        "number": draft.number,
        "createdAt": created,
        "processedAt": created,
        "updatedAt": created,
        "cancelledAt": if draft.cancelled { json!(created) } else { Value::Null },
        "cancelReason": if draft.cancelled { json!("OTHER") } else { Value::Null },
        "confirmed": true,
        "test": false,
        "email": draft.email,
        "phone": draft.phone,
        "customer": draft.customer,
        "purchasingEntity": draft.customer,
        "customerAcceptsMarketing": draft.accepts_marketing,
        "currencyCode": currency,
        "presentmentCurrencyCode": draft
            .presentment
            .as_ref()
            .map_or(currency.as_str(), |presentment| presentment.currency.as_str()),
        "taxesIncluded": taxes_included,
        "taxExempt": draft.tax_exempt,
        "estimatedTaxes": false,
        "dutiesIncluded": false,
        "edited": false,
        "note": draft.note.as_deref().map_or(Value::Null, text),
        "tags": [],
        "customAttributes": attributes(&draft.attributes),
        "discountCode": draft.discount_codes.first(),
        "discountCodes": draft.discount_codes,
        "sourceName": draft.source_name,
        "lineItems": line_items,
        "shippingAddress": draft.shipping_address,
        "billingAddress": draft.billing_address,
        "displayAddress": draft.billing_address.as_ref().or(draft.shipping_address.as_ref()),
        "billingAddressMatchesShippingAddress": match (&draft.billing_address, &draft.shipping_address) {
            (Some(billing), Some(shipping)) => same_address(billing, shipping),
            _ => false,
        },
        "shippingLine": shipping_line,
        "shippingLines": shipping_lines,
        "taxLines": tax_lines,
        "currentTaxLines": tax_lines,
    }));
    // The amounts, then the state of the order.
    record.extend(value::object(json!({
        "subtotalLineItemsQuantity": quantity,
        "currentSubtotalLineItemsQuantity": quantity,
        "subtotalPriceSet": bag(subtotal, subtotal_p),
        "currentSubtotalPriceSet": bag(subtotal, subtotal_p),
        "totalShippingPriceSet": bag(shipping_discounted, shipping_discounted_p),
        "currentShippingPriceSet": bag(shipping_discounted, shipping_discounted_p),
        "totalTaxSet": bag(draft.tax, tax_p),
        "currentTotalTaxSet": bag(draft.tax, tax_p),
        "totalDiscountsSet": bag(discounts, discounts_p),
        "currentTotalDiscountsSet": bag(discounts, discounts_p),
        "cartDiscountAmountSet": bag(draft.order_discount, order_discount_p),
        "currentCartDiscountAmountSet": bag(draft.order_discount, order_discount_p),
        "totalPriceSet": bag(total, total_p),
        "currentTotalPriceSet": bag(total, total_p),
        "originalTotalPriceSet": bag(total, total_p),
        "totalReceivedSet": bag(paid, paid_p),
        "netPaymentSet": bag(paid - refunded, paid_p - refunded_p),
        "totalRefundedSet": bag(refunded, refunded_p),
        "totalRefundedShippingSet": bag(0, 0),
        "totalOutstandingSet": bag(
            if financial.captured() { (total - paid).max(0) } else { total },
            if financial.captured() { (total_p - paid_p).max(0) } else { total_p },
        ),
        "totalCapturableSet": bag(
            if financial == FinancialStatus::Authorized { total } else { 0 },
            if financial == FinancialStatus::Authorized { total_p } else { 0 },
        ),
        "totalTipReceivedSet": bag(0, 0),
        "totalWeight": grams.to_string(),
        "currentTotalWeight": grams.to_string(),
    })));
    record.extend(value::object(json!({
        "displayFinancialStatus": financial.graphql(),
        "displayFulfillmentStatus": display_fulfillment,
        "fullyPaid": financial.captured() && paid >= total,
        "unpaid": matches!(financial, FinancialStatus::Pending | FinancialStatus::Authorized | FinancialStatus::Expired | FinancialStatus::Voided),
        "capturable": financial == FinancialStatus::Authorized,
        "canMarkAsPaid": matches!(financial, FinancialStatus::Pending | FinancialStatus::PartiallyPaid) && !draft.cancelled,
        "refundable": financial.captured() && financial != FinancialStatus::Refunded,
        "restockable": !draft.cancelled,
        "fulfillable": !draft.cancelled && !fully_fulfilled,
        "requiresShipping": draft.lines.iter().any(|line| line.requires_shipping),
        "returnStatus": return_status,
        "returns": returns,
        "fulfillments": if has_fulfillment { vec![fulfillment] } else { Vec::new() },
        "fulfillmentOrders": fulfillment_orders,
        "transactions": transactions,
        "refunds": [],
        "discountApplications": [],
        "metafields": [],
        "paymentTerms": null,
        "shopifyProtect": null,
    })));
    if let Some(presentment) = &draft.presentment {
        record.insert(model::PRESENTMENT.into(), presentment.to_value());
    }
    state.insert(record);
    // The amounts in the presentment currency, on the order and its records.
    model::apply_presentment(state, &order);
    if let Some(customer) = &draft.customer {
        customers::refresh_customer(state, customer);
    }
    order
}

/// The `LineItem` record of a line: `unfulfilled` of its units left to ship, refundable when
/// the order's money was taken.
pub fn line_item_record(
    id: &str,
    line: &LineDraft,
    currency: &str,
    unfulfilled: u32,
    captured: bool,
    created: &str,
) -> crate::admin::state::Record {
    line_item_record_with_presentment(id, line, currency, None, unfulfilled, captured, created)
}

fn line_item_record_with_presentment(
    id: &str,
    line: &LineDraft,
    currency: &str,
    presentment: Option<&model::Presentment>,
    unfulfilled: u32,
    captured: bool,
    created: &str,
) -> crate::admin::state::Record {
    let pres = |shop: i64, explicit: Option<i64>| match (presentment, explicit) {
        (Some(_), Some(cents)) => cents,
        (Some(p), None) => p.from_shop(shop),
        (None, _) => shop,
    };
    let bag = |shop: i64, presentment_cents: i64| match presentment {
        Some(p) => value::money_bag_in(shop, currency, presentment_cents, &p.currency),
        None => value::money_bag(shop, currency),
    };
    let unit_p = pres(line.unit_price, line.presentment_unit_price);
    let discount_p = pres(line.discount, line.presentment_discount);
    let original = line.unit_price * i64::from(line.quantity);
    let original_p = unit_p * i64::from(line.quantity);
    let discounted = original - line.discount;
    let discounted_p = original_p - discount_p;
    let unit_after = if line.quantity == 0 {
        line.unit_price
    } else {
        discounted / i64::from(line.quantity)
    };
    let unit_after_p = if line.quantity == 0 {
        unit_p
    } else {
        discounted_p / i64::from(line.quantity)
    };
    let unfulfilled_share = |total: i64| {
        if line.quantity == 0 {
            0
        } else {
            model::share(total, i64::from(unfulfilled), i64::from(line.quantity))
        }
    };
    let name = match &line.variant_title {
        Some(variant) => format!("{} - {variant}", line.title),
        None => line.title.clone(),
    };
    let attributes: Vec<Value> = line
        .attributes
        .iter()
        .map(|(key, value)| json!({"key": key, "value": value}))
        .collect();
    value::object(json!({
        "__typename": "LineItem",
        "id": id,
        "name": name,
        "title": line.title,
        "variantTitle": line.variant_title,
        "sku": line.sku,
        "vendor": line.vendor,
        "quantity": line.quantity,
        "currentQuantity": line.quantity,
        "unfulfilledQuantity": unfulfilled,
        "nonFulfillableQuantity": 0,
        "refundableQuantity": if captured { line.quantity } else { 0 },
        "originalUnitPriceSet": bag(line.unit_price, unit_p),
        "discountedUnitPriceSet": bag(unit_after, unit_after_p),
        "discountedUnitPriceAfterAllDiscountsSet": bag(unit_after, unit_after_p),
        "originalTotalSet": bag(original, original_p),
        "discountedTotalSet": bag(discounted, discounted_p),
        "totalDiscountSet": bag(line.discount, discount_p),
        "unfulfilledOriginalTotalSet": bag(unfulfilled_share(original), unfulfilled_share(original_p)),
        "unfulfilledDiscountedTotalSet": bag(unfulfilled_share(discounted), unfulfilled_share(discounted_p)),
        "requiresShipping": line.requires_shipping,
        "taxable": line.taxable,
        "isGiftCard": line.gift_card,
        "restockable": true,
        "product": line.product,
        "variant": line.variant,
        "image": line.image,
        "weight": line.weight,
        "customAttributes": attributes,
        "lineItemGroup": line.group,
        "discountAllocations": [],
        "taxLines": [],
        "duties": [],
        "sellingPlan": null,
        "createdAt": created,
    }))
}

/// The line of an order placed in the local checkout for `line` of the checkout, with
/// `discount` taken off it, in the `LineItemGroup` `group` when it is a component of a bundle.
fn placed_line(
    state: &ShopState,
    line: &crate::admin::checkout_bridge::ResultLine,
    discount: i64,
    group: Option<String>,
) -> LineDraft {
    let variant = gid("ProductVariant", line.variant_id);
    let variant_record = state.get(&variant);
    // The variant's own item: one the Admin API created has an id of the counter, not
    // the one lsf-core would derive.
    let inventory_item = variant_record
        .and_then(|record| record.get("inventoryItem"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let weight = inventory_item
        .as_deref()
        .and_then(|item| state.get(item))
        .and_then(|item| item.get("measurement"))
        .and_then(|measurement| measurement.get("weight"))
        .cloned();
    LineDraft {
        product: Some(gid("Product", line.product_id)),
        variant: Some(variant.clone()),
        inventory_item,
        title: line.title.clone(),
        variant_title: line
            .variant_title
            .clone()
            .filter(|title| title != "Default Title"),
        sku: line.sku.clone().filter(|sku| !sku.is_empty()),
        vendor: Some(line.vendor.clone()).filter(|vendor| !vendor.is_empty()),
        quantity: line.quantity,
        unit_price: line.unit_price,
        discount,
        requires_shipping: line.requires_shipping,
        taxable: variant_record
            .and_then(|record| record.get("taxable"))
            .and_then(Value::as_bool)
            .unwrap_or(true),
        gift_card: state
            .get(&gid("Product", line.product_id))
            .and_then(|record| record.get("isGiftCard"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        image: None,
        weight,
        grams: 0,
        attributes: line
            .attributes
            .iter()
            .map(|attribute| (attribute.key.clone(), attribute.value.clone()))
            .collect(),
        group,
        ..LineDraft::default()
    }
}

/// `amount` shared in proportion to `weights`, to the cent: the last share takes what the
/// others leave.
fn split(amount: i64, weights: &[i64]) -> Vec<i64> {
    let whole: i64 = weights.iter().sum();
    let mut left = amount;
    weights
        .iter()
        .enumerate()
        .map(|(position, weight)| {
            let share = if position + 1 == weights.len() {
                left
            } else {
                model::share(amount, *weight, whole)
            };
            left -= share;
            share
        })
        .collect()
}

/// Records the `LineItemGroup` of the components of the bundle `line`: its title, quantity,
/// product, variant and attributes, as the parent line had them. Returns its GID.
fn insert_line_item_group(
    state: &mut ShopState,
    line: &crate::admin::checkout_bridge::ResultLine,
) -> String {
    let id = state.new_gid("LineItemGroup");
    let attributes: Vec<Value> = line
        .attributes
        .iter()
        .map(|attribute| json!({"key": attribute.key, "value": attribute.value}))
        .collect();
    state.insert(value::object(json!({
        "__typename": "LineItemGroup",
        "id": id,
        "title": line.title,
        "quantity": line.quantity,
        // A merge's parent variant may not be in the shop: no product then.
        "productId": (line.product_id != 0).then(|| gid("Product", line.product_id)),
        "variantId": gid("ProductVariant", line.variant_id),
        "variantSku": line.sku.as_deref().filter(|sku| !sku.is_empty()),
        "customAttributes": attributes,
    })));
    id
}

/// Whether two `MailingAddress`es are the same place for the same person (their ids aside).
fn same_address(a: &Value, b: &Value) -> bool {
    [
        "firstName",
        "lastName",
        "company",
        "address1",
        "address2",
        "city",
        "provinceCode",
        "countryCodeV2",
        "zip",
    ]
    .iter()
    .all(|key| a.get(key) == b.get(key))
}

/// An order placed in the local checkout, as the checkout knows it once the buyer paid: what
/// the server's `place_order` has. [`record_placed_order`] makes it an order of the shop.
pub struct PlacedOrder<'a> {
    /// The id the checkout gave the order, kept when no order of the shop has it. `None`: a new
    /// id of the shop's counter, as `orderCreate` gives (`gid://shopify/Order/<n>`, a large `n`,
    /// not the order number).
    pub id: Option<&'a str>,
    /// The number of the order (`1004` for `#1004`), kept when no order of the shop has it.
    /// `None`: the shop's next one ([`model::next_order_number`]), as `orderCreate` and a
    /// completed draft order take, so that the checkout and the Admin API share one numbering.
    pub number: Option<u64>,
    pub processed_at: DateTime<Utc>,
    /// The lines, discounts, delivery and costs.
    pub result: &'a crate::admin::checkout_bridge::CheckoutResult,
    /// The logged-in customer, by their lsf-core id.
    pub customer_id: Option<u64>,
    /// The company location the buyer ordered for (a B2B checkout), by its lsf-core id: the
    /// order's `purchasingEntity` is then a `PurchasingCompany`, and the location's counters
    /// count it.
    pub company_location_id: Option<u64>,
    pub email: Option<&'a str>,
    pub phone: Option<&'a str>,
    pub shipping_address: Option<&'a crate::admin::checkout_bridge::Address>,
    pub note: Option<&'a str>,
    pub attributes: &'a [(String, String)],
    /// The name of the payment method chosen: the gateway of the transaction.
    pub payment: Option<&'a str>,
    /// The metafields of the cart (those the checkout UI extensions wrote): the ones an ORDER
    /// definition copies become the order's ([`copy_cart_metafields`]).
    pub metafields: &'a [crate::admin::checkout_bridge::Metafield],
}

/// The `DraftOrderInput` of a checkout a payment customization submitted for review
/// (`orderReviewAdd`): its lines, its buyer (the company location they order for, else the
/// customer), its email, phone, shipping address, note, attributes and the delivery option
/// chosen. The draft takes the shop's prices of the variants: the discounts the checkout's
/// Functions applied are not on it.
pub fn review_draft_input(state: &ShopState, placed: &PlacedOrder) -> Value {
    let result = placed.result;
    let money = |cents: i64| format!("{}.{:02}", cents / 100, (cents % 100).abs());
    let line_items: Vec<Value> = result
        .lines
        .iter()
        .map(|line| {
            json!({
                "variantId": gid("ProductVariant", line.variant_id),
                "quantity": line.quantity,
                "customAttributes": line.attributes.iter().map(|attribute| json!({"key": attribute.key, "value": attribute.value})).collect::<Vec<_>>(),
            })
        })
        .collect();
    let mut input = json!({
        "lineItems": line_items,
        "customAttributes": placed.attributes.iter().map(|(key, value)| json!({"key": key, "value": value})).collect::<Vec<_>>(),
    });
    let fields = input.as_object_mut().expect("an object");
    if let Some(email) = placed.email {
        fields.insert("email".into(), json!(email));
    }
    if let Some(phone) = placed.phone {
        fields.insert("phone".into(), json!(phone));
    }
    if let Some(note) = placed.note {
        fields.insert("note".into(), json!(note));
    }
    if let Some(address) = placed.shipping_address {
        fields.insert(
            "shippingAddress".into(),
            json!({
                "firstName": address.first_name, "lastName": address.last_name,
                "company": address.company, "address1": address.address1,
                "address2": address.address2, "city": address.city,
                "countryCode": address.country_code, "provinceCode": address.province_code,
                "zip": address.zip, "phone": address.phone,
            }),
        );
    }
    let selected = result.delivery_groups.iter().find_map(|group| {
        let handle = group.selected.as_ref()?;
        group.options.iter().find(|option| &option.handle == handle)
    });
    if let Some(option) = selected {
        fields.insert(
            "shippingLine".into(),
            json!({
                "title": option.title,
                "priceWithCurrency": {"amount": money(option.cost), "currencyCode": state.currency()},
            }),
        );
    }
    let customer = placed
        .customer_id
        .map(|id| gid("Customer", id))
        .filter(|customer| state.contains(customer));
    let location = placed
        .company_location_id
        .map(|id| gid("CompanyLocation", id))
        .filter(|location| state.contains(location));
    let company = location
        .as_deref()
        .and_then(|location| state.get(location))
        .and_then(|record| record.get("company"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let contact = placed
        .customer_id
        .map(|id| gid("CompanyContact", id))
        .filter(|contact| state.contains(contact));
    match (company, location, contact, customer) {
        (Some(company), Some(location), Some(contact), _) => {
            fields.insert(
                "purchasingEntity".into(),
                json!({"purchasingCompany": {"companyId": company, "companyLocationId": location, "companyContactId": contact}}),
            );
        }
        (_, _, _, Some(customer)) => {
            fields.insert("purchasingEntity".into(), json!({"customerId": customer}));
        }
        _ => {}
    }
    input
}

/// What the shop recorded of an order placed in the local checkout: its GID and its number,
/// which the checkout shows on its thank-you page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedOrder {
    pub id: String,
    pub number: u64,
}

/// Records an order placed in the local checkout: the order, its lines, its fulfillment order,
/// the transaction of what was paid now; the customer's counters follow. Emits `orders/create`,
/// `order_transactions/create` for the payment, then `orders/paid` when paid in full, as Shopify
/// does for a paid order. The stock is left as it is: the local checkout keeps the stock of the
/// data, so that test purchases never sell a product out. Returns the GID and the number the
/// order got: no two orders of the shop share a number.
///
/// The codes of Shopify's own discount types the checkout applied are checked again first, in
/// this change of the shop ([`code_discounts::redemptions`]): when the buyer can no longer use
/// one (another order took its last use since the checkout was priced), nothing is recorded and
/// the code is the `Err`.
///
/// [`code_discounts::redemptions`]: super::app::code_discounts::redemptions
pub fn record_placed_order(
    state: &mut ShopState,
    placed: &PlacedOrder,
) -> Result<RecordedOrder, super::app::code_discounts::Refused> {
    let result = placed.result;
    let redemptions = super::app::code_discounts::redemptions(
        state,
        result,
        &super::app::code_discounts::Buyer {
            customer_id: placed.customer_id,
            email: placed.email,
        },
    )?;
    let number = placed
        .number
        .filter(|number| state.with_number("Order", "number", *number).is_empty())
        .unwrap_or_else(|| model::next_order_number(state));
    let id = placed
        .id
        .filter(|id| !state.contains(id) && crate::admin::state::gid_type(id) == Some("Order"))
        .map_or_else(|| state.new_gid("Order"), str::to_string);
    // A guest whose email is a customer's places the order as that customer: Shopify links a
    // guest checkout to the customer account with the same email (Help Center behaviour, which
    // shopify.dev does not document). Emails compare ignoring case.
    let customer = match placed.customer_id {
        Some(id) => Some(gid("Customer", id)).filter(|customer| state.contains(customer)),
        None => placed
            .email
            .and_then(|email| super::checkouts::customer_by_email(state, email)),
    };
    let customer_record = customer.as_ref().and_then(|customer| state.get(customer));
    let accepts_marketing = customer_record
        .and_then(|record| record.get("emailMarketingConsent"))
        .and_then(|consent| consent.get("marketingState"))
        .and_then(Value::as_str)
        == Some("SUBSCRIBED");
    let tax_exempt = customer_record
        .and_then(|record| record.get("taxExempt"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // A line a cart transform made of others (an expand, a merge) is ordered as its components,
    // in a group that names the bundle, as Shopify stores a bundle in an order. The discount
    // allocations of each line of the order go with it.
    let mut lines = Vec::new();
    let mut line_allocations = Vec::new();
    // The checkout line each line of the order comes from.
    let mut sources: Vec<&str> = Vec::new();
    for line in &result.lines {
        if line.components.is_empty() {
            lines.push(placed_line(state, line, line.subtotal - line.total, None));
            line_allocations.push(line.discount_allocations.clone());
            sources.push(&line.id);
            continue;
        }
        sources.extend(line.components.iter().map(|_| line.id.as_str()));
        let group = insert_line_item_group(state, line);
        // The components are priced at their own prices; what the bundle costs less (its
        // discounts, a price adjustment of the merge) is shared among them in proportion, so
        // that they cost what the bundle costs, and so is each of its discount allocations.
        let originals: Vec<i64> = line
            .components
            .iter()
            .map(|component| component.unit_price * i64::from(component.quantity))
            .collect();
        let reduction = (originals.iter().sum::<i64>() - line.total).max(0);
        let discounts = split(reduction, &originals);
        let allocations: Vec<Vec<i64>> = line
            .discount_allocations
            .iter()
            .map(|allocation| split(allocation.amount, &originals))
            .collect();
        for (position, component) in line.components.iter().enumerate() {
            lines.push(placed_line(
                state,
                component,
                discounts[position],
                Some(group.clone()),
            ));
            line_allocations.push(
                line.discount_allocations
                    .iter()
                    .zip(&allocations)
                    .map(
                        |(allocation, shares)| crate::admin::checkout_bridge::DiscountAllocation {
                            amount: shares[position],
                            ..allocation.clone()
                        },
                    )
                    .collect(),
            );
        }
    }
    let selected = result.delivery_groups.iter().find_map(|group| {
        let handle = group.selected.as_ref()?;
        group.options.iter().find(|option| &option.handle == handle)
    });
    let shipping = selected.map(|option| ShippingDraft {
        title: option.title.clone(),
        handle: Some(option.handle.clone()),
        original: result
            .delivery_groups
            .iter()
            .filter_map(|group| {
                let handle = group.selected.as_ref()?;
                group.options.iter().find(|option| &option.handle == handle)
            })
            .map(|option| option.original_cost)
            .sum(),
        discounted: result
            .delivery_groups
            .iter()
            .map(crate::admin::checkout_bridge::DeliveryGroup::selected_cost)
            .sum(),
        ..ShippingDraft::default()
    });
    let line_discounts: i64 = result
        .lines
        .iter()
        .map(|line| line.subtotal - line.total)
        .sum();
    let address = placed
        .shipping_address
        .map(|address| super::checkouts::mailing_address(address, &format!("{id}/shipping")));
    let location = state.keys("Location").next().map(str::to_string);
    // A checkout of several delivery groups (lines that ship from several locations) makes an
    // order of as many shipments, each at the location of its group.
    let shipments: Vec<ShipmentDraft> = if result.delivery_groups.len() > 1 {
        result
            .delivery_groups
            .iter()
            .map(|group| ShipmentDraft {
                lines: (0..lines.len())
                    .filter(|position| group.line_ids.iter().any(|id| id == sources[*position]))
                    .collect(),
                location: group.location.map(|location| gid("Location", location)),
                shipping: group.selected.as_ref().and_then(|handle| {
                    let option = group
                        .options
                        .iter()
                        .find(|option| &option.handle == handle)?;
                    Some(ShippingDraft {
                        title: option.title.clone(),
                        handle: Some(option.handle.clone()),
                        original: option.original_cost,
                        discounted: group.selected_cost(),
                        ..ShippingDraft::default()
                    })
                }),
            })
            .collect()
    } else {
        Vec::new()
    };
    let draft = OrderDraft {
        id: id.clone(),
        name: format!("#{number}"),
        number,
        created_at: placed.processed_at,
        customer,
        email: placed.email.map(str::to_string),
        phone: placed.phone.map(str::to_string),
        accepts_marketing,
        tax_exempt,
        lines,
        billing_address: address.clone(),
        shipping_address: address,
        shipping,
        tax: result.cost.tax,
        order_discount: (result.cost.discounts - line_discounts).max(0),
        // A code that took nothing off is not the order's (a free shipping code on a rate over
        // its maximum).
        discount_codes: result
            .discount_codes
            .iter()
            .filter(|status| status.applicable && !status.took_nothing)
            .map(|status| status.code.clone())
            .collect(),
        note: placed.note.map(str::to_string),
        attributes: placed.attributes.to_vec(),
        financial: if result.cost.due_later > 0 {
            FinancialStatus::PartiallyPaid
        } else {
            FinancialStatus::Paid
        },
        fulfillment: FulfillmentState::Unfulfilled,
        cancelled: false,
        paid: Some(result.cost.due_now),
        gateway: placed.payment.map(str::to_string),
        source_name: Some("web".to_string()),
        returns: Vec::new(),
        location,
        presentment: None,
        shipments,
        ..OrderDraft::default()
    };
    let order = insert_order(state, &draft);
    record_discounts(state, &order, result, &line_allocations);
    // The code discounts it was placed with are used once more.
    if !redemptions.is_empty()
        && let Some(record) = state.get_mut(&order)
    {
        record.insert(
            super::app::code_discounts::REDEMPTIONS.into(),
            Value::Array(redemptions),
        );
    }
    super::app::code_discounts::count_uses(state, &order);
    copy_cart_metafields(state, &order, placed.metafields);
    let location = placed
        .company_location_id
        .map(|id| gid("CompanyLocation", id))
        .filter(|location| state.contains(location));
    if let Some(location) = &location {
        let company = state
            .get(location)
            .and_then(|record| record.get("company"))
            .cloned()
            .unwrap_or(Value::Null);
        // The buyer's contact at the company: `CompanyContact/<customer id>`, the seed's.
        let contact = draft
            .customer
            .as_deref()
            .and_then(crate::admin::state::parse_gid)
            .map(|(_, id)| gid("CompanyContact", id))
            .filter(|contact| state.contains(contact));
        if let Some(record) = state.get_mut(&order) {
            record.insert(
                "purchasingEntity".into(),
                json!({"__typename": "PurchasingCompany", "company": company, "location": location, "contact": contact}),
            );
        }
        customers::refresh_company_location(state, location);
    }
    state.emit("orders/create", &order);
    // What Shopify fires for a paid online order: the order, the transaction of the payment,
    // then `orders/paid`.
    for transaction in state
        .get(&order)
        .map(|record| gids(record.get("transactions")))
        .unwrap_or_default()
    {
        state.emit("order_transactions/create", &transaction);
        payments::emit_tender(state, &transaction);
    }
    if draft.financial == FinancialStatus::Paid {
        state.emit("orders/paid", &order);
    }
    // What is left to pay later (a deposit) is charged to the card the buyer paid with.
    if result.cost.due_later > 0 {
        let name = draft
            .customer
            .as_deref()
            .and_then(|customer| state.get(customer))
            .and_then(|customer| customer.get("displayName"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        payments::vault_checkout_card(state, &order, &name);
    }
    Ok(RecordedOrder { id: order, number })
}

/// Copies the metafields of a cart onto the order placed from it, as Shopify does from 2026-04
/// ("Use metafield capabilities" on shopify.dev): a cart metafield is copied when an ORDER
/// definition has its namespace and key, with `cartToOrderCopyable` enabled; without such a
/// definition, nothing is. The definition comes from `metafieldDefinitionCreate`, or from
/// `[order.metafields…]` of `shopify.app.toml` (`content::metafield_definitions::seed_declared`).
/// The app's namespace (`$app`, `$app:<name>`, as the extensions write it) is its reserved one
/// (`app--<app id>`). The order's metafield has the definition's type; a value its type or its
/// validations refuse is not copied (shopify.dev does not say what Shopify does with one).
fn copy_cart_metafields(
    state: &mut ShopState,
    order: &str,
    metafields: &[crate::admin::checkout_bridge::Metafield],
) {
    use super::content::metafields::{
        definition_kind, find_definition, set, shop_currency, stored_namespace, validations_of,
    };
    use super::content::types::{Context, check};
    for metafield in metafields {
        let namespace = stored_namespace(state, Some(&metafield.namespace));
        let Some(definition) = find_definition(state, "ORDER", &namespace, &metafield.key) else {
            continue;
        };
        let copyable = state
            .get(&definition)
            .and_then(|record| record.get("capabilities"))
            .and_then(|capabilities| capabilities.get("cartToOrderCopyable"))
            .and_then(|capability| capability.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let Some(kind) = definition_kind(state, &definition).filter(|_| copyable) else {
            continue;
        };
        let validations = validations_of(state, Some(&definition));
        let currency = shop_currency(state);
        let cx = Context {
            state,
            currency: &currency,
            validations: &validations,
        };
        let Ok(checked) = check(&kind, &metafield.value, &cx) else {
            continue;
        };
        set(state, order, &namespace, &metafield.key, &kind, &checked);
    }
}

/// The discounts of a checkout as its order keeps them: a `DiscountApplication` for each, in the
/// checkout's order (an `AutomaticDiscountApplication`, or a `DiscountCodeApplication` for one of
/// a code), and on each line and on the shipping line the `DiscountAllocation`s the discounts
/// made, which name their application. What `Order.discountApplications`, the lines'
/// `discountAllocations` and the `discount_applications` of the order webhooks read.
fn record_discounts(
    state: &mut ShopState,
    order: &str,
    result: &crate::admin::checkout_bridge::CheckoutResult,
    line_allocations: &[Vec<crate::admin::checkout_bridge::DiscountAllocation>],
) {
    let Some(currency) = state
        .get(order)
        .and_then(|record| record.get("currencyCode"))
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return;
    };
    let applications: Vec<Value> = result
        .discounts
        .iter()
        .enumerate()
        .map(|(index, discount)| {
            let details = &discount.details;
            let value = match details.value {
                crate::admin::checkout_bridge::DiscountValue::Percentage(percentage) => {
                    json!({"__typename": "PricingPercentageValue", "percentage": percentage})
                }
                crate::admin::checkout_bridge::DiscountValue::Fixed(cents) => {
                    let mut money = value::money_v2(cents, &currency);
                    money["__typename"] = json!("MoneyV2");
                    money
                }
            };
            let mut application = json!({
                "index": index,
                "allocationMethod": details.allocation_method.graphql(),
                "targetSelection": details.target_selection.graphql(),
                "targetType": details.target_type.graphql(),
                "value": value,
            });
            match &discount.code {
                Some(code) => {
                    application["__typename"] = json!("DiscountCodeApplication");
                    application["code"] = json!(code);
                }
                None => {
                    application["__typename"] = json!("AutomaticDiscountApplication");
                    application["title"] = json!(discount.title);
                }
            }
            application
        })
        .collect();
    if applications.is_empty() {
        return;
    }
    let allocations = |made: &[crate::admin::checkout_bridge::DiscountAllocation]| -> Value {
        made.iter()
            .filter_map(|allocation| {
                Some(json!({
                    "allocatedAmountSet": value::money_bag(allocation.amount, &currency),
                    "discountApplication": applications.get(allocation.discount)?,
                }))
            })
            .collect()
    };
    for (made, item) in line_allocations.iter().zip(line_items(state, order)) {
        let made = allocations(made);
        if let Some(record) = state.get_mut(&item) {
            record.insert("discountAllocations".to_string(), made);
        }
    }
    let shipping: Vec<crate::admin::checkout_bridge::DiscountAllocation> = result
        .delivery_groups
        .iter()
        .flat_map(|group| group.discount_allocations.iter().cloned())
        .collect();
    let shipping = allocations(&shipping);
    if let Some(record) = state.get_mut(order) {
        for key in ["shippingLine", "shippingLines"] {
            match record.get_mut(key) {
                Some(Value::Object(line)) => {
                    line.insert("discountAllocations".to_string(), shipping.clone());
                }
                Some(Value::Array(lines)) => {
                    for line in lines.iter_mut().filter_map(Value::as_object_mut) {
                        line.insert("discountAllocations".to_string(), shipping.clone());
                    }
                }
                _ => {}
            }
        }
        record.insert(
            "discountApplications".to_string(),
            Value::Array(applications.clone()),
        );
    }
}

/// The line items of a record that has them: an order, a draft order, a fulfillment order.
pub fn line_items(state: &ShopState, order: &str) -> Vec<String> {
    state
        .get(order)
        .map(|record| gids(record.get("lineItems")))
        .unwrap_or_default()
}

/// What happens when the shop's clock passes a date: the payment schedules that came due fire
/// `payment_schedules/due` ([`payments::tick`]), the store credit that expired leaves its
/// account ([`store_credit::tick`]), the days Shopify Payments processed are paid out
/// ([`shopify_payments::tick`]). Runs before every request of the Admin API,
/// and when the clock is moved (`POST /__lsf/admin/clock`).
pub fn tick(state: &mut ShopState) {
    payments::tick(state);
    store_credit::tick(state);
    shopify_payments::tick(state);
}

/// The custom resolvers and the mutations of this family: see "Writing a resolver or a
/// mutation" in `crates/app/docs/admin/design.md`.
pub fn register(registry: &mut crate::admin::resolve::Registry) {
    queries::register(registry);
    lifecycle::register(registry);
    fulfillments::register(registry);
    refunds::register(registry);
    returns::register(registry);
    return_extras::register(registry);
    edits::register(registry);
    edit_extras::register(registry);
    deprecated::register(registry);
    drafts::register(registry);
    draft_extras::register(registry);
    services::register(registry);
    payments::register(registry);
    requested_edits::register(registry);
    risk::register(registry);
    shopify_payments::register(registry);
    store_credit::register(registry);
    tax::register(registry);
}
