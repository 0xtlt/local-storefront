//! The state of a shop: its records, seeded from the store data, and the events of what changed.
//!
//! A record is a JSON object in the shape of its GraphQL type, keyed by its GID. [`ShopState`]
//! holds the records of one shop, its clock and its pending events; [`Shops`] holds every shop of
//! the server, by domain, each seeded from the same store data. What a record of each type holds
//! and how its id is made: the "Records" section of `crates/admin/docs/admin/design.md`.

pub mod seed;
pub mod value;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use chrono::{DateTime, NaiveDate, SubsecRound, Utc};
use chrono_tz::Tz;
use indexmap::{IndexMap, IndexSet};
use lsf_core::Store;
use serde_json::{Map, Value};

use crate::app_config::AdminApp;
use crate::runtime::{AdminClock, IdGen};

/// Internal record keys attached by domain mutations for event snapshots and webhook payloads.
pub(crate) mod event_keys {
    /// The key of the event context in a logistics event's snapshot: what a change was about
    /// (the items it added, the quantities it changed).
    pub const LOGISTICS_EVENT: &str = "lsfLogistics";
    /// The fields of an order edit lsf keeps on the committed `CalculatedOrder` for
    /// `orders/edited`: when it was committed, whether the customer was to be notified, the staff
    /// note, and the line items added and removed (`[{id, delta}]`).
    pub const EDIT_COMMITTED_AT: &str = "lsfCommittedAt";
    pub const EDIT_NOTIFY_CUSTOMER: &str = "lsfNotifyCustomer";
    pub const EDIT_STAFF_NOTE: &str = "lsfStaffNote";
    pub const EDIT_ADDITIONS: &str = "lsfAdditions";
    pub const EDIT_REMOVALS: &str = "lsfRemovals";
    /// The context of a fulfillment order topic lsf keeps on the fulfillment order it is about:
    /// the other fulfillment orders and line items of the change (`lsfEvent`).
    pub const FULFILLMENT_ORDER_EVENT: &str = "lsfEvent";
}

/// A record: a JSON object in the shape of its GraphQL type, with its GID in `id` and its type in
/// `__typename`.
pub type Record = Map<String, Value>;

/// A value at a JSON pointer of a record, as `Value::pointer` reads one: `/state/__typename`.
pub trait Pointer {
    /// The value at `path`, `None` when there is none.
    fn pointer(&self, path: &str) -> Option<&Value>;

    /// [`Pointer::pointer`], when it is a string.
    fn pointer_str(&self, path: &str) -> Option<&str> {
        self.pointer(path).and_then(Value::as_str)
    }
}

impl Pointer for Record {
    fn pointer(&self, path: &str) -> Option<&Value> {
        let path = path.strip_prefix('/')?;
        match path.split_once('/') {
            Some((first, rest)) => self.get(first)?.pointer(&format!("/{rest}")),
            None => self.get(path),
        }
    }
}

/// The GID of an entity: `gid://shopify/Product/1`.
pub fn gid(type_name: &str, id: u64) -> String {
    format!("gid://shopify/{type_name}/{id}")
}

/// The type and the numeric id of a GID, when it is one of the form `gid://shopify/<Type>/<id>`
/// (a query string after the id, as some GIDs have, is ignored).
pub fn parse_gid(gid: &str) -> Option<(&str, u64)> {
    let rest = gid.strip_prefix("gid://shopify/")?;
    let (type_name, id) = rest.split_once('/')?;
    let id = id.split_once('?').map_or(id, |(id, _)| id);
    Some((type_name, id.parse().ok()?))
}

/// The number of a GID (`gid://shopify/Order/7` is 7), 0 when it is not one.
pub fn gid_number(gid: &str) -> u64 {
    parse_gid(gid).map_or(0, |(_, number)| number)
}

/// The type a GID names, whatever its id looks like: `Product` for `gid://shopify/Product/1`.
pub fn gid_type(gid: &str) -> Option<&str> {
    let rest = gid.strip_prefix("gid://shopify/")?;
    let (type_name, _) = rest.split_once('/')?;
    (!type_name.is_empty()).then_some(type_name)
}

/// A free handle made from `base`: itself, else with `-1`, `-2`, … appended, the first one
/// `taken` says is not ([`ShopState::handle_taken`]).
pub fn free_handle(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    (1..)
        .map(|n| format!("{base}-{n}"))
        .find(|handle| !taken(handle))
        .unwrap_or_else(|| base.to_string())
}

/// Something that changed in a shop, which webhooks report.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// The webhook topic, as Shopify writes it in `X-Shopify-Topic`: `products/update`.
    pub topic: String,
    /// The shop it happened in: `my-shop.myshopify.com`.
    pub shop: String,
    /// The record it is about.
    pub gid: String,
    /// When it happened, by the clock of the shop.
    pub at: DateTime<Utc>,
    /// A unique id, `X-Shopify-Event-Id`: random, so that a backend that remembers the events it
    /// processed (across server runs, or a reseed) never takes a new one for a duplicate.
    pub id: String,
    /// The record as it was when the event happened: what a `…/delete` topic reports, since the
    /// record is gone by the time the webhook is built. For another topic, the record before the
    /// change, when the payload says what changed ([`ShopState::emit_with`]).
    pub snapshot: Option<Record>,
    /// Extra structured payload carried on non-record events such as `flow/trigger_received` and
    /// `customers/redact` ([`ShopState::emit_payload`]).
    pub payload: Option<Value>,
}

/// The clock of a shop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clock {
    /// The `now` of the store data: every change happens at that instant, so a test reads the
    /// same dates every run.
    Frozen(DateTime<Utc>),
    /// The time of the machine, to the second (Shopify's `DateTime`s have no fraction).
    System,
}

impl Clock {
    /// The clock the store data asks for.
    pub fn of(store: &Store) -> Clock {
        store.now.map_or(Clock::System, Clock::Frozen)
    }

    pub fn now(self) -> DateTime<Utc> {
        match self {
            Clock::Frozen(now) => now.trunc_subsecs(0),
            Clock::System => Utc::now().trunc_subsecs(0),
        }
    }
}

/// A record and its type, as the state keeps it.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    type_name: String,
    record: Record,
}

/// The fields the state indexes, by type: what finds a record by its handle, and the highest
/// order number, without reading every record of the type ([`ShopState::with_text`],
/// [`ShopState::max_number`]). Another field is read record by record.
const INDEXED: &[(&str, &str)] = &[
    ("Product", "handle"),
    ("Collection", "handle"),
    ("Metaobject", "handle"),
    ("Page", "handle"),
    ("Blog", "handle"),
    ("Article", "handle"),
    ("Market", "handle"),
    ("Channel", "handle"),
    ("Order", "number"),
];

/// The records of the fields of [`INDEXED`] by their value, one [`FieldIndex`] per field, in
/// step with every write: added, replaced, removed, undone. The record [`ShopState::get_mut`]
/// handed out last is out of it until the next write puts it back as it is then (see the
/// `lent` field).
#[derive(Clone, Debug, PartialEq)]
struct Index {
    fields: Vec<FieldIndex>,
}

/// The keys of the records whose field is a string, or a non-negative integer, by that value,
/// in no order.
#[derive(Clone, Debug, Default, PartialEq)]
struct FieldIndex {
    texts: HashMap<String, Vec<String>>,
    numbers: BTreeMap<u64, Vec<String>>,
}

/// What a lookup of the index looks for.
#[derive(Clone, Copy)]
enum Probe<'v> {
    Text(&'v str),
    Number(u64),
}

impl Probe<'_> {
    fn matches(self, value: Option<&Value>) -> bool {
        match self {
            Probe::Text(text) => value.and_then(Value::as_str) == Some(text),
            Probe::Number(number) => value.and_then(Value::as_u64) == Some(number),
        }
    }
}

impl Index {
    fn new() -> Index {
        Index {
            fields: vec![FieldIndex::default(); INDEXED.len()],
        }
    }

    /// The index of `field` of the records of `type_name`, when it is one of [`INDEXED`].
    fn field(&self, type_name: &str, field: &str) -> Option<&FieldIndex> {
        INDEXED
            .iter()
            .position(|indexed| *indexed == (type_name, field))
            .map(|position| &self.fields[position])
    }

    fn add(&mut self, key: &str, entry: &Entry) {
        self.change(key, entry, true);
    }

    fn remove(&mut self, key: &str, entry: &Entry) {
        self.change(key, entry, false);
    }

    fn change(&mut self, key: &str, entry: &Entry, add: bool) {
        for (position, (type_name, field)) in INDEXED.iter().enumerate() {
            if entry.type_name == *type_name {
                let index = &mut self.fields[position];
                match entry.record.get(*field) {
                    Some(Value::String(text)) if add => {
                        index
                            .texts
                            .entry(text.clone())
                            .or_default()
                            .push(key.to_string());
                    }
                    Some(Value::String(text)) => {
                        if let Some(keys) = index.texts.get_mut(text.as_str())
                            && without(keys, key)
                        {
                            index.texts.remove(text.as_str());
                        }
                    }
                    Some(Value::Number(number)) => {
                        let Some(number) = number.as_u64() else {
                            continue;
                        };
                        if add {
                            index
                                .numbers
                                .entry(number)
                                .or_default()
                                .push(key.to_string());
                        } else if let Some(keys) = index.numbers.get_mut(&number)
                            && without(keys, key)
                        {
                            index.numbers.remove(&number);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

/// Takes `key` out of `keys`: whether none is left.
fn without(keys: &mut Vec<String>, key: &str) -> bool {
    if let Some(position) = keys.iter().position(|other| other == key) {
        keys.swap_remove(position);
    }
    keys.is_empty()
}

/// Whether a type has a field in [`INDEXED`].
fn is_indexed(type_name: &str) -> bool {
    INDEXED.iter().any(|(indexed, _)| *indexed == type_name)
}

/// What changed in a record since the seed: see [`ShopState::changes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    /// Created since the seed.
    Inserted,
    /// Seeded, and no longer the same.
    Changed,
    /// Seeded, and gone.
    Removed,
}

/// A record that changed since the seed: its key, how it changed, and what it was in the seed
/// (`None` for a record created since).
#[derive(Clone, Copy, Debug)]
pub struct Change<'s> {
    pub key: &'s str,
    pub kind: ChangeKind,
    pub original: Option<&'s Record>,
}

/// The records of one shop, its clock and the events of what changed.
///
/// Records are kept in creation order: the order of the store data for the seeded ones, then the
/// order the Admin API created the others in. That is the order [`ShopState::all`] lists, and the
/// order a connection shows before a `sortKey` applies; the root connections of Shopify sort by
/// `ID` by default (`locations` and `markets` by `NAME`, `orders` by `PROCESSED_AT`), which the
/// resolver applies on top. There is no locking here: the `api` layer keeps a shop behind a
/// mutex.
#[derive(Clone, Debug)]
pub struct ShopState {
    domain: String,
    records: IndexMap<String, Entry>,
    /// The keys of the records of each type, in creation order.
    by_type: HashMap<String, IndexSet<String>>,
    /// The next numeric id of each group of types (see [`counter_group`]).
    counters: HashMap<String, u64>,
    /// What the ids of the records this shop creates are moved by, so that they are unique
    /// across the shops of the server, as Shopify's are: 0 for the default shop, a multiple of
    /// [`ID_STRIDE`] from 10¹³ for a shop made with `POST /__lsf/admin/shops`
    /// ([`ShopState::set_id_slot`]).
    id_offset: u64,
    clock: Clock,
    /// Optional instance-wide clock shared with [`crate::api::AdminApi`].
    admin_clock: Option<AdminClock>,
    /// Per-instance UUID generator for emitted events and generated identifiers.
    ids: Arc<IdGen>,
    events: Vec<Event>,
    /// How many events the shop emitted, ever (a reset does not restart it). Event ids are random
    /// (`Event::id`), not made from it.
    emitted: u64,
    /// The records as they were before their first change since the seed, by key (`None` for a
    /// record that did not exist), once [`ShopState::track_changes`] turned tracking on: what
    /// the store sync projects, and what it compares with to drop the changes that were undone.
    originals: Option<IndexMap<String, Option<Record>>>,
    /// The files the shop keeps beside its records, by key: the bytes of a staged upload, the
    /// result of a bulk operation. Not records: no GraphQL type, no event, no sync.
    blobs: HashMap<String, Blob>,
    /// How many times a record was written (added, removed, or handed out to change), ever:
    /// what tells whether a request changed the shop, without comparing records. A reset does
    /// not restart it.
    revision: u64,
    /// What a mutation keeps for the requests that follow and that is not a record, by key: the
    /// idempotency keys of the `@idempotent` mutations and what they answered. A failed mutation
    /// puts them back with the shop; a reset forgets them.
    memos: HashMap<String, Value>,
    /// What the store data says of the shop that no record holds, by name: the checkout's tax
    /// rate (`taxRateBps`), which draft orders compute their taxes with. Set by the seed, kept
    /// by a reset.
    settings: Map<String, Value>,
    /// What undoes the writes made since the open savepoints, while there are some
    /// ([`ShopState::savepoint`]).
    journal: Option<Journal>,
    /// The records by the fields of [`INDEXED`].
    index: Index,
    /// The key of the record of an indexed type [`ShopState::get_mut`] handed out last: it may
    /// have changed since, so it is out of the index, and a lookup reads it as it is. The next
    /// write puts it back ([`ShopState::settle`]).
    lent: Option<String>,
}

/// The undo log of a shop: each write made since the oldest open savepoint, with what it
/// overwrote, so that a failed mutation puts back what it touched and nothing else. Copying the
/// shop instead costs what the whole shop costs (400 ms for 198,000 records); this costs what
/// the mutation wrote.
#[derive(Clone, Debug, Default)]
struct Journal {
    /// What undoes each write, in the order of the writes.
    steps: Vec<Undo>,
    /// The step that keeps the value of a record before an in-place write, by key: a record
    /// written again within the same savepoint needs no second copy.
    saved: HashMap<String, usize>,
    /// Where each open savepoint starts in `steps`, the innermost last (a bulk operation runs
    /// a mutation per line within its own).
    starts: Vec<usize>,
}

/// What undoes one write ([`Journal`]).
#[derive(Clone, Debug)]
enum Undo {
    /// A record was changed in place, or replaced by one of the same type: its entry before.
    Changed {
        key: String,
        before: Entry,
    },
    /// A record was added, at the end: remove it.
    Added {
        key: String,
    },
    /// A record was replaced by one of another type: its entry before, and its position among
    /// the keys of that type.
    Retyped {
        key: String,
        before: Entry,
        position: usize,
    },
    /// A record was removed: it, and its positions among the records and among those of its
    /// type.
    Removed {
        key: String,
        entry: Entry,
        index: usize,
        position: Option<usize>,
    },
    /// A counter moved: its value before.
    Counter {
        group: String,
        before: Option<u64>,
    },
    /// A side entry was set: its value before.
    Blob {
        key: String,
        before: Option<Blob>,
    },
    Memo {
        key: String,
        before: Option<Value>,
    },
    Setting {
        key: String,
        before: Option<Value>,
    },
}

/// Where a mutation started writing ([`ShopState::savepoint`]): what [`ShopState::rollback`]
/// goes back to, besides the records the journal keeps.
#[derive(Clone, Copy, Debug)]
#[must_use = "a savepoint is closed by `rollback` or `release`"]
pub struct Savepoint {
    steps: usize,
    /// How many savepoints were open before this one: what a rollback after a panic closes
    /// the inner ones it left open down to.
    depth: usize,
    events: usize,
    emitted: u64,
    revision: u64,
    originals: Option<usize>,
    clock: Clock,
}

/// A file a shop keeps beside its records ([`ShopState::put_blob`]): what a client uploaded to a
/// staged upload target, or what a bulk operation wrote. Cloning it is cheap, so that copying a
/// shop (another shop made from the seed, the undo log of a mutation) does not copy the bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blob {
    pub bytes: std::sync::Arc<[u8]>,
    /// The MIME type it was uploaded or written with: `text/jsonl`, `image/png`.
    pub content_type: String,
}

impl Blob {
    pub fn new(bytes: impl Into<Vec<u8>>, content_type: impl Into<String>) -> Blob {
        Blob {
            bytes: std::sync::Arc::from(bytes.into()),
            content_type: content_type.into(),
        }
    }
}

impl ShopState {
    /// An empty shop.
    pub fn new(domain: impl Into<String>, clock: Clock) -> ShopState {
        ShopState {
            domain: domain.into(),
            records: IndexMap::new(),
            by_type: HashMap::new(),
            counters: HashMap::new(),
            id_offset: 0,
            clock,
            admin_clock: None,
            ids: Arc::new(IdGen::random()),
            events: Vec::new(),
            emitted: 0,
            originals: None,
            blobs: HashMap::new(),
            revision: 0,
            memos: HashMap::new(),
            settings: Map::new(),
            journal: None,
            index: Index::new(),
            lent: None,
        }
    }

    /// Keeps a file beside the records, under `key` (replacing the one there). A reset forgets
    /// it, as it forgets what the Admin API changed.
    pub fn put_blob(&mut self, key: impl Into<String>, blob: Blob) {
        let key = key.into();
        let before = self.blobs.insert(key.clone(), blob);
        self.log(|| Undo::Blob { key, before });
    }

    /// The file kept under `key`.
    pub fn blob(&self, key: &str) -> Option<&Blob> {
        self.blobs.get(key)
    }

    /// A shop seeded from the store data and the app: see [`seed::seed`].
    pub fn seeded(store: &Store, app: Option<&AdminApp>) -> ShopState {
        seed::seed(store, app)
    }

    /// Changes what the seed holds from outside of it (what the server knows and the store data
    /// does not: the directory of the local theme). What `amend` writes is not a change of the
    /// Admin API: store sync does not see it.
    pub fn amend_seed(&mut self, amend: impl FnOnce(&mut ShopState)) {
        let originals = self.originals.take();
        amend(self);
        self.originals = originals;
    }

    /// A setting of the shop the seed made: see the `settings` field.
    pub fn setting(&self, name: &str) -> Option<&Value> {
        self.settings.get(name)
    }

    /// Sets a setting of the shop (the seed does).
    pub fn set_setting(&mut self, name: &str, value: Value) {
        let before = self.settings.insert(name.to_string(), value);
        self.log(|| Undo::Setting {
            key: name.to_string(),
            before,
        });
    }

    /// The `*.myshopify.com` domain of the shop.
    pub fn domain(&self) -> &str {
        &self.domain
    }

    /// The GID of the `Shop` record.
    pub fn shop_gid(&self) -> Option<&str> {
        self.keys("Shop").next()
    }

    /// The `Shop` record.
    pub fn shop(&self) -> Option<&Record> {
        self.shop_gid().and_then(|gid| self.get(gid))
    }

    /// The GID of the `App` record: the app the shop runs with, which creates what the Admin API
    /// creates.
    pub fn app_gid(&self) -> Option<&str> {
        self.keys("App").next()
    }

    /// The number of [`ShopState::app_gid`] (its reserved namespaces name it), 0 without an app.
    pub fn app_id(&self) -> u64 {
        self.app_gid().map_or(0, gid_number)
    }

    /// The currency of the shop (`Shop.currencyCode`, `USD` without one): every amount of an
    /// order is in it.
    pub fn currency(&self) -> String {
        self.shop()
            .and_then(|shop| shop.get("currencyCode"))
            .and_then(Value::as_str)
            .unwrap_or("USD")
            .to_string()
    }

    pub fn clock(&self) -> Clock {
        self.clock
    }

    pub fn set_clock(&mut self, clock: Clock) {
        self.clock = clock;
    }

    /// Attaches the shared [`AdminClock`] of the owning [`crate::api::AdminApi`].
    pub fn set_admin_clock(&mut self, clock: AdminClock) {
        self.admin_clock = Some(clock);
    }

    /// Attaches the shared [`IdGen`] of the owning [`crate::api::AdminApi`].
    pub fn set_id_gen(&mut self, ids: Arc<IdGen>) {
        self.ids = ids;
    }

    /// Generates a new UUID v4 string using this shop's [`IdGen`].
    pub fn next_id(&self) -> String {
        self.ids.next_id()
    }

    /// Whether the shop's effective clock is frozen (either per-shop or via its [`AdminClock`]).
    pub fn is_clock_frozen(&self) -> bool {
        matches!(self.clock, Clock::Frozen(_))
            || self.admin_clock.as_ref().is_some_and(AdminClock::is_frozen)
    }

    /// The time of the shop: the store data's `now` when it has one, the attached [`AdminClock`]
    /// when present, or the system clock otherwise.
    pub fn now(&self) -> DateTime<Utc> {
        match self.clock {
            Clock::Frozen(now) => now.trunc_subsecs(0),
            Clock::System => self
                .admin_clock
                .as_ref()
                .map_or_else(|| Clock::System.now(), AdminClock::now_secs),
        }
    }

    /// [`ShopState::now`] as a GraphQL `DateTime`: `2026-01-01T00:00:00Z`.
    pub fn timestamp(&self) -> String {
        value::date_time(self.now())
    }

    /// The shop's time zone, `Shop.ianaTimezone`: `None` when it names none chrono-tz knows.
    pub fn iana_time_zone(&self) -> Option<Tz> {
        self.shop()
            .and_then(|shop| shop.get("ianaTimezone"))
            .and_then(Value::as_str)
            .and_then(|zone| zone.parse::<Tz>().ok())
    }

    /// The zone of the shop's days: [`ShopState::iana_time_zone`], UTC without one.
    pub fn time_zone(&self) -> Tz {
        self.iana_time_zone().unwrap_or(Tz::UTC)
    }

    /// The shop's day of an instant, in [`ShopState::time_zone`].
    pub fn day_of(&self, at: DateTime<Utc>) -> NaiveDate {
        at.with_timezone(&self.time_zone()).date_naive()
    }

    /// The shop's date today: [`ShopState::day_of`] its clock.
    pub fn today(&self) -> NaiveDate {
        self.day_of(self.now())
    }

    /// The record of a GID (or of the key a record without a GID is kept under, see
    /// [`ShopState::insert_as`]).
    pub fn get(&self, gid: &str) -> Option<&Record> {
        self.records.get(gid).map(|entry| &entry.record)
    }

    /// The record of a GID, to change. With tracking on, the record counts as changed from now
    /// on (it is kept as it was, and compared with when the changes are read).
    pub fn get_mut(&mut self, gid: &str) -> Option<&mut Record> {
        if self.lent.as_deref() != Some(gid) {
            self.settle();
            if let Some(entry) = self.records.get(gid)
                && is_indexed(&entry.type_name)
            {
                self.index.remove(gid, entry);
                self.lent = Some(gid.to_string());
            }
        }
        self.note(gid);
        self.save_entry(gid);
        self.records.get_mut(gid).map(|entry| &mut entry.record)
    }

    /// Puts the record [`ShopState::get_mut`] handed out last back in the index, as it is now:
    /// before any other write, which keeps the index in step.
    fn settle(&mut self) {
        if let Some(key) = self.lent.take()
            && let Some(entry) = self.records.get(&key)
        {
            self.index.add(&key, entry);
        }
    }

    /// The keys of the records of `type_name` whose `field` is the string `value`, in creation
    /// order: through the index for a field of [`INDEXED`] (a handle), else record by record.
    pub fn with_text<'s>(&'s self, type_name: &str, field: &str, value: &str) -> Vec<&'s str> {
        self.with(type_name, field, Probe::Text(value))
    }

    /// The keys of the records of `type_name` whose `field` is the integer `value`, in creation
    /// order (see [`ShopState::with_text`]).
    pub fn with_number<'s>(&'s self, type_name: &str, field: &str, value: u64) -> Vec<&'s str> {
        self.with(type_name, field, Probe::Number(value))
    }

    fn with<'s>(&'s self, type_name: &str, field: &str, probe: Probe<'_>) -> Vec<&'s str> {
        let matches = |key: &str| probe.matches(self.get(key).and_then(|record| record.get(field)));
        let Some(index) = self.index.field(type_name, field) else {
            return self.keys(type_name).filter(|key| matches(key)).collect();
        };
        let found = match probe {
            Probe::Text(text) => index.texts.get(text),
            Probe::Number(number) => index.numbers.get(&number),
        };
        let mut keys: Vec<&str> = found.into_iter().flatten().map(String::as_str).collect();
        keys.extend(self.lent_of(type_name).filter(|key| matches(key)));
        if keys.len() > 1
            && let Some(order) = self.by_type.get(type_name)
        {
            keys.sort_by_key(|key| order.get_index_of(*key));
        }
        keys
    }

    /// The records of `type_name` whose `handle` is `handle`, in creation order. With `scope`
    /// (`("blog", <GID>)` for an article, `("type", <type>)` for a metaobject), those whose
    /// field of that name is that value too (a record without it has `""`).
    pub fn with_handle<'s>(
        &'s self,
        type_name: &str,
        handle: &str,
        scope: Option<(&str, &str)>,
    ) -> Vec<&'s str> {
        let mut keys = self.with_text(type_name, "handle", handle);
        if let Some((field, value)) = scope {
            keys.retain(|key| {
                self.get(key)
                    .and_then(|record| record.get(field))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    == value
            });
        }
        keys
    }

    /// Whether a record of `type_name` other than `except` has `handle` (in `scope`: see
    /// [`ShopState::with_handle`]).
    pub fn handle_taken(
        &self,
        type_name: &str,
        handle: &str,
        scope: Option<(&str, &str)>,
        except: Option<&str>,
    ) -> bool {
        self.with_handle(type_name, handle, scope)
            .into_iter()
            .any(|key| Some(key) != except)
    }

    /// The largest non-negative integer `field` of the records of `type_name` holds (`number`
    /// of the orders): through the index for a field of [`INDEXED`], else record by record.
    pub fn max_number(&self, type_name: &str, field: &str) -> Option<u64> {
        let number = |key: &str| {
            self.get(key)
                .and_then(|record| record.get(field))
                .and_then(Value::as_u64)
        };
        let Some(index) = self.index.field(type_name, field) else {
            return self.keys(type_name).filter_map(number).max();
        };
        let lent = self.lent_of(type_name).and_then(number);
        index.numbers.keys().next_back().copied().max(lent)
    }

    /// The record out of the index ([`ShopState::get_mut`]), when it is of `type_name`.
    fn lent_of(&self, type_name: &str) -> Option<&str> {
        self.lent
            .as_deref()
            .filter(|key| self.type_of(key) == Some(type_name))
    }

    pub fn contains(&self, gid: &str) -> bool {
        self.records.contains_key(gid)
    }

    /// The type of the record of a GID: its `__typename`.
    pub fn type_of(&self, gid: &str) -> Option<&str> {
        self.records.get(gid).map(|entry| entry.type_name.as_str())
    }

    /// Appends `key` to the array field `field` of a record (made when missing), unless it lists
    /// it already. A field that holds something else is left as it is.
    pub fn push_key(&mut self, gid: &str, field: &str, key: &str) {
        if let Some(record) = self.get_mut(gid) {
            let items = record
                .entry(field.to_string())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Value::Array(items) = items
                && !items.iter().any(|item| item.as_str() == Some(key))
            {
                items.push(Value::String(key.to_string()));
            }
        }
    }

    /// Removes `key` from the array field `field` of a record.
    pub fn pull_key(&mut self, gid: &str, field: &str, key: &str) {
        if let Some(Value::Array(items)) =
            self.get_mut(gid).and_then(|record| record.get_mut(field))
        {
            items.retain(|item| item.as_str() != Some(key));
        }
    }

    /// The record of a GID when it is one of `type_name` ([`ShopState::type_of`]).
    pub fn get_of(&self, gid: &str, type_name: &str) -> Option<&Record> {
        self.records
            .get(gid)
            .filter(|entry| entry.type_name == type_name)
            .map(|entry| &entry.record)
    }

    /// Whether the record of a GID is one of `type_name` ([`ShopState::type_of`]).
    pub fn is_of(&self, gid: &str, type_name: &str) -> bool {
        self.type_of(gid) == Some(type_name)
    }

    /// Adds a record, or replaces the record of the same GID where it was. The key is the
    /// record's `id`; a record without one gets a new GID of its `__typename`
    /// ([`ShopState::new_gid`]) as its `id`. The type is `__typename`, else the type of the GID.
    /// Returns the GID.
    pub fn insert(&mut self, mut record: Record) -> String {
        let type_name = record_type(&record);
        let key = match record.get("id").and_then(Value::as_str) {
            Some(id) => id.to_string(),
            None => {
                let id = self.new_gid(&type_name);
                record.insert("id".to_string(), Value::String(id.clone()));
                id
            }
        };
        self.insert_as(key, record)
    }

    /// Adds a record under `key`, for the records whose `id` is not a GID or that have none
    /// (`ShopifyFunction`, whose id is a UUID; `ShopLocale`, kept under its locale).
    pub fn insert_as(&mut self, key: impl Into<String>, record: Record) -> String {
        let key = key.into();
        self.settle();
        self.note(&key);
        let type_name = record_type(&record).to_string();
        if let Some((gid_type, id)) = parse_gid(&key) {
            let group = counter_group(gid_type);
            let before = self.counters.get(&group).copied();
            let next = before
                .unwrap_or_else(|| first_id(&group) + self.id_offset)
                .max(id.saturating_add(1));
            if before != Some(next) {
                self.counters.insert(group.clone(), next);
                self.log(|| Undo::Counter { group, before });
            }
        }
        let previous_type = self.records.get(&key).map(|entry| entry.type_name.clone());
        match previous_type {
            None => self.log(|| Undo::Added { key: key.clone() }),
            Some(previous) if previous == type_name => self.save_entry(&key),
            Some(previous) => {
                let position = self
                    .by_type
                    .get_mut(&previous)
                    .and_then(|keys| keys.shift_remove_full(&key))
                    .map_or(0, |(position, _)| position);
                if let Some(journal) = &mut self.journal
                    && let Some(before) = self.records.get(&key)
                {
                    journal.steps.push(Undo::Retyped {
                        key: key.clone(),
                        before: before.clone(),
                        position,
                    });
                }
            }
        }
        self.by_type
            .entry(type_name.clone())
            .or_default()
            .insert(key.clone());
        if let Some(before) = self.records.get(&key) {
            self.index.remove(&key, before);
        }
        let entry = Entry { type_name, record };
        self.index.add(&key, &entry);
        self.records.insert(key.clone(), entry);
        key
    }

    /// Removes a record. What refers to it is left as it is: a reference to a record that is
    /// gone resolves to `null`.
    pub fn remove(&mut self, gid: &str) -> Option<Record> {
        self.settle();
        if self.records.contains_key(gid) {
            self.note(gid);
        }
        let (index, key, entry) = self.records.shift_remove_full(gid)?;
        self.index.remove(&key, &entry);
        let position = self
            .by_type
            .get_mut(&entry.type_name)
            .and_then(|keys| keys.shift_remove_full(gid))
            .map(|(position, _)| position);
        if let Some(journal) = &mut self.journal {
            journal.steps.push(Undo::Removed {
                key,
                entry: entry.clone(),
                index,
                position,
            });
        }
        Some(entry.record)
    }

    /// Emits `topic` for the record, then removes it: the event keeps the record as it was.
    pub fn delete(&mut self, gid: &str, topic: &str) -> Option<Record> {
        if !self.contains(gid) {
            return None;
        }
        self.emit(topic, gid);
        self.remove(gid)
    }

    /// The GIDs of the records of a type, in creation order.
    pub fn keys<'s>(&'s self, type_name: &str) -> impl Iterator<Item = &'s str> + 's {
        self.by_type
            .get(type_name)
            .into_iter()
            .flat_map(|keys| keys.iter().map(String::as_str))
    }

    /// The records of a type, in creation order.
    pub fn all<'s>(&'s self, type_name: &str) -> impl Iterator<Item = &'s Record> + 's {
        self.keys(type_name).filter_map(|key| self.get(key))
    }

    /// The records of any of `types`, in creation order across them: the members of an interface
    /// or a union (`files`: `MediaImage`, `Video`, `GenericFile`, …).
    pub fn all_of<'s>(&'s self, types: &'s [&str]) -> impl Iterator<Item = &'s Record> + 's {
        self.keys_of(types)
            .into_iter()
            .filter_map(|key| self.get(key))
    }

    /// The keys of the records of any of `types`, in creation order across them (see
    /// [`ShopState::all_of`]): those of each type, put in the order of every record.
    pub fn keys_of<'s>(&'s self, types: &[&str]) -> Vec<&'s str> {
        let mut keys: Vec<(usize, &str)> = types
            .iter()
            .enumerate()
            .filter(|(position, type_name)| !types[..*position].contains(type_name))
            .flat_map(|(_, type_name)| self.keys(type_name))
            .filter_map(|key| Some((self.records.get_index_of(key)?, key)))
            .collect();
        keys.sort_unstable_by_key(|(position, _)| *position);
        keys.into_iter().map(|(_, key)| key).collect()
    }

    /// The number of records of a type.
    pub fn count(&self, type_name: &str) -> usize {
        self.by_type.get(type_name).map_or(0, IndexSet::len)
    }

    /// The number of records of every type.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Every record, in creation order, with its key.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Record)> {
        self.records
            .iter()
            .map(|(key, entry)| (key.as_str(), &entry.record))
    }

    /// The types that have records.
    pub fn types(&self) -> impl Iterator<Item = &str> {
        self.by_type
            .iter()
            .filter(|(_, keys)| !keys.is_empty())
            .map(|(type_name, _)| type_name.as_str())
    }

    /// A new GID for a record of `type_name`, from a counter that starts above every id of the
    /// type the state holds, and at [`first_id`] of the type at least: the ids of new records
    /// have 13 digits, as Shopify's and the seeded products' do, and are the same every run. The
    /// discount nodes (`DiscountAutomaticNode`, `DiscountCodeNode`, `DiscountNode`) share a
    /// counter, as they share their ids on Shopify.
    ///
    /// A shop other than the default one has ids of its own ([`ShopState::set_id_slot`]): a
    /// record it creates has an id no other shop gives.
    pub fn new_gid(&mut self, type_name: &str) -> String {
        let group = counter_group(type_name);
        let before = self.counters.get(&group).copied();
        let id = before.unwrap_or_else(|| first_id(&group) + self.id_offset);
        self.counters.insert(group.clone(), id + 1);
        self.log(|| Undo::Counter { group, before });
        gid(type_name, id)
    }

    /// The id of a record the Admin API creates whose id lsf derives from what names it
    /// (`stable`: a metafield from its owner, namespace and key, a metaobject from its type and
    /// handle), as the store data's are: `stable` in the default shop when no record has it, a
    /// new id of the counter otherwise. Another shop always takes a new id: it would share
    /// `stable` with every shop made from the same seed.
    pub fn created_gid(&mut self, type_name: &str, stable: String) -> String {
        if self.id_offset == 0 && !self.contains(&stable) {
            stable
        } else {
            self.new_gid(type_name)
        }
    }

    /// What the ids of the records this shop creates are moved by: 0 for the default shop.
    pub fn id_offset(&self) -> u64 {
        self.id_offset
    }

    /// Gives the shop its ids: those of the records it creates from now on are moved by `slot`
    /// times [`ID_STRIDE`], above every id of the seed, so that two shops never create the same
    /// id. Slot 0 is the default shop's. The records already there keep theirs.
    pub fn set_id_slot(&mut self, slot: u64) {
        let offset = slot * ID_STRIDE;
        let shift = offset.wrapping_sub(self.id_offset);
        for counter in self.counters.values_mut() {
            *counter = counter.wrapping_add(shift);
        }
        self.id_offset = offset;
    }

    /// Sets `updatedAt` of a record to now, when the record has that field. Returns whether the
    /// record exists.
    pub fn touch(&mut self, gid: &str) -> bool {
        let now = self.timestamp();
        match self.get_mut(gid) {
            Some(record) => {
                if record.contains_key("updatedAt") {
                    record.insert("updatedAt".to_string(), Value::String(now));
                }
                true
            }
            None => false,
        }
    }

    /// Records that `topic` happened to a record. A `…/delete` event (and
    /// `inventory_levels/disconnect`, whose level goes too) keeps a copy of the record: emit it
    /// before removing the record (or use [`ShopState::delete`]).
    pub fn emit(&mut self, topic: &str, gid: &str) -> &Event {
        let snapshot = (topic.ends_with("/delete") || topic == "inventory_levels/disconnect")
            .then(|| self.get(gid).cloned())
            .flatten();
        self.emitted += 1;
        let event = Event {
            topic: topic.to_string(),
            shop: self.domain.clone(),
            gid: gid.to_string(),
            at: self.now(),
            id: self.ids.next_id(),
            snapshot,
            payload: None,
        };
        self.events.push(event);
        &self.events[self.events.len() - 1]
    }

    /// Records that `topic` happened to a record, with the record the event keeps given rather
    /// than copied: the record before the change, for a topic whose payload says what changed
    /// (`customer.tags_added` names the tags the record did not have), or a record about to go
    /// with what its payload embeds (a role assignment revoked, a contact deleted with its
    /// company inline), or something that is not a record of its own (a redeem code of a
    /// discount, whose `gid` is its id; a product on a publication, for
    /// `product_publications/create`, whose snapshot holds both). See `Event::snapshot`.
    pub fn emit_with(&mut self, topic: &str, gid: &str, snapshot: Record) -> &Event {
        self.emit(topic, gid);
        let last = self.events.len() - 1;
        self.events[last].snapshot = Some(snapshot);
        &self.events[last]
    }

    /// Records a non-record or trigger event carrying a structured JSON `payload` (for example
    /// `flow/trigger_received` or `customers/redact`).
    pub fn emit_payload(&mut self, topic: &str, gid: &str, payload: Value) -> &Event {
        self.emit(topic, gid);
        let last = self.events.len() - 1;
        self.events[last].snapshot = None;
        self.events[last].payload = Some(payload);
        &self.events[last]
    }

    /// The events not taken yet, in the order they happened.
    pub fn events(&self) -> &[Event] {
        &self.events
    }

    /// Takes the events emitted since the last call.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// How many events are pending: where the events of what runs next start.
    pub fn event_count(&self) -> usize {
        self.events.len()
    }

    /// Merges the events emitted since `start` that repeat a topic and a record into the first
    /// of them, which keeps its place: one mutation sends one webhook per topic and record (an
    /// order that commits then ships units of one level, a product and its variant given
    /// metafields at once), as Shopify does. Its payload is built from the record as the
    /// mutation left it; the snapshot kept is the first's (the record before the changes), or,
    /// when the key names no record, the last's (the snapshot is then the state reported).
    /// The first of each topic and record is found through a map, so that a mutation that emits
    /// many events (an import of 100,000 redirects) merges them in one pass.
    pub fn merge_events_from(&mut self, start: usize) {
        let mut merged: Vec<Event> = Vec::new();
        let mut firsts: HashMap<(String, String), usize> = HashMap::new();
        for event in self.events.drain(start.min(self.events.len())..) {
            let key = (event.topic.clone(), event.gid.clone());
            match firsts.get(&key) {
                Some(&index) => {
                    let first = &mut merged[index];
                    if !self.records.contains_key(&event.gid) || first.snapshot.is_none() {
                        first.snapshot = event.snapshot.or(first.snapshot.take());
                    }
                    if first.payload.is_none() {
                        first.payload = event.payload;
                    }
                }
                None => {
                    firsts.insert(key, merged.len());
                    merged.push(event);
                }
            }
        }
        self.events.extend(merged);
    }

    /// The memos whose key starts with `prefix`, in no order: for a family that keeps a memo
    /// per record and must know, cheaply, whether any is there.
    pub fn memos_with_prefix<'s>(
        &'s self,
        prefix: &'s str,
    ) -> impl Iterator<Item = (&'s str, &'s Value)> + 's {
        self.memos
            .iter()
            .filter(move |(key, _)| key.starts_with(prefix))
            .map(|(key, value)| (key.as_str(), value))
    }

    /// What a mutation kept under `key` (see [`ShopState::set_memo`]).
    pub fn memo(&self, key: &str) -> Option<&Value> {
        self.memos.get(key)
    }

    /// Keeps `value` under `key` for the requests that follow: what is not a record, such as an
    /// idempotency key and the answer it gave. Not a change of the records: the store sync does
    /// not see it.
    pub fn set_memo(&mut self, key: impl Into<String>, value: Value) {
        let key = key.into();
        let before = self.memos.insert(key.clone(), value);
        self.log(|| Undo::Memo { key, before });
    }

    /// Forgets what was kept under `key` (see [`ShopState::set_memo`]).
    pub fn remove_memo(&mut self, key: &str) {
        if let Some(before) = self.memos.remove(key) {
            let key = key.to_string();
            self.log(|| Undo::Memo {
                key,
                before: Some(before),
            });
        }
    }

    /// Opens a savepoint: from now on each write keeps what it overwrote, until
    /// [`ShopState::rollback`] puts it back or [`ShopState::release`] keeps the writes. What a
    /// mutation does before it fails is undone this way ([`crate::resolve::Mutation`]): the
    /// records it wrote, created and removed (in their places), the counters of new ids, the
    /// events it emitted, the side entries (blobs, memos, settings), the changes tracked for the
    /// store sync, the revision and the clock. Savepoints nest (a bulk operation runs a mutation
    /// per line within its own) and close in the reverse order. The events taken meanwhile
    /// ([`ShopState::take_events`]) are not put back, nor what a reset or [`Shops`] does.
    pub fn savepoint(&mut self) -> Savepoint {
        let journal = self.journal.get_or_insert_with(Journal::default);
        let depth = journal.starts.len();
        journal.starts.push(journal.steps.len());
        Savepoint {
            steps: journal.steps.len(),
            depth,
            events: self.events.len(),
            emitted: self.emitted,
            revision: self.revision,
            originals: self.originals.as_ref().map(IndexMap::len),
            clock: self.clock,
        }
    }

    /// Keeps the writes made since `savepoint`. They stay in the journal while an outer
    /// savepoint is open, which may still undo them.
    pub fn release(&mut self, savepoint: Savepoint) {
        let Some(journal) = &mut self.journal else {
            return;
        };
        debug_assert_eq!(
            journal.starts.last(),
            Some(&savepoint.steps),
            "the innermost savepoint"
        );
        journal.starts.pop();
        if journal.starts.is_empty() {
            self.journal = None;
        }
    }

    /// Returns the pre-savepoint state for each key in `gids` that was added, modified, retyped,
    /// or removed since `savepoint` was opened: `None` if the record did not exist before
    /// `savepoint`, or `Some(record)` with its state immediately before the first write.
    ///
    /// Keys in `gids` that were not written since `savepoint` are absent from the returned map.
    pub fn before_savepoint_for(
        &self,
        savepoint: Savepoint,
        gids: &HashSet<&str>,
    ) -> HashMap<String, Option<Record>> {
        let mut before = HashMap::new();
        if gids.is_empty() {
            return before;
        }
        let Some(journal) = &self.journal else {
            return before;
        };
        let steps = journal.steps.get(savepoint.steps..).unwrap_or_default();
        for step in steps {
            match step {
                Undo::Added { key } if gids.contains(key.as_str()) => {
                    before.entry(key.clone()).or_insert(None);
                }
                Undo::Changed { key, before: entry }
                | Undo::Retyped {
                    key, before: entry, ..
                }
                | Undo::Removed { key, entry, .. }
                    if gids.contains(key.as_str()) =>
                {
                    before
                        .entry(key.clone())
                        .or_insert_with(|| Some(entry.record.clone()));
                }
                _ => {}
            }
            if before.len() == gids.len() {
                break;
            }
        }
        before
    }

    /// Puts the shop back as it was when `savepoint` was opened (see [`ShopState::savepoint`]),
    /// and closes it.
    pub fn rollback(&mut self, savepoint: Savepoint) {
        let Some(mut journal) = self.journal.take() else {
            return;
        };
        debug_assert_eq!(
            journal.starts.last(),
            Some(&savepoint.steps),
            "the innermost savepoint"
        );
        self.settle();
        while journal.steps.len() > savepoint.steps {
            let Some(step) = journal.steps.pop() else {
                break;
            };
            self.undo(step);
        }
        journal.saved.retain(|_, step| *step < savepoint.steps);
        journal.starts.pop();
        if !journal.starts.is_empty() {
            self.journal = Some(journal);
        }
        self.events.truncate(savepoint.events);
        self.emitted = savepoint.emitted;
        self.revision = savepoint.revision;
        match (&mut self.originals, savepoint.originals) {
            (Some(originals), Some(len)) => originals.truncate(len),
            (originals, None) => *originals = None,
            (None, Some(_)) => {}
        }
        self.clock = savepoint.clock;
    }

    /// [`ShopState::rollback`] after a panic: the savepoints opened after `savepoint` that the
    /// panic left open are closed first, and undone with it.
    pub fn rollback_unwound(&mut self, savepoint: Savepoint) {
        if let Some(journal) = &mut self.journal {
            journal.starts.truncate(savepoint.depth + 1);
        }
        self.rollback(savepoint);
    }

    /// Runs `change` on the shop and, when it panics, puts the shop back as it was before it
    /// (see [`ShopState::savepoint`]) and answers the panic: a bug in a mutation, or in what
    /// follows one, then leaves no half-made change behind for every later request to trip on.
    pub fn unwinding<T>(
        &mut self,
        change: impl FnOnce(&mut ShopState) -> T,
    ) -> Result<T, Box<dyn std::any::Any + Send>> {
        let savepoint = self.savepoint();
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| change(self))) {
            Ok(value) => {
                self.release(savepoint);
                Ok(value)
            }
            Err(panic) => {
                self.rollback_unwound(savepoint);
                Err(panic)
            }
        }
    }

    /// Adds a step to the journal, when a savepoint is open.
    fn log(&mut self, step: impl FnOnce() -> Undo) {
        if let Some(journal) = &mut self.journal {
            journal.steps.push(step());
        }
    }

    /// Keeps the entry of `key` before an in-place write, unless the innermost savepoint keeps
    /// it already.
    fn save_entry(&mut self, key: &str) {
        let Some(journal) = &mut self.journal else {
            return;
        };
        let start = journal.starts.last().copied().unwrap_or(0);
        if journal.saved.get(key).is_some_and(|&step| step >= start) {
            return;
        }
        let Some(entry) = self.records.get(key) else {
            return;
        };
        journal.saved.insert(key.to_string(), journal.steps.len());
        journal.steps.push(Undo::Changed {
            key: key.to_string(),
            before: entry.clone(),
        });
    }

    /// Undoes one write: the shop is as it was right after it, the later ones being undone.
    fn undo(&mut self, step: Undo) {
        match step {
            Undo::Changed { key, before } => {
                if let Some(entry) = self.records.get_mut(&key) {
                    self.index.remove(&key, entry);
                    self.index.add(&key, &before);
                    *entry = before;
                }
            }
            Undo::Added { key } => {
                if let Some(entry) = self.records.shift_remove(&key) {
                    self.index.remove(&key, &entry);
                    if let Some(keys) = self.by_type.get_mut(&entry.type_name) {
                        keys.shift_remove(&key);
                    }
                }
            }
            Undo::Retyped {
                key,
                before,
                position,
            } => {
                if let Some(entry) = self.records.get_mut(&key) {
                    if let Some(keys) = self.by_type.get_mut(&entry.type_name) {
                        keys.shift_remove(&key);
                    }
                    self.index.remove(&key, entry);
                    self.index.add(&key, &before);
                    let keys = self.by_type.entry(before.type_name.clone()).or_default();
                    keys.shift_insert(position.min(keys.len()), key);
                    *entry = before;
                }
            }
            Undo::Removed {
                key,
                entry,
                index,
                position,
            } => {
                self.index.add(&key, &entry);
                if let Some(position) = position {
                    let keys = self.by_type.entry(entry.type_name.clone()).or_default();
                    keys.shift_insert(position.min(keys.len()), key.clone());
                }
                let index = index.min(self.records.len());
                self.records.shift_insert(index, key, entry);
            }
            Undo::Counter { group, before } => match before {
                Some(next) => {
                    self.counters.insert(group, next);
                }
                None => {
                    self.counters.remove(&group);
                }
            },
            Undo::Blob { key, before } => restore(&mut self.blobs, key, before),
            Undo::Memo { key, before } => restore(&mut self.memos, key, before),
            // The key set last is the map's last: removing it keeps the order of the others.
            Undo::Setting { key, before } => match before {
                Some(value) => {
                    self.settings.insert(key, value);
                }
                None => {
                    self.settings.remove(&key);
                }
            },
        }
    }

    /// Starts tracking the changes made to the records from now on, forgetting those tracked so
    /// far: the seed calls it once the records of the data are made, so that what
    /// [`ShopState::changes`] lists is what the Admin API changed since.
    pub fn track_changes(&mut self) {
        self.originals = Some(IndexMap::new());
    }

    /// Keeps the record of `key` as it is, before its first change since tracking started.
    /// Cheap: one copy of a record the first time it changes, nothing afterwards.
    fn note(&mut self, key: &str) {
        self.revision += 1;
        let Some(originals) = &mut self.originals else {
            return;
        };
        if !originals.contains_key(key) {
            let original = self.records.get(key).map(|entry| entry.record.clone());
            originals.insert(key.to_string(), original);
        }
    }

    /// A number that grows whenever a record is written: added, removed, or handed out by
    /// [`ShopState::get_mut`] (which may leave it as it was). The same number before and after a
    /// request means that the request changed nothing.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether a record may have changed since the seed: it was changed, created or removed,
    /// possibly back to what it was. Without tracking, nothing has.
    pub fn touched(&self) -> bool {
        self.originals
            .as_ref()
            .is_some_and(|originals| !originals.is_empty())
    }

    /// The records that changed since the seed, in the order they were first changed: created,
    /// changed (and not back to what they were), or removed. A record created then removed is
    /// not listed. Without tracking, none.
    pub fn changes(&self) -> Vec<Change<'_>> {
        let Some(originals) = &self.originals else {
            return Vec::new();
        };
        originals
            .iter()
            .filter_map(|(key, original)| {
                let current = self.get(key);
                let kind = match (original, current) {
                    (None, Some(_)) => ChangeKind::Inserted,
                    (Some(_), None) => ChangeKind::Removed,
                    (Some(before), Some(now)) if before != now => ChangeKind::Changed,
                    _ => return None,
                };
                Some(Change {
                    key,
                    kind,
                    original: original.as_ref(),
                })
            })
            .collect()
    }

    /// The record of a key as the seed made it: the record itself when it did not change, its
    /// copy when it did, `None` when the seed did not make it.
    pub fn original(&self, key: &str) -> Option<&Record> {
        match self
            .originals
            .as_ref()
            .and_then(|originals| originals.get(key))
        {
            Some(original) => original.as_ref(),
            None => self.get(key),
        }
    }

    /// Whether the record of a key differs from the seed's (created, changed or removed).
    pub fn changed(&self, key: &str) -> bool {
        match self
            .originals
            .as_ref()
            .and_then(|originals| originals.get(key))
        {
            Some(original) => original.as_ref() != self.get(key),
            None => false,
        }
    }

    /// Everything the shop holds, in a form two shops can be compared by (the orders included:
    /// records, keys by type, counters, events, side entries, tracked changes): what the tests
    /// of a rollback compare.
    #[cfg(test)]
    pub(crate) fn picture(&self) -> String {
        fn sorted<T: std::fmt::Debug>(items: impl Iterator<Item = T>) -> Vec<String> {
            let mut items: Vec<String> = items.map(|item| format!("{item:?}")).collect();
            items.sort();
            items
        }
        let by_type = sorted(
            self.by_type
                .iter()
                .filter(|(_, keys)| !keys.is_empty())
                .map(|(type_name, keys)| (type_name, keys.iter().collect::<Vec<_>>())),
        );
        format!(
            "domain {:?}\nrecords {:?}\nby type {by_type:?}\ncounters {:?}\nclock {:?}\n\
             events {:?}\nemitted {}\noriginals {:?}\nblobs {:?}\nrevision {}\nmemos {:?}\n\
             settings {:?}\nindex {:?}",
            self.domain,
            self.records.iter().collect::<Vec<_>>(),
            sorted(self.counters.iter()),
            self.clock,
            self.events,
            self.emitted,
            self.originals
                .as_ref()
                .map(|originals| originals.iter().collect::<Vec<_>>()),
            sorted(self.blobs.iter()),
            self.revision,
            sorted(self.memos.iter()),
            self.settings,
            self.index_lines(),
        )
    }

    /// The index as lines that compare (`(type, field) value [keys]`, sorted), the record out of
    /// it put back.
    #[cfg(test)]
    fn index_lines(&self) -> Vec<String> {
        let mut index = self.index.clone();
        if let Some(key) = &self.lent
            && let Some(entry) = self.records.get(key)
        {
            index.add(key, entry);
        }
        let mut lines = Vec::new();
        for (field, values) in INDEXED.iter().zip(&index.fields) {
            let texts = values
                .texts
                .iter()
                .map(|(text, keys)| (format!("{text:?}"), keys));
            let numbers = values.numbers.iter().map(|(n, keys)| (n.to_string(), keys));
            for (value, keys) in texts.chain(numbers) {
                let mut keys = keys.clone();
                keys.sort();
                lines.push(format!("{field:?} {value} {keys:?}"));
            }
        }
        lines.sort();
        lines
    }

    /// Whether the index holds what reading every record finds.
    #[cfg(test)]
    pub(crate) fn index_in_step(&self) -> bool {
        let mut fresh = ShopState::new(self.domain.clone(), self.clock);
        for (key, entry) in &self.records {
            fresh.index.add(key, entry);
        }
        fresh.index_lines() == self.index_lines()
    }

    /// Moves the shop to another domain: what a shop created from the seed of another one needs.
    /// The `Shop` record gets the id of the new domain, and every value naming the old domain
    /// (`myshopifyDomain`, the host of the primary domain when it is the myshopify one, URLs on
    /// it) or the old `Shop` GID is rewritten.
    fn rehost(&mut self, domain: &str) {
        let old_domain = std::mem::replace(&mut self.domain, domain.to_string());
        let old_origin = format!("https://{old_domain}");
        let new_origin = format!("https://{domain}");
        let old_shop = self.shop_gid().map(str::to_string);
        let new_shop = gid("Shop", lsf_core::util::stable_id("shop", domain));
        let rewrite = |text: &str| -> Option<String> {
            if Some(text) == old_shop.as_deref() {
                Some(new_shop.clone())
            } else if text == old_domain {
                Some(domain.to_string())
            } else {
                text.strip_prefix(&old_origin)
                    .filter(|rest| rest.is_empty() || rest.starts_with(['/', '?']))
                    .map(|rest| format!("{new_origin}{rest}"))
            }
        };
        self.settle();
        for (key, entry) in self.records.iter_mut() {
            self.index.remove(key, entry);
            for value in entry.record.values_mut() {
                rewrite_strings(value, &rewrite);
            }
            self.index.add(key, entry);
        }
        // Moving is not a change the store sync projects: what was tracked stays as it was.
        let originals = self.originals.take();
        if let Some(old_shop) = old_shop
            && let Some(record) = self.remove(&old_shop)
        {
            self.insert(record);
        }
        self.originals = originals;
    }

    /// The shop as it is after a reset: `seed`, under this shop's domain, with the events gone
    /// and the event sequence kept. The revision moves on: a reset is a write.
    fn reset_from(&mut self, seed: &ShopState) {
        let domain = self.domain.clone();
        let (emitted, revision, slot) = (self.emitted, self.revision, self.id_offset / ID_STRIDE);
        *self = seed.clone();
        self.emitted = emitted;
        self.revision = revision + 1;
        if domain != self.domain {
            self.rehost(&domain);
        }
        self.set_id_slot(slot);
    }
}

/// Puts back the value a key of a side map had (`None`: it had none).
fn restore<V>(map: &mut HashMap<String, V>, key: String, before: Option<V>) {
    match before {
        Some(value) => {
            map.insert(key, value);
        }
        None => {
            map.remove(&key);
        }
    }
}

/// The type of a record: its `__typename`, else the type of its GID.
fn record_type(record: &Record) -> String {
    record
        .get("__typename")
        .and_then(Value::as_str)
        .or_else(|| record.get("id").and_then(Value::as_str).and_then(gid_type))
        .unwrap_or_default()
        .to_string()
}

/// The counter a type takes its new ids from: its own, except the discount nodes, which share
/// one.
/// Where the ids of new records of a counter's group start: a 13-digit number of the group's
/// name (`DraftOrder/4…`), as lsf-core derives the ids of the store data's records. Ids then
/// follow one another (`…012`, `…013`).
pub(crate) fn first_id(group: &str) -> u64 {
    lsf_core::util::stable_id("new_gid", group)
}

/// How far apart the ids of two shops are ([`ShopState::set_id_slot`]): a shop creates up to a
/// million records of a type before it reaches the ids of the next slot.
pub const ID_STRIDE: u64 = 1_000_000;

/// The first slot of a test shop: its ids start at 10¹³, above every id of the store data and
/// of the default shop (13 digits), so that a test shop's ids have 14 digits.
const FIRST_SLOT: u64 = 10_000_000;

/// How many slots of ids there are for test shops. The last one ends below 10¹⁴: ids keep 14
/// digits, below 2⁵³ (`Number.MAX_SAFE_INTEGER` of JavaScript).
const ID_SLOTS: u64 = 80_000_000;

/// The slot of ids of a shop made under `domain` ([`ShopState::set_id_slot`]): a number of the
/// domain alone, the same every run whatever other shops exist. Two domains share one once in
/// 80 million pairs; `taken` then gives the next free one, so that ids stay unique across shops.
/// Never 0, the default shop's.
pub fn id_slot(domain: &str, taken: impl Fn(u64) -> bool) -> u64 {
    // `stable_id` is 10¹² + an FNV-1a hash modulo 8·10¹², which `ID_SLOTS` divides.
    let first = (lsf_core::util::stable_id("id slot", domain) - 1_000_000_000_000) % ID_SLOTS;
    (0..ID_SLOTS)
        .map(|step| FIRST_SLOT + (first + step) % ID_SLOTS)
        .find(|slot| !taken(*slot))
        .unwrap_or(FIRST_SLOT + first)
}

fn counter_group(type_name: &str) -> String {
    match type_name {
        "DiscountAutomaticNode" | "DiscountCodeNode" | "DiscountNode" => "DiscountNode".to_string(),
        // `Catalog/<n>` names any catalog: they share their ids.
        "MarketCatalog" | "CompanyLocationCatalog" | "AppCatalog" | "Catalog" => {
            "Catalog".to_string()
        }
        other => other.to_string(),
    }
}

fn rewrite_strings(value: &mut Value, rewrite: &impl Fn(&str) -> Option<String>) {
    match value {
        Value::String(text) => {
            if let Some(new) = rewrite(text) {
                *text = new;
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| rewrite_strings(item, rewrite)),
        Value::Object(map) => map
            .values_mut()
            .for_each(|item| rewrite_strings(item, rewrite)),
        _ => {}
    }
}

/// The shops of the server, by domain (`my-shop.myshopify.com`).
///
/// The default shop is the store data's (`shop.permanent_domain`). Others are created for test
/// isolation, each a copy of the same seed. No locking here: the `api` layer wraps each shop in
/// a mutex.
#[derive(Clone, Debug)]
pub struct Shops {
    /// The records the store data and the app give, under the default domain: every shop starts
    /// as a copy of them.
    seed: ShopState,
    shops: IndexMap<String, ShopState>,
}

impl Shops {
    /// The default shop, seeded from the store data and the app.
    pub fn new(store: &Store, app: Option<&AdminApp>) -> Shops {
        let seed = ShopState::seeded(store, app);
        let mut shops = IndexMap::new();
        shops.insert(seed.domain().to_string(), seed.clone());
        Shops { seed, shops }
    }

    /// The domain of the default shop: `shop.permanent_domain` of the store data.
    pub fn default_domain(&self) -> &str {
        self.seed.domain()
    }

    pub fn default_shop(&self) -> Option<&ShopState> {
        self.shops.get(self.seed.domain())
    }

    pub fn default_shop_mut(&mut self) -> Option<&mut ShopState> {
        self.shops.get_mut(self.seed.domain())
    }

    pub fn get(&self, domain: &str) -> Option<&ShopState> {
        self.shops.get(&domain.to_ascii_lowercase())
    }

    pub fn get_mut(&mut self, domain: &str) -> Option<&mut ShopState> {
        self.shops.get_mut(&domain.to_ascii_lowercase())
    }

    /// The domains of the shops, the default one first, then in creation order.
    pub fn domains(&self) -> impl Iterator<Item = &str> {
        self.shops.keys().map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.shops.len()
    }

    pub fn is_empty(&self) -> bool {
        self.shops.is_empty()
    }

    /// Creates a shop seeded from the same data: `test-1` (or `test-1.myshopify.com`) makes
    /// `test-1.myshopify.com`. An error when the name is not a valid shop name, or is taken.
    pub fn create(&mut self, name: &str) -> Result<&mut ShopState, String> {
        let domain = shop_domain(name)?;
        if self.shops.contains_key(&domain) {
            return Err(format!("the shop {domain} already exists"));
        }
        let mut shop = self.seed.clone();
        shop.rehost(&domain);
        let taken: Vec<u64> = self.shops.values().map(|shop| shop.id_offset).collect();
        shop.set_id_slot(id_slot(&domain, |slot| taken.contains(&(slot * ID_STRIDE))));
        Ok(self.shops.entry(domain).or_insert(shop))
    }

    /// A shop seeded from the same data under the domain of `name`, as [`Shops::create`] makes
    /// it, but not kept here: for a server that keeps each shop behind a lock of its own. It
    /// creates the ids of the default shop until it is given a slot of its own
    /// ([`ShopState::set_id_slot`]).
    pub fn new_shop(&self, name: &str) -> Result<ShopState, String> {
        let domain = shop_domain(name)?;
        let mut shop = self.seed.clone();
        if domain != self.seed.domain() {
            shop.rehost(&domain);
        }
        Ok(shop)
    }

    /// Puts a shop kept outside back to the seed, as [`Shops::reset`] does to those kept here:
    /// its domain and its event sequence stay.
    pub fn reset_shop(&self, shop: &mut ShopState) {
        shop.reset_from(&self.seed);
    }

    /// Forgets a shop other than the default one. Returns whether it existed.
    pub fn remove(&mut self, domain: &str) -> bool {
        let domain = domain.to_ascii_lowercase();
        domain != self.seed.domain() && self.shops.shift_remove(&domain).is_some()
    }

    /// Puts every shop back to the seed: what the Admin API changed is dropped, the shops
    /// created stay (seeded again), and the pending events are dropped.
    pub fn reset(&mut self) {
        let seed = &self.seed;
        for shop in self.shops.values_mut() {
            shop.reset_from(seed);
        }
    }

    /// Changes the seed, and every shop kept here, with what the server knows and the store data
    /// does not (the directory of the local theme): not a change of the Admin API
    /// ([`ShopState::amend_seed`]). A reseed starts from the store data again: amend it again.
    pub fn amend(&mut self, amend: impl Fn(&mut ShopState)) {
        self.seed.amend_seed(&amend);
        for shop in self.shops.values_mut() {
            shop.amend_seed(&amend);
        }
    }

    /// Seeds again from new store data (the data changed on disk), then resets every shop. The
    /// default shop follows `shop.permanent_domain` if it changed.
    pub fn reseed(&mut self, store: &Store, app: Option<&AdminApp>) {
        let seed = ShopState::seeded(store, app);
        let old_default = self.seed.domain().to_string();
        if seed.domain() != old_default
            && let Some(shop) = self.shops.shift_remove(&old_default)
        {
            let mut moved = shop;
            moved.domain = seed.domain().to_string();
            self.shops.insert(seed.domain().to_string(), moved);
            self.shops.move_index(self.shops.len() - 1, 0);
        }
        self.seed = seed;
        self.reset();
    }
}

/// The domain of a shop name: `test-1` → `test-1.myshopify.com`.
pub fn shop_domain(name: &str) -> Result<String, String> {
    let name = name.trim().to_ascii_lowercase();
    let handle = name.strip_suffix(".myshopify.com").unwrap_or(&name);
    let valid = !handle.is_empty()
        && handle.len() <= 60
        && handle
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        && !handle.starts_with('-')
        && !handle.ends_with('-');
    if valid {
        Ok(format!("{handle}.myshopify.com"))
    } else {
        Err(format!(
            "\"{name}\" is not a shop name: use lowercase letters, digits and hyphens, e.g. \"test-1\""
        ))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn record(value: Value) -> Record {
        match value {
            Value::Object(map) => map,
            _ => unreachable!(),
        }
    }

    /// Two shops never create the same id, a reset keeps a shop's ids, and two domains of the
    /// same slot get two.
    #[test]
    fn shops_create_ids_of_their_own() {
        let mut shops = Shops {
            seed: ShopState::new("seed.myshopify.com", Clock::System),
            shops: IndexMap::new(),
        };
        let default = shops.seed.clone().new_gid("Product");
        let one = shops.create("one").unwrap().new_gid("Product");
        let two = shops.create("two").unwrap().new_gid("Product");
        assert_ne!(one, two);
        assert_ne!(one, default);
        assert!(gid_number(&one) < 1 << 53, "{one}");
        shops.reset();
        assert_eq!(
            shops
                .get_mut("one.myshopify.com")
                .unwrap()
                .new_gid("Product"),
            one
        );
        let first = id_slot("a.myshopify.com", |_| false);
        assert_ne!(first, 0);
        assert_ne!(id_slot("a.myshopify.com", |slot| slot == first), first);
    }

    /// A test shop's ids are a number of its name alone: the order the shops are made in does
    /// not change them. `test-286` and `test-542` shared a slot when there were 89,999.
    #[test]
    fn a_shop_has_the_same_ids_whatever_shops_came_before() {
        let product = |names: &[&str]| {
            let mut shops = Shops {
                seed: ShopState::new("seed.myshopify.com", Clock::System),
                shops: IndexMap::new(),
            };
            names
                .iter()
                .map(|name| {
                    (
                        name.to_string(),
                        shops.create(name).unwrap().new_gid("Product"),
                    )
                })
                .collect::<HashMap<_, _>>()
        };
        let forward = product(&["test-286", "test-542"]);
        let backward = product(&["test-542", "test-286"]);
        assert_eq!(forward, backward);
        assert_ne!(forward["test-286"], forward["test-542"]);
        for id in forward.values() {
            let number = gid_number(id);
            assert_eq!(number.to_string().len(), 14, "{id}");
            assert!(number < 1 << 53, "{id}");
        }
        // No two of a thousand names share a slot.
        let slots: std::collections::HashSet<u64> = (0..1000)
            .map(|n| id_slot(&format!("test-{n}.myshopify.com"), |_| false))
            .collect();
        assert_eq!(slots.len(), 1000);
    }

    #[test]
    fn reads_the_days_of_the_shop_in_its_time_zone() {
        let now = DateTime::parse_from_rfc3339("2026-03-01T02:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let mut state = ShopState::new("a.myshopify.com", Clock::Frozen(now));
        assert_eq!(state.iana_time_zone(), None);
        assert_eq!(state.today().to_string(), "2026-03-01");
        let shop = state.insert(record(json!({
            "__typename": "Shop",
            "id": "gid://shopify/Shop/1",
            "ianaTimezone": "America/New_York",
        })));
        assert_eq!(state.time_zone(), chrono_tz::America::New_York);
        assert_eq!(state.today().to_string(), "2026-02-28");
        state.get_mut(&shop).unwrap()["ianaTimezone"] = json!("Mars/Olympus");
        assert_eq!(state.iana_time_zone(), None);
        assert_eq!(state.time_zone(), Tz::UTC);
    }

    #[test]
    fn reads_the_app_and_the_currency_of_the_shop() {
        let mut state = ShopState::new("a.myshopify.com", Clock::System);
        assert_eq!((state.app_gid(), state.app_id()), (None, 0));
        assert_eq!(state.currency(), "USD");
        state.insert(record(
            json!({"__typename": "App", "id": "gid://shopify/App/42"}),
        ));
        state.insert(record(json!({
            "__typename": "Shop",
            "id": "gid://shopify/Shop/1",
            "currencyCode": "EUR",
        })));
        assert_eq!(state.app_gid(), Some("gid://shopify/App/42"));
        assert_eq!(state.app_id(), 42);
        assert_eq!(state.currency(), "EUR");
    }

    #[test]
    fn adds_and_removes_keys_of_array_fields() {
        let mut state = ShopState::new("a.myshopify.com", Clock::System);
        let order = state.insert(record(json!({
            "__typename": "Order",
            "id": "gid://shopify/Order/1",
            "refunds": null,
        })));
        state.push_key(&order, "returns", "gid://shopify/Return/1");
        state.push_key(&order, "returns", "gid://shopify/Return/1");
        state.push_key(&order, "returns", "gid://shopify/Return/2");
        state.push_key(&order, "refunds", "gid://shopify/Refund/1");
        state.push_key("gid://shopify/Order/9", "returns", "gid://shopify/Return/1");
        let record = state.get(&order).unwrap();
        assert_eq!(
            record["returns"],
            json!(["gid://shopify/Return/1", "gid://shopify/Return/2"])
        );
        assert_eq!(record["refunds"], Value::Null);
        state.pull_key(&order, "returns", "gid://shopify/Return/1");
        state.pull_key(&order, "refunds", "gid://shopify/Refund/1");
        let record = state.get(&order).unwrap();
        assert_eq!(record["returns"], json!(["gid://shopify/Return/2"]));
        assert_eq!(record["refunds"], Value::Null);
    }

    #[test]
    fn reads_pointers_of_records() {
        let market = record(json!({
            "currencySettings": {"baseCurrency": {"currencyCode": "EUR"}},
            "status": "ACTIVE",
            "regions": [{"code": "FR"}],
        }));
        assert_eq!(
            market.pointer_str("/currencySettings/baseCurrency/currencyCode"),
            Some("EUR")
        );
        assert_eq!(market.pointer("/status"), Some(&json!("ACTIVE")));
        assert_eq!(market.pointer_str("/regions/0/code"), Some("FR"));
        assert_eq!(market.pointer_str("/regions"), None);
        assert_eq!(market.pointer("status"), None);
        assert_eq!(market.pointer("/missing/field"), None);
    }

    #[test]
    fn reads_gids() {
        assert_eq!(gid("Product", 7), "gid://shopify/Product/7");
        assert_eq!(parse_gid("gid://shopify/Product/7"), Some(("Product", 7)));
        assert_eq!(
            parse_gid("gid://shopify/ProductImage/3?product_id=7"),
            Some(("ProductImage", 3))
        );
        assert_eq!(parse_gid("gid://other/Product/7"), None);
        assert_eq!(parse_gid("gid://shopify/Product/x"), None);
        assert_eq!(gid_number("gid://shopify/Order/7"), 7);
        assert_eq!(
            gid_number("gid://shopify/MailingAddress/3?model_name=Address"),
            3
        );
        assert_eq!(gid_number("gid://shopify/Order/x"), 0);
        assert_eq!(gid_number(""), 0);
        assert_eq!(
            gid_type("gid://shopify/ShopifyFunction/a-b"),
            Some("ShopifyFunction")
        );
        assert_eq!(gid_type("fr"), None);
    }

    /// Two runs of the same data (two shops seeded alike) do not repeat event ids: a backend that
    /// remembers the events it processed would drop the second run's webhooks.
    #[test]
    fn event_ids_differ_between_runs_of_the_same_data() {
        let mut first = ShopState::new("a.myshopify.com", Clock::System);
        let mut second = ShopState::new("a.myshopify.com", Clock::System);
        let a = first
            .emit("products/update", "gid://shopify/Product/1")
            .id
            .clone();
        let b = second
            .emit("products/update", "gid://shopify/Product/1")
            .id
            .clone();
        assert_ne!(a, b);
        assert_eq!(a.len(), 36);
    }

    #[test]
    fn keeps_records_by_type_in_creation_order() {
        let mut state = ShopState::new("a.myshopify.com", Clock::System);
        state.insert(record(
            json!({"__typename": "Product", "id": "gid://shopify/Product/9"}),
        ));
        state.insert(record(
            json!({"__typename": "Product", "id": "gid://shopify/Product/3"}),
        ));
        state.insert(record(
            json!({"__typename": "Collection", "id": "gid://shopify/Collection/5"}),
        ));
        let ids: Vec<&str> = state.keys("Product").collect();
        assert_eq!(ids, ["gid://shopify/Product/9", "gid://shopify/Product/3"]);
        assert_eq!(state.count("Product"), 2);
        assert_eq!(state.all_of(&["Collection", "Product"]).count(), 3);
        // A new id is above every id of the type, and has 13 digits, the same every run.
        let first = first_id("Product");
        assert_eq!(first.to_string().len(), 13);
        assert_eq!(state.new_gid("Product"), gid("Product", first));
        assert_eq!(state.new_gid("Product"), gid("Product", first + 1));
        assert_eq!(state.new_gid("Order"), gid("Order", first_id("Order")));
        state.insert(record(
            json!({"__typename": "Product", "id": gid("Product", first + 10)}),
        ));
        assert_eq!(state.new_gid("Product"), gid("Product", first + 11));
        // A record without an id gets a new one.
        let new = state.insert(record(json!({"__typename": "Product", "title": "New"})));
        assert_eq!(new, gid("Product", first + 12));
        assert_eq!(state.get(&new).unwrap()["id"], json!(new));
        // Replacing keeps the position; removing forgets it.
        state.insert(record(
            json!({"__typename": "Product", "id": "gid://shopify/Product/9", "title": "Nine"}),
        ));
        assert_eq!(
            state.keys("Product").next(),
            Some("gid://shopify/Product/9")
        );
        assert!(state.remove("gid://shopify/Product/3").is_some());
        assert_eq!(state.count("Product"), 3);
        assert!(state.get("gid://shopify/Product/3").is_none());
    }

    #[test]
    fn discount_nodes_share_their_ids() {
        let mut state = ShopState::new("a.myshopify.com", Clock::System);
        let first = first_id("DiscountNode");
        state.insert(record(
            json!({"__typename": "DiscountCodeNode", "id": gid("DiscountCodeNode", first + 1)}),
        ));
        assert_eq!(
            state.new_gid("DiscountAutomaticNode"),
            gid("DiscountAutomaticNode", first + 2)
        );
    }

    #[test]
    fn touches_and_emits_at_the_frozen_clock() {
        let now = DateTime::parse_from_rfc3339("2026-03-01T10:00:00.5Z")
            .unwrap()
            .with_timezone(&Utc);
        let mut state = ShopState::new("a.myshopify.com", Clock::Frozen(now));
        let gid = state.insert(record(json!({
            "__typename": "Product", "id": "gid://shopify/Product/1",
            "title": "Hat", "updatedAt": "2024-01-01T00:00:00Z"
        })));
        assert!(state.touch(&gid));
        assert_eq!(
            state.get(&gid).unwrap()["updatedAt"],
            json!("2026-03-01T10:00:00Z")
        );
        assert!(!state.touch("gid://shopify/Product/2"));

        let first = state.emit("products/update", &gid).clone();
        assert_eq!(first.shop, "a.myshopify.com");
        assert_eq!(first.snapshot, None);
        let deleted = state.delete(&gid, "products/delete").unwrap();
        assert_eq!(deleted["title"], json!("Hat"));
        let events = state.take_events();
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].snapshot.as_ref().unwrap()["title"], json!("Hat"));
        assert_ne!(events[0].id, events[1].id);
        assert_eq!(events[0].id.len(), 36);
        assert!(state.take_events().is_empty());
    }

    #[test]
    fn tracks_what_changed_since_the_seed() {
        let mut state = ShopState::new("a.myshopify.com", Clock::System);
        let product = |id: u64, title: &str| {
            record(json!({"__typename": "Product", "id": gid("Product", id), "title": title}))
        };
        state.insert(product(1, "One"));
        state.insert(product(2, "Two"));
        state.insert(product(3, "Three"));
        state.insert(product(4, "Four"));
        // Before tracking starts, nothing counts.
        assert!(!state.touched());
        state.track_changes();
        assert!(!state.touched() && state.changes().is_empty());

        state.get_mut("gid://shopify/Product/1").unwrap()["title"] = json!("Uno");
        // Changed, then back to what it was: not a change.
        state.get_mut("gid://shopify/Product/2").unwrap()["title"] = json!("Dos");
        state.get_mut("gid://shopify/Product/2").unwrap()["title"] = json!("Two");
        // Read through `get_mut` without a change: not a change either.
        let _ = state.get_mut("gid://shopify/Product/4");
        state.remove("gid://shopify/Product/3");
        let created = state.insert(record(json!({"__typename": "Product", "title": "New"})));
        // Created then removed: nothing to say.
        let gone = state.insert(record(json!({"__typename": "Product", "title": "Gone"})));
        state.remove(&gone);

        assert!(state.touched());
        let changes: Vec<(&str, ChangeKind)> = state
            .changes()
            .iter()
            .map(|change| (change.key, change.kind))
            .collect();
        assert_eq!(
            changes,
            [
                ("gid://shopify/Product/1", ChangeKind::Changed),
                ("gid://shopify/Product/3", ChangeKind::Removed),
                (created.as_str(), ChangeKind::Inserted),
            ]
        );
        assert_eq!(
            state.original("gid://shopify/Product/1").unwrap()["title"],
            json!("One")
        );
        assert_eq!(
            state.original("gid://shopify/Product/3").unwrap()["title"],
            json!("Three")
        );
        assert_eq!(
            state.original("gid://shopify/Product/4").unwrap()["title"],
            json!("Four")
        );
        assert!(state.original(&created).is_none());
        assert!(state.changed("gid://shopify/Product/1"));
        assert!(!state.changed("gid://shopify/Product/2"));
        assert!(!state.changed("gid://shopify/Product/4"));

        // Reading leaves the revision as it is; any write moves it on.
        let revision = state.revision();
        let _ = state.get("gid://shopify/Product/1");
        let _ = state.changes();
        assert_eq!(state.revision(), revision);
        let _ = state.get_mut("gid://shopify/Product/4");
        assert!(state.revision() > revision);
    }

    #[test]
    fn a_rollback_puts_back_every_write_since_its_savepoint() {
        let mut state = ShopState::new("a.myshopify.com", Clock::System);
        for id in 1..=6 {
            state.insert(record(json!({
                "__typename": "Product", "id": gid("Product", id), "title": format!("P{id}"),
                "updatedAt": "2024-01-01T00:00:00Z"
            })));
        }
        state.insert(record(
            json!({"__typename": "Collection", "id": "gid://shopify/Collection/1"}),
        ));
        state.set_setting("taxRateBps", json!(2000));
        state.set_memo("kept", json!(1));
        state.put_blob("kept", Blob::new("a", "text/plain"));
        state.track_changes();
        state.get_mut("gid://shopify/Product/1").unwrap()["title"] = json!("Changed before");
        state.emit("products/update", "gid://shopify/Product/1");
        let before = state.picture();

        let savepoint = state.savepoint();
        // Every kind of write, some twice, in an order that moves positions.
        state.get_mut("gid://shopify/Product/2").unwrap()["title"] = json!("Two");
        state.get_mut("gid://shopify/Product/2").unwrap()["title"] = json!("Deux");
        state.touch("gid://shopify/Product/3");
        state.remove("gid://shopify/Product/4");
        state.delete("gid://shopify/Product/2", "products/delete");
        let created = state.insert(record(json!({"__typename": "Product", "title": "New"})));
        state.get_mut(&created).unwrap()["title"] = json!("Newer");
        state.insert(record(json!({
            "__typename": "Product", "id": "gid://shopify/Product/2", "title": "Back"
        })));
        state.insert(record(json!({
            "__typename": "Collection", "id": "gid://shopify/Product/5", "title": "Retyped"
        })));
        state.insert(record(
            json!({"__typename": "Order", "id": "gid://shopify/Order/40"}),
        ));
        state.new_gid("Customer");
        state.emit_with("customer.tags_added", &created, Record::new());
        state.set_setting("taxRateBps", json!(0));
        state.set_setting("new", json!(true));
        state.set_memo("kept", json!(2));
        state.set_memo("new", json!(3));
        state.put_blob("kept", Blob::new("b", "text/plain"));
        state.put_blob("new", Blob::new("c", "text/plain"));
        state.set_clock(Clock::Frozen(Utc::now()));
        // A nested savepoint kept, then one undone: the outer rollback undoes both.
        let inner = state.savepoint();
        state.get_mut("gid://shopify/Product/6").unwrap()["title"] = json!("Inner");
        state.remove("gid://shopify/Collection/1");
        state.release(inner);
        let inner = state.savepoint();
        let mid = state.picture();
        state.get_mut("gid://shopify/Product/6").unwrap()["title"] = json!("Undone");
        state.remove("gid://shopify/Product/1");
        state.rollback(inner);
        assert_eq!(state.picture(), mid, "the inner rollback");
        state.get_mut("gid://shopify/Product/6").unwrap()["title"] = json!("Again");
        assert_ne!(state.picture(), before);
        state.rollback(savepoint);

        assert_eq!(state.picture(), before);
        assert!(state.journal.is_none());
        // New ids start where they did, and the next event has the next sequence.
        assert_eq!(
            state.new_gid("Product"),
            gid("Product", first_id("Product"))
        );
        assert_eq!(state.changes().len(), 1);
    }

    #[test]
    fn a_released_savepoint_keeps_the_writes() {
        let mut state = ShopState::new("a.myshopify.com", Clock::System);
        state.insert(record(
            json!({"__typename": "Product", "id": "gid://shopify/Product/1", "title": "One"}),
        ));
        let savepoint = state.savepoint();
        state.get_mut("gid://shopify/Product/1").unwrap()["title"] = json!("Kept");
        state.emit("products/update", "gid://shopify/Product/1");
        state.release(savepoint);
        assert!(state.journal.is_none());
        assert_eq!(
            state.get("gid://shopify/Product/1").unwrap()["title"],
            json!("Kept")
        );
        assert_eq!(state.events().len(), 1);
    }

    #[test]
    fn a_shop_starts_without_changes_and_a_reset_forgets_them() {
        let store = lsf_core::store::load::load(
            &lsf_core::store::load::DataSource::Demo,
            &lsf_core::store::load::LoadOptions::default(),
        )
        .0;
        let mut shops = Shops::new(&store, None);
        let shop = shops.default_shop_mut().unwrap();
        assert!(!shop.touched());
        let product = shop.keys("Product").next().unwrap().to_string();
        shop.get_mut(&product).unwrap()["title"] = json!("Changed");
        assert_eq!(shop.changes().len(), 1);
        // A shop made from the seed is moved to its domain without a change.
        let other = shops.create("test-1").unwrap();
        assert!(other.changes().is_empty());
        assert!(other.index_in_step());
        shops.reset();
        assert!(!shops.default_shop().unwrap().touched());
        assert!(shops.default_shop().unwrap().index_in_step());
    }

    /// The index finds what reading every record finds, through every kind of write: a record
    /// added, replaced, changed in place (found by its new value before any other write),
    /// retyped, removed, and all of it undone.
    #[test]
    fn the_index_follows_every_write() {
        let mut state = ShopState::new("a.myshopify.com", Clock::System);
        let product = |id: u64, handle: &str| {
            record(json!({"__typename": "Product", "id": gid("Product", id), "handle": handle}))
        };
        let order = |id: u64, number: u64| {
            record(json!({"__typename": "Order", "id": gid("Order", id), "number": number}))
        };
        let (one, two, three) = (gid("Product", 1), gid("Product", 2), gid("Product", 3));
        state.insert(product(1, "hat"));
        state.insert(product(2, "hat"));
        state.insert(product(3, "scarf"));
        // Two records with one handle: in creation order.
        assert_eq!(state.with_handle("Product", "hat", None), [&one, &two]);
        state.get_mut(&one).unwrap()["handle"] = json!("cap");
        assert_eq!(state.with_handle("Product", "hat", None), [&two]);
        assert_eq!(state.with_handle("Product", "cap", None), [&one]);
        assert!(state.handle_taken("Product", "cap", None, None));
        assert!(!state.handle_taken("Product", "cap", None, Some(&one)));
        let free = |state: &ShopState, base: &str| {
            free_handle(base, |handle| {
                state.handle_taken("Product", handle, None, None)
            })
        };
        assert_eq!(free(&state, "hat"), "hat-1");
        state.insert(product(4, "hat-1"));
        assert_eq!(free(&state, "hat"), "hat-2");
        assert_eq!(free(&state, "boots"), "boots");

        state.insert(order(1, 1001));
        state.insert(order(2, 1003));
        assert_eq!(state.max_number("Order", "number"), Some(1003));
        state.get_mut(&gid("Order", 1)).unwrap()["number"] = json!(1007);
        assert_eq!(state.max_number("Order", "number"), Some(1007));
        assert_eq!(
            state.with_number("Order", "number", 1007),
            [gid("Order", 1)]
        );
        // The highest gone, the next highest is.
        state.remove(&gid("Order", 1));
        assert_eq!(state.max_number("Order", "number"), Some(1003));
        assert!(state.index_in_step());

        let before = state.picture();
        let savepoint = state.savepoint();
        state.insert(order(3, 1010));
        state.get_mut(&gid("Order", 2)).unwrap()["number"] = json!(1020);
        state.get_mut(&three).unwrap()["handle"] = json!("hat");
        state.remove(&two);
        state.insert(record(
            json!({"__typename": "Collection", "id": one, "handle": "hat"}),
        ));
        state.insert(product(4, "gloves"));
        // Changed in place last: out of the index when the rollback starts.
        state.get_mut(&three).unwrap()["handle"] = json!("mittens");
        assert_eq!(state.max_number("Order", "number"), Some(1020));
        assert_eq!(state.with_handle("Collection", "hat", None), [&one]);
        assert!(state.index_in_step());
        state.rollback(savepoint);
        assert_eq!(state.picture(), before);
        assert!(state.index_in_step());
        assert_eq!(state.max_number("Order", "number"), Some(1003));
        assert_eq!(state.with_handle("Product", "hat", None), [&two]);
        assert!(state.with_handle("Collection", "hat", None).is_empty());

        // A scope, and a field the index does not keep, read record by record alike.
        let article = |id: u64, blog: &str| {
            record(
                json!({"__typename": "Article", "id": gid("Article", id), "handle": "news", "blog": blog}),
            )
        };
        state.insert(article(1, "gid://shopify/Blog/1"));
        state.insert(article(2, "gid://shopify/Blog/2"));
        assert_eq!(
            state.with_handle("Article", "news", Some(("blog", "gid://shopify/Blog/2"))),
            [gid("Article", 2)]
        );
        assert!(!state.handle_taken(
            "Article",
            "news",
            Some(("blog", "gid://shopify/Blog/3")),
            None
        ));
        state.insert(record(
            json!({"__typename": "Menu", "id": gid("Menu", 1), "handle": "main"}),
        ));
        assert_eq!(state.with_handle("Menu", "main", None), [gid("Menu", 1)]);
        assert_eq!(state.max_number("Menu", "number"), None);
        assert!(state.index_in_step());
    }

    #[test]
    fn lists_the_records_of_several_types_in_creation_order() {
        let mut state = ShopState::new("a.myshopify.com", Clock::System);
        for (type_name, id) in [("A", 1), ("B", 2), ("A", 3), ("C", 4), ("B", 5)] {
            state.insert(record(
                json!({"__typename": type_name, "id": gid(type_name, id)}),
            ));
        }
        // Retyped in place: it keeps its place among every record.
        state.insert(record(
            json!({"__typename": "B", "id": "gid://shopify/A/1"}),
        ));
        assert_eq!(
            state.keys_of(&["B", "A", "B"]),
            [
                "gid://shopify/A/1",
                "gid://shopify/B/2",
                "gid://shopify/A/3",
                "gid://shopify/B/5"
            ]
        );
        assert_eq!(state.all_of(&["C"]).count(), 1);
    }

    #[test]
    fn names_shops() {
        assert_eq!(shop_domain("test-1").unwrap(), "test-1.myshopify.com");
        assert_eq!(
            shop_domain("Test-1.myshopify.com").unwrap(),
            "test-1.myshopify.com"
        );
        assert!(shop_domain("").is_err());
        assert!(shop_domain("a b").is_err());
        assert!(shop_domain("other.example.com").is_err());
    }
}
