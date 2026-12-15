//! Unstable in-process Rust facade over [`AdminApi`]: unified GraphQL execution
//! ([`OpContext`], [`OpAuth`], [`OpCause`], [`ExecuteResponse`], [`ExecuteError`]) and a
//! read-only [`ShopView`] that exposes owned JSON values without leaking internal shop state.

use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::AdminApi;
use crate::outbox::{self, Channel as OutboxChannel};
use crate::state::ShopState;
use crate::version::ApiVersion;

/// Causal lineage for an operation invoked in reaction to a prior event.
///
/// Carried on [`OpContext::cause`] so downstream orchestrators can track causal chains and
/// cascade limits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpCause {
    /// Stable identifier of the originating root operation/event chain.
    pub chain_id: String,
    /// `0` for root operations; `parent.depth + 1` for reactive follow-up calls.
    pub depth: u16,
    /// Sequence number of the event that triggered this operation, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_seq: Option<u64>,
}

impl OpCause {
    /// Starts a root causal chain at depth `0`.
    pub fn root(chain_id: impl Into<String>) -> OpCause {
        OpCause {
            chain_id: chain_id.into(),
            depth: 0,
            parent_seq: None,
        }
    }

    /// Derives a child causal link from `self` for a reactive follow-up operation.
    pub fn child(&self, parent_seq: u64) -> OpCause {
        OpCause {
            chain_id: self.chain_id.clone(),
            depth: self.depth.saturating_add(1),
            parent_seq: Some(parent_seq),
        }
    }
}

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
    /// Causal metadata when invoked in reaction to a prior event.
    pub cause: Option<OpCause>,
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
    pub fn with_cause(mut self, cause: OpCause) -> OpContext {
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

/// An error looking up or addressing a shop through [`AdminApi`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdminError {
    /// The requested shop domain does not exist on this [`AdminApi`] instance.
    ShopNotFound(String),
}

impl fmt::Display for AdminError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AdminError::ShopNotFound(shop) => write!(f, "there is no shop {shop}"),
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
    /// and throttling disabled, rejecting mutations and subscriptions without running shop ticks
    /// or mutating shop state.
    pub fn query(
        &self,
        document: &str,
        variables: Map<String, Value>,
    ) -> Result<Value, ExecuteError> {
        self.query_operation(document, None, variables)
    }

    /// Like [`ShopView::query`], selecting a named operation from `document`.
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
