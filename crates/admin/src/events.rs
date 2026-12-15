//! Post-commit event log, structured deltas, causal lineage, cascade limits, and subscriber
//! fan-out for [`crate::AdminApi`].
//!
//! Every committed mutation appends its [`AdminEvent`]s to a bounded ring buffer with strictly
//! monotonic sequence numbers starting at `1` (never reused across shop resets), tracks causal
//! chain counts in a bounded LRU map to guard against runaway reactive loops, and delivers events
//! to registered subscribers strictly after the shop lock is released.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::auth::oauth;
use crate::state::Record;
#[cfg(feature = "webhooks")]
use crate::webhooks::events::PreparedAppEvent;
#[cfg(feature = "webhooks")]
use crate::webhooks::{PreparedDelivery, Webhooks};

/// Maximum number of distinct causal chains tracked simultaneously in the cascade counter map.
/// Older inactive chains are evicted in LRU order so long-lived instances never leak memory.
const MAX_TRACKED_CHAINS: usize = 4_096;

/// Configuration for the post-commit event log and cascade guard limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventOptions {
    /// Maximum nested cause depth allowed for reactive operations (default: `8`).
    pub max_cascade_depth: u16,
    /// Maximum total reactive follow-up events emitted across a single causal chain
    /// (default: `256`).
    ///
    /// Root operations (`OpContext.cause == None`) are uncapped and do not consume a chain's
    /// cascade budget; this limit cooperatively governs reactive follow-up calls
    /// (`OpContext.cause == Some(...)`).
    pub max_cascade_events: usize,
    /// Ring-buffer capacity for `events_since` and `GET /__lsf/admin/events` (default: `10_000`).
    pub log_capacity: usize,
}

impl Default for EventOptions {
    fn default() -> EventOptions {
        EventOptions {
            max_cascade_depth: 8,
            max_cascade_events: 256,
            log_capacity: 10_000,
        }
    }
}

/// Causal lineage for an operation or event invoked in reaction to a prior [`AdminEvent`].
///
/// Carried on [`crate::OpContext::cause`] and [`AdminEvent::cause`] so downstream orchestrators
/// and cascade guards can track causal chains across reactive mutations.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventCause {
    /// Stable identifier of the originating root operation/event chain.
    pub chain_id: String,
    /// `0` for root operations; `parent.depth + 1` for reactive follow-up calls.
    pub depth: u16,
    /// Sequence number of the event that triggered this operation, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_seq: Option<u64>,
}

impl EventCause {
    /// Starts a root causal chain at depth `0`.
    pub fn root(chain_id: impl Into<String>) -> EventCause {
        EventCause {
            chain_id: chain_id.into(),
            depth: 0,
            parent_seq: None,
        }
    }

    /// Derives a child causal link from `self` for a reactive follow-up operation.
    pub fn child(&self, parent_seq: u64) -> EventCause {
        EventCause {
            chain_id: self.chain_id.clone(),
            depth: self.depth.saturating_add(1),
            parent_seq: Some(parent_seq),
        }
    }

    /// Derives a child causal link triggered by `event`.
    pub fn child_of(event: &AdminEvent) -> EventCause {
        event.cause.child(event.seq)
    }
}

/// Structured summary of what changed in an [`AdminEvent`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventDelta {
    /// Record snapshot before the change (`None` on create or non-record events).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Value>,
    /// Record state after the change (`None` on delete or non-record events).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Value>,
    /// Sorted top-level field names that differed between `before` and `after`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_fields: Vec<String>,
    /// Extra structured payload (for example `{ "handle": "...", "payload": { ... } }`
    /// for `flow/trigger_received`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
}

impl EventDelta {
    /// Builds a structured delta from optional pre- and post-mutation records and an optional
    /// extra payload.
    pub fn from_records(
        before: Option<Record>,
        after: Option<Record>,
        payload: Option<Value>,
    ) -> EventDelta {
        let changed_fields = diff_record_fields(before.as_ref(), after.as_ref());
        EventDelta {
            before: before.map(Value::Object),
            after: after.map(Value::Object),
            changed_fields,
            payload,
        }
    }

    /// Builds a payload-only delta for non-record events such as `flow/trigger_received`.
    pub fn with_payload(payload: Value) -> EventDelta {
        EventDelta {
            before: None,
            after: None,
            changed_fields: Vec::new(),
            payload: Some(payload),
        }
    }
}

/// Sorted top-level keys that differ between `before` and `after`.
fn diff_record_fields(before: Option<&Record>, after: Option<&Record>) -> Vec<String> {
    match (before, after) {
        (None, None) => Vec::new(),
        (None, Some(after)) => {
            let mut fields: Vec<String> = after.keys().cloned().collect();
            fields.sort();
            fields
        }
        (Some(before), None) => {
            let mut fields: Vec<String> = before.keys().cloned().collect();
            fields.sort();
            fields
        }
        (Some(before), Some(after)) => {
            let mut fields = BTreeSet::new();
            for (key, before_val) in before {
                if after.get(key) != Some(before_val) {
                    fields.insert(key.clone());
                }
            }
            for key in after.keys() {
                if !before.contains_key(key) {
                    fields.insert(key.clone());
                }
            }
            fields.into_iter().collect()
        }
    }
}

/// A committed post-commit event produced by [`crate::AdminApi`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdminEvent {
    /// Strictly monotonic sequence number per `AdminApi` instance (starts at `1`, never reused
    /// across resets).
    pub seq: u64,
    /// Unique event id (`X-Shopify-Event-Id`).
    pub id: String,
    /// Shop domain (`local-supply-co.myshopify.com`).
    pub shop: String,
    /// Topic name (`orders/create`, `products/update`, `flow/trigger_received`,
    /// `customers/redact`, ...).
    pub topic: String,
    /// Resource GID (or trigger handle identifier for `flow/trigger_received`).
    pub gid: String,
    /// Timestamp by the shop's clock.
    pub at: DateTime<Utc>,
    /// What changed: structured diff, before/after snapshots, or trigger payload.
    pub delta: EventDelta,
    /// Causal lineage for loop and cascade detection.
    pub cause: EventCause,
}

/// Filter criteria for polling committed events via [`crate::AdminApi::events_since`] or
/// `GET /__lsf/admin/events`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EventFilter {
    /// Restrict results to a single shop domain (normalized like Shopify shop names).
    pub shop: Option<String>,
    /// Restrict results to a single exact topic name (for example `"orders/create"`).
    pub topic: Option<String>,
    /// Maximum number of matching events to return in this page.
    pub limit: Option<usize>,
}

/// A page of committed events returned by [`crate::AdminApi::events_since`] and
/// `GET /__lsf/admin/events`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventPage {
    /// Matching committed events in strictly increasing `seq` order.
    pub events: Vec<AdminEvent>,
    /// Sequence cursor of the last returned event (or the latest scanned sequence when not
    /// truncated by `limit`). Pass this as `since_seq` to fetch subsequent events.
    pub last_seq: u64,
    /// `true` if one or more events strictly after `since_seq` were already evicted from the
    /// bounded ring buffer before this read.
    pub truncated: bool,
}

/// Handle identifying a subscriber registered via [`crate::AdminApi::subscribe`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SubscriptionId(u64);

/// Pre-built webhook and Shopify App Event deliveries captured under the shop lock for a single
/// committed [`AdminEvent`], dispatched post-commit in exact `seq` order without holding any shop
/// or event log lock.
#[derive(Default)]
pub(crate) struct PreparedDeliveries {
    #[cfg(feature = "webhooks")]
    pub webhooks: Vec<PreparedDelivery>,
    #[cfg(feature = "webhooks")]
    pub app_events: Vec<PreparedAppEvent>,
}

/// Event data prepared under the shop lock before sequence assignment and commit.
pub(crate) struct PendingEvent {
    pub id: String,
    pub shop: String,
    pub topic: String,
    pub gid: String,
    pub at: DateTime<Utc>,
    pub delta: EventDelta,
    pub deliveries: PreparedDeliveries,
}

/// A committed event paired with its prepared webhook/app-event deliveries queued for FIFO
/// post-commit dispatch in strictly increasing `seq` order.
struct DispatchItem {
    event: AdminEvent,
    deliveries: PreparedDeliveries,
}

/// Error returned when committing a batch would violate cascade limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CascadeError {
    DepthExceeded { depth: u16, limit: u16 },
    EventsExceeded { count: usize, limit: usize },
}

type SubscriberFn = Arc<dyn Fn(&AdminEvent) + Send + Sync>;

/// Bounded post-commit event log with monotonic sequence assignment, causal chain tracking, and
/// lock-free FIFO subscriber fan-out.
pub struct EventLog {
    options: EventOptions,
    inner: Mutex<LogInner>,
    subscribers: Mutex<Subscribers>,
}

struct LogInner {
    /// Next sequence number to assign (starts at 1, never reused across resets).
    next_seq: u64,
    /// Highest sequence number evicted (or dropped when `log_capacity == 0`).
    evicted_through: u64,
    /// Bounded ring buffer of retained committed events.
    buffer: VecDeque<AdminEvent>,
    /// Bounded LRU map of committed reactive event counts per `chain_id`.
    chains: ChainCounter,
    /// FIFO queue of committed events awaiting post-commit delivery, populated under this mutex
    /// atomically with `seq` assignment so delivery order is strictly increasing by `seq`.
    dispatch_queue: VecDeque<DispatchItem>,
    /// Whether a thread/frame is currently draining `dispatch_queue`.
    draining: bool,
}

struct Subscribers {
    next_id: u64,
    entries: Vec<(SubscriptionId, SubscriberFn)>,
}

/// Bounded LRU counter tracking how many events each `chain_id` has emitted.
struct ChainCounter {
    max_chains: usize,
    tick: u64,
    counts: HashMap<String, (usize, u64)>,
    order: VecDeque<(String, u64)>,
}

impl ChainCounter {
    fn new(max_chains: usize) -> ChainCounter {
        ChainCounter {
            max_chains: max_chains.max(1),
            tick: 0,
            counts: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn count(&self, chain_id: &str) -> usize {
        self.counts.get(chain_id).map_or(0, |&(count, _)| count)
    }

    fn add(&mut self, chain_id: &str, delta: usize) -> usize {
        if delta == 0 {
            return self.count(chain_id);
        }
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        let new_count = self
            .counts
            .get(chain_id)
            .map_or(delta, |&(count, _)| count.saturating_add(delta));
        self.counts.insert(chain_id.to_string(), (new_count, tick));
        self.order.push_back((chain_id.to_string(), tick));
        self.evict_if_needed();
        new_count
    }

    fn evict_if_needed(&mut self) {
        while self.counts.len() > self.max_chains {
            let Some((old_id, old_tick)) = self.order.pop_front() else {
                break;
            };
            if self
                .counts
                .get(&old_id)
                .is_some_and(|&(_, latest_tick)| latest_tick == old_tick)
            {
                self.counts.remove(&old_id);
            }
        }
        // Compact stale duplicate queue entries if a few hot chains updated repeatedly.
        if self.order.len() > self.max_chains.saturating_mul(4) {
            let counts = &self.counts;
            self.order.retain(|(id, tick)| {
                counts
                    .get(id)
                    .is_some_and(|&(_, latest_tick)| latest_tick == *tick)
            });
        }
    }

    fn clear(&mut self) {
        self.counts.clear();
        self.order.clear();
        self.tick = 0;
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl EventLog {
    /// Creates an empty [`EventLog`] configured with `options`.
    pub fn new(options: EventOptions) -> EventLog {
        EventLog {
            options,
            inner: Mutex::new(LogInner {
                next_seq: 1,
                evicted_through: 0,
                buffer: VecDeque::with_capacity(options.log_capacity.min(1_024)),
                chains: ChainCounter::new(MAX_TRACKED_CHAINS),
                dispatch_queue: VecDeque::new(),
                draining: false,
            }),
            subscribers: Mutex::new(Subscribers {
                next_id: 1,
                entries: Vec::new(),
            }),
        }
    }

    /// Configured event log and cascade guard options.
    pub fn options(&self) -> EventOptions {
        self.options
    }

    /// Registers a post-commit subscriber invoked in `seq` order for every committed event.
    pub fn subscribe(
        &self,
        handler: impl Fn(&AdminEvent) + Send + Sync + 'static,
    ) -> SubscriptionId {
        let mut subs = lock(&self.subscribers);
        let id = SubscriptionId(subs.next_id);
        subs.next_id += 1;
        subs.entries.push((id, Arc::new(handler)));
        id
    }

    /// Unregisters a previously registered subscriber. Returns `true` if it was present.
    pub fn unsubscribe(&self, id: SubscriptionId) -> bool {
        let mut subs = lock(&self.subscribers);
        let before = subs.entries.len();
        subs.entries.retain(|(entry_id, _)| *entry_id != id);
        subs.entries.len() < before
    }

    /// Clears buffered events and tracked reactive cascade chains while keeping `next_seq`
    /// strictly monotonic (never reusing sequence numbers across resets) and preserving
    /// registered subscribers.
    pub(crate) fn clear(&self) {
        let mut inner = lock(&self.inner);
        inner.buffer.clear();
        inner.evicted_through = inner.next_seq.saturating_sub(1);
        inner.chains.clear();
    }

    /// Checks whether entering a reactive operation with `cause` is permitted under the configured
    /// cascade depth and per-chain event limits.
    pub(crate) fn check_entry(&self, cause: &EventCause) -> Result<(), CascadeError> {
        if cause.depth > self.options.max_cascade_depth {
            return Err(CascadeError::DepthExceeded {
                depth: cause.depth,
                limit: self.options.max_cascade_depth,
            });
        }
        let count = lock(&self.inner).chains.count(&cause.chain_id);
        if count >= self.options.max_cascade_events {
            return Err(CascadeError::EventsExceeded {
                count,
                limit: self.options.max_cascade_events,
            });
        }
        Ok(())
    }

    /// Atomically checks per-chain event limits (when `track_cascade` is `true`), assigns strictly
    /// monotonic sequence numbers, appends `pending` to the bounded ring buffer, enqueues each
    /// committed item into the FIFO dispatch queue in exact `seq` order, and updates the reactive
    /// chain counter.
    ///
    /// Root operations pass `track_cascade = false` so bulk root mutations are uncapped, never
    /// consume the chain's reactive follow-up budget, and never evict active reactive chains from
    /// the bounded chain map.
    ///
    /// If `track_cascade` is `true` and committing `pending` would exceed `max_cascade_events`,
    /// nothing is mutated and [`CascadeError::EventsExceeded`] is returned so the caller can roll
    /// back shop state.
    pub(crate) fn try_commit(
        &self,
        pending: Vec<PendingEvent>,
        cause: EventCause,
        track_cascade: bool,
    ) -> Result<Vec<AdminEvent>, CascadeError> {
        if pending.is_empty() {
            return Ok(Vec::new());
        }
        let mut inner = lock(&self.inner);
        if track_cascade {
            let current = inner.chains.count(&cause.chain_id);
            let next_total = current.saturating_add(pending.len());
            if next_total > self.options.max_cascade_events {
                return Err(CascadeError::EventsExceeded {
                    count: next_total,
                    limit: self.options.max_cascade_events,
                });
            }
            inner.chains.add(&cause.chain_id, pending.len());
        }
        let capacity = self.options.log_capacity;
        let mut committed = Vec::with_capacity(pending.len());
        for item in pending {
            let seq = inner.next_seq;
            inner.next_seq += 1;
            let event = AdminEvent {
                seq,
                id: item.id,
                shop: item.shop,
                topic: item.topic,
                gid: item.gid,
                at: item.at,
                delta: item.delta,
                cause: cause.clone(),
            };
            if capacity == 0 {
                inner.evicted_through = inner.evicted_through.max(seq);
            } else {
                while inner.buffer.len() >= capacity {
                    if let Some(evicted) = inner.buffer.pop_front() {
                        inner.evicted_through = inner.evicted_through.max(evicted.seq);
                    }
                }
                inner.buffer.push_back(event.clone());
            }
            inner.dispatch_queue.push_back(DispatchItem {
                event: event.clone(),
                deliveries: item.deliveries,
            });
            committed.push(event);
        }
        Ok(committed)
    }

    /// Drains queued committed events and their prepared webhook deliveries in strictly increasing
    /// `seq` order without holding any shop or event log lock during callbacks.
    ///
    /// If another frame (re-entrant subscriber call) or another thread is already draining, this
    /// returns immediately; the active drainer will pop and deliver the newly enqueued items right
    /// after finishing earlier sequence numbers. Each subscriber callback is isolated with
    /// `catch_unwind` so a panicking subscriber cannot drop webhooks, skip later subscribers, or
    /// abort the drain loop.
    pub(crate) fn drain_dispatch_queue(&self, #[cfg(feature = "webhooks")] webhooks: &Webhooks) {
        let mut next_item = {
            let mut inner = lock(&self.inner);
            if inner.draining {
                return;
            }
            let Some(item) = inner.dispatch_queue.pop_front() else {
                return;
            };
            inner.draining = true;
            item
        };

        struct DrainGuard<'a> {
            inner: &'a Mutex<LogInner>,
            active: bool,
        }
        impl Drop for DrainGuard<'_> {
            fn drop(&mut self) {
                if self.active {
                    lock(self.inner).draining = false;
                }
            }
        }

        let mut guard = DrainGuard {
            inner: &self.inner,
            active: true,
        };

        loop {
            let DispatchItem { event, deliveries } = next_item;
            #[cfg(feature = "webhooks")]
            {
                if !deliveries.webhooks.is_empty() {
                    webhooks.dispatch_prepared(deliveries.webhooks);
                }
                for app_event in deliveries.app_events {
                    webhooks.send_prepared_event(app_event);
                }
            }
            #[cfg(not(feature = "webhooks"))]
            let _ = deliveries;
            let subs: Vec<SubscriberFn> = {
                let subs_guard = lock(&self.subscribers);
                subs_guard
                    .entries
                    .iter()
                    .map(|(_, cb)| Arc::clone(cb))
                    .collect()
            };
            for handler in &subs {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler(&event)));
            }
            let mut inner = lock(&self.inner);
            match inner.dispatch_queue.pop_front() {
                Some(item) => {
                    drop(inner);
                    next_item = item;
                }
                None => {
                    inner.draining = false;
                    guard.active = false;
                    break;
                }
            }
        }
    }

    /// Returns committed events with `seq > since_seq` matching `filter`.
    pub fn events_since(&self, since_seq: u64, filter: &EventFilter) -> EventPage {
        let shop_filter = filter.shop.as_deref().map(oauth::normalize_shop);
        let topic_filter = filter.topic.as_deref();
        let inner = lock(&self.inner);
        let latest_seq = inner.next_seq.saturating_sub(1);
        let truncated = inner.evicted_through > since_seq;
        if filter.limit == Some(0) {
            return EventPage {
                events: Vec::new(),
                last_seq: since_seq.min(latest_seq),
                truncated,
            };
        }
        let mut events = Vec::new();
        for event in &inner.buffer {
            if event.seq <= since_seq {
                continue;
            }
            if let Some(shop) = &shop_filter
                && !event.shop.eq_ignore_ascii_case(shop)
            {
                continue;
            }
            if let Some(topic) = topic_filter
                && event.topic != topic
            {
                continue;
            }
            events.push(event.clone());
            if filter.limit == Some(events.len()) {
                let last_seq = event.seq;
                return EventPage {
                    events,
                    last_seq,
                    truncated,
                };
            }
        }
        EventPage {
            events,
            last_seq: latest_seq,
            truncated,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_pending(shop: &str, topic: &str, gid: &str) -> PendingEvent {
        PendingEvent {
            id: format!("evt-{gid}"),
            shop: shop.to_string(),
            topic: topic.to_string(),
            gid: gid.to_string(),
            at: Utc::now(),
            delta: EventDelta::default(),
            deliveries: PreparedDeliveries::default(),
        }
    }

    #[test]
    fn diff_record_fields_sorts_create_update_and_delete_keys() {
        let mut before = Record::new();
        before.insert("title".into(), json!("Old"));
        before.insert("status".into(), json!("ACTIVE"));
        before.insert("removed".into(), json!(true));

        let mut after = Record::new();
        after.insert("title".into(), json!("New"));
        after.insert("status".into(), json!("ACTIVE"));
        after.insert("added".into(), json!(1));

        let create = EventDelta::from_records(None, Some(after.clone()), None);
        assert_eq!(create.before, None);
        assert!(create.after.is_some());
        assert_eq!(create.changed_fields, vec!["added", "status", "title"]);

        let update = EventDelta::from_records(Some(before.clone()), Some(after), None);
        assert_eq!(update.changed_fields, vec!["added", "removed", "title"]);

        let delete = EventDelta::from_records(Some(before), None, None);
        assert!(delete.before.is_some());
        assert_eq!(delete.after, None);
        assert_eq!(delete.changed_fields, vec!["removed", "status", "title"]);
    }

    #[test]
    fn ring_buffer_eviction_tracks_truncation_and_cursor_pagination() {
        let log = EventLog::new(EventOptions {
            max_cascade_depth: 8,
            max_cascade_events: 256,
            log_capacity: 4,
        });
        for i in 1..=7 {
            let topic = if i % 2 == 0 {
                "orders/create"
            } else {
                "products/update"
            };
            log.try_commit(
                vec![sample_pending(
                    "shop.myshopify.com",
                    topic,
                    &format!("gid://shopify/Product/{i}"),
                )],
                EventCause::root(format!("chain-{i}")),
                false,
            )
            .unwrap();
        }

        // Events 1, 2, 3 were evicted; buffer retains 4, 5, 6, 7.
        let old = log.events_since(0, &EventFilter::default());
        assert!(old.truncated);
        assert_eq!(old.last_seq, 7);
        assert_eq!(
            old.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![4, 5, 6, 7]
        );

        let still_old = log.events_since(2, &EventFilter::default());
        assert!(still_old.truncated);
        assert_eq!(
            still_old.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![4, 5, 6, 7]
        );

        // Cursor 3 is right before earliest retained seq 4: nothing missed.
        let exact = log.events_since(3, &EventFilter::default());
        assert!(!exact.truncated);
        assert_eq!(exact.last_seq, 7);
        assert_eq!(
            exact.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![4, 5, 6, 7]
        );

        // Limit pagination advances last_seq to the last returned item.
        let page1 = log.events_since(
            3,
            &EventFilter {
                limit: Some(2),
                ..EventFilter::default()
            },
        );
        assert!(!page1.truncated);
        assert_eq!(
            page1.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![4, 5]
        );
        assert_eq!(page1.last_seq, 5);

        let page2 = log.events_since(
            page1.last_seq,
            &EventFilter {
                limit: Some(2),
                ..EventFilter::default()
            },
        );
        assert!(!page2.truncated);
        assert_eq!(
            page2.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![6, 7]
        );
        assert_eq!(page2.last_seq, 7);
    }

    #[test]
    fn chain_counter_evicts_oldest_inactive_chains_without_leaking() {
        let mut counter = ChainCounter::new(3);
        counter.add("c1", 1);
        counter.add("c2", 2);
        counter.add("c3", 3);
        // Touch c1 so c2 becomes the least recently used chain.
        counter.add("c1", 1);
        counter.add("c4", 4);

        assert_eq!(counter.counts.len(), 3);
        assert_eq!(counter.count("c1"), 2);
        assert_eq!(counter.count("c2"), 0);
        assert_eq!(counter.count("c3"), 3);
        assert_eq!(counter.count("c4"), 4);
    }

    #[test]
    fn root_commits_do_not_consume_budget_or_evict_active_reactive_chains() {
        let log = EventLog::new(EventOptions {
            max_cascade_depth: 8,
            max_cascade_events: 2,
            log_capacity: 16,
        });

        // A reactive chain records 1 event.
        let reactive_cause = EventCause {
            chain_id: "active-reactive".to_string(),
            depth: 1,
            parent_seq: Some(1),
        };
        log.try_commit(
            vec![sample_pending(
                "shop.myshopify.com",
                "products/update",
                "gid://shopify/Product/1",
            )],
            reactive_cause.clone(),
            true,
        )
        .unwrap();

        // Thousands of unrelated root commits (exceeding MAX_TRACKED_CHAINS and max_cascade_events)
        // must succeed and never evict active reactive chains.
        let batch: Vec<PendingEvent> = (0..5)
            .map(|i| {
                sample_pending(
                    "shop.myshopify.com",
                    "products/update",
                    &format!("gid://shopify/Product/root-{i}"),
                )
            })
            .collect();
        log.try_commit(batch, EventCause::root("big-root"), false)
            .unwrap();
        for i in 0..=MAX_TRACKED_CHAINS {
            log.try_commit(
                vec![sample_pending(
                    "shop.myshopify.com",
                    "products/update",
                    &format!("gid://shopify/Product/noise-{i}"),
                )],
                EventCause::root(format!("root-noise-{i}")),
                false,
            )
            .unwrap();
        }

        // The active reactive chain is still tracked at count 1, so adding 2 more exceeds 2.
        let err = log
            .try_commit(
                vec![
                    sample_pending(
                        "shop.myshopify.com",
                        "products/update",
                        "gid://shopify/Product/r1",
                    ),
                    sample_pending(
                        "shop.myshopify.com",
                        "products/update",
                        "gid://shopify/Product/r2",
                    ),
                ],
                reactive_cause,
                true,
            )
            .expect_err("reactive chain must still be tracked and enforced");
        assert_eq!(err, CascadeError::EventsExceeded { count: 3, limit: 2 });
    }
}
