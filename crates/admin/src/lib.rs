//! A local Shopify Admin API built on `lsf-core`, without `wasmtime` or `oxc`.
//!
//! `lsf-admin` simulates the GraphQL Admin API (in the versions of [`version`]), OAuth, webhooks,
//! the Partner API, and store sync over an in-memory shop seeded from [`lsf_core::Store`].
//! Constructing [`AdminApi::new`] spawns zero background threads and performs no network I/O.
//!
//! # Unstable `0.x` Rust Facade
//!
//! Embedders can drive shops directly in process or route HTTP requests through
//! [`AdminApi::handle`] (using [`AdminOptions::control_routes`] to control whether `/__lsf/*`
//! control endpoints and `/admin` preview routes are served):
//!
//! - [`AdminApi::execute`] and [`AdminApi::execute_operation`]: run GraphQL queries and mutations
//!   with [`OpContext`] (all scopes, explicit scopes, or an access token) and causal lineage
//!   ([`EventCause`]).
//! - [`AdminApi::view`]: obtain a read-only [`ShopView`] holding no lock across calls (taking
//!   only a brief scoped lock per read) that returns owned JSON records and runs strictly
//!   read-only GraphQL queries (`ShopView::query`).
//! - [`AdminApi::subscribe`] and [`AdminApi::events_since`]: observe committed [`AdminEvent`]s in
//!   strictly increasing `seq` order with structured [`EventDelta`]s and cascade guard limits
//!   ([`EventOptions`]).
//! - [`AdminApi::now`], [`AdminApi::set_clock`], [`AdminApi::advance_clock`], and
//!   [`AdminApi::tick`]: move deterministic clocks and commit due time-based work
//!   (`payment_schedules/due`, `customers/redact`, expired abandoned checkouts), returning a
//!   [`TickReport`].
//! - [`AdminApi::load_fixture`]: atomically validate and insert pre-shaped [`Fixture`] records
//!   verbatim (preserving exact GIDs, `createdAt`, and `updatedAt`, updating field indexes and ID
//!   counters) while emitting zero events.
//! - [`AdminApi::reset`]: restore every shop to its seed and initial [`AdminOptions::clock`],
//!   clear outboxes, throttle buckets, webhook subscriptions, and buffered events while keeping
//!   `EventLog` sequence numbers strictly monotonic and preserving in-process subscribers.
//!
//! # Cargo Features
//!
//! - `network` (default): enables HTTP webhook delivery workers (`ureq` + `rustls`, opt-in at
//!   runtime via `AdminApi::start_webhook_dispatcher` or `AdminApi::with_webhook_dispatcher`) and
//!   remote URL source prefetching. Implies `webhooks`.
//! - `embedded-ui` (default): embeds the local admin preview UI and offline GraphiQL assets.
//! - `webhooks` (default): enables webhook subscriptions, payload builders, delivery logs,
//!   GraphQL webhook mutations, and `/__lsf/webhooks/*` control endpoints.
//! - `rc-version` (default): embeds the `2027-01` release-candidate Admin and Partner schemas
//!   and adapters alongside `2026-10`.
//! - `validation` (default): enables `lsf-core/validation` for structural JSON Schema store
//!   validation and JSON metafield definition `schema` checks. When disabled, `Store::from_json`
//!   and JSON metafield definition `schema` checks skip JSON Schema validation, assuming trusted
//!   valid JSON (valid fixtures produce identical stores and deterministic IDs, whereas invalid or
//!   unknown nested fields fail serde deserialization without per-field salvage diagnostics).
//! - `image-probe` (default): enables `lsf-core/image-probe` for reading image header dimensions.
//!
//! Pure in-process embedders can depend on `lsf-admin` with `default-features = false`.
//!
//! # Quick Start
//!
//! ```rust
//! use std::sync::{Arc, Mutex};
//!
//! use chrono::{TimeZone, Utc};
//! use lsf_admin::{AdminApi, AdminClock, AdminOptions, OpContext, ThrottleSetting};
//! use lsf_core::Store;
//! use serde_json::json;
//!
//! let store = Store::demo();
//! let clock = AdminClock::frozen(Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap());
//! let api = AdminApi::new(
//!     &store,
//!     AdminOptions {
//!         clock: Some(clock),
//!         throttle: ThrottleSetting::Off,
//!         control_routes: false,
//!         ..AdminOptions::default()
//!     },
//! );
//!
//! let seen = Arc::new(Mutex::new(Vec::new()));
//! let seen_cb = Arc::clone(&seen);
//! api.subscribe(move |ev| seen_cb.lock().unwrap().push((ev.seq, ev.topic.clone())));
//!
//! let res = api
//!     .execute(
//!         &OpContext::all_scopes(),
//!         r#"mutation($input: ProductCreateInput!) {
//!             productCreate(product: $input) {
//!                 product { id title }
//!                 userErrors { message }
//!             }
//!         }"#,
//!         json!({ "input": { "title": "Widget" } }).as_object().unwrap().clone(),
//!     )
//!     .unwrap();
//! assert!(!res.has_errors());
//! assert_eq!(res.events[0].topic, "products/create");
//! assert!(seen.lock().unwrap().iter().any(|(_, topic)| topic == "products/create"));
//! ```
//!
//! # Fixtures, Read-Only Views, Clock Ticks, and Reset
//!
//! ```rust
//! use chrono::{Duration, TimeZone, Utc};
//! use lsf_admin::{
//!     AdminApi, AdminClock, AdminOptions, EventFilter, Fixture, ThrottleSetting,
//! };
//! use lsf_core::Store;
//! use serde_json::{Map, json};
//!
//! let store = Store::demo();
//! let start = Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap();
//! let api = AdminApi::new(
//!     &store,
//!     AdminOptions {
//!         clock: Some(AdminClock::frozen(start)),
//!         throttle: ThrottleSetting::Off,
//!         ..AdminOptions::default()
//!     },
//! );
//!
//! // Load a fixture silently (zero events emitted, exact GID and timestamps preserved).
//! let loaded = api
//!     .load_fixture(
//!         None,
//!         Fixture::new(vec![json!({
//!             "__typename": "Product",
//!             "id": "gid://shopify/Product/999000",
//!             "title": "Archive Coat",
//!             "handle": "archive-coat",
//!             "status": "ACTIVE",
//!             "createdAt": "2020-01-02T03:04:05Z",
//!             "updatedAt": "2021-06-07T08:09:10Z",
//!         })]),
//!     )
//!     .unwrap();
//! assert_eq!(loaded.loaded, 1);
//! assert!(api.events_since(0, &EventFilter::default()).events.is_empty());
//!
//! // Inspect shop state through the read-only ShopView facade.
//! let view = api.view(None).unwrap();
//! let found = view
//!     .query(
//!         r#"{ productByIdentifier(identifier: { handle: "archive-coat" }) { id createdAt } }"#,
//!         Map::new(),
//!     )
//!     .unwrap();
//! assert_eq!(found["data"]["productByIdentifier"]["id"], "gid://shopify/Product/999000");
//! assert_eq!(found["data"]["productByIdentifier"]["createdAt"], "2020-01-02T03:04:05Z");
//!
//! // Advance the clock and tick due work, then reset back to the seed and initial clock.
//! let report = api.advance_clock(None, Duration::days(11)).unwrap();
//! assert_eq!(report.now, start + Duration::days(11));
//! let ticked = api.tick(None).unwrap();
//! assert!(ticked.events.is_empty());
//!
//! api.reset();
//! assert_eq!(api.now(None).unwrap(), start);
//! assert!(!view.contains("gid://shopify/Product/999000"));
//! ```
//!
//! The design, and what each module owns: `crates/admin/docs/admin/design.md`.

pub mod api;
pub mod app_config;
#[doc(hidden)]
pub mod assets;
pub mod auth;
pub mod checkout_bridge;
#[doc(hidden)]
pub mod domains;
pub mod events;
pub mod graphiql;
#[doc(hidden)]
pub mod graphql;
pub mod outbox;
pub mod partner;
#[doc(hidden)]
pub mod resolve;
pub mod runtime;
#[doc(hidden)]
pub mod schema;
pub(crate) mod search;
pub mod sources;
#[doc(hidden)]
pub mod state;
#[doc(hidden)]
pub mod sync;
pub mod throttle;
pub mod version;
#[cfg(feature = "webhooks")]
pub mod webhooks;

pub use api::{
    AdminApi, AdminError, AdminOptions, ExecuteError, ExecuteResponse, Fixture, FixtureReport,
    HttpRequest, HttpResponse, OpAuth, OpCause, OpContext, Preview, Reseeded, ShopView,
    ThrottleSetting, TickReport,
};
pub use app_config::AdminApp;
pub use events::{
    AdminEvent, EventCause, EventDelta, EventFilter, EventLog, EventOptions, EventPage,
    SubscriptionId,
};
pub use outbox::Channel as OutboxChannel;
pub use runtime::{AdminClock, AdminRuntime};
pub use version::{ApiVersion, Served};
