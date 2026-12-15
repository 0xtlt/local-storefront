//! `metafields`, `metafield`, `metaobjects` and `metaobject`.

use std::any::Any;
use std::borrow::Cow;
use std::cell::Cell;
use std::sync::Arc;

use indexmap::IndexMap;
use lsf_core::store::metafield_references::Referenced;
use lsf_core::store::{Image, Media, MediaKind, MediaSource, Metafield, Metafields, Metaobject};
use lsf_core::util::stable_id;
use lsf_liquid::{Object, Value};
use serde_json::Value as Json;

use super::color::ColorDrop;
use super::localization::currency_value;
use super::media::{ImageDrop, MediaDrop};
use super::{EmptyDrop, PaginatedList, SiteRef, hash, json_not_allowed};
use crate::render::cost;

/// `resource.metafields`: namespaces of metafields.
pub struct MetafieldsDrop {
    site: SiteRef,
    metafields: Metafields,
    /// Tells the resource from the others, for what a profile charges: where its
    /// metafields are in the store.
    owner: usize,
}

impl MetafieldsDrop {
    pub fn value(site: &SiteRef, metafields: &Metafields) -> Value {
        Value::object(MetafieldsDrop {
            site: site.clone(),
            metafields: metafields.clone(),
            owner: std::ptr::from_ref(metafields) as usize,
        })
    }
}

impl Object for MetafieldsDrop {
    fn type_name(&self) -> &str {
        "metafields"
    }

    fn get(&self, key: &str) -> Option<Value> {
        let Some(fields) = self.metafields.get(key) else {
            // Asking for a metafield that is not there is a lookup all the same.
            cost::loaded(cost::METAFIELD, (self.owner, key, ""));
            // A namespace the resource does not have is Shopify's `empty` object.
            return (!matches!(key, "size" | "first" | "last"))
                .then(|| EmptyDrop::value(EmptyDrop::NONE));
        };
        Some(Value::object(FieldsDrop {
            site: self.site.clone(),
            fields: fields.clone(),
            kind: "metafield_namespace",
            namespace: Some((self.owner, key.to_string())),
        }))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// A set of named metafields: a metafield namespace, or the fields of a metaobject.
struct FieldsDrop {
    site: SiteRef,
    fields: IndexMap<String, Metafield>,
    kind: &'static str,
    /// For a namespace of metafields: the resource it belongs to and its name. Each of its
    /// metafields is loaded when it is read, unlike the fields of a metaobject.
    namespace: Option<(usize, String)>,
}

impl FieldsDrop {
    fn read(&self, key: &str) {
        if let Some((owner, namespace)) = &self.namespace {
            cost::loaded(cost::METAFIELD, (owner, namespace, key));
        }
    }

    /// `namespace.key`.
    fn name(&self, key: &str) -> String {
        match &self.namespace {
            Some((_, namespace)) => format!("{namespace}.{key}"),
            None => key.to_string(),
        }
    }
}

impl Object for FieldsDrop {
    fn type_name(&self) -> &str {
        self.kind
    }

    fn get(&self, key: &str) -> Option<Value> {
        // Whether the metafield is there or not: it is looked for.
        self.read(key);
        self.fields
            .get(key)
            .map(|field| MetafieldDrop::value(&self.site, field, self.name(key)))
    }

    /// `{{ product.metafields.custom | json }}`: the value of each metafield, by key, as
    /// Shopify gives them.
    fn to_json(&self) -> Json {
        values_json(
            self.fields.keys().map(|key| {
                self.read(key);
                (key.as_str(), self.fields.get(key).map(Cow::Borrowed))
            }),
            &self.site,
            |key| self.name(key),
        )
    }

    /// Iterating yields `[key, metafield]` pairs, like a hash.
    fn items(&self) -> Option<Arc<Vec<Value>>> {
        Some(Arc::new(
            self.fields
                .iter()
                .map(|(key, field)| {
                    self.read(key);
                    Value::array(vec![
                        Value::from(key),
                        MetafieldDrop::value(&self.site, field, self.name(key)),
                    ])
                })
                .collect(),
        ))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

pub struct MetafieldDrop {
    pub site: SiteRef,
    pub field: Metafield,
    /// Where it is, `namespace.key` or `<type>/<handle>.key`: with its value, it names the page
    /// parameter of a list of references.
    pub name: String,
}

impl MetafieldDrop {
    pub fn value(site: &SiteRef, field: &Metafield, name: String) -> Value {
        Value::object(MetafieldDrop {
            site: site.clone(),
            field: field.clone(),
            name,
        })
    }

    pub fn is_list(&self) -> bool {
        self.field.kind.starts_with("list.")
    }

    /// The type of the items for list metafields, the type itself otherwise.
    pub fn base_kind(&self) -> &str {
        self.field
            .kind
            .strip_prefix("list.")
            .unwrap_or(&self.field.kind)
    }

    pub fn typed_value(&self) -> Value {
        if self.is_list() {
            let items: Vec<Value> = self
                .field
                .value
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .map(|item| typed(&self.site, self.base_kind(), item))
                        .collect()
                })
                .unwrap_or_default();
            // A list of products or of metaobjects is one of Shopify's list drops, which
            // `paginate` pages with a parameter of its own; the other lists are arrays, as on
            // Shopify.
            let key = || format!("{}\0{}", self.name, self.field.value);
            match self.base_kind() {
                "product_reference" => {
                    PaginatedList::paged_list_drop(&self.site, "product_list", &key(), items)
                }
                "metaobject_reference" => {
                    PaginatedList::paged_list_drop(&self.site, "metaobject_list", &key(), items)
                }
                _ => Value::array(items),
            }
        } else {
            typed(&self.site, &self.field.kind, &self.field.value)
        }
    }

    /// The value the metafield stands for when it is used without `.value`: in `if`, `==`,
    /// `>`, math and date filters, `size`, and as the property of `sort`, `where` and `sum`.
    /// Only the types whose value is a text, a number, a boolean or a date; a reference, a
    /// list or a JSON value stays the metafield.
    fn scalar(&self) -> Option<Value> {
        if !matches!(
            self.field.kind.as_str(),
            "single_line_text_field"
                | "multi_line_text_field"
                | "url"
                | "id"
                | "number_integer"
                | "string"
                | "integer"
                | "number_decimal"
                | "boolean"
                | "date"
                | "date_time"
        ) {
            return None;
        }
        let value = self.typed_value();
        // A decimal stands for its number.
        match value.to_liquid_value() {
            value @ (Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Str(_)) => {
                Some(value)
            }
            _ => None,
        }
    }
}

/// A file reference: an image or a video when the extension says so.
fn file_value(site: &SiteRef, src: &str) -> Value {
    let extension = src.rsplit('.').next().unwrap_or_default().to_lowercase();
    if matches!(
        extension.as_str(),
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "avif" | "svg" | "bmp"
    ) {
        return ImageDrop::value(site, &image_from_src(site, src));
    }
    if matches!(extension.as_str(), "mp4" | "mov" | "webm" | "m4v") {
        return MediaDrop::value(site, &video_from_src(site, src), None);
    }
    hash([
        ("url", Value::from(crate::urls::file_url(site, src))),
        ("media_type", Value::str("generic_file")),
        ("id", Value::Int(stable_id("file", src) as i64)),
        ("alt", Value::empty_string()),
        ("preview_image", Value::Nil),
    ])
}

/// An image known only by its path in `files/`, with the metadata declared for that file. Its
/// size is the file's when it exists, as a product image's is, else the declared one, else
/// 1200 × 1200.
pub fn image_from_src(site: &SiteRef, src: &str) -> Image {
    let meta = site.store.files.get(src);
    let read = site.store.file_sizes.get(src);
    Image {
        id: stable_id("image", src),
        src: src.to_string(),
        alt: meta.map(|meta| meta.alt.clone()).unwrap_or_default(),
        width: read
            .map(|(width, _)| *width)
            .or(meta.and_then(|meta| meta.width))
            .unwrap_or(1200),
        height: read
            .map(|(_, height)| *height)
            .or(meta.and_then(|meta| meta.height))
            .unwrap_or(1200),
        focal_point: meta.and_then(|meta| meta.focal_point),
    }
}

/// A video known only by its path in `files/`. Its poster is the `.jpg` of the same name, and
/// its size the one declared for that file (1920×1080 otherwise).
pub fn video_from_src(site: &SiteRef, src: &str) -> Media {
    let meta = site.store.files.get(src);
    let width = meta.and_then(|meta| meta.width).unwrap_or(1920);
    let height = meta.and_then(|meta| meta.height).unwrap_or(1080);
    let (stem, extension) = src.rsplit_once('.').unwrap_or((src, "mp4"));
    // Shopify turns every uploaded video into an MP4, and says so in `<source type>`: a
    // `.mov` labelled `video/quicktime` would not play in Chrome or Firefox.
    let extension = match extension.to_lowercase().as_str() {
        "mov" | "m4v" => "mp4".to_string(),
        other => other.to_string(),
    };
    let mime_type = format!("video/{extension}");
    Media {
        id: stable_id("video", src),
        position: 1,
        alt: meta.map(|meta| meta.alt.clone()).unwrap_or_default(),
        preview: Some(image_from_src(site, &format!("{stem}.jpg"))),
        kind: MediaKind::Video {
            sources: vec![MediaSource {
                url: src.to_string(),
                mime_type,
                format: extension,
                width,
                height,
            }],
            duration: 0,
        },
        aspect_ratio: if height == 0 {
            16.0 / 9.0
        } else {
            f64::from(width) / f64::from(height)
        },
    }
}

/// The metafield types whose value is a measurement: a number and its unit.
pub fn is_measurement(kind: &str) -> bool {
    lsf_core::store::metafield_types::is_measurement(kind)
}

/// An article named `blog/article`, or by its handle alone when only one blog has it: a
/// handle that several blogs have names none of them.
/// What a reference names, as `validate` resolves it ([`Store::metafield_reference`]): a
/// handle, `blog/article`, `type/handle`, a SKU or a variant id, or a GID. `nil` when it names
/// nothing.
///
/// [`Store::metafield_reference`]: lsf_core::store::Store::metafield_reference
fn reference_value(site: &SiteRef, kind: &str, value: &Json) -> Value {
    let Some(found) = site.store.metafield_reference(kind, value) else {
        return Value::Nil;
    };
    match found {
        Referenced::Product(index) => super::product::ProductDrop::value(site, index),
        Referenced::Variant(product, variant) => {
            super::product::VariantDrop::value(site, product, variant)
        }
        Referenced::Collection(index) => super::collection::CollectionDrop::value(site, index),
        Referenced::Page(index) => super::content::PageDrop::value(site, index),
        Referenced::Article(blog, article) => {
            super::content::ArticleDrop::value(site, blog, article)
        }
        Referenced::Metaobject(index) => {
            MetaobjectDrop::value(site, &site.store.metaobjects[index])
        }
    }
}

/// A `money` metafield: prints and computes as cents, as on Shopify, and has a currency.
pub struct MoneyDrop {
    pub cents: i64,
    pub currency: String,
}

impl Object for MoneyDrop {
    fn type_name(&self) -> &str {
        "money"
    }

    fn get(&self, key: &str) -> Option<Value> {
        match key {
            "currency" => Some(currency_value(&self.currency)),
            _ => None,
        }
    }

    fn to_value(&self) -> Option<Value> {
        Some(Value::Int(self.cents))
    }

    fn render(&self) -> Cow<'_, str> {
        Cow::Owned(self.cents.to_string())
    }

    fn to_json(&self) -> Json {
        Json::from(self.cents)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// A money value as the visitor sees it: in the currency prices are in, at the market's rate,
/// when it is in the shop's currency, as Shopify gives a `money` "in the customer's local
/// (presentment) currency". An amount in another currency has no rate to convert it with.
fn presented_money(site: &SiteRef, cents: i64, currency: String) -> MoneyDrop {
    match &site.store.presentment {
        Some(presentment) if currency.eq_ignore_ascii_case(&site.store.shop.currency) => {
            MoneyDrop {
                cents: presentment.rate.convert(cents, &presentment.currency),
                currency: presentment.currency.clone(),
            }
        }
        _ => MoneyDrop { cents, currency },
    }
}

fn typed(site: &SiteRef, kind: &str, value: &Json) -> Value {
    let text = || value.as_str().unwrap_or_default();
    match kind {
        "number_integer" | "integer" => value
            .as_i64()
            .map_or_else(|| Value::from(value), Value::Int),
        "number_decimal" => match value {
            Json::String(text) => text
                .parse::<f64>()
                .map_or_else(|_| Value::from(value), Decimal::value),
            Json::Number(number) if number.is_f64() => number
                .as_f64()
                .map_or_else(|| Value::from(value), Decimal::value),
            other => Value::from(other),
        },
        // A value `validate` refuses is shown as it is written, not as `false`.
        "boolean" => value
            .as_bool()
            .map_or_else(|| Value::from(value), Value::Bool),
        // "A date string. To format the string, use the date filter."
        // (https://shopify.dev/docs/api/liquid/objects/metafield): the value as it is stored.
        "date" => Value::from(value),
        "date_time" => match value {
            Json::String(text) => Value::from(date_time_text(text)),
            other => Value::from(other),
        },
        "money" => match value {
            Json::Object(map) => {
                let cents = map
                    .get("amount")
                    .and_then(|amount| match amount {
                        Json::String(text) => {
                            lsf_core::store::model::Money::Decimal(text.clone()).cents()
                        }
                        Json::Number(number) => number
                            .as_f64()
                            .map(|amount| (amount * 100.0).round() as i64),
                        _ => None,
                    })
                    .unwrap_or(0);
                // The currency written with the amount, else the shop's.
                let currency = map
                    .get("currency_code")
                    .and_then(Json::as_str)
                    .filter(|code| !code.is_empty())
                    .map_or_else(|| site.store.shop.currency.clone(), str::to_uppercase);
                Value::object(presented_money(site, cents, currency))
            }
            other => Value::from(other),
        },
        "color" => ColorDrop::parse(text()).unwrap_or_else(|| Value::from(value)),
        // Strings, as Shopify gives them: `{"rating": "4.5", "scale_max": "5.0", "scale_min":
        // "0.0"}` in its Liquid reference. `(1..rating.scale_max)` takes the string "5.0"; it
        // raises "invalid integer" on the number 5.0, here as on Shopify.
        // Shopify's `rating` object prints its rating (`3.5`).
        "rating" => {
            let rating = text_of_number(value.get("value"));
            PrintedDrop::value(
                "rating",
                rating.to_str().into_owned(),
                hash([
                    ("rating", rating),
                    ("scale_max", text_of_number(value.get("scale_max"))),
                    ("scale_min", text_of_number(value.get("scale_min"))),
                ]),
            )
        }
        // Shopify's `measurement` object, with a decimal `value` (`500.0`) and the unit Liquid
        // gives (`mL`): it prints both, as `metafield_text` does (`1.5 cm`).
        kind if is_measurement(kind) => {
            let number = decimal(value.get("value"));
            let unit = liquid_unit(
                kind,
                value.get("unit").and_then(Json::as_str).unwrap_or_default(),
            );
            PrintedDrop::value(
                "measurement",
                format!("{} {unit}", measure(&number)),
                hash([
                    ("type", Value::str(kind)),
                    ("value", number),
                    ("unit", Value::from(unit)),
                ]),
            )
        }
        "product_reference"
        | "collection_reference"
        | "page_reference"
        | "article_reference"
        | "variant_reference"
        | "metaobject_reference"
        | "mixed_reference" => reference_value(site, kind, value),
        "file_reference" => file_value(site, text()),
        "rich_text_field" if value.is_object() => Value::object(RichText {
            tree: Value::from(value),
            raw: value.clone(),
        }),
        _ => Value::from(value),
    }
}

/// A `date_time` as Shopify stores it: as it is written, with `+00:00` when it has no offset,
/// since a `date_time` "Defaults to Greenwich Mean Time (GMT)"
/// (https://shopify.dev/docs/apps/build/metafields/list-of-data-types).
fn date_time_text(text: &str) -> String {
    let local = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S").is_ok()
        || chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f").is_ok();
    if local {
        format!("{text}+00:00")
    } else {
        text.to_string()
    }
}

thread_local! {
    /// How many metaobjects deep `| json` is: an entry that references itself, directly or
    /// not, stops there.
    static JSON_DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// The JSON of named values, sorted by key, as Shopify gives a metaobject's fields and a
/// namespace's metafields: `{"answer": ..., "order": 2, "question": "Can I return an item?"}`.
fn values_json<'a>(
    fields: impl Iterator<Item = (&'a str, Option<Cow<'a, Metafield>>)>,
    site: &SiteRef,
    name: impl Fn(&str) -> String,
) -> Json {
    let depth = JSON_DEPTH.with(Cell::get);
    if depth >= 4 {
        return Json::Null;
    }
    JSON_DEPTH.with(|cell| cell.set(depth + 1));
    let mut values: Vec<(String, Json)> = fields
        .filter_map(|(key, field)| {
            let drop = MetafieldDrop {
                site: site.clone(),
                field: field?.into_owned(),
                name: name(key),
            };
            Some((key.to_string(), drop.typed_value().to_json()))
        })
        .collect();
    JSON_DEPTH.with(|cell| cell.set(depth));
    values.sort_by(|(a, _), (b, _)| a.cmp(b));
    Json::Object(values.into_iter().collect())
}

/// The value of a `number_decimal`: a number, which `| json` gives as a string, as Shopify
/// gives its decimals (`"1.5"`).
struct Decimal(f64);

impl Decimal {
    fn value(number: f64) -> Value {
        Value::object(Decimal(number))
    }
}

impl Object for Decimal {
    fn type_name(&self) -> &str {
        "number"
    }

    fn to_value(&self) -> Option<Value> {
        Some(Value::Float(self.0))
    }

    fn to_json(&self) -> Json {
        Json::String(lsf_liquid::number::float_to_s(self.0))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// The value of a `rich_text_field`: its tree, whose `| json` HTML-escapes the text, as
/// Shopify's does (`"Care &amp; use"`).
struct RichText {
    tree: Value,
    raw: Json,
}

impl Object for RichText {
    fn type_name(&self) -> &str {
        "rich_text"
    }

    fn get(&self, key: &str) -> Option<Value> {
        Some(self.tree.get(key)).filter(|value| !value.is_nil())
    }

    fn items(&self) -> Option<Arc<Vec<Value>>> {
        self.tree.items()
    }

    fn size(&self) -> Option<usize> {
        self.tree.size()
    }

    fn render(&self) -> Cow<'_, str> {
        Cow::Owned(self.tree.to_str().into_owned())
    }

    fn to_json(&self) -> Json {
        fn escaped(node: &Json) -> Json {
            match node {
                Json::Object(map) => {
                    let text = map.get("type").and_then(Json::as_str) == Some("text");
                    Json::Object(
                        map.iter()
                            .map(|(key, value)| match (text, key.as_str(), value) {
                                (true, "value", Json::String(text)) => (
                                    key.clone(),
                                    Json::String(lsf_liquid::filters::escape_html(text)),
                                ),
                                _ => (key.clone(), escaped(value)),
                            })
                            .collect(),
                    )
                }
                Json::Array(items) => Json::Array(items.iter().map(escaped).collect()),
                other => other.clone(),
            }
        }
        escaped(&self.raw)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// An object Shopify does not serialise, such as `metaobject.system`: `| json` refuses it.
struct RefusesJson {
    inner: Value,
}

impl RefusesJson {
    fn value(inner: Value) -> Value {
        Value::object(RefusesJson { inner })
    }
}

impl Object for RefusesJson {
    fn type_name(&self) -> &str {
        "metaobject_system"
    }

    fn get(&self, key: &str) -> Option<Value> {
        Some(self.inner.get(key)).filter(|value| !value.is_nil())
    }

    fn items(&self) -> Option<Arc<Vec<Value>>> {
        self.inner.items()
    }

    fn render(&self) -> Cow<'_, str> {
        Cow::Owned(self.inner.to_str().into_owned())
    }

    fn to_json(&self) -> Json {
        json_not_allowed()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// A number of the store data as text: a string as it is, a number as it is written.
fn text_of_number(value: Option<&Json>) -> Value {
    match value {
        Some(Json::Number(number)) => Value::from(number.to_string()),
        Some(other) => Value::from(other),
        None => Value::Nil,
    }
}

/// The number of a measurement: a decimal, as on Shopify, where `500` is `500.0`.
fn decimal(value: Option<&Json>) -> Value {
    match value {
        Some(Json::String(text)) => text
            .parse::<f64>()
            .map_or_else(|_| Value::from(text), Value::Float),
        Some(Json::Number(number)) => number
            .as_f64()
            .map_or_else(|| Value::from(number.to_string()), Value::Float),
        Some(other) => Value::from(other),
        None => Value::Nil,
    }
}

/// The unit of a measurement as Shopify's Liquid gives it: `kg` and `cm` for `kilograms` and
/// `centimeters`, `mL`, `cL` and `gal` for `milliliters` (`ml`), `centiliters` (`cl`) and
/// `us_gallons` (`us_gal`), as a store prints them. Another unit is given as it is written.
pub fn liquid_unit(kind: &str, unit: &str) -> String {
    let lower = unit.to_ascii_lowercase();
    let short = match (kind, lower.as_str()) {
        ("weight", "grams" | "g") => "g",
        ("weight", "kilograms" | "kg") => "kg",
        ("weight", "ounces" | "oz") => "oz",
        ("weight", "pounds" | "lb") => "lb",
        ("dimension", "millimeters" | "mm") => "mm",
        ("dimension", "centimeters" | "cm") => "cm",
        ("dimension", "meters" | "m") => "m",
        ("dimension", "inches" | "in") => "in",
        ("dimension", "feet" | "ft") => "ft",
        ("dimension", "yards" | "yd") => "yd",
        ("volume", "milliliters" | "ml") => "mL",
        ("volume", "centiliters" | "cl") => "cL",
        ("volume", "us_gallons" | "us_gal") => "gal",
        _ => return unit.to_string(),
    };
    short.to_string()
}

/// The number of a measurement as Shopify prints it: two decimals at most, without trailing
/// zeros (<https://shopify.dev/docs/api/liquid/filters/metafield_text>).
pub fn measure(value: &Value) -> String {
    match value {
        Value::Float(f) => compact(&Value::Float((f * 100.0).round() / 100.0)),
        other => compact(other),
    }
}

/// A number without a trailing `.0`.
pub fn compact(value: &Value) -> String {
    match value {
        Value::Float(f) => {
            let text = lsf_liquid::number::float_to_s(*f);
            text.strip_suffix(".0").map(str::to_string).unwrap_or(text)
        }
        other => other.to_str().into_owned(),
    }
}

/// An object of Shopify's Liquid that has properties and prints as a text of its own: a
/// `measurement` prints `1.5 cm`, a `rating` `3.5`. `| json` refuses it, as a store does: the
/// JSON form of a rating in Shopify's reference is the stored value's, not the Liquid object's
/// (observed on a development store, #315).
struct PrintedDrop {
    kind: &'static str,
    text: String,
    fields: Value,
}

impl PrintedDrop {
    fn value(kind: &'static str, text: String, fields: Value) -> Value {
        Value::object(PrintedDrop { kind, text, fields })
    }
}

impl Object for PrintedDrop {
    fn type_name(&self) -> &str {
        self.kind
    }

    fn get(&self, key: &str) -> Option<Value> {
        self.fields.as_hash()?.get(key).cloned()
    }

    fn render(&self) -> Cow<'_, str> {
        Cow::Borrowed(&self.text)
    }

    fn to_json(&self) -> Json {
        json_not_allowed()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl Object for MetafieldDrop {
    fn type_name(&self) -> &str {
        "metafield"
    }

    fn get(&self, key: &str) -> Option<Value> {
        Some(match key {
            "value" => self.typed_value(),
            "type" => Value::from(&self.field.kind),
            "list?" => Value::Bool(self.is_list()),
            _ => return None,
        })
    }

    fn to_value(&self) -> Option<Value> {
        self.scalar()
    }

    /// `{{ metafield | size }}`: the size of its value (the length of a text).
    fn size(&self) -> Option<usize> {
        self.scalar()?.size()
    }

    /// Printing a metafield prints its value, as Shopify still does for legacy themes.
    fn render(&self) -> Cow<'_, str> {
        Cow::Owned(self.typed_value().to_str().into_owned())
    }

    /// Shopify refuses `| json` of a metafield: `{{ m.value | json }}` gives its value. Only
    /// the deprecated types, which "return the metafield value directly", give it.
    fn to_json(&self) -> Json {
        match self.field.kind.as_str() {
            "string" | "integer" | "json_string" => self.typed_value().to_json(),
            _ => json_not_allowed(),
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

pub struct MetaobjectDrop {
    site: SiteRef,
    entry: Metaobject,
}

impl MetaobjectDrop {
    pub fn value(site: &SiteRef, entry: &Metaobject) -> Value {
        cost::loaded(cost::METAOBJECT, (&entry.kind, &entry.handle));
        Value::object(MetaobjectDrop {
            site: site.clone(),
            entry: entry.clone(),
        })
    }
}

impl Object for MetaobjectDrop {
    fn type_name(&self) -> &str {
        "metaobject"
    }

    fn get(&self, key: &str) -> Option<Value> {
        if key == "system" {
            return Some(RefusesJson::value(hash([
                ("type", Value::from(&self.entry.kind)),
                ("handle", Value::from(&self.entry.handle)),
                (
                    "id",
                    Value::Int(stable_id(
                        "metaobject",
                        &format!("{}/{}", self.entry.kind, self.entry.handle),
                    ) as i64),
                ),
                // Only the types that have pages (`templates/metaobject/<type>.json`) have an URL.
                (
                    "url",
                    if crate::render::routes::has_metaobject_page(
                        &self.site.theme,
                        &self.entry.kind,
                    ) {
                        Value::from(
                            self.site
                                .request
                                .localized(&self.site.store.metaobject_path(&self.entry)),
                        )
                    } else {
                        Value::Nil
                    },
                ),
            ])));
        }
        // On a localized route (`/fr/...`), a field shows its translation when it has one.
        self.entry
            .field_in(key, &self.site.request.locale)
            .map(|field| {
                let name = format!("{}/{}.{key}", self.entry.kind, self.entry.handle);
                MetafieldDrop::value(&self.site, &field, name)
            })
    }

    /// `{{ entry | json }}`: the value of each field, by key, as Shopify gives them.
    fn to_json(&self) -> Json {
        let locale = &self.site.request.locale;
        values_json(
            self.entry
                .fields
                .keys()
                .map(|key| (key.as_str(), self.entry.field_in(key, locale))),
            &self.site,
            |key| format!("{}/{}.{key}", self.entry.kind, self.entry.handle),
        )
    }

    fn identity(&self) -> Option<String> {
        Some(format!(
            "metaobject:{}/{}",
            self.entry.kind, self.entry.handle
        ))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Whether an entry is the one a storefront names by type, and by handle with `handle`: in any
/// case (`metaobjects.FAQ['ONE']`, `/pages/faq/ONE`), as Shopify finds it.
pub fn is_named(entry: &Metaobject, kind: &str, handle: Option<&str>) -> bool {
    (entry.is_of(kind) || entry.kind.eq_ignore_ascii_case(kind))
        && handle.is_none_or(|handle| entry.handle.eq_ignore_ascii_case(handle))
}

/// The global `metaobjects`: `metaobjects.<type>.<handle>` and `metaobjects.<type>.values`.
pub struct MetaobjectsDrop {
    pub site: SiteRef,
}

struct MetaobjectTypeDrop {
    site: SiteRef,
    kind: String,
}

impl Object for MetaobjectsDrop {
    fn type_name(&self) -> &str {
        "metaobjects"
    }

    fn get(&self, key: &str) -> Option<Value> {
        self.site
            .store
            .metaobjects
            .iter()
            .any(|entry| is_named(entry, key, None))
            .then(|| {
                Value::object(MetaobjectTypeDrop {
                    site: self.site.clone(),
                    kind: key.to_string(),
                })
            })
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl Object for MetaobjectTypeDrop {
    fn type_name(&self) -> &str {
        "metaobject_definition"
    }

    fn get(&self, key: &str) -> Option<Value> {
        let entries = || {
            self.site
                .store
                .metaobjects
                .iter()
                .filter(|entry| is_named(entry, &self.kind, None))
        };
        match key {
            "values" => Some(PaginatedList::paged_list_drop(
                &self.site,
                "metaobject_list",
                &format!("metaobjects.{}", self.kind),
                entries()
                    .map(|entry| MetaobjectDrop::value(&self.site, entry))
                    .collect(),
            )),
            "values_count" => Some(Value::from(entries().count())),
            handle => entries()
                .find(|entry| entry.handle.eq_ignore_ascii_case(handle))
                .map(|entry| MetaobjectDrop::value(&self.site, entry)),
        }
    }

    fn lookup(&self, key: &str) -> lsf_liquid::Result<Option<Value>> {
        if !matches!(key, "values" | "values_count") {
            self.site.count_handle_lookup(&self.kind, key)?;
        }
        Ok(self.get(key))
    }

    fn to_json(&self) -> Json {
        json_not_allowed()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}
