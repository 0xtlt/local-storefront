//! [`AdminApi`]: the shops, the tokens, the webhooks and the throttle of a server, and the one
//! function that answers their HTTP requests.

#[cfg(feature = "webhooks")]
use std::collections::BTreeMap;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use chrono::{DateTime, Datelike, SubsecRound, Utc};
use indexmap::IndexMap;
use lsf_core::Store;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::facade::{
    AdminError, ExecuteError, ExecuteResponse, Fixture, FixtureReport, OpAuth, OpContext, ShopView,
    TickReport,
};
#[cfg(feature = "webhooks")]
use super::samples::{self, SampleError, ShopLookup};
use super::sync::{StoreSync, Synced};
use super::{HttpRequest, HttpResponse};
use crate::app_config::{AdminApp, uninstalled_app_reason, uninstalled_proxy_reason};
#[cfg(feature = "webhooks")]
use crate::app_config::{EVENT_TOPICS, EventSubscriptionConfig};
use crate::auth::oauth::{self, AppAuth};
use crate::auth::scopes::{self, ALL_SCOPES};
use crate::auth::tokens::{AccessMode, Grant, GrantSource, Revocation, TokenError, Tokens};
use crate::domains::app::pricing::Pricing;
use crate::domains::platform::{self, access::AuthEffect};
use crate::domains::{app as app_domain, orders};
use crate::events::{
    AdminEvent, CascadeError, EventCause, EventDelta, EventFilter, EventLog, EventOptions,
    EventPage, PendingEvent, PreparedDeliveries, SubscriptionId,
};
use crate::graphql::{self, Bucket, Request};
use crate::resolve::ShopResolver;
use crate::runtime::{AdminClock, AdminRuntime, ClockSnapshot, IdGen};
use crate::state::{self, Clock, Event, Record, Savepoint, ShopState, Shops};
use crate::throttle::{self, Plan, Throttle};
use crate::version::{self, AdminPath, ApiVersion, Resolution, Served};
#[cfg(feature = "network")]
use crate::webhooks::WebhookDispatcher;
#[cfg(feature = "webhooks")]
use crate::webhooks::events::PreparedAppEvent;
#[cfg(feature = "webhooks")]
use crate::webhooks::{
    AppUrls, DeliveryOptions, Settings, Trigger, TriggerError, TriggerRequest, Webhooks,
};

/// The answer to a request without a valid access token: Shopify's, word for word.
/// Shopify's REST endpoint of a token's scopes, the one REST path lsf serves.
pub const ACCESS_SCOPES: &str = "/admin/oauth/access_scopes.json";

pub const INVALID_TOKEN: &str =
    "[API] Invalid API key or access token (unrecognized login or wrong password)";

/// The size of the cost bucket of every shop and app.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ThrottleSetting {
    /// The plan of the store data: Plus for a shop with companies (B2B is a Plus feature),
    /// Standard otherwise.
    #[default]
    Store,
    /// No throttle: a full bucket, nothing refused.
    Off,
    /// A plan's bucket.
    Plan(Plan),
}

impl ThrottleSetting {
    /// `off`, `store`, or a plan: `standard`, `advanced`, `plus`, `enterprise`, `legacy`.
    pub fn parse(text: &str) -> Result<ThrottleSetting, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "off" | "none" => Ok(ThrottleSetting::Off),
            "store" | "auto" | "" => Ok(ThrottleSetting::Store),
            name => Plan::from_name(name).map(ThrottleSetting::Plan).ok_or_else(|| {
                format!(
                    "`{text}` is not a throttle plan: off, store, standard, advanced, plus, enterprise or legacy"
                )
            }),
        }
    }
}

/// A page of the server that lsf's admin links to, in a new tab: the storefront, the checkout
/// ([`AdminApi::with_previews`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    /// What the link says: `Online Store`, `Checkout`.
    pub label: String,
    /// Where it leads, on the server's origin: `/`, `/__lsf/checkouts`.
    pub path: String,
}

/// How the Admin API of a server is set up.
#[derive(Clone, Debug)]
pub struct AdminOptions {
    /// The app of `--app`: its client id, scopes, webhooks and redirect URLs. Without it, lsf's
    /// local client id, every scope, and no subscription.
    pub app: Option<AdminApp>,
    /// What OAuth, session tokens and webhooks are signed with: [`crate::auth::client_secret`].
    pub client_secret: String,
    /// `--app-url`: where the backend listens.
    pub app_url: Option<String>,
    pub throttle: ThrottleSetting,
    #[cfg(feature = "webhooks")]
    pub delivery: DeliveryOptions,
    /// Makes the tokens OAuth issues the same every run whatever the secret (tests). Without it,
    /// they are the same every run of an app and its secret ([`Tokens::stable`]), and those of
    /// an earlier run are taken back. The default tokens are always the same.
    pub token_seed: Option<u64>,
    /// Deterministic UUID seed for events, webhook deliveries, and request IDs (`None` uses
    /// per-instance OS entropy, never global mutable state).
    pub id_seed: Option<u64>,
    /// Explicit per-instance clock (`None` uses the live system clock while preserving `store.now`
    /// on seeded shops).
    pub clock: Option<AdminClock>,
    /// Read-only runtime holding the domain registry and per-version access tables (`None` uses
    /// [`AdminRuntime::shared`]).
    pub runtime: Option<Arc<AdminRuntime>>,
    /// Whether [`AdminApi::handle`] serves `/__lsf/*` control routes (admin control, webhooks
    /// control, session token/launch helpers, GraphiQL) and embedded `/admin` UI routes
    /// (`/admin`, `/admin/apps/*`, `/admin/charges/*`). Defaults to `true` for the local `lsf`
    /// server on loopback; embedders can set `false` to expose only standard Shopify protocol
    /// endpoints.
    pub control_routes: bool,
    /// Post-commit event log ring-buffer capacity and cascade guard limits
    /// (defaults: max depth 8, max cascade events 256, log capacity 10_000).
    pub events: EventOptions,
}

impl Default for AdminOptions {
    fn default() -> AdminOptions {
        AdminOptions {
            app: None,
            client_secret: String::new(),
            app_url: None,
            throttle: ThrottleSetting::default(),
            #[cfg(feature = "webhooks")]
            delivery: DeliveryOptions::default(),
            token_seed: None,
            id_seed: None,
            clock: None,
            runtime: None,
            control_routes: true,
            events: EventOptions::default(),
        }
    }
}

/// A shop of the server, behind its own lock.
struct LiveShop {
    state: ShopState,
    /// Whether the Admin API changed it since it was seeded: a change emits an event.
    changed: bool,
    /// Whether it is the default shop, the one store sync projects. It stays the default one
    /// when a reseed moves it to another domain.
    default: bool,
    /// Moves with every change of what the tokens of the shop grant (an uninstall, scopes
    /// revoked or installed, a delegate destroyed, a reset, an OAuth grant): a request whose
    /// token was looked up before it moved looks it up again before it runs ([`AdminApi::
    /// authorized`]).
    auth_generation: u64,
    /// The changes of the tokens a request decided under this lock (its `AuthEffect`s) that are
    /// not applied to them yet: they are applied once the shop is unlocked, the tokens coming
    /// first in the order of the locks. No request runs while one is pending.
    auth_pending: u32,
}

impl LiveShop {
    fn new(state: ShopState, default: bool) -> LiveShop {
        LiveShop {
            state,
            changed: false,
            default,
            auth_generation: 0,
            auth_pending: 0,
        }
    }
}

/// Internal movement passed to [`AdminApi::run_clock_tick`].
enum ClockMove {
    Absolute(DateTime<Utc>),
    Advance(chrono::Duration),
}

/// Internal output of [`AdminApi::execute_inner`], carrying extra HTTP audit metadata alongside
/// the public [`ExecuteResponse`].
struct ExecutedOperation {
    response: ExecuteResponse,
    #[cfg(feature = "webhooks")]
    grant: Option<Grant>,
    #[cfg(feature = "webhooks")]
    elapsed: std::time::Duration,
    #[cfg(feature = "webhooks")]
    app: Option<(String, String)>,
}

/// What a reseed dropped, for the server to say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reseeded {
    /// The shops the Admin API had changed, whose changes are gone.
    pub dropped: Vec<String>,
}

/// The Admin API of a server: its shops (each behind a lock), the tokens, the webhooks of the
/// app, the throttle, and [`AdminApi::handle`], which answers the HTTP requests of all of it.
///
/// Locks are taken in one order: the seed, the tokens, the map of the shops, a shop, the
/// registry of the webhooks. None is taken while one that comes after it is held.
pub struct AdminApi {
    runtime: Arc<AdminRuntime>,
    clock: AdminClock,
    /// Initial mode of `clock` captured at construction, restored by [`AdminApi::reset`].
    initial_clock: ClockSnapshot,
    /// Whether `options.clock` was provided explicitly (takes precedence over `store.now`).
    explicit_clock: bool,
    ids: Arc<IdGen>,
    /// The seed every shop is made from.
    seed: Mutex<Shops>,
    /// The shops, by domain, the default one first.
    shops: RwLock<IndexMap<String, Arc<Mutex<LiveShop>>>>,
    /// The slot of ids of each shop [`AdminApi::create_shop`] made
    /// ([`ShopState::set_id_slot`]): what keeps two shops from creating the same id. Written
    /// with the map of the shops held.
    id_slots: Mutex<HashMap<String, u64>>,
    /// The stamp of the app's configuration file when it was last looked at, and the scopes it
    /// declared then (sorted): what [`AdminApi::app_scopes_changed`] compares with.
    app_config_seen: Mutex<AppConfigSeen>,
    tokens: Mutex<Tokens>,
    #[cfg(feature = "webhooks")]
    webhooks: Arc<Webhooks>,
    /// Tracks uninstalled shops when the `webhooks` feature is disabled so reinstall still
    /// restores removed app definitions.
    #[cfg(not(feature = "webhooks"))]
    uninstalled_shops: Mutex<HashSet<String>>,
    /// Bounded post-commit event log, cascade guard, FIFO dispatch queue, and subscriber registry.
    events: EventLog,
    throttle: Throttle,
    auth: AppAuth,
    app: Option<AdminApp>,
    /// The scopes the app is installed with: `[access_scopes] scopes`, every scope without an
    /// app.
    scopes: Vec<String>,
    /// Store sync of the default shop, once the server turns it on ([`AdminApi::sync_store`]).
    sync: StoreSync,
    /// The versions of the Admin API it serves ([`AdminApi::with_versions`]).
    versions: Served,
    /// The directory of the theme the storefront serves: the shops' main theme
    /// ([`AdminApi::with_theme`]).
    theme: Option<std::path::PathBuf>,
    /// What the sources of the mutations may reach.
    fetch: crate::sources::FetchOptions,
    /// One set for every shop, kept when they are reset.
    stubs: crate::sources::Stubs,
    /// The pages of the server lsf's admin links to ([`AdminApi::with_previews`]): none by
    /// default.
    previews: Vec<Preview>,
    /// Where what the server should print goes ([`AdminApi::with_log`]): nowhere by default.
    log: Option<Log>,
    /// Where what the server says of a change of the app's installation goes
    /// ([`AdminApi::with_notices`]): nowhere by default.
    notices: Option<Log>,
    /// The plans of managed pricing, every shop's: those of `--pricing-plans`, or those a request
    /// set. Kept when the shops are reset.
    pricing: RwLock<PricingPlans>,
    /// What the Events of the app (`[[events.subscription]]`) compare a product's change with:
    /// its last snapshot, by shop and product. Empty for an app without Events.
    #[cfg(feature = "webhooks")]
    event_snapshots: Mutex<HashMap<String, BTreeMap<String, Value>>>,
    /// The origin lsf's admin opens the app's frame on, in place of the backend's: the proxy
    /// the server puts in front of it ([`AdminApi::set_frame_origin`]).
    frame_origin: RwLock<Option<String>>,
    /// Whether [`AdminApi::handle`] serves `/__lsf/*` control routes and embedded `/admin` UI
    /// routes.
    control_routes: bool,
    /// Whether the app's backend talks to lsf ([`AdminApi::backend_watch`]).
    backend: Arc<super::BackendWatch>,
    /// What a test runs once at a point of a request ([`Hook`]).
    #[cfg(test)]
    test_hooks: TestHooks,
}

/// What prints a line the server's terminal should show ([`AdminApi::with_log`]).
pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

/// The plans of managed pricing ([`crate::domains::app::pricing`]) and where they come
/// from: a file (`--pricing-plans`), or `"request"` (`PUT /__lsf/admin/pricing-plans`).
#[derive(Default)]
struct PricingPlans {
    /// Those of `--pricing-plans`, which `DELETE /__lsf/admin/pricing-plans` puts back.
    configured: Option<(Arc<Pricing>, String)>,
    /// Those that apply.
    current: Option<(Arc<Pricing>, String)>,
    /// The size and the modification time of the file of `configured` when it was last read:
    /// a server without `--static` reads it again when they change.
    stamp: Option<(u64, u128)>,
}

/// The size and the modification time of a file, to tell that it changed.
/// The stamp of a file and the scopes the app's configuration declared ([`AdminApi::
/// app_scopes_changed`]).
type AppConfigSeen = (Option<(u64, u128)>, Option<Vec<String>>);

/// The app's configuration file as the server starts: what a later look compares with.
fn app_config_seen(app: Option<&AdminApp>) -> AppConfigSeen {
    let Some(app) = app else {
        return (None, None);
    };
    let stamp = app
        .config_file
        .clone()
        .or_else(|| scopes::app_config_file(&app.root))
        .and_then(|file| file_stamp(&file));
    let mut declared = app.config.scopes.clone();
    declared.sort();
    (stamp, Some(declared))
}

fn file_stamp(path: &std::path::Path) -> Option<(u64, u128)> {
    let metadata = std::fs::metadata(path).ok()?;
    let modified = metadata
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some((metadata.len(), modified))
}

/// A point of a GraphQL request a test runs code at.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Hook {
    /// After the request looked its token up, before it locks the shop: the window of a
    /// request that waits on a shop another holds.
    LookedUp,
    /// After the request unlocked the shop, before it applies its auth effects to the tokens.
    Unlocked,
}

#[cfg(test)]
type TestHooks = Mutex<std::collections::HashMap<Hook, Box<dyn FnOnce() + Send>>>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl AdminApi {
    /// The Admin API of the store data and the app: the default shop seeded, the app installed
    /// on it with its scopes and [`crate::auth::default_token`]. Spawns zero background
    /// threads; call `AdminApi::start_webhook_dispatcher` or
    /// `AdminApi::with_webhook_dispatcher` to enable background HTTP webhook delivery.
    pub fn new(store: &Store, options: AdminOptions) -> AdminApi {
        let AdminOptions {
            app,
            client_secret,
            app_url,
            throttle: setting,
            #[cfg(feature = "webhooks")]
            delivery,
            token_seed,
            id_seed,
            clock,
            runtime,
            control_routes,
            events: event_options,
        } = options;
        let runtime = runtime.unwrap_or_else(AdminRuntime::shared);
        let explicit_clock = clock.is_some();
        let clock = clock.unwrap_or_else(AdminClock::system);
        let initial_clock = clock.snapshot();
        let ids = Arc::new(IdGen::from_seed(id_seed));
        let client_id = app_domain::client_id(app.as_ref());
        let scopes: Vec<String> = match &app {
            Some(app) => app.config.scopes.clone(),
            None => ALL_SCOPES.iter().map(|scope| scope.to_string()).collect(),
        };
        let auth = match &app {
            Some(app) => {
                AppAuth::from_app(&app.config, &client_id, &client_secret, app_url.as_deref())
            }
            None => AppAuth {
                client_id: client_id.clone(),
                client_secret: client_secret.clone(),
                scopes: scopes.clone(),
                redirect_urls: None,
                application_url: None,
                app_url: app_url.clone(),
                config_file: None,
            },
        };
        #[cfg(feature = "webhooks")]
        let webhooks = {
            let webhooks = match &app {
                Some(app) => Webhooks::for_app_with(
                    &app.config,
                    app_url,
                    client_secret,
                    delivery,
                    clock.clone(),
                    Arc::clone(&ids),
                ),
                None => Webhooks::new_with(
                    Vec::new(),
                    Settings {
                        urls: AppUrls {
                            app_url,
                            application_url: None,
                        },
                        client_secret,
                        delivery,
                    },
                    clock.clone(),
                    Arc::clone(&ids),
                ),
            };
            // A relative date of a filter counts from the event, by the shop's clock.
            Arc::new(
                webhooks.with_filter(Arc::new(|filter: &str, payload: &Value, now| {
                    crate::search::filter::webhook_filter_matches(
                        filter,
                        payload,
                        &crate::search::Options::utc(now),
                    )
                    .map_err(|error| error.to_string())
                })),
            )
        };
        let events = EventLog::new(event_options);
        let mut seed = Shops::new(store, app.as_ref());
        seed.amend(|state| attach_shop_runtime(state, &clock, &ids, explicit_clock));
        let default = seed.default_shop().cloned().unwrap_or_else(|| {
            let mut state = ShopState::seeded(store, app.as_ref());
            attach_shop_runtime(&mut state, &clock, &ids, explicit_clock);
            state
        });
        let plan = match setting {
            ThrottleSetting::Plan(plan) => plan,
            _ if is_plus(&default) => Plan::PLUS,
            _ => Plan::STANDARD,
        };
        let throttle = Throttle::with_clock(plan, clock.clone());
        throttle.set_enabled(setting != ThrottleSetting::Off);
        let mut tokens = token_seed.map_or_else(
            || Tokens::stable(&client_id, &auth.client_secret),
            Tokens::with_seed,
        );
        tokens.install(default.domain(), &client_id, &scopes, clock.now());
        let mut shops = IndexMap::new();
        shops.insert(
            default.domain().to_string(),
            Arc::new(Mutex::new(LiveShop::new(default, true))),
        );
        AdminApi {
            runtime,
            clock: clock.clone(),
            initial_clock,
            explicit_clock,
            ids,
            seed: Mutex::new(seed),
            shops: RwLock::new(shops),
            id_slots: Mutex::new(HashMap::new()),
            app_config_seen: Mutex::new(app_config_seen(app.as_ref())),
            tokens: Mutex::new(tokens),
            #[cfg(feature = "webhooks")]
            webhooks,
            #[cfg(not(feature = "webhooks"))]
            uninstalled_shops: Mutex::new(HashSet::new()),
            events,
            throttle,
            auth,
            app,
            scopes,
            sync: StoreSync::with_clock(clock),
            versions: Served::default(),
            theme: None,
            fetch: crate::sources::FetchOptions::default(),
            stubs: crate::sources::Stubs::default(),
            previews: Vec::new(),
            log: None,
            notices: None,
            pricing: RwLock::new(PricingPlans::default()),
            #[cfg(feature = "webhooks")]
            event_snapshots: Mutex::new(HashMap::new()),
            frame_origin: RwLock::new(None),
            control_routes,
            backend: Arc::default(),
            #[cfg(test)]
            test_hooks: Mutex::new(Default::default()),
        }
    }

    /// The read-only runtime (domain registry and per-version access tables) used by this instance.
    pub fn runtime(&self) -> &Arc<AdminRuntime> {
        &self.runtime
    }

    /// The explicit clock shared by this instance's tokens, throttle, store sync, and webhooks.
    pub fn clock(&self) -> &AdminClock {
        &self.clock
    }

    /// Generates a new UUID v4 string from this instance's [`IdGen`].
    pub fn next_id(&self) -> String {
        self.ids.next_id()
    }

    /// Whether [`AdminApi::handle`] serves `/__lsf/*` control routes and embedded `/admin` UI
    /// routes.
    pub fn control_routes(&self) -> bool {
        self.control_routes
    }

    /// Registers a post-commit subscriber invoked in strictly increasing `seq` order for every
    /// committed [`AdminEvent`].
    ///
    /// Subscribers are always invoked after the shop lock has been released, so re-entrant calls
    /// to [`AdminApi::view`], [`AdminApi::execute`], [`AdminApi::subscribe`], and
    /// [`AdminApi::unsubscribe`] never deadlock. Registered subscribers are preserved across
    /// [`AdminApi::reset`].
    ///
    /// While [`EventLog`] guarantees strict global `seq` order across all subscriber and webhook
    /// deliveries, under concurrent calls an [`AdminApi::execute`] (or clock tick) call may return
    /// while another thread is actively draining its committed batch from the shared FIFO dispatch
    /// queue.
    pub fn subscribe(
        &self,
        handler: impl Fn(&AdminEvent) + Send + Sync + 'static,
    ) -> SubscriptionId {
        self.events.subscribe(handler)
    }

    /// Unregisters a previously registered post-commit event subscriber.
    ///
    /// Returns `true` if `id` was active and removed, `false` otherwise.
    pub fn unsubscribe(&self, id: SubscriptionId) -> bool {
        self.events.unsubscribe(id)
    }

    /// Returns committed events with `seq > since_seq` matching `filter` from the bounded
    /// post-commit event log.
    pub fn events_since(&self, since_seq: u64, filter: &EventFilter) -> EventPage {
        self.events.events_since(since_seq, filter)
    }

    /// Resolves `shop` (`None` targets the default shop) to its normalized domain and live lock.
    fn resolve_shop(
        &self,
        shop: Option<&str>,
    ) -> Result<(String, Arc<Mutex<LiveShop>>), AdminError> {
        let domain = shop
            .map(oauth::normalize_shop)
            .unwrap_or_else(|| self.default_shop());
        let live = self
            .shop(&domain)
            .ok_or_else(|| AdminError::ShopNotFound(domain.clone()))?;
        Ok((domain, live))
    }

    /// Returns a read-only [`ShopView`] facade over `shop` (`None` targets the default shop).
    ///
    /// Never exposes internal mutable shop state and holds no lock across calls.
    pub fn view(&self, shop: Option<&str>) -> Result<ShopView<'_>, AdminError> {
        let (domain, _) = self.resolve_shop(shop)?;
        Ok(ShopView::new(self, domain))
    }

    /// Returns the effective UTC timestamp of `shop` (`None` targets the default shop), truncated
    /// to whole seconds.
    pub fn now(&self, shop: Option<&str>) -> Result<DateTime<Utc>, AdminError> {
        let (_, live) = self.resolve_shop(shop)?;
        Ok(lock(&live).state.now())
    }

    /// Freezes `shop`'s clock at `at` (`None` targets the default shop), runs due time-based work
    /// (`domains::tick`), commits due events (`payment_schedules/due`, `customers/redact`, etc.)
    /// as a root batch (`cause: None`), and drains subscribers and webhooks without holding any
    /// shop lock.
    ///
    /// When targeting the default shop and the instance [`AdminClock`] is already frozen/manual
    /// (for example configured via [`AdminOptions::clock`]), this also updates the shared
    /// [`AdminClock`] used by throttling, tokens, store sync, and webhook timestamps. When the
    /// instance uses the live system [`AdminClock`], or when targeting a secondary shop, only the
    /// target shop's own clock is frozen so throttle refilling, token expiry, and other shops stay
    /// isolated.
    pub fn set_clock(
        &self,
        shop: Option<&str>,
        at: DateTime<Utc>,
    ) -> Result<TickReport, AdminError> {
        self.run_clock_tick(shop, Some(ClockMove::Absolute(at)))
    }

    /// Advances `shop`'s clock by `by` (`None` targets the default shop), runs due time-based work
    /// (`domains::tick`), commits due events as a root batch (`cause: None`), and drains
    /// subscribers and webhooks without holding any shop lock.
    ///
    /// Updates the shared [`AdminClock`] when targeting the default shop on an instance configured
    /// with a frozen [`AdminClock`]; otherwise updates only the target shop's own clock without
    /// freezing or disturbing the live system [`AdminClock`] or other shops.
    pub fn advance_clock(
        &self,
        shop: Option<&str>,
        by: chrono::Duration,
    ) -> Result<TickReport, AdminError> {
        self.run_clock_tick(shop, Some(ClockMove::Advance(by)))
    }

    /// Runs due time-based work on `shop` (`None` targets the default shop) at its current clock
    /// without moving the clock, commits due events as a root batch (`cause: None`), and drains
    /// subscribers and webhooks without holding any shop lock.
    pub fn tick(&self, shop: Option<&str>) -> Result<TickReport, AdminError> {
        self.run_clock_tick(shop, None)
    }

    fn run_clock_tick(
        &self,
        shop: Option<&str>,
        movement: Option<ClockMove>,
    ) -> Result<TickReport, AdminError> {
        let (_, shop) = self.resolve_shop(shop)?;
        let (report, committed) = {
            let mut live = lock(&shop);
            let before_clock = live.state.clock();
            let before_now = live.state.now();
            let before = (live.state.revision(), before_clock);
            let mut clock_moved = false;
            if let Some(movement) = movement {
                let target = match movement {
                    ClockMove::Absolute(at) => (1..=9999)
                        .contains(&at.year())
                        .then_some(at.trunc_subsecs(0)),
                    ClockMove::Advance(by) => before_now
                        .checked_add_signed(by)
                        .filter(|at| (1..=9999).contains(&at.year()))
                        .map(|at| at.trunc_subsecs(0)),
                }
                .ok_or_else(|| {
                    AdminError::InvalidClock(
                        "the clock cannot move that far: it stays between the years 1 and 9999"
                            .to_string(),
                    )
                })?;
                if live.default && self.clock.set_if_frozen(target) {
                    live.state.set_clock(Clock::System);
                } else {
                    live.state.set_clock(Clock::Frozen(target));
                }
                clock_moved = live.state.now() != before_now || live.state.clock() != before_clock;
            }
            self.prepare_events(&live.state);
            let savepoint = live.state.savepoint();
            let ticked = self.tick_state(&mut live.state);
            let raw_events = live.state.take_events();
            let committed = self
                .commit_shop_events(&mut live, savepoint, before, raw_events, None)
                .expect("root tick commit cannot exceed cascade limits");
            // `count_change` checks `(revision, state.clock())`, which stays `(r, Clock::System)`
            // when the default shop's frozen `AdminClock` moved without writing records.
            if live.default && clock_moved && (live.state.revision(), live.state.clock()) == before
            {
                self.sync.changed();
            }
            let erased_customer_ids = ticked
                .erased
                .iter()
                .filter_map(|customer| customer.get("id").and_then(Value::as_str))
                .map(str::to_string)
                .collect();
            let report = TickReport {
                now: live.state.now(),
                events: committed.clone(),
                erased_customer_ids,
                deleted_checkouts: ticked.deleted_checkouts,
            };
            (report, committed)
        };
        self.drain_events(&committed);
        Ok(report)
    }

    /// Silently loads pre-shaped fixture records (and an optional replacement clock) directly into
    /// `shop` (`None` targets the default shop).
    ///
    /// Guarantees:
    /// - Validates all records before mutating shop state (including non-empty `__typename` and
    ///   `id`, no duplicate `id`s within the batch, and numeric GID suffixes strictly below
    ///   `2^53`) so malformed input never leaves partial writes behind (returning
    ///   [`AdminError::InvalidFixture`]).
    /// - Preserves exact GIDs, `createdAt`, and `updatedAt` verbatim.
    /// - Updates `by_type`, field indexes (such as handle and order-number lookups), and advances
    ///   ID counters strictly above any loaded numeric GID suffix so subsequent mutations never
    ///   collide.
    /// - Emits zero events to [`EventLog`], subscribers, or webhooks.
    /// - Increments `StoreSync` on the default shop so storefront and checkout views reflect the
    ///   fixture immediately.
    pub fn load_fixture(
        &self,
        shop: Option<&str>,
        fixture: Fixture,
    ) -> Result<FixtureReport, AdminError> {
        const MAX_FIXTURE_GID_ID: u64 = 1u64 << 53;

        let mut validated = Vec::with_capacity(fixture.records.len());
        let mut seen_ids = HashSet::with_capacity(fixture.records.len());
        for (index, value) in fixture.records.into_iter().enumerate() {
            let Value::Object(map) = value else {
                return Err(AdminError::InvalidFixture(format!(
                    "fixture record at index {index} must be a JSON object"
                )));
            };
            let valid_typename = map
                .get("__typename")
                .and_then(Value::as_str)
                .is_some_and(|name| !name.trim().is_empty());
            if !valid_typename {
                return Err(AdminError::InvalidFixture(format!(
                    "fixture record at index {index} is missing a non-empty string `__typename`"
                )));
            }
            let Some(id) = map
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty())
                .map(str::to_string)
            else {
                return Err(AdminError::InvalidFixture(format!(
                    "fixture record at index {index} is missing a non-empty string `id`"
                )));
            };
            if let Some((_, numeric_id)) = state::parse_gid(&id) {
                if numeric_id >= MAX_FIXTURE_GID_ID {
                    return Err(AdminError::InvalidFixture(format!(
                        "fixture record at index {index} has numeric GID suffix {numeric_id} >= {MAX_FIXTURE_GID_ID}: {id}"
                    )));
                }
            } else if let Some(rest) = id.strip_prefix("gid://shopify/")
                && let Some((_, suffix)) = rest.split_once('/')
                && {
                    let suffix = suffix.split_once('?').map_or(suffix, |(head, _)| head);
                    !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
                }
            {
                return Err(AdminError::InvalidFixture(format!(
                    "fixture record at index {index} has overflowing numeric GID suffix: {id}"
                )));
            }
            if !seen_ids.insert(id.clone()) {
                return Err(AdminError::InvalidFixture(format!(
                    "fixture record at index {index} has duplicate `id`: {id}"
                )));
            }
            validated.push((id, map));
        }
        let clock_update = match fixture.clock {
            Some(clock) if clock.is_frozen() => {
                let at = clock.now_secs();
                if !(1..=9999).contains(&at.year()) {
                    return Err(AdminError::InvalidClock(
                        "the clock cannot move that far: it stays between the years 1 and 9999"
                            .to_string(),
                    ));
                }
                Some(Some(at))
            }
            Some(_) => Some(None),
            None => None,
        };

        let (domain, shop) = self.resolve_shop(shop)?;
        #[cfg(not(feature = "webhooks"))]
        let _ = domain;
        let loaded = validated.len();
        let now = {
            let mut live = lock(&shop);
            let before_now = live.state.now();
            let before_clock = live.state.clock();
            for (id, record) in validated {
                live.state.insert_as(id, record);
            }
            if let Some(target) = clock_update {
                match target {
                    Some(at) => {
                        if live.default && self.clock.set_if_frozen(at) {
                            live.state.set_clock(Clock::System);
                        } else {
                            live.state.set_clock(Clock::Frozen(at));
                        }
                    }
                    None => {
                        if live.default && self.clock.is_frozen() {
                            self.clock.reset_to_system();
                        }
                        live.state.set_clock(Clock::System);
                    }
                }
            }
            live.state.take_events();
            let clock_changed =
                live.state.now() != before_now || live.state.clock() != before_clock;
            if loaded > 0 {
                // Invalidate cached product snapshots under the shop lock (matching
                // `prepare_events` lock order: shop lock -> snapshots lock) so a concurrent
                // `productUpdate` never compares against a stale pre-fixture snapshot.
                #[cfg(feature = "webhooks")]
                lock(&self.event_snapshots).remove(&domain);
                live.changed = true;
            }
            if live.default && (loaded > 0 || clock_changed) {
                self.sync.changed();
            }
            live.state.now()
        };
        Ok(FixtureReport { loaded, now })
    }

    /// Unified GraphQL execution for both HTTP handlers and in-process Rust callers.
    pub fn execute(
        &self,
        ctx: &OpContext,
        document: &str,
        variables: Map<String, Value>,
    ) -> Result<ExecuteResponse, ExecuteError> {
        self.execute_operation(ctx, document, None, variables)
    }

    /// Like [`AdminApi::execute`], selecting a named operation from `document`.
    pub fn execute_operation(
        &self,
        ctx: &OpContext,
        document: &str,
        operation_name: Option<&str>,
        variables: Map<String, Value>,
    ) -> Result<ExecuteResponse, ExecuteError> {
        let query = Request {
            query: document.to_string(),
            variables,
            operation_name: operation_name
                .filter(|name| !name.is_empty())
                .map(str::to_string),
        };
        self.execute_inner(ctx, &query, false, true)
            .map(|executed| executed.response)
    }

    /// Executes a strictly read-only GraphQL query for [`ShopView::query`] and
    /// [`ShopView::query_operation`]: rejects mutations and subscriptions and skips shop ticks,
    /// source prefetching, and post-execution side effects.
    pub(super) fn execute_read_only(
        &self,
        ctx: &OpContext,
        document: &str,
        operation_name: Option<&str>,
        variables: Map<String, Value>,
    ) -> Result<ExecuteResponse, ExecuteError> {
        let query = Request {
            query: document.to_string(),
            variables,
            operation_name: operation_name
                .filter(|name| !name.is_empty())
                .map(str::to_string),
        };
        self.execute_inner(ctx, &query, false, false)
            .map(|executed| executed.response)
    }

    /// Starts background HTTP webhook delivery workers and returns a [`WebhookDispatcher`] guard
    /// whose drop stops and joins those workers cleanly.
    #[cfg(feature = "network")]
    #[must_use = "dropping the returned WebhookDispatcher stops its worker threads"]
    pub fn start_webhook_dispatcher(&self) -> WebhookDispatcher {
        self.webhooks.start_dispatcher()
    }

    /// Starts background HTTP webhook delivery workers owned by this [`AdminApi`] instance
    /// (stopped and joined cleanly when [`AdminApi`] is dropped).
    #[cfg(feature = "network")]
    pub fn with_webhook_dispatcher(self) -> AdminApi {
        self.webhooks.deliveries().enable_delivery();
        self
    }

    /// The pages of the server lsf's admin links to, under "Preview" in its navigation, each
    /// opened in a new tab: the storefront and the checkout the server runs. They are the
    /// default shop's, so the admin of another shop has none.
    pub fn with_previews(mut self, previews: Vec<Preview>) -> AdminApi {
        self.previews = previews;
        self
    }

    /// The pages of the server lsf's admin links to.
    pub fn previews(&self) -> &[Preview] {
        &self.previews
    }

    /// The theme the storefront serves is `root`: the main theme of every shop, its files read
    /// from the directory (`domains::themes`). Called once the API is made, before any request.
    pub fn with_theme(mut self, root: std::path::PathBuf) -> AdminApi {
        {
            let mut seed = lock(&self.seed);
            seed.amend(|state| crate::domains::themes::attach(state, &root));
        }
        for (_, shop) in self.all_shops() {
            crate::domains::themes::attach(&mut lock(&shop).state, &root);
        }
        self.theme = Some(root);
        self
    }

    /// What the storefront serves of the default shop's main theme beside the theme directory
    /// (`domains::themes::storefront_overlay`): `None` for the directory alone. The files of
    /// `previous`, the overlay served, are kept where they did not change.
    pub fn storefront_overlay(
        &self,
        previous: Option<&lsf_core::theme::FileOverlay>,
    ) -> Option<lsf_core::theme::FileOverlay> {
        self.with_default_shop(|state| {
            crate::domains::themes::storefront_overlay_from(state, previous)
        })
        .flatten()
    }

    /// The generation of [`AdminApi::storefront_overlay`] without making it: `0` for the
    /// directory alone. What a server compares before it asks for the overlay.
    pub fn storefront_overlay_generation(&self) -> u64 {
        self.with_default_shop(crate::domains::themes::storefront_overlay_generation)
            .unwrap_or(0)
    }

    /// Which theme of the default shop the storefront serves (`domains::themes::
    /// storefront_identity`): `None` for the theme directory as its files name it.
    pub fn storefront_theme(&self) -> Option<lsf_core::theme::ThemeIdentity> {
        self.with_default_shop(crate::domains::themes::storefront_identity)
            .flatten()
    }

    /// What the sources of `themeCreate`, `themeFilesUpsert` and `urlRedirectImportCreate` may
    /// reach (`--admin-fetch-local`, [`crate::sources::FetchOptions`]): public addresses alone
    /// otherwise, as Shopify reaches nothing else.
    pub fn with_fetch(mut self, fetch: crate::sources::FetchOptions) -> AdminApi {
        self.fetch = fetch;
        self
    }

    /// Prints with `log` what the server's terminal should say, a line at a time: a request
    /// refused for a token a reset, a shop deletion or an uninstall revoked, once per token.
    pub fn with_log(mut self, log: Log) -> AdminApi {
        self.log = Some(log);
        self
    }

    /// Prints with `notices` what the server's terminal says when the app is uninstalled from a
    /// shop or installed on it again, a line each: what stops and what comes back
    /// (`crate::app_config::NOT_INSTALLED`). The server leaves it out with `--quiet`.
    pub fn with_notices(mut self, notices: Log) -> AdminApi {
        self.notices = Some(notices);
        self
    }

    /// Says what the change of the app's installation on `shop` does, when the server prints it:
    /// on a reinstall, what `restored` brought back.
    fn notice_installation(&self, shop: &str, installed: bool, restored: app_domain::Reinstalled) {
        let Some(notices) = &self.notices else {
            return;
        };
        notices(&if installed {
            let mut definitions = match restored.metafield_definitions {
                0 => String::new(),
                1 => "; its metafield definition is back, under a new id".to_string(),
                n => format!("; its {n} metafield definitions are back, under new ids"),
            };
            match restored.metaobject_definitions {
                0 => {}
                1 => definitions.push_str(
                    "; its metaobject definition is back, under a new id, with its metaobjects",
                ),
                n => definitions.push_str(&format!(
                    "; its {n} metaobject definitions are back, under new ids, with their metaobjects"
                )),
            }
            let proxy = self
                .proxied_path(shop)
                .map(|path| format!("; {path} goes to its app proxy again"))
                .unwrap_or_default();
            format!(
                "{shop}: the app is installed again: its UI extensions render again, and the \
                 objects that ran its Functions, its script tags and its web pixel are gone, for \
                 the app to create again{definitions}{proxy}"
            )
        } else {
            format!("{shop}: {}", uninstalled_app_reason())
        });
        if !installed && let Some(path) = self.proxied_path(shop) {
            notices(&format!("{shop}: {}", uninstalled_proxy_reason(&path)));
        }
    }

    /// The storefront path of the app proxy (`[app_proxy]`) when `shop` is the default shop, whose
    /// storefront the server serves; `None` for another shop or an app without one.
    fn proxied_path(&self, shop: &str) -> Option<String> {
        let proxy = self.app.as_ref()?.config.app_proxy.as_ref()?;
        (shop == self.default_shop()).then(|| proxy.path())
    }

    /// `--admin-source <url>=<file>`.
    pub fn with_sources(mut self, stubs: crate::sources::Stubs) -> AdminApi {
        self.stubs = stubs;
        self
    }

    /// The plans of managed pricing a file declared (`--pricing-plans`), `source` naming it:
    /// those that apply until a request sets others.
    pub fn with_pricing(self, pricing: Pricing, source: impl Into<String>) -> AdminApi {
        {
            let mut plans = self
                .pricing
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let source: String = source.into();
            plans.stamp = file_stamp(std::path::Path::new(&source));
            let declared = (Arc::new(pricing), source);
            plans.configured = Some(declared.clone());
            plans.current = Some(declared);
        }
        self
    }

    /// Reads the file of `--pricing-plans` again (`DELETE /__lsf/admin/pricing-plans`, and
    /// when it changed, unless `--static`): its plans become those of the file, and those that apply
    /// unless a request set others (`PUT`). `Ok(None)` without a file, or when it is gone (the
    /// plans read last stay); `Ok(Some(file))` once read. A file that no longer reads is the
    /// error, and the plans stay as they were.
    pub fn reload_pricing_file(&self) -> Result<Option<String>, String> {
        let Some(source) = self.pricing_file() else {
            return Ok(None);
        };
        let path = std::path::Path::new(&source);
        let stamp = file_stamp(path);
        let read = path.is_file().then(|| Pricing::read(path));
        let mut plans = self
            .pricing
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Read or not, this version of the file is seen: the server says so once.
        plans.stamp = stamp;
        let Some(read) = read else {
            return Ok(None);
        };
        let declared = (Arc::new(read?), source.clone());
        let from_file = plans
            .current
            .as_ref()
            .is_none_or(|(_, current)| *current == source);
        plans.configured = Some(declared.clone());
        if from_file {
            plans.current = Some(declared);
        }
        Ok(Some(source))
    }

    /// [`reload_pricing_file`](Self::reload_pricing_file) when the file changed since it was
    /// last read (a server without `--static`): `Ok(None)` when it did not, or there is none.
    pub fn reload_pricing_file_if_changed(&self) -> Result<Option<String>, String> {
        let Some(source) = self.pricing_file() else {
            return Ok(None);
        };
        let seen = self
            .pricing
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .stamp;
        if file_stamp(std::path::Path::new(&source)) == seen {
            return Ok(None);
        }
        self.reload_pricing_file()
    }

    /// Looks at the app's configuration file again when it changed since it was last looked at
    /// (a server without `--static`): when its `[access_scopes] scopes` are not those the app
    /// was installed with at start, what to do about it ([`scopes::scopes_changed`]), once per
    /// set of scopes. `None` otherwise, and without an app.
    pub fn app_scopes_changed(&self) -> Option<String> {
        let app = self.app.as_ref()?;
        let file = app
            .config_file
            .clone()
            .or_else(|| scopes::app_config_file(&app.root))?;
        let stamp = file_stamp(&file);
        let mut seen = lock(&self.app_config_seen);
        if seen.0 == stamp {
            return None;
        }
        seen.0 = stamp;
        let declared = scopes::declared_scopes_in(&file)?;
        let mut sorted = declared.clone();
        sorted.sort();
        if seen.1.as_ref() == Some(&sorted) {
            return None;
        }
        seen.1 = Some(sorted);
        scopes::scopes_changed_in(app.config_file_name(), &self.scopes, &declared)
    }

    /// The file of `--pricing-plans`, when the plans come from one.
    pub fn pricing_file(&self) -> Option<String> {
        self.pricing
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .configured
            .as_ref()
            .map(|(_, source)| source.clone())
    }

    /// The plans of managed pricing that apply, and where they come from (a file, or
    /// `"request"`). `None` when none are declared.
    pub fn pricing(&self) -> Option<(Arc<Pricing>, String)> {
        self.pricing
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .current
            .clone()
    }

    /// Whether the app is on managed pricing: it declared at least one plan. The Billing API
    /// then creates no charge.
    pub fn managed_pricing(&self) -> bool {
        self.billing().managed()
    }

    /// How the app bills: by the Billing API, or on managed pricing with or without the legacy
    /// features (`legacy`), which decide the webhooks of a change of a subscription.
    pub fn billing(&self) -> crate::domains::app::pricing::Billing {
        let pricing = self.pricing();
        crate::domains::app::pricing::Billing::of(
            pricing.as_ref().map(|(pricing, _)| pricing.as_ref()),
        )
    }

    /// Sets the plans that apply (`PUT /__lsf/admin/pricing-plans`), or puts back those of
    /// `--pricing-plans` (`None`).
    pub(super) fn set_pricing(&self, pricing: Option<Pricing>) {
        let mut plans = self
            .pricing
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        plans.current = match pricing {
            Some(pricing) => Some((Arc::new(pricing), "request".to_string())),
            None => plans.configured.clone(),
        };
    }

    pub fn stubs(&self) -> &crate::sources::Stubs {
        &self.stubs
    }

    /// Serves these versions of the Admin API (`--admin-versions`), for requests and for the
    /// payloads of webhooks: [`version::DEFAULT`] alone otherwise.
    pub fn with_versions(mut self, versions: Served) -> AdminApi {
        #[cfg(feature = "webhooks")]
        self.webhooks.set_versions(versions.clone());
        self.versions = versions;
        self
    }

    /// The versions of the Admin API it serves.
    pub fn versions(&self) -> &Served {
        &self.versions
    }

    /// The path of the GraphQL Admin API of its primary version:
    /// `/admin/api/2026-10/graphql.json`.
    pub fn graphql_path(&self) -> String {
        format!("/admin/api/{}/graphql.json", self.versions.primary())
    }

    /// The domain of the default shop: `shop.permanent_domain` of the store data.
    pub fn default_shop(&self) -> String {
        self.shops
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .keys()
            .next()
            .cloned()
            .unwrap_or_default()
    }

    /// The client id of the app.
    pub fn client_id(&self) -> &str {
        &self.auth.client_id
    }

    /// The app of `--app`, when the server has one.
    pub fn app(&self) -> Option<&AdminApp> {
        self.app.as_ref()
    }

    /// Where the admin opens the app: `--app-url` on the path of `application_url`, else
    /// `application_url`; `None` when neither is known.
    pub fn app_url(&self) -> Option<String> {
        self.auth.app_url()
    }

    /// Opens the app's frame in lsf's admin on `origin` rather than on the backend's: a proxy
    /// in front of the backend, which lets the admin frame the pages Shopify's libraries let
    /// only Shopify's admin frame. `None` opens the backend itself.
    pub fn set_frame_origin(&self, origin: Option<String>) {
        *self
            .frame_origin
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = origin;
    }

    /// What lsf has seen of the app's backend: the frame's proxy reports the requests that
    /// failed, and lsf's admin shows a hint when the backend seems to send its calls to Shopify.
    pub fn backend_watch(&self) -> Arc<super::BackendWatch> {
        self.backend.clone()
    }

    /// The origin of the app's frame in lsf's admin, when it is not the backend's.
    pub fn frame_origin(&self) -> Option<String> {
        self.frame_origin
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Whether lsf has the shop `domain`.
    pub fn has_shop(&self, domain: &str) -> bool {
        self.shop(domain).is_some()
    }

    /// The locale the admin of `shop` opens the app with: its primary locale.
    pub fn admin_locale(&self, shop: &str) -> String {
        oauth::Shops::locale(&ShopNames(self), shop)
    }

    /// The user `id` of `shop`, `None` when it has no such user.
    pub fn admin_user(&self, shop: &str, id: u64) -> Option<crate::auth::tokens::AssociatedUser> {
        oauth::Shops::user(&ShopNames(self), shop, id)
    }

    /// The scopes the app is installed with on `shop`; `None` when it is not installed there.
    pub fn installed_scopes(&self, shop: &str) -> Option<Vec<String>> {
        lock(&self.tokens)
            .installed_scopes(shop, &self.auth.client_id)
            .map(<[String]>::to_vec)
    }

    /// The URL the admin opens the app at for `user` of `shop`, at `path` of the app, with a new
    /// session token: [`oauth::launch_url`]. `None` without an app URL.
    pub fn launch_url(&self, shop: &str, path: &str, user: u64, locale: &str) -> Option<String> {
        let names = ShopNames(self);
        let cx = oauth::Context {
            app: &self.auth,
            shops: &names,
            now: self.clock.now(),
        };
        let mut tokens = lock(&self.tokens);
        oauth::launch_url(&cx, &mut tokens, shop, path, user, locale)
    }

    /// Whether a request of the Admin API carries a token issued to the backend (a token
    /// exchange, OAuth, a refresh, an earlier run's), not the token lsf installs and prints, which
    /// a test's fixtures use as well: what tells that the backend itself talks to lsf.
    fn sent_by_backend(&self, request: &HttpRequest) -> bool {
        self.grant_of(request)
            .is_ok_and(|grant| grant.source != GrantSource::Install)
    }

    /// The token the app is installed with on `shop`: [`crate::auth::default_token`].
    pub fn token(&self, shop: &str) -> String {
        crate::auth::default_token(shop, &self.auth.client_id)
    }

    /// The scopes the app is installed with when the server starts.
    pub fn scopes(&self) -> &[String] {
        &self.scopes
    }

    /// The webhooks of the app.
    #[cfg(feature = "webhooks")]
    pub fn webhooks(&self) -> &Webhooks {
        &self.webhooks
    }

    /// The throttle of the shops.
    pub fn throttle(&self) -> &Throttle {
        &self.throttle
    }

    fn shop(&self, domain: &str) -> Option<Arc<Mutex<LiveShop>>> {
        self.shops
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&domain.to_ascii_lowercase())
            .cloned()
    }

    fn all_shops(&self) -> Vec<(String, Arc<Mutex<LiveShop>>)> {
        self.shops
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|(domain, shop)| (domain.clone(), shop.clone()))
            .collect()
    }

    /// Reads every shop, the default one first, each locked in turn.
    pub(super) fn read_shops<T>(&self, read: impl Fn(&ShopState) -> T) -> Vec<T> {
        self.all_shops()
            .into_iter()
            .map(|(_, shop)| read(&lock(&shop).state))
            .collect()
    }

    /// Reads the default shop directly. Prefer [`AdminApi::view`] for read-only boundary access.
    #[doc(hidden)]
    pub fn with_default_shop<T>(&self, read: impl FnOnce(&ShopState) -> T) -> Option<T> {
        self.with_shop(&self.default_shop(), read)
    }

    /// Reads a shop directly. Prefer [`AdminApi::view`] for read-only boundary access.
    #[doc(hidden)]
    pub fn with_shop<T>(&self, domain: &str, read: impl FnOnce(&ShopState) -> T) -> Option<T> {
        let shop = self.shop(domain)?;
        let live = lock(&shop);
        Some(read(&live.state))
    }

    /// Changes a shop, then delivers the webhooks of what it emitted, the payloads built from the
    /// shop as the change left it. A change of the default shop is counted for store sync.
    ///
    /// Prefer [`AdminApi::execute`] for GraphQL mutations.
    #[doc(hidden)]
    pub fn change_shop<T>(
        &self,
        domain: &str,
        change: impl FnOnce(&mut ShopState) -> T,
    ) -> Option<T> {
        let shop = self.shop(domain)?;
        let (result, committed) = {
            let mut live = lock(&shop);
            self.prepare_events(&live.state);
            let before = (live.state.revision(), live.state.clock());
            let start = live.state.event_count();
            let savepoint = live.state.savepoint();
            // A panic in the change or in what follows it puts the shop back as it was before
            // (`ShopState::rollback_unwound`), then goes on as the panic it is.
            let result = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let result = change(&mut live.state);
                #[cfg(feature = "webhooks")]
                crate::domains::segments::follow(&mut live.state, start, &|topic| {
                    self.webhooks.subscribes(domain, topic)
                });
                #[cfg(not(feature = "webhooks"))]
                crate::domains::segments::follow(&mut live.state, start, &|_| false);
                result
            })) {
                Ok(result) => result,
                Err(panic) => {
                    live.state.rollback_unwound(savepoint);
                    std::panic::resume_unwind(panic);
                }
            };
            let raw_events = live.state.take_events();
            let committed = self
                .commit_shop_events(&mut live, savepoint, before, raw_events, None)
                .expect("root commit cannot exceed cascade limits");
            (result, committed)
        };
        self.drain_events(&committed);
        Some(result)
    }

    /// Does what the shop's clock passed since the last time (`domains::tick`), while the shop
    /// is locked, and records `customers/redact` events for any processed data erasures so they
    /// are committed to the event log and triggered post-commit after the shop lock is released.
    pub(super) fn tick_state(&self, state: &mut ShopState) -> crate::domains::Ticked {
        let ticked = crate::domains::tick(state);
        #[cfg(feature = "webhooks")]
        let redact_events: Vec<(String, Value)> = {
            let lookup = samples::ShopLookup(state);
            ticked
                .erased
                .iter()
                .filter_map(|customer| {
                    let payload =
                        crate::webhooks::payload::payload("customers/redact", customer, &lookup)?;
                    let gid = customer
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    Some((gid, payload))
                })
                .collect()
        };
        #[cfg(not(feature = "webhooks"))]
        let redact_events: Vec<(String, Value)> = ticked
            .erased
            .iter()
            .map(|customer| {
                let gid = customer
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let payload = json!({
                    "shop_domain": state.domain(),
                    "customer": {
                        "id": crate::state::gid_number(&gid),
                        "email": customer.get("email").cloned().unwrap_or(Value::Null),
                    }
                });
                (gid, payload)
            })
            .collect();
        for (gid, payload) in redact_events {
            state.emit_payload("customers/redact", &gid, payload);
        }
        ticked
    }

    /// Counts a change of the default shop for store sync, when a record of it was written since
    /// `before` (its revision and its clock then), or its clock moved: what the storefront sees
    /// depends on the time too (an app discount runs between its dates). Called while the shop
    /// is locked.
    fn count_change(&self, live: &LiveShop, before: (u64, Clock)) {
        if live.default && (live.state.revision(), live.state.clock()) != before {
            self.sync.changed();
        }
    }

    /// Turns store sync on: from now on, what the Admin API changes in the default shop is
    /// projected onto `base`, the store the shops were seeded from (the files, without any
    /// overlay), when [`AdminApi::synced`] asks for it. A server calls it once the API is made,
    /// and again after each [`AdminApi::reseed`], with the store it reseeded from.
    pub fn sync_store(&self, base: Arc<Store>) {
        let Some(shop) = self.shop(&self.default_shop()) else {
            return;
        };
        let _live = lock(&shop);
        self.sync.start(base);
    }

    /// How many times the default shop changed (an Admin API request or a recorded order that
    /// wrote a record, a reset, a reseed): cheap, so that a server can ask it on every request,
    /// and call [`AdminApi::synced`] only when it moved.
    pub fn store_changes(&self) -> u64 {
        self.sync.changes()
    }

    /// What the Admin API changed in the default shop, as an overlay of the store data, made
    /// again (while the shop is locked) when the shop changed since it was last made. `None`
    /// while store sync is off. The other shops never sync: they isolate tests.
    pub fn synced(&self) -> Option<Synced> {
        if !self.sync.is_on() {
            return None;
        }
        let shop = self.shop(&self.default_shop())?;
        let live = lock(&shop);
        self.sync.update(&live.state)
    }

    /// Notes what the server built with the overlay of `generation`, for `GET /__lsf/admin`: how
    /// long it took, and what the store data said of the overlay.
    pub fn sync_built(
        &self,
        generation: u64,
        took: std::time::Duration,
        diagnostics: &lsf_core::diagnostics::Diagnostics,
    ) {
        self.sync.built(generation, took, diagnostics);
    }

    /// Records a change of a storefront cart in the default shop (`carts/create` or
    /// `carts/update`).
    pub fn record_cart(&self, cart: &crate::domains::checkouts::Cart<'_>) {
        self.change_shop(&self.default_shop(), |state| {
            crate::domains::checkouts::record_cart(state, cart);
        });
    }

    /// Records a local checkout computation in the default shop (`checkouts/create` or
    /// `checkouts/update`), returning the `AbandonedCheckout` GID when recorded.
    pub fn record_checkout(
        &self,
        checkout: &crate::domains::checkouts::Checkout<'_>,
    ) -> Option<String> {
        self.change_shop(&self.default_shop(), |state| {
            crate::domains::checkouts::record_checkout(state, checkout)
        })
        .flatten()
    }

    /// Marks the checkout of `cart_token` at `generation` completed in the default shop
    /// (`checkouts/update`).
    pub fn complete_checkout(&self, cart_token: &str, generation: u64) {
        self.change_shop(&self.default_shop(), |state| {
            crate::domains::checkouts::complete_checkout(state, cart_token, generation);
        });
    }

    /// Active Shopify code discounts of the default shop eligible for `buyer`.
    pub fn code_discounts(
        &self,
        buyer: &crate::domains::app::code_discounts::Buyer<'_>,
    ) -> Vec<crate::checkout_bridge::CodeDiscountConfig> {
        self.with_default_shop(|state| {
            crate::domains::app::code_discounts::for_checkout(state, buyer)
        })
        .unwrap_or_default()
    }

    /// The metafields of `owner_gid` stored on the default shop, or `None` when the default shop
    /// has no record for `owner_gid`.
    pub fn owner_metafields(&self, owner_gid: &str) -> Option<lsf_core::store::Metafields> {
        self.with_default_shop(|state| {
            state
                .contains(owner_gid)
                .then(|| crate::domains::content::metafields::of_owner(state, owner_gid))
        })
        .flatten()
    }

    /// Byte length of a staged upload stored at `resource_url` in the default shop, if present.
    pub fn staged_upload_len(&self, resource_url: &str) -> Option<usize> {
        self.with_default_shop(|state| {
            crate::domains::app::uploads::bytes(state, resource_url).map(|blob| blob.bytes.len())
        })
        .flatten()
    }

    /// Records an order placed in the local checkout in the default shop, and delivers its
    /// `orders/create` (and `orders/paid`) webhooks. Returns the GID and the number the shop
    /// gave the order (its next one when the checkout gives none). `Err`, and nothing recorded,
    /// when the buyer can no longer use a code the checkout applied
    /// ([`orders::record_placed_order`]).
    pub fn record_order(
        &self,
        placed: &orders::PlacedOrder,
    ) -> Option<Result<orders::RecordedOrder, crate::domains::app::code_discounts::Refused>> {
        self.change_shop(&self.default_shop(), |state| {
            let recorded = orders::record_placed_order(state, placed)?;
            // A subscription bought at the checkout is a contract, as on Shopify.
            crate::domains::subscriptions::checkout::contracts_from_order(
                state,
                &recorded.id,
                placed,
            );
            Ok(recorded)
        })
    }

    /// Records a checkout that a payment customization submitted for review (`orderReviewAdd`,
    /// on a B2B checkout) as a draft order of the default shop, as Shopify does: "the checkout
    /// will be submitted as a draft, requiring merchant review and approval to finalize the
    /// order" (Payment Customization Function API). It is `draftOrderCreate` with
    /// [`orders::review_draft_input`], so the backend gets `draft_orders/create`, and no order
    /// is made. The draft's GID and name (`#D1`); `None` when the shop refuses it.
    pub fn record_review_draft(&self, placed: &orders::PlacedOrder) -> Option<(String, String)> {
        const CREATE: &str = "mutation($input: DraftOrderInput!) { draftOrderCreate(input: $input) { draftOrder { id name } userErrors { field message } } }";
        let version = self.versions.primary();
        self.change_shop(&self.default_shop(), |state| {
            let input = orders::review_draft_input(state, placed);
            let variables = json!({ "input": input });
            let variables = variables.as_object().expect("an object");
            // Shopify's own change, not the app's: every scope.
            let mut resolver =
                ShopResolver::with_runtime(state, &self.runtime).with_version(version);
            let prepared = graphql::prepare(version.schema(), CREATE, None, variables).ok()?;
            let executed = prepared.execute(&mut resolver);
            let draft = &executed.data["draftOrderCreate"]["draftOrder"];
            Some((
                draft["id"].as_str()?.to_string(),
                draft["name"].as_str()?.to_string(),
            ))
        })
        .flatten()
    }

    /// Seeds every shop again from new store data (the data changed on disk). The webhook
    /// subscriptions the backend made stay: they are the app's setup of the shop, not data.
    pub fn reseed(&self, store: &Store) -> Reseeded {
        #[cfg(feature = "webhooks")]
        lock(&self.event_snapshots).clear();
        let mut seed = lock(&self.seed);
        let old_default = seed.default_domain().to_string();
        seed.reseed(store, self.app.as_ref());
        seed.amend(|state| attach_shop_runtime(state, &self.clock, &self.ids, self.explicit_clock));
        if let Some(root) = &self.theme {
            seed.amend(|state| crate::domains::themes::attach(state, root));
        }
        let new_default = seed.default_domain().to_string();
        let mut dropped = Vec::new();
        let mut shops = self
            .shops
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if new_default != old_default
            && let Some(shop) = shops.shift_remove(&old_default)
        {
            if let Some(fresh) = seed.default_shop().cloned() {
                let mut live = lock(&shop);
                if live.changed {
                    dropped.push(old_default.clone());
                }
                live.state = fresh;
                live.changed = false;
            }
            shops.insert(new_default.clone(), shop);
            let last = shops.len() - 1;
            shops.move_index(last, 0);
        }
        for (domain, shop) in shops.iter() {
            if *domain == new_default && new_default != old_default {
                continue;
            }
            let mut live = lock(shop);
            if live.changed {
                dropped.push(domain.clone());
            }
            seed.reset_shop(&mut live.state);
            live.changed = false;
        }
        drop(shops);
        drop(seed);
        if new_default != old_default {
            lock(&self.tokens).install(
                &new_default,
                &self.auth.client_id,
                &self.scopes,
                self.clock.now(),
            );
        }
        // A shop the app is not installed on has no object that runs its Functions, whatever
        // the store data declares: uninstalling removed them, and a new seed does not bring
        // them back before the app is installed again.
        let uninstalled: Vec<Arc<Mutex<LiveShop>>> = {
            let tokens = lock(&self.tokens);
            self.all_shops()
                .into_iter()
                .filter(|(domain, _)| {
                    tokens
                        .installed_scopes(domain, &self.auth.client_id)
                        .is_none()
                })
                .map(|(_, shop)| shop)
                .collect()
        };
        for shop in uninstalled {
            let mut live = lock(&shop);
            app_domain::reseed_uninstalled(&mut live.state);
            live.state.take_events();
        }
        Reseeded { dropped }
    }

    /// Resets every shop back to its seed and restores the instance clock to its initial
    /// [`AdminOptions::clock`] configuration (`DELETE /__lsf/admin`).
    ///
    /// Clears per-shop mutations, outboxes, blobs, GraphQL webhook subscriptions, throttle
    /// buckets, Shopify App Event product snapshots, and buffered [`EventLog`] entries (including
    /// reactive cascade chain counters), revokes OAuth tokens and reinstalls default tokens, and
    /// increments `StoreSync` for the default shop.
    ///
    /// Keeps [`EventLog`] sequence numbers strictly monotonic (never reusing `seq` numbers across
    /// resets) and preserves in-process subscribers registered via [`AdminApi::subscribe`].
    pub fn reset(&self) -> Vec<String> {
        self.clock.restore(self.initial_clock);
        let seed = lock(&self.seed);
        let mut tokens = lock(&self.tokens);
        let mut domains = Vec::new();
        for (domain, shop) in self.all_shops() {
            let mut live = lock(&shop);
            seed.reset_shop(&mut live.state);
            live.changed = false;
            if live.default {
                self.sync.changed();
            }
            let now = self.clock.now();
            tokens.revoke_shop(&domain, Revocation::Reset, now);
            tokens.install(&domain, &self.auth.client_id, &self.scopes, now);
            live.auth_generation += 1;
            domains.push(domain);
        }
        #[cfg(feature = "webhooks")]
        self.webhooks.registry().clear_all();
        #[cfg(not(feature = "webhooks"))]
        lock(&self.uninstalled_shops).clear();
        drop(tokens);
        drop(seed);
        self.throttle.reset();
        // The products are the seed's again: the Events compare with them from the next change.
        #[cfg(feature = "webhooks")]
        lock(&self.event_snapshots).clear();
        self.events.clear();
        domains
    }

    /// Creates a shop seeded from the same data, with the app installed: its domain and token.
    pub fn create_shop(&self, name: &str) -> Result<(String, String), (u16, String)> {
        let mut shop = lock(&self.seed)
            .new_shop(name)
            .map_err(|error| (422, error))?;
        let domain = shop.domain().to_string();
        {
            let mut shops = self
                .shops
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if shops.contains_key(&domain) {
                return Err((409, format!("the shop {domain} already exists")));
            }
            let mut slots = lock(&self.id_slots);
            let slot = state::id_slot(&domain, |slot| slots.values().any(|taken| *taken == slot));
            slots.insert(domain.clone(), slot);
            drop(slots);
            shop.set_id_slot(slot);
            shops.insert(
                domain.clone(),
                Arc::new(Mutex::new(LiveShop::new(shop, false))),
            );
        }
        // The map of the shops is released before the tokens are locked (see `AdminApi`).
        let token = lock(&self.tokens).install(
            &domain,
            &self.auth.client_id,
            &self.scopes,
            self.clock.now(),
        );
        Ok((domain, token))
    }

    /// Deletes a shop [`AdminApi::create_shop`] made, and frees what it held: its records, its
    /// tokens and installation, the subscriptions the backend made on it, its throttle. A
    /// request waiting on it looks its token up again, which is refused. The default shop is
    /// the store data's, and stays. Answers its domain, the access tokens revoked and the
    /// subscriptions deleted.
    pub fn delete_shop(&self, name: &str) -> Result<(String, usize, usize), (u16, String)> {
        let domain = oauth::normalize_shop(name);
        #[cfg(feature = "webhooks")]
        lock(&self.event_snapshots).remove(&domain);
        let shop = {
            let mut shops = self
                .shops
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match shops.get_index_of(&domain) {
                None => return Err((404, format!("there is no shop {domain}"))),
                // The default shop is the first.
                Some(0) => {
                    return Err((
                        409,
                        format!(
                            "{domain} is the default shop, the store data's: it cannot be deleted \
                             (`DELETE /__lsf/admin` puts it back to the store data)"
                        ),
                    ));
                }
                Some(_) => {
                    lock(&self.id_slots).remove(&domain);
                    shops.shift_remove(&domain)
                }
            }
        };
        // The map of the shops is released before the tokens are locked (see `AdminApi`).
        let revoked =
            lock(&self.tokens).revoke_shop(&domain, Revocation::ShopDeleted, self.clock.now());
        if let Some(shop) = shop {
            lock(&shop).auth_generation += 1;
        }
        #[cfg(feature = "webhooks")]
        let deleted = {
            let mut registry = self.webhooks.registry();
            // A shop made again under the name starts installed, as a new one does.
            registry.set_installed(&domain, true);
            registry.clear(&domain)
        };
        #[cfg(not(feature = "webhooks"))]
        let deleted = {
            lock(&self.uninstalled_shops).remove(&domain);
            0
        };
        self.throttle.forget_shop(&domain);
        Ok((domain, revoked, deleted))
    }

    /// Tells the webhooks the shops the app was installed on again, as `tokens` has them: the
    /// subscriptions of `shopify.app.toml` deliver for them again. Called with the tokens locked,
    /// which come before the registry of the webhooks.
    ///
    /// Returns the domains of newly reinstalled shops so [`AdminApi::finish_reinstalls`] can
    /// restore shop records and fan out post-commit events after releasing the tokens lock.
    fn note_installs(&self, tokens: &Tokens) -> Vec<String> {
        let mut installed = Vec::new();
        #[cfg(feature = "webhooks")]
        {
            let mut registry = self.webhooks.registry();
            for shop in registry.uninstalled_shops() {
                if tokens
                    .installed_scopes(&shop, &self.auth.client_id)
                    .is_some()
                {
                    registry.set_installed(&shop, true);
                    installed.push(shop);
                }
            }
        }
        #[cfg(not(feature = "webhooks"))]
        {
            let mut uninstalled = lock(&self.uninstalled_shops);
            let candidates: Vec<String> = uninstalled.iter().cloned().collect();
            for shop in candidates {
                if tokens
                    .installed_scopes(&shop, &self.auth.client_id)
                    .is_some()
                {
                    uninstalled.remove(&shop);
                    installed.push(shop);
                }
            }
        }
        installed
    }

    /// Restores shop definitions removed on uninstall and notifies listeners after the tokens lock
    /// has been released, so post-commit event subscribers never run while `tokens` is locked.
    fn finish_reinstalls(&self, installed: &[String]) {
        for shop in installed {
            // The metafield definitions the uninstall deleted come back, under new ids.
            let restored = self
                .change_shop(shop, app_domain::reinstall)
                .unwrap_or_default();
            self.notice_installation(shop, true, restored);
        }
    }

    /// Pre-builds webhook and Shopify App Event payloads under the shop lock, atomically commits
    /// raw events into the post-commit [`EventLog`] and its FIFO dispatch queue in exact `seq`
    /// order, updates app event snapshots, and increments [`StoreSync`].
    ///
    /// When `cause` is `Some(_)`, enforces `EventOptions::max_cascade_events` on the reactive
    /// causal chain; on overflow, rolls back `live.state` via `savepoint` without mutating
    /// `StoreSync`, `event_snapshots`, or the event log and returns
    /// [`ExecuteError::CascadeEventsExceeded`]. Root operations (`cause == None`) are uncapped and
    /// do not consume a chain's cascade budget.
    fn commit_shop_events(
        &self,
        live: &mut LiveShop,
        savepoint: Savepoint,
        before_state: (u64, Clock),
        raw_events: Vec<Event>,
        cause: Option<&EventCause>,
    ) -> Result<Vec<AdminEvent>, ExecuteError> {
        if raw_events.is_empty() {
            live.state.release(savepoint);
            self.count_change(live, before_state);
            return Ok(Vec::new());
        }
        let gids: HashSet<&str> = raw_events
            .iter()
            .filter(|event| event.payload.is_none())
            .map(|event| event.gid.as_str())
            .collect();
        let before_map = live.state.before_savepoint_for(savepoint, &gids);
        // Pre-build webhook and Shopify App Event payloads from the post-mutation shop snapshot
        // while holding the shop lock; snapshot updates are staged locally so a rolled-back
        // cascade overflow never mutates `self.event_snapshots`.
        #[cfg(feature = "webhooks")]
        let mut staged_app_snapshots: HashMap<String, Option<Value>> = HashMap::new();
        let pending: Vec<PendingEvent> = raw_events
            .iter()
            .map(|event| {
                #[cfg(feature = "webhooks")]
                let deliveries = {
                    let webhooks = if event.topic == "customers/redact"
                        && let Some(payload) = &event.payload
                    {
                        self.webhooks.prepare_trigger_with_id(
                            &Trigger {
                                topic: "customers/redact",
                                shop: &event.shop,
                                payload,
                                address: None,
                                at: event.at,
                            },
                            &event.id,
                        )
                    } else {
                        let lookup = ShopLookup(&live.state);
                        self.webhooks.prepare_emit(event, &lookup)
                    };
                    let app_events =
                        self.prepare_app_events(&mut live.state, event, &mut staged_app_snapshots);
                    PreparedDeliveries {
                        webhooks,
                        app_events,
                    }
                };
                #[cfg(not(feature = "webhooks"))]
                let deliveries = PreparedDeliveries::default();
                PendingEvent {
                    id: event.id.clone(),
                    shop: event.shop.clone(),
                    topic: event.topic.clone(),
                    gid: event.gid.clone(),
                    at: event.at,
                    delta: build_event_delta(event, &before_map, &live.state),
                    deliveries,
                }
            })
            .collect();
        let track_cascade = cause.is_some();
        let resolved_cause = cause
            .cloned()
            .unwrap_or_else(|| EventCause::root(self.ids.next_id()));
        let committed = match self
            .events
            .try_commit(pending, resolved_cause, track_cascade)
        {
            Ok(committed) => committed,
            Err(CascadeError::DepthExceeded { depth, limit }) => {
                live.state.rollback(savepoint);
                return Err(ExecuteError::CascadeDepthExceeded { depth, limit });
            }
            Err(CascadeError::EventsExceeded { count, limit }) => {
                live.state.rollback(savepoint);
                return Err(ExecuteError::CascadeEventsExceeded { count, limit });
            }
        };
        #[cfg(feature = "webhooks")]
        if !staged_app_snapshots.is_empty() {
            let mut snapshots = lock(&self.event_snapshots);
            let shop = snapshots
                .entry(live.state.domain().to_string())
                .or_default();
            for (gid, after) in staged_app_snapshots {
                match after {
                    Some(after) => {
                        shop.insert(gid, after);
                    }
                    None => {
                        shop.remove(&gid);
                    }
                }
            }
        }
        live.state.release(savepoint);
        self.count_change(live, before_state);
        live.changed = true;
        Ok(committed)
    }

    /// Drains queued committed events and their prepared webhooks in strictly increasing `seq`
    /// order after releasing any shop lock and settling pending auth effects.
    fn drain_events(&self, committed: &[AdminEvent]) {
        if committed.is_empty() {
            return;
        }
        #[cfg(feature = "webhooks")]
        self.events.drain_dispatch_queue(&self.webhooks);
        #[cfg(not(feature = "webhooks"))]
        self.events.drain_dispatch_queue();
    }

    /// The `[[events.subscription]]` of the app lsf delivers.
    #[cfg(feature = "webhooks")]
    fn event_subscriptions(&self) -> Vec<&EventSubscriptionConfig> {
        self.app
            .iter()
            .flat_map(|app| &app.config.event_subscriptions)
            .filter(|subscription| EVENT_TOPICS.contains(&subscription.topic.as_str()))
            .collect()
    }

    /// Takes the snapshots of a shop's products, before its first change: what the app's Events
    /// compare a change with. Nothing for an app without Events.
    fn prepare_events(&self, state: &ShopState) {
        #[cfg(feature = "webhooks")]
        {
            if self.event_subscriptions().is_empty() {
                return;
            }
            let mut snapshots = lock(&self.event_snapshots);
            if !snapshots.contains_key(state.domain()) {
                snapshots.insert(
                    state.domain().to_string(),
                    crate::webhooks::events::snapshots(state),
                );
            }
        }
        #[cfg(not(feature = "webhooks"))]
        let _ = state;
    }

    /// Builds owned Shopify App Event payloads (`[[events.subscription]]`) for a single pending
    /// shop event while holding the shop lock, staging updated product snapshots in
    /// `staged_snapshots` for application only after the event batch commits.
    #[cfg(feature = "webhooks")]
    fn prepare_app_events(
        &self,
        state: &mut ShopState,
        event: &Event,
        staged_snapshots: &mut HashMap<String, Option<Value>>,
    ) -> Vec<PreparedAppEvent> {
        use crate::webhooks::events;
        let subscriptions = self.event_subscriptions();
        if subscriptions.is_empty() {
            return Vec::new();
        }
        let Some((topic, action)) = events::topic_action(&event.topic) else {
            return Vec::new();
        };
        let installed = self.webhooks.installed(state.domain());
        let after = if action == "delete" {
            None
        } else {
            events::snapshot(state, &event.gid)
        };
        let before = match staged_snapshots.get(&event.gid) {
            Some(previous) => previous.clone(),
            None => lock(&self.event_snapshots)
                .get(state.domain())
                .and_then(|shop| shop.get(&event.gid))
                .cloned(),
        };
        staged_snapshots.insert(event.gid.clone(), after.clone());
        if !installed {
            return Vec::new();
        }
        let mut prepared = Vec::new();
        for change in events::changes(&event.gid, before.as_ref(), after.as_ref()) {
            for subscription in &subscriptions {
                if subscription.topic != topic || !events::wanted(subscription, action, &change) {
                    continue;
                }
                let version = self
                    .app
                    .as_ref()
                    .and_then(|app| app.config.events_api_version.as_deref())
                    .and_then(crate::version::ApiVersion::get)
                    .filter(|version| self.versions.serves(*version))
                    .unwrap_or_else(|| self.versions.primary());
                let data = subscription
                    .query
                    .as_deref()
                    .map(|query| self.event_query(state, version, query, &change.variables));
                let filtered_out = match (&subscription.query_filter, &data) {
                    (Some(filter), Some((data, _))) => {
                        match crate::search::filter::webhook_filter_matches(
                            filter,
                            data,
                            &crate::search::Options::utc(event.at),
                        ) {
                            Ok(true) => None,
                            Ok(false) => Some(format!(
                                "the query_filter `{filter}` does not match what the query answers"
                            )),
                            Err(error) => Some(format!(
                                "the query_filter `{filter}` cannot be evaluated ({error})"
                            )),
                        }
                    }
                    _ => None,
                };
                let body = events::body(subscription, action, &change, data);
                prepared.push(PreparedAppEvent {
                    subscription: (*subscription).clone(),
                    action: action.to_string(),
                    shop: state.domain().to_string(),
                    api_version: version.name().to_string(),
                    resource: event.gid.clone(),
                    at: event.at,
                    body,
                    filtered_out,
                });
            }
        }
        prepared
    }

    /// What the `query` of an Event answers with `variables`, run with the app's scopes: its
    /// data and the messages of its errors.
    #[cfg(feature = "webhooks")]
    fn event_query(
        &self,
        state: &mut ShopState,
        version: crate::version::ApiVersion,
        query: &str,
        variables: &serde_json::Map<String, Value>,
    ) -> (Value, Vec<String>) {
        let grant = Grant {
            shop: state.domain().to_string(),
            client_id: self.auth.client_id.clone(),
            scopes: self.scopes.clone(),
            mode: crate::auth::tokens::AccessMode::Offline,
            user: None,
            issued_at: self.clock.now(),
            expires_at: None,
            source: crate::auth::tokens::GrantSource::Install,
        };
        let mut resolver = ShopResolver::with_runtime(state, &self.runtime)
            .with_version(version)
            .with_grant(&grant);
        match graphql::prepare(version.schema(), query, None, variables) {
            Ok(prepared) => {
                let executed = prepared.execute(&mut resolver);
                (
                    executed.data,
                    executed
                        .errors
                        .into_iter()
                        .map(|error| error.message)
                        .collect(),
                )
            }
            Err(errors) => (
                Value::Null,
                errors.into_iter().map(|error| error.message).collect(),
            ),
        }
    }

    /// The answer to a request of the Admin API, of OAuth, or of the control endpoints of the
    /// Admin API and of the webhooks; `None` for any other path.
    ///
    /// | Path | What answers |
    /// |---|---|
    /// | `/admin/api/<version>/graphql.json` | the GraphQL Admin API of a version it serves; one Shopify no longer serves falls forward; another is a `404` |
    /// | `/admin/api/<version>/<other>.json` | `404`: the REST Admin API is not served |
    /// | `/admin/oauth/*`, `/__lsf/admin/session-token`, `/__lsf/admin/launch` | [`oauth::handle`] |
    /// | `/admin`, `/admin/apps/<app>/*` and the other pages of `/admin`, `/__lsf/admin/app-bridge.js`, `/__lsf/admin/assets/*`, `/__lsf/admin/resources` | the admin an embedded app is previewed in (`embedded`) |
    /// | `/__lsf/admin`, `/__lsf/admin/shops`, `/__lsf/admin/install`, `/__lsf/admin/uninstall` | the control endpoints |
    /// | `/__lsf/webhooks`, `/__lsf/webhooks/trigger` | `Webhooks::handle` |
    /// | `/{partner_id}/api/{version}/graphql.json` | the Partner API (`crate::partner`) |
    pub fn handle(&self, request: &HttpRequest) -> Option<HttpResponse> {
        let path = request.path.as_str();
        if !self.control_routes && (path == "/__lsf" || path.starts_with("/__lsf/")) {
            return None;
        }
        if let Some((partner_id, version)) = crate::partner::parse_path(path) {
            return Some(super::partner::handle(self, request, partner_id, version));
        }
        if let Some(admin) = version::parse_path(path) {
            if self.sent_by_backend(request) {
                self.backend.called();
            }
            let primary = self.versions.primary();
            return Some(match admin {
                AdminPath::Graphql(asked) => match self.versions.resolve(asked) {
                    Resolution::Served(version) => self.graphql(request, version),
                    // As Shopify: the oldest supported version answers, and says so in
                    // `X-Shopify-API-Version`.
                    Resolution::FellForward { asked, served } => {
                        let response = self.graphql(request, served);
                        if response
                            .headers
                            .iter()
                            .any(|(name, _)| name == "x-lsf-reason")
                        {
                            response
                        } else {
                            response.header(
                                "x-lsf-reason",
                                format!(
                                    "API version {asked} is no longer supported: {served} answered, \
                                     as Shopify falls forward to the oldest supported version"
                                ),
                            )
                        }
                    }
                    Resolution::NotServed(body) => {
                        self.api_headers(HttpResponse::json(404, &body), primary)
                    }
                },
                AdminPath::UnsupportedVersion(asked) => self.api_headers(
                    HttpResponse::json(404, &self.versions.refusal(asked)),
                    primary,
                ),
                AdminPath::Rest { resource, .. } => self.api_headers(
                    HttpResponse::json(404, &version::rest_not_served_by(&self.versions, resource)),
                    primary,
                ),
            });
        }
        if path.trim_end_matches('/') == crate::graphiql::PATH {
            return Some(crate::graphiql::page(request));
        }
        if path.trim_end_matches('/') == ACCESS_SCOPES {
            return Some(self.access_scopes(request));
        }
        if path.starts_with("/admin/oauth/")
            || path.trim_end_matches('/') == "/__lsf/admin/session-token"
            || path.trim_end_matches('/') == "/__lsf/admin/launch"
        {
            let names = ShopNames(self);
            let cx = oauth::Context {
                app: &self.auth,
                shops: &names,
                now: self.clock.now(),
            };
            let (response, reinstalled, installed) = {
                let mut tokens = lock(&self.tokens);
                let installed_before = |tokens: &Tokens| -> Vec<(String, Option<Vec<String>>)> {
                    self.all_shops()
                        .into_iter()
                        .map(|(domain, _)| {
                            let scopes = tokens
                                .installed_scopes(&domain, &self.auth.client_id)
                                .map(<[String]>::to_vec);
                            (domain, scopes)
                        })
                        .collect()
                };
                let before = installed_before(&tokens);
                let response = oauth::handle(request, &cx, &mut tokens);
                // An authorization or a token exchange installs the app where it was not.
                let reinstalled = self.note_installs(&tokens);
                // The shops whose installation a grant changed: the scopes before, and now.
                let installed: Vec<(String, Option<Vec<String>>, Vec<String>)> = before
                    .into_iter()
                    .filter_map(|(domain, before)| {
                        let now = tokens
                            .installed_scopes(&domain, &self.auth.client_id)?
                            .to_vec();
                        (before.as_ref() != Some(&now)).then_some((domain, before, now))
                    })
                    .collect();
                (response, reinstalled, installed)
            };
            self.finish_reinstalls(&reinstalled);
            // The installation lists the scopes the grant left it, and `app/scopes_update` says
            // they changed, as `POST /__lsf/admin/install` does.
            for (domain, before, now) in installed {
                self.record_scopes(&domain, &now, before.as_deref());
            }
            // A grant may install the app again with fewer scopes, which narrows every token of
            // the installation: the requests waiting on a shop look their token up again.
            if path.trim_end_matches('/') == "/admin/oauth/access_token" {
                self.backend.called();
                for (domain, _) in self.all_shops() {
                    self.auth_changed(&domain);
                }
            }
            // Another path of OAuth's (a REST endpoint lsf does not have) says so.
            return response.or_else(|| {
                path.starts_with("/admin/oauth/")
                    .then(|| self.rest_not_simulated(path))
            });
        }
        // A REST path without a version (`/admin/products.json`, `/admin/shop.json`).
        if path.starts_with("/admin/") && path.trim_end_matches('/').ends_with(".json") {
            return Some(self.rest_not_simulated(path));
        }
        if self.control_routes
            && let Some(response) = super::embedded::handle(self, request)
        {
            return Some(response);
        }
        let trimmed = path.trim_end_matches('/');
        if trimmed == "/__lsf/admin" || trimmed.starts_with("/__lsf/admin/") {
            return Some(self.control(request, trimmed));
        }
        #[cfg(feature = "webhooks")]
        if trimmed == "/__lsf/webhooks" || trimmed.starts_with("/__lsf/webhooks/") {
            return self
                .webhooks
                .handle(request, &|trigger| self.build_trigger(trigger), &|| {
                    self.all_shops()
                        .into_iter()
                        .map(|(domain, _)| domain)
                        .collect()
                });
        }
        None
    }

    /// `GET /admin/oauth/access_scopes.json`: the scopes of the request's access token, as
    /// Shopify's REST endpoint lists them (`{"access_scopes": [{"handle": "read_products"}]}`),
    /// a scope it implies after each (`read_orders` after `write_orders`, as shopify.dev's
    /// example). The same token as the GraphQL Admin API's, or `401`.
    fn access_scopes(&self, request: &HttpRequest) -> HttpResponse {
        let primary = self.versions.primary();
        let method = request.method.to_ascii_uppercase();
        if method != "GET" && method != "HEAD" {
            return self.api_headers(HttpResponse::not_allowed(&method), primary);
        }
        let grant = match self.grant_of(request) {
            Ok(grant) => grant,
            Err(reason) => {
                return self
                    .api_headers(
                        HttpResponse::json(401, &json!({ "errors": INVALID_TOKEN })),
                        primary,
                    )
                    .header("x-lsf-reason", reason);
            }
        };
        let mut handles: Vec<String> = Vec::new();
        for scope in &grant.scopes {
            let scope = scope.trim().to_string();
            let implied = crate::auth::scopes::implied(&scope);
            for handle in std::iter::once(scope).chain(implied) {
                if !handle.is_empty() && !handles.contains(&handle) {
                    handles.push(handle);
                }
            }
        }
        let scopes: Vec<Value> = handles
            .into_iter()
            .map(|handle| json!({ "handle": handle }))
            .collect();
        self.api_headers(
            HttpResponse::json(200, &json!({ "access_scopes": scopes })),
            primary,
        )
    }

    /// The `404` of a path of the REST Admin API lsf does not have.
    fn rest_not_simulated(&self, path: &str) -> HttpResponse {
        let primary = self.versions.primary();
        let body = version::rest_not_served_by(&self.versions, path.trim_start_matches("/admin/"));
        let reason = body["errors"].as_str().unwrap_or_default().to_string();
        self.api_headers(HttpResponse::json(404, &body), primary)
            .header("x-lsf-reason", reason)
    }

    /// The headers of every answer of the Admin API: `X-Shopify-API-Version`, the version that
    /// answered.
    fn api_headers(&self, response: HttpResponse, version: ApiVersion) -> HttpResponse {
        response
            .header("x-shopify-api-version", version.name())
            .header("x-request-id", self.ids.next_id())
    }

    /// `POST /admin/api/<version>/graphql.json`, in `version`: its schema, its access scopes, its
    /// search filters, its adapters. Thin HTTP adapter over [`AdminApi::execute_inner`].
    fn graphql(&self, request: &HttpRequest, version: ApiVersion) -> HttpResponse {
        let method = request.method.to_ascii_uppercase();
        if method != "POST" && method != "GET" {
            return self.api_headers(
                HttpResponse::json(
                    405,
                    &json!({"errors": format!("{method} is not allowed: POST the query (or GET it with ?query=)")}),
                ),
                version,
            );
        }
        // A browser that opens the endpoint is told where GraphiQL is.
        let browser = request
            .header("accept")
            .is_some_and(|accept| accept.contains("text/html"));
        let unauthorized = |reason: String| {
            let reason = if browser {
                format!(
                    "{reason}; in a browser, open {} (GraphiQL, the token filled in)",
                    crate::graphiql::PATH
                )
            } else {
                reason
            };
            self.api_headers(
                HttpResponse::json(401, &json!({ "errors": INVALID_TOKEN })),
                version,
            )
            .header("x-lsf-reason", reason)
        };
        if let Err(reason) = self.grant_of(request) {
            return unauthorized(reason);
        }
        let query = match graphql_request(request) {
            Ok(query) => query,
            Err(reason) => {
                return self
                    .api_headers(
                        HttpResponse::json(
                            400,
                            &json!({"errors": {"query": "Required parameter missing or invalid"}}),
                        ),
                        version,
                    )
                    .header("x-lsf-reason", reason);
            }
        };
        let token = request
            .header("x-shopify-access-token")
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        let ctx = OpContext {
            shop: None,
            version: Some(version),
            auth: OpAuth::Token(token),
            origin: Some(origin_of(request)),
            cause: None,
            throttle: true,
            cost_debug: request
                .header("shopify-graphql-cost-debug")
                .is_some_and(|flag| flag.trim() == "1"),
        };
        let executed = match self.execute_inner(&ctx, &query, true, true) {
            Ok(executed) => executed,
            Err(ExecuteError::Unauthorized(reason)) => return unauthorized(reason),
            Err(ExecuteError::ShopNotFound(domain)) => {
                return unauthorized(format!("the shop {domain} of this token is gone"));
            }
            Err(ExecuteError::UnsupportedVersion(version)) => {
                return self.api_headers(
                    HttpResponse::json(404, &self.versions.refusal(version.name())),
                    version,
                );
            }
            Err(ExecuteError::MutationNotAllowed) => {
                return self.api_headers(
                    HttpResponse::json(500, &json!({ "errors": "Internal Server Error" })),
                    version,
                );
            }
            Err(
                error @ (ExecuteError::CascadeDepthExceeded { .. }
                | ExecuteError::CascadeEventsExceeded { .. }),
            ) => {
                return self.api_headers(
                    HttpResponse::json(
                        429,
                        &json!({ "errors": [{ "message": error.to_string() }] }),
                    ),
                    version,
                );
            }
        };
        #[cfg(feature = "webhooks")]
        if let Some(grant) = &executed.grant {
            super::audit::record(
                self,
                request,
                grant,
                &query,
                &executed.response.body,
                version,
                executed.elapsed,
                executed.app,
            );
        }
        self.api_headers(HttpResponse::json(200, &executed.response.body), version)
    }

    /// Single GraphQL execution spine shared between HTTP (`AdminApi::graphql`) and in-process
    /// callers (`AdminApi::execute` / `AdminApi::execute_operation` / `ShopView::query`).
    fn execute_inner(
        &self,
        ctx: &OpContext,
        query: &Request,
        capture_audit: bool,
        allow_mutation: bool,
    ) -> Result<ExecutedOperation, ExecuteError> {
        let version = ctx.version.unwrap_or_else(|| self.versions.primary());
        if !self.versions.serves(version) {
            return Err(ExecuteError::UnsupportedVersion(version));
        }
        if let Some(cause) = &ctx.cause {
            self.events
                .check_entry(cause)
                .map_err(|error| match error {
                    CascadeError::DepthExceeded { depth, limit } => {
                        ExecuteError::CascadeDepthExceeded { depth, limit }
                    }
                    CascadeError::EventsExceeded { count, limit } => {
                        ExecuteError::CascadeEventsExceeded { count, limit }
                    }
                })?;
        }
        if !allow_mutation && let Ok(parsed) = crate::graphql::parse::parse(&query.query) {
            let ops: Vec<_> = parsed.operations().collect();
            let op_name = query
                .operation_name
                .as_deref()
                .filter(|name| !name.is_empty());
            let selected = match (op_name, ops.as_slice()) {
                (None, [only]) => Some(*only),
                (name, _) => ops.iter().copied().find(|op| op.name == name),
            };
            if let Some(op) = selected
                && op.kind != crate::graphql::OperationKind::Query
            {
                return Err(ExecuteError::MutationNotAllowed);
            }
        }
        let expected_shop = ctx.shop.as_deref().map(oauth::normalize_shop);
        let initial_grant = match &ctx.auth {
            OpAuth::Token(token) => {
                let grant = self
                    .grant_of_token(token)
                    .map_err(ExecuteError::Unauthorized)?;
                if let Some(expected) = &expected_shop
                    && grant.shop != *expected
                {
                    return Err(ExecuteError::Unauthorized(format!(
                        "this access token is for {}, not {expected}",
                        grant.shop
                    )));
                }
                Some(grant)
            }
            OpAuth::Scopes(scopes) => {
                let domain = expected_shop.clone().unwrap_or_else(|| self.default_shop());
                if self.shop(&domain).is_none() {
                    return Err(ExecuteError::ShopNotFound(domain));
                }
                Some(Grant {
                    shop: domain,
                    client_id: self.auth.client_id.clone(),
                    scopes: scopes.clone(),
                    mode: AccessMode::Offline,
                    user: None,
                    issued_at: self.clock.now(),
                    expires_at: None,
                    source: GrantSource::Install,
                })
            }
            OpAuth::AllScopes => {
                let domain = expected_shop.clone().unwrap_or_else(|| self.default_shop());
                if self.shop(&domain).is_none() {
                    return Err(ExecuteError::ShopNotFound(domain));
                }
                None
            }
        };
        // The URLs its mutations read, fetched now: no shop is locked while they download.
        let fetched = if allow_mutation {
            let access = self.runtime.access_table(version);
            let may_run = |field: &str| match &initial_grant {
                Some(grant) => access
                    .required_access_ref(crate::auth::scopes::Root::Mutation, field)
                    .is_none_or(|required| grant.allows(required)),
                None => true,
            };
            crate::sources::prefetch(
                &crate::sources::urls(query, &may_run),
                self.fetch,
                &self.stubs,
            )
        } else {
            crate::sources::Fetched::default()
        };
        let (shop, generation_token) = match &ctx.auth {
            OpAuth::Token(token) => {
                let ((grant, generation), shop) = self
                    .authorized_token(token, expected_shop.as_deref())
                    .map_err(ExecuteError::Unauthorized)?;
                (shop, Some((token.as_str(), grant, generation)))
            }
            OpAuth::Scopes(_) | OpAuth::AllScopes => {
                let domain = initial_grant
                    .as_ref()
                    .map(|grant| grant.shop.clone())
                    .or(expected_shop.clone())
                    .unwrap_or_else(|| self.default_shop());
                let shop = self
                    .shop(&domain)
                    .ok_or(ExecuteError::ShopNotFound(domain))?;
                (shop, None)
            }
        };
        let (grant, mut live) = match generation_token {
            Some((token, grant, generation)) => {
                let live = lock(&shop);
                // The token as of the last change of what the shop's tokens grant: one that moved
                // since it was looked up (an uninstall, a revoke, a reset that ran while this
                // request waited on the shop) is looked up again, which may now refuse it or
                // narrow its scopes.
                if live.auth_generation == generation && live.auth_pending == 0 {
                    (Some(grant), live)
                } else {
                    drop(live);
                    let (grant, live) = self
                        .authorized_token_again(token, expected_shop.as_deref(), &shop)
                        .map_err(ExecuteError::Unauthorized)?;
                    (Some(grant), live)
                }
            }
            None => loop {
                let live = lock(&shop);
                if live.auth_pending == 0 {
                    break (initial_grant, live);
                }
                drop(live);
                std::thread::yield_now();
            },
        };
        let domain = live.state.domain().to_string();
        let client_id = grant
            .as_ref()
            .map_or(self.auth.client_id.as_str(), |grant| {
                grant.client_id.as_str()
            });
        let key = throttle::key(&domain, client_id);
        // Commit any due clock work as its own root batch (`cause: None`) before opening the
        // operation's savepoint, so due ticks (for example a due data erasure) are never billed to
        // a reactive chain's cascade budget and never rolled back if the operation fails.
        let tick_committed = if allow_mutation {
            self.prepare_events(&live.state);
            let tick_before = (live.state.revision(), live.state.clock());
            let tick_savepoint = live.state.savepoint();
            self.tick_state(&mut live.state);
            let tick_events = live.state.take_events();
            self.commit_shop_events(&mut live, tick_savepoint, tick_before, tick_events, None)
                .expect("root tick commit cannot exceed cascade limits")
        } else {
            Vec::new()
        };
        let before = (live.state.revision(), live.state.clock());
        let savepoint = allow_mutation.then(|| live.state.savepoint());
        let origin = ctx
            .origin
            .as_deref()
            .unwrap_or(crate::resolve::DEFAULT_ORIGIN);
        let mut resolver = ShopResolver::with_runtime(&mut live.state, &self.runtime)
            .with_version(version)
            .with_origin(origin)
            .with_fetched(&fetched)
            .with_billing(self.billing());
        #[cfg(feature = "webhooks")]
        {
            resolver = resolver.with_webhooks(&self.webhooks);
        }
        if let Some(grant) = &grant {
            resolver = resolver.with_grant(grant);
        }
        let bucket = ctx.throttle.then_some(Bucket {
            throttle: &self.throttle,
            key: &key,
        });
        #[cfg(feature = "webhooks")]
        let started = std::time::Instant::now();
        let mut response = graphql::run(version.schema(), &mut resolver, query, bucket);
        if ctx.cost_debug {
            graphql::add_cost_fields(version.schema(), query, &mut response);
        }
        response.extensions.extend(resolver.extensions());
        let op_result = if allow_mutation {
            let savepoint = savepoint.expect("savepoint opened for mutation");
            let raw_events = live.state.take_events();
            let effects = platform::access::effects(&raw_events);
            match self.commit_shop_events(
                &mut live,
                savepoint,
                before,
                raw_events,
                ctx.cause.as_ref(),
            ) {
                Ok(committed) => {
                    if !effects.is_empty() {
                        // Applied to the tokens once the shop is unlocked: no request runs on the
                        // shop until they are.
                        live.auth_generation += 1;
                        live.auth_pending += 1;
                    }
                    Ok((effects, committed))
                }
                Err(err) => Err(err),
            }
        } else {
            Ok((Vec::new(), Vec::new()))
        };
        let (effects, committed) = match op_result {
            Ok(pair) => pair,
            Err(err) => {
                drop(live);
                self.drain_events(&tick_committed);
                return Err(err);
            }
        };
        #[cfg(feature = "webhooks")]
        let app = if capture_audit {
            live.state.all("App").next().map(|app| {
                let text = |field: &str| {
                    app.get(field)
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                };
                (text("id"), text("title"))
            })
        } else {
            None
        };
        #[cfg(not(feature = "webhooks"))]
        let _ = capture_audit;
        drop(live);
        // What the request changed of the tokens, now that the shop is unlocked (the tokens
        // come first in the order of the locks), before subscribers run and before the caller
        // hears the answer.
        if !effects.is_empty() {
            #[cfg(test)]
            self.hook(Hook::Unlocked);
            self.apply_auth_effects(&domain, &effects);
            let mut live = lock(&shop);
            live.auth_pending -= 1;
            live.auth_generation += 1;
        }
        if !tick_committed.is_empty() || !committed.is_empty() {
            #[cfg(feature = "webhooks")]
            self.events.drain_dispatch_queue(&self.webhooks);
            #[cfg(not(feature = "webhooks"))]
            self.events.drain_dispatch_queue();
        }
        #[cfg(feature = "webhooks")]
        let elapsed = started.elapsed();
        let body = response.to_json();
        Ok(ExecutedOperation {
            response: ExecuteResponse {
                body,
                events: committed,
                api_version: version,
            },
            #[cfg(feature = "webhooks")]
            grant,
            #[cfg(feature = "webhooks")]
            elapsed,
            #[cfg(feature = "webhooks")]
            app,
        })
    }

    /// What a token grants, the shop it is for, and the shop's auth generation it was looked up
    /// at: read first, once no change of the tokens is pending, so that every change counted by
    /// then is in what the lookup finds.
    #[allow(clippy::type_complexity)]
    fn authorized_token(
        &self,
        token: &str,
        expected_shop: Option<&str>,
    ) -> Result<((Grant, u64), Arc<Mutex<LiveShop>>), String> {
        let grant = self.grant_of_token(token)?;
        if let Some(expected) = expected_shop
            && grant.shop != expected
        {
            return Err(format!(
                "this access token is for {}, not {expected}",
                grant.shop
            ));
        }
        let shop = self
            .shop(&grant.shop)
            .ok_or_else(|| format!("the shop {} of this token is gone", grant.shop))?;
        let generation = Self::settled_generation(&shop);
        let grant = self.grant_of_token(token)?;
        #[cfg(test)]
        self.hook(Hook::LookedUp);
        Ok(((grant, generation), shop))
    }

    /// [`AdminApi::authorized_token`] again, until the token is looked up at the generation the
    /// shop has once it is locked: the grant, and the locked shop.
    fn authorized_token_again<'s>(
        &self,
        token: &str,
        expected_shop: Option<&str>,
        shop: &'s Arc<Mutex<LiveShop>>,
    ) -> Result<(Grant, MutexGuard<'s, LiveShop>), String> {
        loop {
            let generation = Self::settled_generation(shop);
            let grant = self.grant_of_token(token)?;
            if let Some(expected) = expected_shop
                && grant.shop != expected
            {
                return Err(format!(
                    "this access token is for {}, not {expected}",
                    grant.shop
                ));
            }
            let live = lock(shop);
            if live.auth_generation == generation && live.auth_pending == 0 {
                return Ok((grant, live));
            }
        }
    }

    /// The auth generation of a shop once no change of its tokens is pending: those are applied
    /// right after the request that made them unlocks the shop.
    fn settled_generation(shop: &Mutex<LiveShop>) -> u64 {
        loop {
            {
                let live = lock(shop);
                if live.auth_pending == 0 {
                    return live.auth_generation;
                }
            }
            std::thread::yield_now();
        }
    }

    /// Counts a change of what the tokens of `domain` grant, made outside its lock (after the
    /// change): a request that looked its token up before looks it up again.
    fn auth_changed(&self, domain: &str) {
        if let Some(shop) = self.shop(domain) {
            lock(&shop).auth_generation += 1;
        }
    }

    /// Runs what a test set at `at`, once.
    #[cfg(test)]
    fn hook(&self, at: Hook) {
        let hook = lock(&self.test_hooks).remove(&at);
        if let Some(hook) = hook {
            hook();
        }
    }

    /// Runs `hook` once, when the next request reaches `at`.
    #[cfg(test)]
    pub(crate) fn at_next(&self, at: Hook, hook: impl FnOnce() + Send + 'static) {
        lock(&self.test_hooks).insert(at, Box::new(hook));
    }

    /// What the request's `X-Shopify-Access-Token` grants, or why it grants nothing.
    fn grant_of(&self, request: &HttpRequest) -> Result<Grant, String> {
        let token = request
            .header("x-shopify-access-token")
            .map(str::trim)
            .unwrap_or_default();
        self.grant_of_token(token)
    }

    /// What `token` grants, or why it grants nothing.
    fn grant_of_token(&self, token: &str) -> Result<Grant, String> {
        let token = token.trim();
        if token.is_empty() {
            return Err(
                "no X-Shopify-Access-Token header: send the token the server printed when it started"
                    .to_string(),
            );
        }
        let mut tokens = lock(&self.tokens);
        let now = self.clock.now();
        // A token of an earlier run of lsf, which the backend kept.
        if tokens.lookup(token, now) == Err(TokenError::Unknown)
            && tokens.recognize(token, now)
            && let Some(log) = &self.log
        {
            log(&format!(
                "took back an access token of an earlier run of lsf ({}…): tokens are the same every run of the app",
                &token[..token.len().min(12)]
            ));
        }
        let looked_up = tokens.lookup(token, now).cloned();
        match looked_up {
            Ok(grant) => Ok(grant),
            Err(TokenError::Expired) => Err("the access token expired".to_string()),
            Err(TokenError::Unknown) => {
                let Some(reason) = tokens.revocation(token).map(|revoked| revoked.reason()) else {
                    return Err(
                        "lsf did not issue this access token, or it was revoked (the app was uninstalled, or the server reset)"
                            .to_string(),
                    );
                };
                let first = tokens.first_refusal(token);
                drop(tokens);
                if first && let Some(log) = &self.log {
                    log(&format!("401 for a revoked access token: {reason}"));
                }
                Err(reason)
            }
        }
    }

    /// The shop and the payload of `POST /__lsf/webhooks/trigger`: the payload from the shop's
    /// records, unless the trigger gives its own. A given payload may be for a shop lsf does not
    /// have (sent to an `address`).
    #[cfg(feature = "webhooks")]
    fn build_trigger(&self, trigger: &TriggerRequest) -> Result<(String, Value), TriggerError> {
        let domain = match &trigger.shop {
            Some(shop) => oauth::normalize_shop(shop),
            None => self.default_shop(),
        };
        if let Some(payload) = &trigger.payload {
            return Ok((domain, payload.clone()));
        }
        let shop = self
            .shop(&domain)
            .ok_or_else(|| TriggerError::NotFound(format!("there is no shop {domain}")))?;
        let live = lock(&shop);
        samples::payload_of(&live.state, &trigger.topic, trigger.id.as_deref())
            .map(|payload| (domain, payload))
            .map_err(|error| match error {
                SampleError::NotFound(message) => TriggerError::NotFound(message),
                SampleError::NotBuilt(message) => TriggerError::NotBuilt(message),
            })
    }

    /// The control endpoints under `/__lsf/admin`.
    fn control(&self, request: &HttpRequest, path: &str) -> HttpResponse {
        if let Some(response) = super::app::handle(self, request, path) {
            return response;
        }
        if let Some(response) = super::subscriptions::handle(self, request, path) {
            return response;
        }
        if let Some(response) = super::simulate::handle(self, request, path) {
            return response;
        }
        let method = request.method.to_ascii_uppercase();
        if let Some(name) = path
            .strip_prefix("/__lsf/admin/shops/")
            .filter(|name| !name.contains('/'))
        {
            if method != "DELETE" {
                return HttpResponse::not_allowed(&method);
            }
            return match self.delete_shop(name) {
                Ok((domain, revoked, deleted)) => HttpResponse::json(
                    200,
                    &json!({"ok": true, "shop": domain, "revoked": revoked, "deletedSubscriptions": deleted}),
                ),
                Err((status, error)) => HttpResponse::error(status, error),
            };
        }
        match (method.as_str(), path) {
            ("GET", "/__lsf/admin") => HttpResponse::json(200, &self.status()),
            ("DELETE", "/__lsf/admin") => {
                let shops = self.reset();
                HttpResponse::json(200, &json!({"ok": true, "shops": shops}))
            }
            ("GET", "/__lsf/admin/events") => self.control_events(request),
            ("POST", "/__lsf/admin/shops") => {
                let body: ShopBody = match body_of(request) {
                    Ok(body) => body,
                    Err(response) => return response,
                };
                let Some(name) = body.shop else {
                    return HttpResponse::error(422, "the body is {\"shop\": \"test-1\"}");
                };
                match self.create_shop(&name) {
                    Ok((domain, token)) => HttpResponse::json(
                        201,
                        &json!({
                            "shop": domain,
                            "token": token,
                            "graphql": self.graphql_path(),
                        }),
                    ),
                    Err((status, error)) => HttpResponse::error(status, error),
                }
            }
            (_, "/__lsf/admin/partner") => super::partner::control(self, request),
            ("POST", "/__lsf/admin/uninstall") => self.uninstall(request),
            ("POST", "/__lsf/admin/install") => self.install(request),
            (
                _,
                "/__lsf/admin"
                | "/__lsf/admin/events"
                | "/__lsf/admin/shops"
                | "/__lsf/admin/uninstall"
                | "/__lsf/admin/install",
            ) => HttpResponse::not_allowed(&method),
            _ => HttpResponse::error(404, format!("no control endpoint at {path}")),
        }
    }

    /// `GET /__lsf/admin/events?since=<seq>&shop=<domain>&topic=<topic>&limit=<n>`.
    fn control_events(&self, request: &HttpRequest) -> HttpResponse {
        let since = match request.query_param("since") {
            None => 0,
            Some(raw) => match raw.trim().parse::<u64>() {
                Ok(value) => value,
                Err(_) => {
                    return HttpResponse::error(
                        400,
                        format!("`since` must be a non-negative integer: {raw}"),
                    );
                }
            },
        };
        let limit = match request.query_param("limit") {
            None => None,
            Some(raw) => match raw.trim().parse::<usize>() {
                Ok(value) => Some(value),
                Err(_) => {
                    return HttpResponse::error(
                        400,
                        format!("`limit` must be a non-negative integer: {raw}"),
                    );
                }
            },
        };
        let shop = request
            .query_param("shop")
            .map(str::trim)
            .filter(|shop| !shop.is_empty())
            .map(oauth::normalize_shop);
        let topic = request
            .query_param("topic")
            .map(str::trim)
            .filter(|topic| !topic.is_empty())
            .map(str::to_string);
        let page = self.events_since(since, &EventFilter { shop, topic, limit });
        HttpResponse::json(
            200,
            &serde_json::to_value(&page).unwrap_or_else(|_| json!({})),
        )
    }

    /// `GET /__lsf/admin`.
    pub fn status(&self) -> Value {
        let now = self.clock.now();
        let all_shops = self.all_shops();
        // What the tokens say of each shop, copied so the tokens are not locked while a shop
        // is: a shop busy with a long mutation would hold up every request's authentication.
        let mut tokens_of: std::collections::HashMap<String, (Option<Vec<String>>, Vec<Value>)> = {
            let tokens = lock(&self.tokens);
            all_shops
                .iter()
                .map(|(domain, _)| {
                    let installed = tokens
                        .installed_scopes(domain, &self.auth.client_id)
                        .map(<[String]>::to_vec);
                    let grants = tokens
                        .grants()
                        .filter(|(_, grant)| grant.shop == *domain && !grant.expired(now))
                        .map(|(token, grant)| {
                            json!({
                                "token": token,
                                "mode": grant.mode,
                                "source": grant.source,
                                "scopes": grant.scopes.join(","),
                                "expiresAt": grant.expires_at.map(|at| at.to_rfc3339()),
                                "user": grant.user.as_ref().map(|user| user.id),
                            })
                        })
                        .collect();
                    (domain.clone(), (installed, grants))
                })
                .collect()
        };
        let shops: Vec<Value> = all_shops
            .into_iter()
            .map(|(domain, shop)| {
                let (installed, grants) = tokens_of.remove(&domain).unwrap_or_default();
                let live = lock(&shop);
                let mut counts: Vec<(&str, usize)> = live
                    .state
                    .types()
                    .map(|type_name| (type_name, live.state.count(type_name)))
                    .collect();
                counts.sort();
                #[cfg(feature = "webhooks")]
                let subscriptions: Vec<Value> = self
                    .webhooks
                    .registry()
                    .list(&domain)
                    .iter()
                    .map(|subscription| json!(subscription))
                    .collect();
                #[cfg(not(feature = "webhooks"))]
                let subscriptions: Vec<Value> = Vec::new();
                json!({
                    "shop": domain,
                    "installed": installed.is_some(),
                    "scopes": installed,
                    "token": self.token(&domain),
                    "changed": live.changed,
                    "records": live.state.len(),
                    "counts": counts.into_iter().collect::<IndexMap<_, _>>(),
                    "tokens": grants,
                    "subscriptions": subscriptions,
                    // What Shopify would have sent the outside world, which lsf never sends.
                    "outbox": crate::outbox::entries(&live.state, None),
                    "shippingPackages": crate::domains::logistics::delivery::packages(&live.state),
                })
            })
            .collect();
        let plan = self.throttle.plan();
        #[cfg(feature = "webhooks")]
        let webhooks_status = json!({
            "summary": self.webhooks.summary(),
            "appSubscriptions": self.webhooks.app_subscriptions(),
            "deliveries": self.webhooks.deliveries().list(&Default::default()).len(),
        });
        #[cfg(not(feature = "webhooks"))]
        let webhooks_status = json!({
            "summary": [],
            "appSubscriptions": [],
            "deliveries": 0,
        });
        json!({
            "apiVersion": self.versions.primary().name(),
            "graphql": self.graphql_path(),
            "apiVersions": ApiVersion::all()
                .map(|version| json!({
                    "version": version.name(),
                    "status": version.status().as_str(),
                    "served": self.versions.serves(version),
                    "graphql": format!("/admin/api/{version}/graphql.json"),
                }))
                .collect::<Vec<_>>(),
            "defaultShop": self.default_shop(),
            "app": {
                "clientId": self.auth.client_id,
                "appUrl": self.auth.app_url(),
                "scopes": self.scopes,
                "pricingPlans": self.pricing().map(|(pricing, source)| json!({
                    "plans": pricing.plans.len(),
                    "legacy": pricing.legacy,
                    "source": source,
                })),
            },
            "partner": super::partner::summary(self),
            "throttle": {
                "enabled": self.throttle.is_enabled(),
                "maximumAvailable": plan.maximum_available,
                "restoreRate": plan.restore_rate,
            },
            "webhooks": webhooks_status,
            "mutations": self.runtime.registry().mutations(),
            "storeSync": self.sync.status(),
            "shops": shops,
        })
    }

    /// `POST /__lsf/admin/uninstall`: the app's tokens on the shop are revoked, its subscription
    /// cancelled, its Functions removed with every object that runs them (`app::uninstall`:
    /// the shop's checkout runs none of them), `app/uninstalled` is delivered, then the
    /// subscriptions the backend made on the shop are deleted and nothing more is delivered for
    /// it until the app is installed again (`POST /__lsf/admin/install`, OAuth, a token
    /// exchange), which brings back those of `shopify.app.toml`, and not the objects that ran
    /// its Functions: the app creates them again.
    ///
    /// As Shopify does: "When an app uninstalls, Shopify automatically performs cleanup tasks,
    /// such as deleting WebhookSubscription objects and admin links associated with the app"
    /// (shopify.dev, `appUninstall`,
    /// <https://shopify.dev/docs/api/admin-graphql/2026-10/mutations/appUninstall>), and the
    /// subscriptions of `shopify.app.toml` are "applied uniformly across every shop that
    /// installs your app" (<https://shopify.dev/docs/apps/build/webhooks/subscribe>).
    /// `shop/redact` comes "48 hours after a store owner uninstalls your app"
    /// (<https://shopify.dev/docs/apps/build/compliance/privacy-law-compliance>): lsf does not
    /// wait, it is sent on demand (`POST /__lsf/webhooks/trigger`).
    fn uninstall(&self, request: &HttpRequest) -> HttpResponse {
        let body: InstallBody = match body_of(request) {
            Ok(body) => body,
            Err(response) => return response,
        };
        let domain = body
            .shop
            .as_deref()
            .map_or_else(|| self.default_shop(), oauth::normalize_shop);
        if self.shop(&domain).is_none() {
            return HttpResponse::error(404, format!("there is no shop {domain}"));
        }
        let installed = lock(&self.tokens)
            .installed_scopes(&domain, &self.auth.client_id)
            .is_some();
        let mut removed = app_domain::Uninstalled::default();
        let (revoked, deleted) = self.finish_uninstall(&domain, installed, || {
            if installed {
                self.change_shop(&domain, |state| {
                    // Shopify cancels the app's subscription when it is uninstalled, removes its
                    // Functions with every object that runs them, its script tags and its web
                    // pixel.
                    removed = app_domain::uninstall(state);
                    if let Some(shop) = state.shop_gid().map(str::to_string) {
                        state.emit("app/uninstalled", &shop);
                    }
                });
            }
        });
        HttpResponse::json(
            200,
            &json!({
                "ok": true,
                "shop": domain,
                "revoked": revoked,
                "deletedSubscriptions": deleted,
                "removedFunctionOwners": removed.function_owners,
                "removedScriptTags": removed.script_tags,
                "removedWebPixels": removed.web_pixels,
                "removedMetafieldDefinitions": removed.metafield_definitions,
                "removedMetaobjectDefinitions": removed.metaobject_definitions,
                "retainedMetaobjects": removed.retained_metaobjects,
            }),
        )
    }

    /// The uninstall of the app from a shop, whether the control endpoint or `appUninstall` asked
    /// for it: its tokens revoked, then `delivered` (what delivers `app/uninstalled` through the
    /// subscriptions the shop had, if it was not delivered already), then nothing more is
    /// delivered for the shop and the subscriptions it made are deleted. An app that was
    /// `installed` until now says so in the terminal ([`AdminApi::with_notices`]). Answers how many
    /// tokens were revoked and subscriptions deleted.
    fn finish_uninstall(
        &self,
        domain: &str,
        installed: bool,
        delivered: impl FnOnce(),
    ) -> (usize, usize) {
        let revoked = lock(&self.tokens).uninstall(domain, &self.auth.client_id, self.clock.now());
        self.auth_changed(domain);
        // From now on only `app/uninstalled` is delivered for the shop, through the
        // subscriptions it had; an app uninstalled already is not uninstalled again.
        #[cfg(feature = "webhooks")]
        self.webhooks.registry().set_installed(domain, false);
        #[cfg(not(feature = "webhooks"))]
        lock(&self.uninstalled_shops).insert(domain.to_string());
        delivered();
        #[cfg(feature = "webhooks")]
        let deleted = self.webhooks.registry().clear(domain);
        #[cfg(not(feature = "webhooks"))]
        let deleted = 0;
        if installed {
            self.notice_installation(domain, false, app_domain::Reinstalled::default());
        }
        (revoked, deleted)
    }

    /// Applies to the tokens what the mutations of a request changed of them
    /// (`domains::platform::access`): an uninstall, the installation's new scopes, a delegate
    /// token made or destroyed.
    fn apply_auth_effects(&self, shop: &str, effects: &[AuthEffect]) {
        for effect in effects {
            match effect {
                AuthEffect::Uninstall => {
                    // `appUninstall` delivered `app/uninstalled` with the request's events.
                    self.finish_uninstall(shop, true, || {});
                }
                AuthEffect::Scopes(scopes) => {
                    lock(&self.tokens).set_scopes(shop, &self.auth.client_id, scopes);
                }
                AuthEffect::Delegate {
                    token,
                    scopes,
                    expires_at,
                } => lock(&self.tokens).delegate(
                    token,
                    shop,
                    &self.auth.client_id,
                    scopes,
                    *expires_at,
                    self.clock.now(),
                ),
                AuthEffect::Destroy { token } => {
                    lock(&self.tokens).revoke(token);
                }
            }
        }
    }

    /// The association file the storefront serves at `path` (`/.well-known/assetlinks.json`,
    /// `/.well-known/apple-app-site-association`) from the mobile platform applications of the
    /// default shop: `None` when there is none to serve.
    pub fn association_file(&self, path: &str) -> Option<Value> {
        self.with_default_shop(|state| platform::mobile::association_file(state, path))
            .flatten()
    }

    /// The `src` of the script tags of the default shop that the storefront loads, in order
    /// (`domains::storefront::storefront_scripts`).
    pub fn storefront_scripts(&self) -> Vec<String> {
        self.with_default_shop(crate::domains::storefront::storefront_scripts)
            .unwrap_or_default()
    }

    /// `POST /__lsf/admin/install`: installs the app again (its token works again), with other
    /// scopes when the body gives some; `app/scopes_update` is delivered when they changed.
    fn install(&self, request: &HttpRequest) -> HttpResponse {
        let body: InstallBody = match body_of(request) {
            Ok(body) => body,
            Err(response) => return response,
        };
        let domain = body
            .shop
            .as_deref()
            .map_or_else(|| self.default_shop(), oauth::normalize_shop);
        if self.shop(&domain).is_none() {
            return HttpResponse::error(404, format!("there is no shop {domain}"));
        }
        let scopes = match body.scopes {
            None => self.scopes.clone(),
            Some(Value::String(list)) => scopes::parse_scopes(&list),
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
            Some(_) => {
                return HttpResponse::error(
                    422,
                    "`scopes` is a list of scopes, or a comma-separated string",
                );
            }
        };
        if let Some(bad) = scopes.iter().find(|scope| !scopes::is_scope_name(scope)) {
            return HttpResponse::error(422, format!("`{bad}` is not an access scope"));
        }
        let (token, before, reinstalled) = {
            let mut tokens = lock(&self.tokens);
            let before = tokens
                .installed_scopes(&domain, &self.auth.client_id)
                .map(<[String]>::to_vec);
            let token = tokens.install(&domain, &self.auth.client_id, &scopes, self.clock.now());
            let reinstalled = self.note_installs(&tokens);
            (token, before, reinstalled)
        };
        self.finish_reinstalls(&reinstalled);
        let changed = self.record_scopes(&domain, &scopes, before.as_deref());
        HttpResponse::json(
            200,
            &json!({"ok": true, "shop": domain, "token": token, "scopes": scopes, "scopesChanged": changed}),
        )
    }

    /// Writes the scopes the app is now installed with on a shop into its installation
    /// (`currentAppInstallation.accessScopes`), and delivers `app/scopes_update` when they are
    /// not those of `before` (`None`: the app was not installed). Whether they changed.
    fn record_scopes(&self, domain: &str, scopes: &[String], before: Option<&[String]>) -> bool {
        let changed = before.is_some_and(|before| scopes::expand(before) != scopes::expand(scopes));
        let handles: Vec<Value> = scopes
            .iter()
            .map(|scope| json!({"handle": scope}))
            .collect();
        let mut committed = Vec::new();
        if let Some(shop) = self.shop(domain) {
            let mut live = lock(&shop);
            // The tokens carry the scopes installed now.
            live.auth_generation += 1;
            let installation = live
                .state
                .keys("AppInstallation")
                .next()
                .map(str::to_string);
            if let Some(installation) = installation {
                let before_state = (live.state.revision(), live.state.clock());
                let savepoint = live.state.savepoint();
                let previous = live.state.get(&installation).cloned();
                if let Some(record) = live.state.get_mut(&installation) {
                    record.insert("accessScopes".into(), Value::Array(handles));
                }
                if changed {
                    live.state.emit("app/scopes_update", &installation);
                    let mut raw_events = live.state.take_events();
                    // The payload reads the scopes before the change from the event's snapshot.
                    if let Some(event) = raw_events.last_mut() {
                        event.snapshot = previous;
                    }
                    committed = self
                        .commit_shop_events(&mut live, savepoint, before_state, raw_events, None)
                        .expect("root commit cannot exceed cascade limits");
                } else {
                    live.state.release(savepoint);
                }
            }
        }
        self.drain_events(&committed);
        changed
    }
}

/// Builds a structured [`EventDelta`] for a committed raw [`Event`] from the pre-savepoint map
/// and post-mutation shop state.
fn build_event_delta(
    event: &Event,
    before_map: &HashMap<String, Option<Record>>,
    state: &ShopState,
) -> EventDelta {
    if let Some(payload) = &event.payload {
        return EventDelta::with_payload(payload.clone());
    }
    let gone = event.topic.ends_with("/delete") || event.topic == "inventory_levels/disconnect";
    let after = (!gone).then(|| state.get(&event.gid).cloned()).flatten();
    let before = match before_map.get(&event.gid) {
        Some(recorded) => recorded.clone(),
        None if gone => event.snapshot.clone(),
        None if after.is_some() => event.snapshot.clone().or_else(|| after.clone()),
        None => None,
    };
    let after = if !gone && after.is_none() {
        event.snapshot.clone()
    } else {
        after
    };
    EventDelta::from_records(before, after, None)
}

/// Attaches an [`AdminApi`]'s clock and ID generator to a shop state.
fn attach_shop_runtime(
    state: &mut ShopState,
    clock: &AdminClock,
    ids: &Arc<IdGen>,
    override_store_clock: bool,
) {
    state.set_admin_clock(clock.clone());
    state.set_id_gen(Arc::clone(ids));
    if override_store_clock {
        state.set_clock(Clock::System);
    }
}

/// Where a request reached lsf, `http://<Host>`: the origin of the URLs lsf answers that point
/// back at itself (a charge's confirmation page, an upload target, a bulk operation's file).
/// `X-Forwarded-Proto` says the scheme behind a proxy; `X-Forwarded-Host` does not move the
/// host, since clients send the shop's domain in it (`docs/admin.md`).
pub(super) fn origin_of(request: &HttpRequest) -> String {
    let host = request
        .header("host")
        .map(str::trim)
        .filter(|host| !host.is_empty());
    match host {
        Some(host) => {
            let scheme = request
                .header("x-forwarded-proto")
                .filter(|scheme| matches!(*scheme, "http" | "https"))
                .unwrap_or("http");
            format!("{scheme}://{host}")
        }
        None => crate::resolve::DEFAULT_ORIGIN.to_string(),
    }
}

/// Whether the shop is on Shopify Plus: its `plan.shopifyPlus`.
fn is_plus(shop: &ShopState) -> bool {
    shop.shop()
        .and_then(|record| record.get("plan"))
        .and_then(|plan| plan.get("shopifyPlus"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// The shops, as OAuth sees them.
struct ShopNames<'a>(&'a AdminApi);

impl oauth::Shops for ShopNames<'_> {
    fn exists(&self, shop: &str) -> bool {
        self.0.shop(shop).is_some()
    }

    fn default_shop(&self) -> String {
        self.0.default_shop()
    }

    fn locale(&self, shop: &str) -> String {
        self.0
            .shop(shop)
            .and_then(|shop| {
                let live = lock(&shop);
                live.state
                    .all("ShopLocale")
                    .find(|locale| locale.get("primary").and_then(Value::as_bool) == Some(true))
                    .and_then(|locale| locale.get("locale").and_then(Value::as_str))
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "en".to_string())
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ShopBody {
    shop: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallBody {
    shop: Option<String>,
    scopes: Option<Value>,
}

/// The JSON body of a control request; an empty body is the default.
fn body_of<T: Default + for<'de> Deserialize<'de>>(
    request: &HttpRequest,
) -> Result<T, HttpResponse> {
    if request.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(T::default());
    }
    serde_json::from_slice(&request.body).map_err(|error| {
        HttpResponse::error(
            422,
            format!("the body is not what this endpoint takes: {error}"),
        )
    })
}

/// The GraphQL request of an HTTP request: a JSON body `{"query", "variables",
/// "operationName"}`, a body of `application/graphql` that is the query, or `?query=` (with
/// `?variables=` and `?operationName=`) of a `GET`.
pub(super) fn graphql_request(request: &HttpRequest) -> Result<Request, String> {
    let content_type = request
        .header("content-type")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let (query, variables, operation_name) = if request.method.eq_ignore_ascii_case("GET")
        || (request.body.is_empty() && request.query_param("query").is_some())
    {
        let variables = match request.query_param("variables") {
            Some(text) if !text.trim().is_empty() => serde_json::from_str(text)
                .map_err(|error| format!("?variables= is not JSON: {error}"))?,
            _ => Value::Null,
        };
        (
            request.query_param("query").map(str::to_string),
            variables,
            request.query_param("operationName").map(str::to_string),
        )
    } else if content_type.starts_with("application/graphql") {
        (
            Some(String::from_utf8_lossy(&request.body).into_owned()),
            Value::Null,
            None,
        )
    } else {
        let body: Value = serde_json::from_slice(&request.body)
            .map_err(|error| format!("the body is not JSON: {error}"))?;
        let field = |name: &str| body.get(name).and_then(Value::as_str).map(str::to_string);
        (
            field("query"),
            body.get("variables").cloned().unwrap_or(Value::Null),
            field("operationName"),
        )
    };
    let query = query
        .filter(|query| !query.trim().is_empty())
        .ok_or_else(|| "no query: send {\"query\": \"...\"}".to_string())?;
    let variables = match variables {
        Value::Object(map) => map,
        Value::String(text) if !text.trim().is_empty() => match serde_json::from_str(&text) {
            Ok(Value::Object(map)) => map,
            _ => return Err("`variables` is not a JSON object".to_string()),
        },
        Value::Null | Value::String(_) => Map::new(),
        _ => return Err("`variables` is not a JSON object".to_string()),
    };
    Ok(Request {
        query,
        variables,
        operation_name: operation_name.filter(|name| !name.is_empty()),
    })
}
