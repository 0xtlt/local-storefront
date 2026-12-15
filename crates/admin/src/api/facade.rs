//! Unstable in-process Rust facade over [`AdminApi`]: unified GraphQL execution
//! ([`OpContext`], [`OpAuth`], [`EventCause`], [`ExecuteResponse`], [`ExecuteError`]) and a
//! read-only [`ShopView`] that exposes owned JSON values without leaking internal shop state.

use std::fmt;

use chrono::{DateTime, Utc};
use serde_json::{Map, Value};

use super::AdminApi;
pub use crate::events::{AdminEvent, EventCause};
use crate::outbox::{self, Channel as OutboxChannel};
use crate::runtime::AdminClock;
use crate::state::ShopState;
use crate::version::ApiVersion;

/// Backwards-compatible alias for [`EventCause`].
pub type OpCause = EventCause;

/// Authorization context for an [`AdminApi::execute`] call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpAuth {
    /// Bypass access scope checks (in-process embedder or Shopify internal operation).
    AllScopes,
    /// Enforce explicit access scopes (for example `["read_orders", "write_orders"]`).
    Scopes(Vec<String>),
    /// Validate an HTTP access token (`X-Shopify-Access-Token`).
    Token(String),
}

/// Context for a single GraphQL Admin API operation via [`AdminApi::execute`].
#[derive(Clone, Debug)]
pub struct OpContext {
    /// Target shop domain (`None` targets the default shop, or the token's shop for [`OpAuth::Token`]).
    pub shop: Option<String>,
    /// API version (`None` uses the primary served version).
    pub version: Option<ApiVersion>,
    /// Authorization context: unrestricted, explicit scopes, or an access token.
    pub auth: OpAuth,
    /// Optional origin for self-referential URLs (uploads, bulk results, billing confirmation).
    pub origin: Option<String>,
    /// Causal lineage metadata when invoked in reaction to a prior [`AdminEvent`].
    ///
    /// Propagates `chain_id`, `depth`, and `parent_seq` onto committed events and enforces
    /// [`crate::EventOptions::max_cascade_depth`] and [`crate::EventOptions::max_cascade_events`]
    /// on entry and on commit.
    pub cause: Option<EventCause>,
    /// Whether to charge the shop's leaky-bucket throttle.
    pub throttle: bool,
    /// Include `extensions.cost.fields` debug breakdown in the GraphQL response.
    pub cost_debug: bool,
}

impl Default for OpContext {
    fn default() -> OpContext {
        OpContext::all_scopes()
    }
}

impl OpContext {
    /// An unrestricted in-process context targeting the default shop and primary API version.
    ///
    /// Note that `throttle` defaults to `true` and charges the shop's shared throttle bucket for
    /// this [`AdminApi`] instance's `client_id`. Call [`OpContext::with_throttle`]`(false)` when
    /// an in-process operation should bypass rate limiting.
    pub fn all_scopes() -> OpContext {
        OpContext {
            shop: None,
            version: None,
            auth: OpAuth::AllScopes,
            origin: None,
            cause: None,
            throttle: true,
            cost_debug: false,
        }
    }

    /// A context enforcing the given access scopes on the default shop.
    pub fn with_scopes<I, S>(scopes: I) -> OpContext
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        OpContext {
            auth: OpAuth::Scopes(scopes.into_iter().map(Into::into).collect()),
            ..OpContext::all_scopes()
        }
    }

    /// A context authenticated with an access token (the same authorization path as HTTP).
    pub fn with_token(token: impl Into<String>) -> OpContext {
        OpContext {
            auth: OpAuth::Token(token.into()),
            ..OpContext::all_scopes()
        }
    }

    /// A context for a reactive operation triggered by `event`.
    ///
    /// Targets `event.shop` with unrestricted scopes (`OpAuth::AllScopes`) and attaches
    /// [`EventCause::child_of`]`(event)` so cascade depth and chain event limits are enforced.
    pub fn triggered_by(event: &AdminEvent) -> OpContext {
        OpContext::all_scopes()
            .with_shop(&event.shop)
            .with_cause(EventCause::child_of(event))
    }

    /// Targets a specific shop domain (normalized like Shopify shop names).
    pub fn with_shop(mut self, shop: impl Into<String>) -> OpContext {
        self.shop = Some(shop.into());
        self
    }

    /// Selects a specific Admin API version.
    pub fn with_version(mut self, version: ApiVersion) -> OpContext {
        self.version = Some(version);
        self
    }

    /// Sets the origin used for self-referential URLs.
    pub fn with_origin(mut self, origin: impl Into<String>) -> OpContext {
        self.origin = Some(origin.into());
        self
    }

    /// Attaches causal lineage metadata for reactive operations.
    pub fn with_cause(mut self, cause: EventCause) -> OpContext {
        self.cause = Some(cause);
        self
    }

    /// Controls whether this operation charges the shop's leaky-bucket throttle.
    pub fn with_throttle(mut self, enabled: bool) -> OpContext {
        self.throttle = enabled;
        self
    }

    /// Controls whether `extensions.cost.fields` is included in the response.
    pub fn with_cost_debug(mut self, enabled: bool) -> OpContext {
        self.cost_debug = enabled;
        self
    }
}

/// The result of a GraphQL operation executed via [`AdminApi::execute`].
#[derive(Clone, Debug, PartialEq)]
pub struct ExecuteResponse {
    /// Standard GraphQL JSON envelope (`{"errors": [...], "data": ..., "extensions": {...}}`).
    pub body: Value,
    /// Committed events produced by this operation, in strictly increasing `seq` order.
    ///
    /// While [`crate::EventLog`] guarantees strict global `seq` order for all subscriber and
    /// webhook deliveries, under concurrent calls [`AdminApi::execute`] may return while another
    /// thread is actively draining this batch from the shared FIFO dispatch queue.
    pub events: Vec<AdminEvent>,
    /// API version that answered.
    pub api_version: ApiVersion,
}

impl ExecuteResponse {
    /// The `data` field of the GraphQL response, when present.
    pub fn data(&self) -> Option<&Value> {
        self.body.get("data")
    }

    /// The `errors` array of the GraphQL response, when present.
    pub fn errors(&self) -> Option<&[Value]> {
        self.body
            .get("errors")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
    }

    /// Whether the GraphQL response contains any top-level errors.
    pub fn has_errors(&self) -> bool {
        self.errors().is_some_and(|errors| !errors.is_empty())
    }
}

/// Result of advancing a shop's clock or ticking due time-based work via [`AdminApi::tick`],
/// [`AdminApi::set_clock`], or [`AdminApi::advance_clock`].
#[derive(Clone, Debug, PartialEq)]
pub struct TickReport {
    /// Effective shop timestamp after the tick (truncated to whole seconds).
    pub now: DateTime<Utc>,
    /// Committed events produced by the tick (such as `payment_schedules/due` or
    /// `customers/redact`), in strictly increasing `seq` order.
    ///
    /// While [`crate::EventLog`] guarantees strict global `seq` order for all subscriber and
    /// webhook deliveries, under concurrent calls a tick call may return while another thread is
    /// actively draining this batch from the shared FIFO dispatch queue.
    pub events: Vec<AdminEvent>,
    /// Customer GIDs whose scheduled data erasure completed during the tick.
    pub erased_customer_ids: Vec<String>,
    /// Number of expired abandoned checkouts deleted during the tick.
    pub deleted_checkouts: usize,
}

/// Pre-shaped shop records (and an optional replacement clock) loaded silently into a shop via
/// [`AdminApi::load_fixture`].
#[derive(Clone, Debug, Default)]
pub struct Fixture {
    /// GraphQL-shaped JSON objects, each with a non-empty string `__typename` and `id`.
    /// Inserted verbatim: exact GIDs, `createdAt`, and `updatedAt` are preserved.
    pub records: Vec<Value>,
    /// Optional replacement clock applied to the target shop.
    pub clock: Option<AdminClock>,
}

impl Fixture {
    /// Creates a fixture carrying `records` without changing the shop's clock.
    pub fn new(records: Vec<Value>) -> Fixture {
        Fixture {
            records,
            clock: None,
        }
    }

    /// Sets an optional replacement clock to apply when loading this fixture.
    pub fn with_clock(mut self, clock: AdminClock) -> Fixture {
        self.clock = Some(clock);
        self
    }
}

/// Summary returned by [`AdminApi::load_fixture`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixtureReport {
    /// Number of fixture records inserted into the shop.
    pub loaded: usize,
    /// Effective timestamp of the target shop after loading the fixture.
    pub now: DateTime<Utc>,
}

/// An error addressing or updating a shop through [`AdminApi`] helper methods.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdminError {
    /// The requested shop domain does not exist on this [`AdminApi`] instance.
    ShopNotFound(String),
    /// The supplied fixture failed validation before any shop state was mutated.
    InvalidFixture(String),
    /// The requested clock timestamp is outside the valid RFC 3339 range (years 1..=9999).
    InvalidClock(String),
}

impl fmt::Display for AdminError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AdminError::ShopNotFound(shop) => write!(f, "there is no shop {shop}"),
            AdminError::InvalidFixture(reason) => write!(f, "invalid fixture: {reason}"),
            AdminError::InvalidClock(reason) => write!(f, "invalid clock: {reason}"),
        }
    }
}

impl std::error::Error for AdminError {}

/// An error refusing an [`AdminApi::execute`] or [`ShopView::query`] call before GraphQL
/// execution produces a standard GraphQL response envelope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecuteError {
    /// The supplied access token is missing, invalid, expired, revoked, or for another shop.
    Unauthorized(String),
    /// The target shop domain does not exist on this [`AdminApi`] instance.
    ShopNotFound(String),
    /// The requested API version is not served by this [`AdminApi`] instance.
    UnsupportedVersion(ApiVersion),
    /// A mutation or subscription was passed to a read-only [`ShopView::query`] call.
    MutationNotAllowed,
    /// Reactive `OpContext.cause.depth` exceeded [`crate::EventOptions::max_cascade_depth`].
    CascadeDepthExceeded { depth: u16, limit: u16 },
    /// Reactive causal chain emitted (or would emit) more events than
    /// [`crate::EventOptions::max_cascade_events`].
    CascadeEventsExceeded { count: usize, limit: usize },
}

impl fmt::Display for ExecuteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExecuteError::Unauthorized(reason) => write!(f, "unauthorized: {reason}"),
            ExecuteError::ShopNotFound(shop) => write!(f, "there is no shop {shop}"),
            ExecuteError::UnsupportedVersion(version) => {
                write!(f, "API version {version} is not served by this AdminApi")
            }
            ExecuteError::MutationNotAllowed => {
                write!(
                    f,
                    "mutations are not allowed through read-only ShopView::query"
                )
            }
            ExecuteError::CascadeDepthExceeded { depth, limit } => {
                write!(f, "cascade depth {depth} exceeds limit {limit}")
            }
            ExecuteError::CascadeEventsExceeded { count, limit } => {
                write!(f, "cascade event count {count} exceeds limit {limit}")
            }
        }
    }
}

impl std::error::Error for ExecuteError {}

/// Read-only facade over a single shop on [`AdminApi`].
///
/// Holding a `ShopView` holds no lock: each read method resolves the current shop by domain on
/// [`AdminApi`], acquires a short scoped lock, and returns owned JSON values or primitives, never
/// exposing internal mutable shop state. If the shop is deleted while a `ShopView` is held, read
/// accessors return empty/default values (`None`, `false`, `0`, empty `Vec`) and [`ShopView::query`]
/// returns [`ExecuteError::ShopNotFound`]; if a shop with the same domain is later created again,
/// all methods read the newly created shop consistently.
pub struct ShopView<'a> {
    api: &'a AdminApi,
    domain: String,
}

impl<'a> ShopView<'a> {
    pub(super) fn new(api: &'a AdminApi, domain: String) -> ShopView<'a> {
        ShopView { api, domain }
    }

    fn read<T>(&self, read: impl FnOnce(&ShopState) -> T) -> Option<T> {
        self.api.with_shop(&self.domain, read)
    }

    /// The normalized domain of this shop (for example `local-supply-co.myshopify.com`).
    pub fn domain(&self) -> &str {
        &self.domain
    }

    /// The current timestamp according to this shop's clock (or the instance clock if the shop
    /// has been deleted).
    pub fn now(&self) -> DateTime<Utc> {
        self.read(ShopState::now)
            .unwrap_or_else(|| self.api.clock().now_secs())
    }

    /// The GID of the `Shop` record, when present.
    pub fn shop_gid(&self) -> Option<String> {
        self.read(|state| state.shop_gid().map(str::to_string))
            .flatten()
    }

    /// Looks up a record by GID and returns an owned JSON clone of it.
    pub fn get(&self, gid: &str) -> Option<Value> {
        self.read(|state| state.get(gid).cloned().map(Value::Object))
            .flatten()
    }

    /// Whether a record with `gid` exists in this shop.
    pub fn contains(&self, gid: &str) -> bool {
        self.read(|state| state.contains(gid)).unwrap_or(false)
    }

    /// Returns owned JSON clones of all records of `type_name` (for example `"Product"`, `"Order"`).
    pub fn list(&self, type_name: &str) -> Vec<Value> {
        self.read(|state| state.all(type_name).cloned().map(Value::Object).collect())
            .unwrap_or_default()
    }

    /// The number of records of `type_name` in this shop.
    pub fn count(&self, type_name: &str) -> usize {
        self.read(|state| state.count(type_name)).unwrap_or(0)
    }

    /// Total number of records stored in this shop across all types.
    pub fn record_count(&self) -> usize {
        self.read(ShopState::len).unwrap_or(0)
    }

    /// Sorted list of GraphQL type names that currently have records in this shop.
    pub fn types(&self) -> Vec<String> {
        self.read(|state| {
            let mut names: Vec<String> = state.types().map(str::to_string).collect();
            names.sort();
            names
        })
        .unwrap_or_default()
    }

    /// Entries recorded in this shop's local outbox (oldest first), optionally filtered by channel.
    pub fn outbox(&self, channel: Option<OutboxChannel>) -> Vec<Value> {
        self.read(|state| outbox::entries(state, channel))
            .unwrap_or_default()
    }

    /// Executes a strictly read-only GraphQL query against this shop with unrestricted read scopes
    /// and throttling disabled, rejecting mutations and subscriptions.
    ///
    /// Unlike [`AdminApi::execute`], this skips `tick()` so due clock events (such as scheduled
    /// listings, payment schedules, or data erasures) do not fire on reads and no shop state is
    /// mutated.
    pub fn query(
        &self,
        document: &str,
        variables: Map<String, Value>,
    ) -> Result<Value, ExecuteError> {
        self.query_operation(document, None, variables)
    }

    /// Like [`ShopView::query`], selecting a named operation from `document`.
    ///
    /// Skips `tick()` so due clock events do not fire on reads and no shop state is mutated.
    pub fn query_operation(
        &self,
        document: &str,
        operation_name: Option<&str>,
        variables: Map<String, Value>,
    ) -> Result<Value, ExecuteError> {
        let ctx = OpContext::all_scopes()
            .with_shop(&self.domain)
            .with_throttle(false);
        self.api
            .execute_read_only(&ctx, document, operation_name, variables)
            .map(|response| response.body)
    }
}
