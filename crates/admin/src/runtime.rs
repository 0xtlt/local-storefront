//! Per-instance runtime assets and explicit clock for [`crate::api::AdminApi`].
//!
//! - [`AdminRuntime`] holds the domain [`Registry`] and per-version [`AccessTable`]s without
//!   requiring `&'static` lifetimes or process-global mutable locks. Callers can create a fresh
//!   per-instance runtime with [`AdminRuntime::new`] or opt into a shared read-only instance with
//!   [`AdminRuntime::shared`].
//! - [`AdminClock`] provides one explicit clock per [`crate::api::AdminApi`] instance for
//!   tokens, throttling, store sync, webhook timestamps, and shop state.

use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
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

/// Instance-owned UUID (version 4) generator for `X-Shopify-Webhook-Id`, `X-Shopify-Event-Id`,
/// and `X-Request-Id`.
///
/// With a seed ([`IdGen::seeded`]), produces a deterministic sequence of UUIDs independent of
/// wall clock, process id, or other instances. Without a seed ([`IdGen::random`]), draws
/// per-instance OS randomness from [`RandomState`] and advances a per-instance atomic counter
/// with zero process-global mutable state.
#[derive(Debug)]
pub struct IdGen {
    seed_high: u64,
    seed_low: u64,
    counter: AtomicU64,
}

impl Default for IdGen {
    fn default() -> IdGen {
        IdGen::random()
    }
}

impl IdGen {
    /// Creates an [`IdGen`] seeded from OS randomness (unique per instance, zero global state).
    pub fn random() -> IdGen {
        let random = RandomState::new();
        let mut first = random.build_hasher();
        first.write_u64(0x243f_6a88_85a3_08d3);
        let seed_high = first.finish();
        let mut second = random.build_hasher();
        second.write_u64(seed_high);
        second.write_u64(0x1319_8a2e_0370_7344);
        let seed_low = second.finish();
        IdGen {
            seed_high,
            seed_low,
            counter: AtomicU64::new(0),
        }
    }

    /// Creates a deterministic [`IdGen`] from `seed`. Two generators with the same seed produce
    /// the exact same UUID sequence without interfering with each other.
    pub fn seeded(seed: u64) -> IdGen {
        let seed_high = splitmix64(seed);
        let seed_low = splitmix64(seed_high ^ 0x9e37_79b9_7f4a_7c15);
        IdGen {
            seed_high,
            seed_low,
            counter: AtomicU64::new(0),
        }
    }

    /// Creates a deterministic [`IdGen`] when `seed` is `Some`, or a random per-instance one when
    /// `None`.
    pub fn from_seed(seed: Option<u64>) -> IdGen {
        seed.map_or_else(IdGen::random, IdGen::seeded)
    }

    /// Returns the next UUID (version 4) string from this generator.
    pub fn next_id(&self) -> String {
        let count = self.counter.fetch_add(1, Ordering::Relaxed);
        let high = splitmix64(self.seed_high ^ count.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let low = splitmix64(self.seed_low ^ high ^ count.rotate_left(32));
        format_uuid_v4(high, low)
    }
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn format_uuid_v4(high: u64, low: u64) -> String {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&high.to_be_bytes());
    bytes[8..].copy_from_slice(&low.to_be_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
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

    #[test]
    fn ids_look_like_uuids_and_do_not_repeat() {
        let ids = IdGen::random();
        let first = ids.next_id();
        let second = ids.next_id();
        assert_ne!(first, second);
        assert_eq!(first.len(), 36);
        assert_eq!(first.matches('-').count(), 4);
        assert_eq!(&first[14..15], "4");
        assert!(matches!(&first[19..20], "8" | "9" | "a" | "b"));
    }

    #[test]
    fn seeded_id_gen_is_deterministic_and_isolated() {
        let a = IdGen::seeded(42);
        let b = IdGen::seeded(42);
        let c = IdGen::seeded(99);
        let seq_a: Vec<String> = (0..5).map(|_| a.next_id()).collect();
        let seq_b: Vec<String> = (0..5).map(|_| b.next_id()).collect();
        let seq_c: Vec<String> = (0..5).map(|_| c.next_id()).collect();
        assert_eq!(seq_a, seq_b);
        assert_ne!(seq_a, seq_c);
        for id in &seq_a {
            assert_eq!(id.len(), 36);
            assert_eq!(&id[14..15], "4");
            assert!(matches!(&id[19..20], "8" | "9" | "a" | "b"));
        }
    }
}
