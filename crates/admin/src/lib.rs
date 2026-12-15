//! A local Shopify Admin API: the GraphQL Admin API of a shop seeded from the store data, in the
//! versions of [`version`] (the default one unless told others), the OAuth endpoints and the
//! webhooks of an app, for the backend of the app to be developed and tested offline. `lsf`
//! serves it next to the storefront and the checkout.
//!
//! Embedders can run GraphQL operations directly in process via [`AdminApi::execute`] and inspect
//! shop state through the read-only [`ShopView`] facade (`AdminApi::view`), or route HTTP requests
//! through [`AdminApi::handle`] (with [`AdminOptions::control_routes`] controlling whether
//! privileged `/__lsf/*` endpoints are served).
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
pub mod webhooks;

pub use api::{
    AdminApi, AdminError, AdminOptions, ExecuteError, ExecuteResponse, HttpRequest, HttpResponse,
    OpAuth, OpCause, OpContext, Preview, Reseeded, ShopView, ThrottleSetting,
};
pub use app_config::AdminApp;
pub use events::{
    AdminEvent, EventCause, EventDelta, EventFilter, EventLog, EventOptions, EventPage,
    SubscriptionId,
};
pub use outbox::Channel as OutboxChannel;
pub use runtime::{AdminClock, AdminRuntime};
pub use version::{ApiVersion, Served};
