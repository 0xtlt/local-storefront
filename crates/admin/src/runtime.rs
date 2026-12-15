//! Per-instance runtime assets and explicit clock for [`crate::api::AdminApi`].
//!
//! - [`AdminRuntime`] holds the domain [`Registry`] and per-version [`AccessTable`]s without
//!   requiring `&'static` lifetimes or process-global mutable locks. Callers can create a fresh
//!   per-instance runtime with [`AdminRuntime::new`] or opt into a shared read-only instance with
//!   [`AdminRuntime::shared`].
//! - [`AdminClock`] provides one explicit clock per [`crate::api::AdminApi`] instance for
//!   tokens, throttling, store sync, webhook timestamps, and shop state.

use std::fmt;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use chrono::{DateTime, SubsecRound, Utc};

use crate::auth::scopes::AccessTable;
use crate::resolve::Registry;
use crate::throttle;
use crate::version::{self, ApiVersion};

/// Read-only runtime assets shared by an [`crate::api::AdminApi`] instance: the domain
/// resolver [`Registry`] and per-version [`AccessTable`]s.
///
/// Construct an isolated instance with [`AdminRuntime::new`], or reuse one shared immutable
/// instance across shops and parallel tests with [`AdminRuntime::shared`].
pub struct AdminRuntime {
    registry: Arc<Registry>,
    access: [OnceLock<AccessTable>; version::COUNT],
}

impl AdminRuntime {
    /// Builds a fresh runtime with its own standard domain registry and lazy per-instance access
    /// tables. Touches no process-global caches.
    pub fn new() -> AdminRuntime {
        AdminRuntime::with_registry(Arc::new(Registry::build_standard()))
    }

    /// Builds a fresh runtime around a custom [`Registry`].
    pub fn with_registry(registry: Arc<Registry>) -> AdminRuntime {
        AdminRuntime {
            registry,
            access: [const { OnceLock::new() }; version::COUNT],
        }
    }

    /// Returns a process-shared, read-only [`AdminRuntime`] for fast parallel tests and
    /// multi-shop servers. Contains no mutable state after each version's immutable table loads.
    pub fn shared() -> Arc<AdminRuntime> {
        static SHARED: OnceLock<Arc<AdminRuntime>> = OnceLock::new();
        Arc::clone(SHARED.get_or_init(|| Arc::new(AdminRuntime::new())))
    }

    /// The domain resolver registry.
    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// Clones the [`Arc`] handle to the domain resolver registry.
    pub fn registry_arc(&self) -> Arc<Registry> {
        Arc::clone(&self.registry)
    }

    /// The pre-parsed access scope table for `version`.
    pub fn access_table(&self, version: ApiVersion) -> &AccessTable {
        self.access[version.index()].get_or_init(|| AccessTable::parse(version))
    }
}

impl Default for AdminRuntime {
    fn default() -> AdminRuntime {
        AdminRuntime::new()
    }
}

impl fmt::Debug for AdminRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AdminRuntime")
            .field("mutations", &self.registry.mutations().len())
            .finish_non_exhaustive()
    }
}

/// Explicit per-instance clock shared by `AdminApi`, `Tokens`, `Throttle`, `StoreSync`, and
/// webhook signing/delivery timestamps.
///
/// Defaults to the live system clock ([`AdminClock::system`]). Construct a manual clock with
/// [`AdminClock::frozen`] for deterministic timestamps, token expiry, and throttle refill.
#[derive(Clone, Debug)]
pub struct AdminClock {
    inner: Arc<ClockState>,
}

#[derive(Debug)]
struct ClockState {
    origin: Instant,
    mode: RwLock<ClockMode>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClockMode {
    System,
    Manual {
        now: DateTime<Utc>,
        origin: DateTime<Utc>,
    },
}

/// Snapshot of an [`AdminClock`]'s initial configuration so [`crate::AdminApi::reset`] can
/// restore it cleanly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClockSnapshot {
    System,
    Frozen(DateTime<Utc>),
}

impl Default for AdminClock {
    fn default() -> AdminClock {
        AdminClock::system()
    }
}

impl AdminClock {
    /// A clock backed by the live system wall clock and monotonic `Instant`.
    pub fn system() -> AdminClock {
        AdminClock {
            inner: Arc::new(ClockState {
                origin: Instant::now(),
                mode: RwLock::new(ClockMode::System),
            }),
        }
    }

    /// A manual clock frozen at `at`, advancing only when [`AdminClock::set`] or
    /// [`AdminClock::advance`] is called.
    pub fn frozen(at: DateTime<Utc>) -> AdminClock {
        AdminClock {
            inner: Arc::new(ClockState {
                origin: Instant::now(),
                mode: RwLock::new(ClockMode::Manual {
                    now: at,
                    origin: at,
                }),
            }),
        }
    }

    fn mode(&self) -> ClockMode {
        *self
            .inner
            .mode
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The current UTC instant on this clock.
    pub fn now(&self) -> DateTime<Utc> {
        match self.mode() {
            ClockMode::System => Utc::now(),
            ClockMode::Manual { now, .. } => now,
        }
    }

    /// The current UTC instant truncated to whole seconds (matching Shopify `DateTime` scalars).
    pub fn now_secs(&self) -> DateTime<Utc> {
        self.now().trunc_subsecs(0)
    }

    /// Whether this clock is frozen/manual rather than following the live system clock.
    pub fn is_frozen(&self) -> bool {
        matches!(self.mode(), ClockMode::Manual { .. })
    }

    /// Freezes or moves this clock to `at`.
    pub fn set(&self, at: DateTime<Utc>) {
        let mut mode = self
            .inner
            .mode
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let origin = match *mode {
            ClockMode::Manual { origin, .. } if at >= origin => origin,
            _ => at,
        };
        *mode = ClockMode::Manual { now: at, origin };
    }

    /// Moves this clock to `at` only if it is already frozen/manual, returning `true` when
    /// updated and `false` if the clock is following live system time.
    pub(crate) fn set_if_frozen(&self, at: DateTime<Utc>) -> bool {
        let mut mode = self
            .inner
            .mode
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let ClockMode::Manual { origin, .. } = *mode else {
            return false;
        };
        let origin = if at >= origin { origin } else { at };
        *mode = ClockMode::Manual { now: at, origin };
        true
    }

    /// Advances this clock by `by`, freezing it first if it was following the live system clock.
    pub fn advance(&self, by: chrono::Duration) -> DateTime<Utc> {
        let mut mode = self
            .inner
            .mode
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (current, origin) = match *mode {
            ClockMode::System => {
                let now = Utc::now();
                (now, now)
            }
            ClockMode::Manual { now, origin } => (now, origin),
        };
        let next = current + by;
        let origin = if next >= origin { origin } else { next };
        *mode = ClockMode::Manual { now: next, origin };
        next
    }

    /// Returns this clock to live system time.
    pub fn reset_to_system(&self) {
        *self
            .inner
            .mode
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = ClockMode::System;
    }

    /// Captures the current clock mode so it can be restored later (for example on reset).
    pub(crate) fn snapshot(&self) -> ClockSnapshot {
        match self.mode() {
            ClockMode::System => ClockSnapshot::System,
            ClockMode::Manual { now, .. } => ClockSnapshot::Frozen(now),
        }
    }

    /// Restores this clock to a previously captured [`ClockSnapshot`], resetting the manual
    /// throttle origin alongside the wall time.
    pub(crate) fn restore(&self, snapshot: ClockSnapshot) {
        let mut mode = self
            .inner
            .mode
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *mode = match snapshot {
            ClockSnapshot::System => ClockMode::System,
            ClockSnapshot::Frozen(at) => ClockMode::Manual {
                now: at,
                origin: at,
            },
        };
    }
}

impl throttle::Clock for AdminClock {
    fn now(&self) -> Duration {
        match self.mode() {
            ClockMode::System => self.inner.origin.elapsed(),
            ClockMode::Manual { now, origin } => (now - origin).to_std().unwrap_or(Duration::ZERO),
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;
    use crate::throttle::Clock as ThrottleClock;

    #[test]
    fn manual_clock_drives_both_wall_time_and_throttle_elapsed() {
        let start = Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap();
        let clock = AdminClock::frozen(start);
        assert!(clock.is_frozen());
        assert_eq!(clock.now(), start);
        assert_eq!(ThrottleClock::now(&clock), Duration::ZERO);

        clock.advance(chrono::Duration::seconds(15));
        assert_eq!(clock.now(), start + chrono::Duration::seconds(15));
        assert_eq!(ThrottleClock::now(&clock), Duration::from_secs(15));

        clock.set(start + chrono::Duration::seconds(45));
        assert_eq!(ThrottleClock::now(&clock), Duration::from_secs(45));

        assert!(clock.set_if_frozen(start + chrono::Duration::seconds(60)));
        assert_eq!(clock.now(), start + chrono::Duration::seconds(60));
        assert_eq!(ThrottleClock::now(&clock), Duration::from_secs(60));

        clock.reset_to_system();
        assert!(!clock.is_frozen());
        assert!(!clock.set_if_frozen(start));
        assert!(!clock.is_frozen());
    }

    #[test]
    fn fresh_runtime_is_independent_from_shared_runtime() {
        let fresh = Arc::new(AdminRuntime::new());
        let shared = AdminRuntime::shared();
        assert!(!Arc::ptr_eq(&fresh, &shared));
        assert!(!Arc::ptr_eq(&fresh.registry_arc(), &shared.registry_arc()));
        assert_eq!(
            fresh.registry().mutations(),
            shared.registry().mutations(),
            "fresh and shared runtimes register the same standard mutations"
        );
    }
}
