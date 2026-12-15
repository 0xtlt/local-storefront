//! The types of metafields, and what a value of each type must look like.
//!
//! A typed metafield of the data (`{"type": "number_integer", "value": 2}`) is checked against
//! its type when the store is built: a value Shopify would refuse is an error, with what the
//! type takes. References are only collected here: they are resolved once every entity they can
//! name is built.
//! <https://shopify.dev/docs/apps/build/custom-data/metafields/list-of-data-types>

use serde_json::Value as Json;

/// The most values a `list.` metafield holds: Shopify refuses more ("Value has more than 128
/// elements").
const MAX_LIST_VALUES: usize = 128;

/// The largest `number_integer`: "A whole number in the range of +/-9,007,199,254,740,991".
const MAX_INTEGER: u64 = 9_007_199_254_740_991;

/// The nodes of a `rich_text_field`: "headings, lists, links, bold, and italics", in Shopify's
/// structure of a root, paragraphs, headings, lists and their items, links and text.
const RICH_TEXT_NODES: [&str; 7] = [
    "root",
    "paragraph",
    "heading",
    "list",
    "list-item",
    "link",
    "text",
];

/// The measurements: a value and a unit.
pub const MEASUREMENTS: [&str; 32] = [
    "antenna_gain",
    "area",
    "battery_charge_capacity",
    "battery_energy_capacity",
    "capacitance",
    "concentration",
    "data_storage_capacity",
    "data_transfer_rate",
    "dimension",
    "display_density",
    "distance",
    "duration",
    "electric_current",
    "electrical_resistance",
    "energy",
    "frequency",
    "illuminance",
    "inductance",
    "luminous_flux",
    "mass_flow_rate",
    "power",
    "pressure",
    "resolution",
    "rotational_speed",
    "sound_level",
    "speed",
    "temperature",
    "thermal_power",
    "voltage",
    "volume",
    "volumetric_flow_rate",
    "weight",
];

/// The other types of Shopify, which can also be lists (`list.<type>`).
const TYPES: [&str; 28] = [
    "article_reference",
    "boolean",
    "collection_reference",
    "color",
    "company_reference",
    "customer_reference",
    "date",
    "date_time",
    "file_reference",
    "id",
    "json",
    "language",
    "link",
    "metaobject_reference",
    "mixed_reference",
    "money",
    "multi_line_text_field",
    "number_decimal",
    "number_integer",
    "order_reference",
    "page_reference",
    "product_reference",
    "product_taxonomy_value_reference",
    "rating",
    "rich_text_field",
    "single_line_text_field",
    "url",
    "variant_reference",
];

/// The types that have no list: one value only.
const SINGLE_ONLY: [&str; 5] = ["boolean", "json", "language", "money", "rich_text_field"];

/// Types that Shopify metafield/metaobject definitions do not allow as `list.<type>`.
const DEFINITION_SINGLE_ONLY: [&str; 7] = [
    "boolean",
    "id",
    "json",
    "language",
    "money",
    "multi_line_text_field",
    "rich_text_field",
];

/// The deprecated types, which the Admin API still creates and Liquid still renders: they
/// "return the metafield value directly" (<https://shopify.dev/docs/api/liquid/objects/metafield>).
/// They have no list, and "did you mean" hints never suggest them.
pub const DEPRECATED: [&str; 3] = ["integer", "json_string", "string"];

/// Whether a type is a measurement (`weight`, `dimension`, …).
pub fn is_measurement(kind: &str) -> bool {
    MEASUREMENTS.contains(&kind)
}

/// The units Shopify takes for the measurements whose units are few: the names its docs list
/// (`kilograms`), and the short forms (`kg`) older data and lsf's own examples use.
fn units(kind: &str) -> Option<&'static [&'static str]> {
    match kind {
        "weight" => Some(&[
            "grams",
            "kilograms",
            "ounces",
            "pounds",
            "g",
            "kg",
            "lb",
            "oz",
        ]),
        "dimension" => Some(&[
            "millimeters",
            "centimeters",
            "meters",
            "inches",
            "feet",
            "yards",
            "mm",
            "cm",
            "m",
            "in",
            "ft",
            "yd",
        ]),
        "volume" => Some(&[
            "milliliters",
            "centiliters",
            "liters",
            "cubic_meters",
            "us_fluid_ounces",
            "us_pints",
            "us_quarts",
            "us_gallons",
            "imperial_fluid_ounces",
            "imperial_pints",
            "imperial_quarts",
            "imperial_gallons",
            "ml",
            "cl",
            "l",
            "m3",
            "us_fl_oz",
            "us_pt",
            "us_qt",
            "us_gal",
            "imp_fl_oz",
            "imp_pt",
            "imp_qt",
            "imp_gal",
        ]),
        _ => None,
    }
}

/// Every type name, lists included, for "did you mean" hints.
pub fn all_types() -> Vec<String> {
    let mut all: Vec<String> = TYPES
        .iter()
        .chain(MEASUREMENTS.iter())
        .map(|kind| (*kind).to_string())
        .collect();
    for kind in TYPES.iter().chain(MEASUREMENTS.iter()) {
        if !SINGLE_ONLY.contains(kind) {
            all.push(format!("list.{kind}"));
        }
    }
    all
}

/// Whether `kind` is a type of Shopify, a [`DEPRECATED`] one included.
pub fn is_known(kind: &str) -> bool {
    match kind.strip_prefix("list.") {
        Some(item) => {
            (TYPES.contains(&item) || is_measurement(item)) && !SINGLE_ONLY.contains(&item)
        }
        None => TYPES.contains(&kind) || is_measurement(kind) || DEPRECATED.contains(&kind),
    }
}

/// Whether `kind` is a valid Shopify metafield or metaobject field definition type (2026-10).
/// Deprecated types (`string`, `integer`, `json_string`) and unsupported list types (`list.id`,
/// `list.multi_line_text_field`, `list.boolean`, ...) are rejected.
pub fn is_definition_type(kind: &str) -> bool {
    match kind.strip_prefix("list.") {
        Some(item) => {
            (TYPES.contains(&item) || is_measurement(item))
                && !DEFINITION_SINGLE_ONLY.contains(&item)
        }
        None => TYPES.contains(&kind) || is_measurement(kind),
    }
}

/// Every valid definition type name, lists included, for "did you mean" hints.
pub fn all_definition_types() -> Vec<String> {
    let mut all: Vec<String> = TYPES
        .iter()
        .chain(MEASUREMENTS.iter())
        .map(|kind| (*kind).to_string())
        .collect();
    for kind in TYPES.iter().chain(MEASUREMENTS.iter()) {
        if !DEFINITION_SINGLE_ONLY.contains(kind) {
            all.push(format!("list.{kind}"));
        }
    }
    all
}

/// The types whose values Shopify translates: the "Translatable" column of
/// <https://shopify.dev/docs/apps/build/metafields/list-of-data-types>. Numbers, booleans,
/// measurements, money and the references other than to files are the same in every language.
pub const TRANSLATABLE: [&str; 11] = [
    "single_line_text_field",
    "multi_line_text_field",
    "rich_text_field",
    "json",
    "link",
    "url",
    "file_reference",
    "list.single_line_text_field",
    "list.link",
    "list.url",
    "list.file_reference",
];

/// Whether a value of the type can be translated ([`TRANSLATABLE`]).
pub fn is_translatable(kind: &str) -> bool {
    TRANSLATABLE.contains(&kind)
}

/// Whether a value of the type is a JSON object: what the Admin API's `value` gives as JSON text.
fn is_object_kind(kind: &str) -> bool {
    matches!(kind, "link" | "money" | "rating" | "rich_text_field") || is_measurement(kind)
}

/// The value as the store keeps it, from what the data writes.
///
/// The Admin API's `value` is always a string: Shopify's values are "always entered and stored
/// as a string" (<https://shopify.dev/docs/apps/build/metafields/list-of-data-types>). So that a
/// value can be pasted from the API as is:
///
/// - The JSON text of an object or a list (`"{\"scale_min\":\"1.0\",...}"`) is that object or
///   list. A `json` metafield is left alone: a string is a value of it. A `json_string` is the
///   JSON its text holds.
/// - A `boolean` written `"true"` or `"false"` is that boolean, and a `number_integer` (or an
///   `integer`) written `"42"` is that number, in a list too (`["10", "20"]`).
/// - A unit of a `weight`, `dimension` or `volume` is in lower case: the API's `KILOGRAMS` is
///   `kilograms`.
/// - The parts of a rating are strings, as Shopify keeps them and as its Liquid gives them
///   (`"5.0"`): a number is written as it is in the data (`5` is `"5"`, `4.5` is `"4.5"`).
///
/// A value that is none of these is kept as it is, for [`check`] to say what is wrong with it.
pub fn normalize(kind: &str, value: &Json) -> Json {
    let item = kind.strip_prefix("list.");
    let parsed = match value {
        Json::String(text) if item.is_some() || is_object_kind(kind) || kind == "json_string" => {
            serde_json::from_str::<Json>(text.trim())
                .ok()
                .filter(|parsed| match item {
                    Some(_) => parsed.is_array(),
                    None => kind == "json_string" || parsed.is_object(),
                })
        }
        _ => None,
    };
    let mut value = parsed.unwrap_or_else(|| value.clone());
    match (item, &mut value) {
        (Some(item), Json::Array(items)) => {
            items.iter_mut().for_each(|one| normalize_one(item, one))
        }
        (Some(_), _) => {}
        (None, value) => normalize_one(kind, value),
    }
    value
}

/// [`normalize`] for one value, not a list.
fn normalize_one(kind: &str, value: &mut Json) {
    let text = value.as_str().map(str::trim);
    match kind {
        "boolean" => match text {
            Some("true") => *value = Json::Bool(true),
            Some("false") => *value = Json::Bool(false),
            _ => {}
        },
        "number_integer" | "integer" => {
            if let Some(number) = text.and_then(|text| text.parse::<i64>().ok()) {
                *value = Json::from(number);
            }
        }
        "rating" => rating_strings(value),
        kind => {
            let Some(units) = units(kind) else {
                return;
            };
            if let Some(Json::String(unit)) = value.get_mut("unit") {
                let lower = unit.to_ascii_lowercase();
                if units.contains(&lower.as_str()) {
                    *unit = lower;
                }
            }
        }
    }
}

/// Writes the numbers of a rating as strings, keeping the order of its fields.
fn rating_strings(rating: &mut Json) {
    let Json::Object(fields) = rating else {
        return;
    };
    for name in ["value", "scale_min", "scale_max"] {
        if let Some(field) = fields.get_mut(name)
            && let Json::Number(number) = field
        {
            *field = Json::String(number.to_string());
        }
    }
}

/// A reference a metafield value makes to another entity of the data, resolved once the store
/// is built.
#[derive(Clone, Debug, PartialEq)]
pub struct Reference {
    /// The type of the item: `product_reference`, `variant_reference`, …
    pub kind: String,
    pub value: Json,
    /// The JSON pointer of the value, below the metafield's own (`/value` or `/value/2`).
    pub pointer: String,
}

/// What is wrong with a value: a message and what to write instead.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// Below the metafield's own pointer: `/type`, `/value`, `/value/1`, `/value/unit`.
    pub pointer: String,
    pub code: &'static str,
    pub message: String,
    pub hint: String,
}

/// Checks a value against its type, once [`normalize`]d, in a shop whose currency is
/// `shop_currency`. Answers what is wrong with it, and the references it makes.
pub fn check(kind: &str, value: &Json, shop_currency: &str) -> (Vec<Problem>, Vec<Reference>) {
    let mut problems = Vec::new();
    let mut references = Vec::new();
    if !is_known(kind) {
        let all = all_types();
        let single = kind
            .strip_prefix("list.")
            .filter(|item| SINGLE_ONLY.contains(item) || DEPRECATED.contains(item));
        let hint = match (single, crate::util::closest_match(kind, all.iter().map(String::as_str))) {
            (Some(item), _) => {
                format!("Shopify has no list of {item}: use a json metafield for several values")
            }
            (None, Some(close)) => format!("did you mean \"{close}\"?"),
            (None, None) => "use a type of Shopify: single_line_text_field, number_integer, boolean, \
                     product_reference, list.product_reference, ... (data-format.md#metafields-and-metaobjects)"
                .to_string(),
        };
        problems.push(Problem {
            pointer: "/type".to_string(),
            code: "unknown_metafield_type",
            message: format!("\"{kind}\" is not a metafield type"),
            hint,
        });
        return (problems, references);
    }
    let value = &normalize(kind, value);
    if let Some(problem) = unparsed(kind, value) {
        problems.push(problem);
        return (problems, references);
    }
    match kind.strip_prefix("list.") {
        Some(item) => match value {
            Json::Array(items) if items.len() > MAX_LIST_VALUES => problems.push(Problem {
                pointer: "/value".to_string(),
                code: "invalid_metafield",
                message: format!(
                    "a {kind} has at most {MAX_LIST_VALUES} values, not {}",
                    items.len()
                ),
                hint: "use a json metafield, or several metafields".to_string(),
            }),
            Json::Array(items) => {
                for (index, item_value) in items.iter().enumerate() {
                    check_one(
                        item,
                        item_value,
                        &format!("/value/{index}"),
                        shop_currency,
                        &mut problems,
                        &mut references,
                    );
                }
            }
            other => problems.push(Problem {
                pointer: "/value".to_string(),
                code: "invalid_metafield",
                message: format!("a {kind} is a list, not {}", describe(other)),
                hint: format!("write the values in a JSON array: [{}]", example(item)),
            }),
        },
        None => check_one(
            kind,
            value,
            "/value",
            shop_currency,
            &mut problems,
            &mut references,
        ),
    }
    (problems, references)
}

/// What is wrong with the JSON text of an object or a list that does not parse.
fn unparsed(kind: &str, value: &Json) -> Option<Problem> {
    let text = value.as_str()?.trim();
    let item = kind.strip_prefix("list.");
    if !(item.is_some() || is_object_kind(kind)) || !text.starts_with(['{', '[']) {
        return None;
    }
    let error = serde_json::from_str::<Json>(text).err()?;
    let example = match item {
        Some(item) => format!("[{}]", example(item)),
        None => example(kind).to_string(),
    };
    Some(Problem {
        pointer: "/value".to_string(),
        code: "invalid_metafield",
        message: format!("the JSON text of this {kind} does not parse: {error}"),
        hint: format!("a {kind} is written {example}, or as the JSON text of that"),
    })
}

fn describe(value: &Json) -> String {
    let kind = match value {
        Json::Null => "null",
        Json::Bool(_) => "a boolean",
        Json::Number(number) if number.is_f64() => "a decimal number",
        Json::Number(_) => "an integer",
        Json::String(_) => "a string",
        Json::Array(_) => "an array",
        Json::Object(_) => "an object",
    };
    let mut text = value.to_string();
    if text.chars().count() > 40 {
        text = format!("{}…", text.chars().take(40).collect::<String>());
    }
    format!("{kind} ({text})")
}

/// A value of the type, as the data writes it.
fn example(kind: &str) -> &'static str {
    match kind {
        "number_integer" | "integer" => "2",
        "number_decimal" => "\"2.5\"",
        "boolean" => "true",
        "date" => "\"2025-05-01\"",
        "date_time" => "\"2025-05-01T10:00:00Z\"",
        "color" => "\"#f4f1ea\"",
        "rating" => "{\"value\": \"4.5\", \"scale_min\": \"1.0\", \"scale_max\": \"5.0\"}",
        "money" => "{\"amount\": \"5.99\", \"currency_code\": \"USD\"}",
        "url" => "\"https://example.com\"",
        "link" => "{\"text\": \"Size guide\", \"url\": \"https://example.com\"}",
        "weight" => "{\"value\": 2.5, \"unit\": \"kilograms\"}",
        "dimension" => "{\"value\": 30, \"unit\": \"centimeters\"}",
        "volume" => "{\"value\": 500, \"unit\": \"milliliters\"}",
        "language" => "\"fr\"",
        kind if is_measurement(kind) => "{\"value\": 2, \"unit\": \"...\"}",
        "variant_reference" => "\"SKU-1\"",
        "metaobject_reference" | "mixed_reference" => "\"designer/sam\"",
        "article_reference" => "\"news/first-post\"",
        "file_reference" => "\"lookbook.jpg\"",
        "rich_text_field" => "{\"type\": \"root\", \"children\": [...]}",
        "json" | "json_string" => "{...}",
        _ => "\"text\"",
    }
}

/// "a" or "an", before the name of a type.
fn article(kind: &str) -> &'static str {
    if kind.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "an"
    } else {
        "a"
    }
}

/// A decimal written as a JSON number or a string.
fn decimal(value: &Json) -> Option<f64> {
    match value {
        Json::Number(number) => number.as_f64(),
        Json::String(text) => text.trim().parse::<f64>().ok().filter(|n| n.is_finite()),
        _ => None,
    }
}

fn check_one(
    kind: &str,
    value: &Json,
    pointer: &str,
    shop_currency: &str,
    problems: &mut Vec<Problem>,
    references: &mut Vec<Reference>,
) {
    let mut wrong = |message: String| {
        problems.push(Problem {
            pointer: pointer.to_string(),
            code: "invalid_metafield",
            message,
            hint: format!("{} {kind} is written {}", article(kind), example(kind)),
        });
    };
    let text = value.as_str();
    match kind {
        "single_line_text_field" | "multi_line_text_field" | "id" | "string" => {
            if text.is_none() {
                wrong(format!("a {kind} is a string, not {}", describe(value)));
            } else if kind == "single_line_text_field" && text.is_some_and(|t| t.trim().is_empty())
            {
                wrong("a single_line_text_field can't be blank".to_string());
            } else if kind == "single_line_text_field" && text.is_some_and(|t| t.contains('\n')) {
                problems.push(Problem {
                    pointer: pointer.to_string(),
                    code: "invalid_metafield",
                    message: "a single_line_text_field has no line break".to_string(),
                    hint: "use the type multi_line_text_field".to_string(),
                });
            }
        }
        "number_integer" | "integer" => {
            let magnitude = value
                .as_i64()
                .map(i64::unsigned_abs)
                .or_else(|| value.as_u64());
            match magnitude {
                None => wrong(format!(
                    "{} {kind} is a whole number, not {}",
                    article(kind),
                    describe(value)
                )),
                Some(magnitude) if magnitude > MAX_INTEGER => wrong(format!(
                    "{} {kind} is between -{MAX_INTEGER} and {MAX_INTEGER}, not {value}",
                    article(kind),
                )),
                Some(_) => {}
            }
        }
        "number_decimal" => {
            if decimal(value).is_none() {
                wrong(format!(
                    "a number_decimal is a number, not {}",
                    describe(value)
                ));
            }
        }
        "boolean" => {
            if !value.is_boolean() {
                wrong(format!(
                    "a boolean is true or false, not {}",
                    describe(value)
                ));
            }
        }
        "date" | "date_time" => {
            let parsed = text.and_then(|text| crate::store::date::parse(text, chrono_tz::Tz::UTC));
            let day_only = text.is_some_and(|text| text.len() == 10);
            if parsed.is_none() || (kind == "date" && !day_only) {
                wrong(format!("not a {kind}: {}", describe(value)));
            }
        }
        "language" => {
            if !text.is_some_and(is_locale_code) {
                wrong(format!(
                    "a language is a locale code (en, fr, pt-BR), not {}",
                    describe(value)
                ));
            }
        }
        // "The hexadecimal code for a color": `#` and six digits, which Shopify keeps.
        "color" => {
            let hex = text.and_then(|text| text.strip_prefix('#'));
            if !hex.is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                wrong(format!(
                    "a color is a hex color code of six digits, not {}",
                    describe(value)
                ));
            }
        }
        "url" => {
            if !text.is_some_and(is_url) {
                wrong(format!(
                    "not a URL (https, http, mailto, sms, tel or shopify:// links): {}",
                    describe(value)
                ));
            }
        }
        "link" => {
            let url = value.get("url").and_then(Json::as_str);
            if !value.is_object() || !url.is_some_and(is_url) {
                wrong(format!(
                    "a link is an object with a \"text\" and a \"url\", not {}",
                    describe(value)
                ));
            }
        }
        "money" => {
            let amount = value.get("amount").and_then(|amount| match amount {
                Json::String(text) => crate::store::model::Money::Decimal(text.clone()).cents(),
                Json::Number(number) => number.as_f64().map(|n| (n * 100.0).round() as i64),
                _ => None,
            });
            // Without a currency, the shop's: "a currency code that matches the store's
            // currency".
            let currency = value.get("currency_code");
            let currency_ok = currency.is_none_or(|code| {
                code.as_str().is_some_and(|code| {
                    code.len() == 3 && code.chars().all(|c| c.is_ascii_alphabetic())
                })
            });
            let foreign = currency
                .and_then(Json::as_str)
                .filter(|code| currency_ok && !code.eq_ignore_ascii_case(shop_currency));
            if amount.is_none() || !currency_ok {
                wrong(format!(
                    "money is an \"amount\" and a \"currency_code\" (the shop's when left out), not {}",
                    describe(value)
                ));
            } else if let Some(code) = foreign {
                problems.push(Problem {
                    pointer: format!("{pointer}/currency_code"),
                    code: "invalid_metafield",
                    message: format!(
                        "money is in the shop's currency, {shop_currency}, not {code}"
                    ),
                    hint: format!("write \"{shop_currency}\", or leave currency_code out"),
                });
            }
        }
        "rating" => {
            let field = |name: &str| value.get(name).and_then(decimal);
            match (field("value"), field("scale_min"), field("scale_max")) {
                (Some(rating), Some(min), Some(max)) if min <= rating && rating <= max => {}
                (Some(_), Some(_), Some(_)) => {
                    wrong("the rating is outside its scale_min and scale_max".to_string())
                }
                _ => wrong(format!(
                    "a rating has a \"value\", a \"scale_min\" and a \"scale_max\", not {}",
                    describe(value)
                )),
            }
        }
        "json" | "json_string" => {}
        "rich_text_field" => {
            if value.get("type").and_then(Json::as_str) != Some("root") {
                wrong(format!(
                    "a rich_text_field is an object of type \"root\", not {}",
                    describe(value)
                ));
            } else if let Some(node) = foreign_rich_text_node(value) {
                wrong(format!(
                    "a rich_text_field has {} nodes, not \"{node}\"",
                    RICH_TEXT_NODES.join(", ")
                ));
            }
        }
        kind if is_measurement(kind) => {
            let number = value.get("value").and_then(decimal);
            let unit = value.get("unit").and_then(Json::as_str);
            match (number, unit) {
                (Some(_), Some(unit)) => {
                    if let Some(units) = units(kind)
                        && !units.contains(&unit)
                    {
                        let hint = match crate::util::closest_match(unit, units.iter().copied()) {
                            Some(close) => format!("did you mean \"{close}\"?"),
                            None => format!("a {kind} is in {}", units.join(", ")),
                        };
                        problems.push(Problem {
                            pointer: format!("{pointer}/unit"),
                            code: "invalid_metafield",
                            message: format!("\"{unit}\" is not a unit of {kind}"),
                            hint,
                        });
                    }
                }
                _ => wrong(format!(
                    "a {kind} has a \"value\" and a \"unit\", not {}",
                    describe(value)
                )),
            }
        }
        "variant_reference" => {
            if !(value.is_u64() || text.is_some()) {
                wrong(format!(
                    "a variant_reference is a SKU or a variant id, not {}",
                    describe(value)
                ));
            } else {
                references.push(Reference {
                    kind: kind.to_string(),
                    value: value.clone(),
                    pointer: pointer.to_string(),
                });
            }
        }
        // A reference by its handle (or path): resolved later.
        _ => match text {
            Some(_) => references.push(Reference {
                kind: kind.to_string(),
                value: value.clone(),
                pointer: pointer.to_string(),
            }),
            None => {
                let message = format!("a {kind} is written as a string, not {}", describe(value));
                // `{"type": "faq", "handle": "size"}`: what the data writes `"faq/size"`.
                let entry = value
                    .get("type")
                    .and_then(Json::as_str)
                    .zip(value.get("handle").and_then(Json::as_str));
                match entry {
                    Some((entry_kind, handle))
                        if matches!(kind, "metaobject_reference" | "mixed_reference") =>
                    {
                        problems.push(Problem {
                            pointer: pointer.to_string(),
                            code: "invalid_metafield",
                            message,
                            hint: format!("use \"{entry_kind}/{handle}\""),
                        })
                    }
                    _ => wrong(message),
                }
            }
        },
    }
}

/// The `type` of the first node of a rich text that Shopify's structure does not have (an
/// `image`).
fn foreign_rich_text_node(node: &Json) -> Option<String> {
    let kind = node.get("type").and_then(Json::as_str).unwrap_or_default();
    if !RICH_TEXT_NODES.contains(&kind) {
        return Some(kind.to_string());
    }
    node.get("children")
        .and_then(Json::as_array)?
        .iter()
        .find_map(foreign_rich_text_node)
}

/// Whether a `url` metafield takes this text: Shopify takes the schemes below, and lsf the
/// paths of the storefront too.
fn is_url(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    if lower.starts_with('/') {
        return !lower.starts_with("//") || lower.len() > 2;
    }
    let Some((scheme, rest)) = lower.split_once(':') else {
        return false;
    };
    match scheme {
        "http" | "https" => rest.starts_with("//") && rest.len() > 2,
        "shopify" => rest.starts_with("//"),
        "mailto" | "sms" | "tel" => !rest.is_empty(),
        _ => false,
    }
}

/// Whether `text` is a locale code: a language (`fr`), maybe with a region or a script
/// (`pt-BR`, `zh-Hant`).
fn is_locale_code(text: &str) -> bool {
    let mut parts = text.split('-');
    let language = parts.next().unwrap_or_default();
    (2..=3).contains(&language.len())
        && language.chars().all(|c| c.is_ascii_lowercase())
        && parts.all(|part| {
            (2..=4).contains(&part.len()) && part.chars().all(|c| c.is_ascii_alphanumeric())
        })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn measurements_take_the_unit_names_of_shopifys_docs_and_the_short_forms() {
        for (kind, unit) in [
            ("weight", "kilograms"),
            ("weight", "kg"),
            ("dimension", "centimeters"),
            ("dimension", "cm"),
            ("volume", "liters"),
            ("volume", "us_fluid_ounces"),
            ("volume", "ml"),
        ] {
            assert!(
                problems(kind, json!({"value": 2, "unit": unit})).is_empty(),
                "{kind} {unit}"
            );
            let list = format!("list.{kind}");
            assert!(
                problems(&list, json!([{"value": 2, "unit": unit}])).is_empty(),
                "{list} {unit}"
            );
        }
        assert_eq!(
            problems("weight", json!({"value": 2, "unit": "kilogram"})),
            ["/value/unit \"kilogram\" is not a unit of weight"]
        );
    }

    #[test]
    fn a_language_is_a_locale_code() {
        for code in ["en", "fr", "pt-BR", "zh-Hant"] {
            assert!(problems("language", json!(code)).is_empty(), "{code}");
        }
        assert_eq!(problems("language", json!("French")).len(), 1);
        assert!(is_known("language"));
        assert!(!is_known("list.language"));
    }

    fn problems(kind: &str, value: Json) -> Vec<String> {
        check(kind, &value, "USD")
            .0
            .into_iter()
            .map(|problem| format!("{} {}", problem.pointer, problem.message))
            .collect()
    }

    #[test]
    fn values_shopify_refuses_are_problems() {
        // #195: what the Admin API refuses whatever the definition.
        assert_eq!(
            problems("number_integer", json!(9_007_199_254_740_993_u64)),
            [
                "/value a number_integer is between -9007199254740991 and 9007199254740991, not 9007199254740993"
            ]
        );
        assert!(problems("number_integer", json!(-9_007_199_254_740_991_i64)).is_empty());
        assert_eq!(
            problems("color", json!("#fff")),
            ["/value a color is a hex color code of six digits, not a string (\"#fff\")"]
        );
        assert!(problems("color", json!("#FF00aa")).is_empty());
        assert_eq!(
            problems("single_line_text_field", json!("")),
            ["/value a single_line_text_field can't be blank"]
        );
        assert_eq!(
            problems("money", json!({"amount": "5.00", "currency_code": "EUR"})),
            ["/value/currency_code money is in the shop's currency, USD, not EUR"]
        );
        let many: Vec<String> = (0..=128).map(|n| format!("v{n}")).collect();
        assert_eq!(
            problems("list.single_line_text_field", json!(many)),
            ["/value a list.single_line_text_field has at most 128 values, not 129"]
        );
        assert!(problems("list.single_line_text_field", json!(many[..128])).is_empty());
        let rich = |node: Json| json!({"type": "root", "children": [{"type": "paragraph", "children": [node]}]});
        assert!(
            problems(
                "rich_text_field",
                rich(json!({"type": "text", "value": "a"}))
            )
            .is_empty()
        );
        assert_eq!(
            problems(
                "rich_text_field",
                rich(json!({"type": "image", "url": "https://example.com/a.png"}))
            ),
            [
                "/value a rich_text_field has root, paragraph, heading, list, list-item, link, text nodes, not \"image\""
            ]
        );
    }

    #[test]
    fn values_follow_their_type() {
        assert!(problems("number_integer", json!(2)).is_empty());
        assert_eq!(
            problems("number_integer", json!("two")),
            ["/value a number_integer is a whole number, not a string (\"two\")"]
        );
        assert!(problems("number_decimal", json!("2.5")).is_empty());
        assert!(!problems("number_decimal", json!("2,5")).is_empty());
        assert!(!problems("boolean", json!("yes")).is_empty());
        assert!(problems("date", json!("2025-05-01")).is_empty());
        assert!(!problems("date", json!("May 1, 2025")).is_empty());
        assert!(problems("date_time", json!("2025-05-01T10:00:00Z")).is_empty());
        assert!(problems("color", json!("#f4f1ea")).is_empty());
        assert!(!problems("color", json!("blurple")).is_empty());
        assert!(problems("url", json!("https://example.com")).is_empty());
        assert!(problems("url", json!("/pages/about")).is_empty());
        assert!(!problems("url", json!("example.com")).is_empty());
        assert!(problems("money", json!({"amount": "5.99", "currency_code": "usd"})).is_empty());
        assert!(!problems("money", json!("5.99")).is_empty());
        assert!(
            problems(
                "rating",
                json!({"value": "4.5", "scale_min": "1", "scale_max": "5"})
            )
            .is_empty()
        );
        assert_eq!(
            problems(
                "rating",
                json!({"value": "6", "scale_min": "1", "scale_max": "5"})
            ),
            ["/value the rating is outside its scale_min and scale_max"]
        );
        assert!(problems("weight", json!({"value": 2.5, "unit": "kg"})).is_empty());
        assert_eq!(
            problems("weight", json!({"value": 2.5, "unit": "kgs"})),
            ["/value/unit \"kgs\" is not a unit of weight"]
        );
        assert!(problems("temperature", json!({"value": 20, "unit": "c"})).is_empty());
        assert!(problems("json", json!([1, {"a": null}])).is_empty());
        assert_eq!(
            problems("list.number_integer", json!([1, "two"])),
            ["/value/1 a number_integer is a whole number, not a string (\"two\")"]
        );
        assert!(!problems("list.product_reference", json!("a")).is_empty());
    }

    #[test]
    fn a_rating_is_kept_with_strings_and_its_json_text_is_the_object() {
        let shopify = json!({"scale_min": "1.0", "scale_max": "5.0", "value": "4.5"});
        assert_eq!(normalize("rating", &shopify), shopify);
        // The Admin API's `value`, pasted as is.
        let text = json!("{\"scale_min\":\"1.0\",\"scale_max\":\"5.0\",\"value\":\"4.5\"}");
        assert_eq!(normalize("rating", &text), shopify);
        assert!(problems("rating", text).is_empty());
        // Numbers as they are written, in the order they are written.
        assert_eq!(
            normalize(
                "rating",
                &json!({"value": 4.5, "scale_min": 1, "scale_max": 5})
            )
            .to_string(),
            r#"{"value":"4.5","scale_min":"1","scale_max":"5"}"#
        );
        assert_eq!(
            normalize(
                "list.rating",
                &json!([{"value": 3, "scale_min": 0, "scale_max": 10}])
            ),
            json!([{"value": "3", "scale_min": "0", "scale_max": "10"}])
        );
        assert_eq!(
            normalize(
                "list.rating",
                &json!("[{\"value\": 3, \"scale_min\": 0, \"scale_max\": 10}]")
            ),
            json!([{"value": "3", "scale_min": "0", "scale_max": "10"}])
        );
    }

    #[test]
    fn the_json_text_of_an_object_or_a_list_is_that_object_or_list() {
        for (kind, text, value) in [
            (
                "money",
                "{\"amount\":\"5.99\",\"currency_code\":\"USD\"}",
                json!({"amount": "5.99", "currency_code": "USD"}),
            ),
            (
                "weight",
                "{\"value\":2.5,\"unit\":\"kilograms\"}",
                json!({"value": 2.5, "unit": "kilograms"}),
            ),
            (
                "link",
                "{\"text\":\"Size guide\",\"url\":\"https://example.com\"}",
                json!({"text": "Size guide", "url": "https://example.com"}),
            ),
            ("list.number_integer", "[1,2]", json!([1, 2])),
            (
                "list.product_reference",
                "[\"linen-shirt\"]",
                json!(["linen-shirt"]),
            ),
        ] {
            assert_eq!(normalize(kind, &json!(text)), value, "{kind}");
            assert!(problems(kind, json!(text)).is_empty(), "{kind}");
        }
        // A string is a value of a `json` metafield, and the text of a text field is text.
        assert_eq!(normalize("json", &json!("[1]")), json!("[1]"));
        assert_eq!(
            normalize("single_line_text_field", &json!("{\"a\":1}")),
            json!("{\"a\":1}")
        );
        // The references of a list written as text are collected.
        let (_, references) = check("list.product_reference", &json!("[\"a\", \"b\"]"), "USD");
        assert_eq!(references.len(), 2);
    }

    #[test]
    fn json_text_that_does_not_parse_is_an_error_that_says_so() {
        let (found, _) = check(
            "rating",
            &json!("{\"scale_min\":\"1.0\",\"value\":}"),
            "USD",
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].code, "invalid_metafield");
        assert_eq!(
            found[0].message,
            "the JSON text of this rating does not parse: expected value at line 1 column 28"
        );
        assert_eq!(
            found[0].hint,
            "a rating is written {\"value\": \"4.5\", \"scale_min\": \"1.0\", \"scale_max\": \
             \"5.0\"}, or as the JSON text of that"
        );
        // Text that is not JSON, or the JSON of something else, is said to be what it is.
        assert_eq!(
            problems("rating", json!("4.5")),
            [
                "/value a rating has a \"value\", a \"scale_min\" and a \"scale_max\", not a string (\"4.5\")"
            ]
        );
        assert_eq!(
            problems("rating", json!("[1]")),
            [
                "/value a rating has a \"value\", a \"scale_min\" and a \"scale_max\", not a string (\"[1]\")"
            ]
        );
        assert_eq!(
            problems("list.rating", json!("[1,")),
            [
                "/value the JSON text of this list.rating does not parse: EOF while parsing a value at line 1 column 3"
            ]
        );
    }

    #[test]
    fn values_as_the_admin_api_returns_them_are_taken() {
        // Values are "always entered and stored as a string": the Admin API's `value`.
        for (kind, text, value) in [
            ("boolean", json!("true"), json!(true)),
            ("boolean", json!("false"), json!(false)),
            ("number_integer", json!("42"), json!(42)),
            ("number_integer", json!("-7"), json!(-7)),
            ("list.number_integer", json!(["10", "20"]), json!([10, 20])),
            (
                "list.number_integer",
                json!("[\"10\",\"20\"]"),
                json!([10, 20]),
            ),
            (
                "weight",
                json!("{\"value\":2.25,\"unit\":\"KILOGRAMS\"}"),
                json!({"value": 2.25, "unit": "kilograms"}),
            ),
            (
                "list.volume",
                json!([{"value": 1, "unit": "US_GALLONS"}]),
                json!([{"value": 1, "unit": "us_gallons"}]),
            ),
            (
                "dimension",
                json!({"value": 1.5, "unit": "CM"}),
                json!({"value": 1.5, "unit": "cm"}),
            ),
        ] {
            assert_eq!(normalize(kind, &text), value, "{kind} {text}");
            assert!(problems(kind, text.clone()).is_empty(), "{kind} {text}");
        }
        assert_eq!(
            problems("boolean", json!("TRUE")),
            ["/value a boolean is true or false, not a string (\"TRUE\")"]
        );
        assert_eq!(
            problems("number_integer", json!("4.5")),
            ["/value a number_integer is a whole number, not a string (\"4.5\")"]
        );
        assert_eq!(
            problems("weight", json!({"value": 2, "unit": "KILOGRAM"})),
            ["/value/unit \"KILOGRAM\" is not a unit of weight"]
        );
    }

    #[test]
    fn the_deprecated_types_are_types() {
        assert!(problems("string", json!("legacy")).is_empty());
        assert!(problems("string", json!("two\nlines")).is_empty());
        assert!(problems("integer", json!("42")).is_empty());
        assert_eq!(normalize("integer", &json!("42")), json!(42));
        assert_eq!(
            problems("integer", json!("forty")),
            ["/value an integer is a whole number, not a string (\"forty\")"]
        );
        assert_eq!(
            normalize("json_string", &json!("{\"a\":[1]}")),
            json!({"a": [1]})
        );
        assert!(problems("json_string", json!("not json")).is_empty());
        // They have no list, and hints never suggest them.
        assert!(!is_known("list.string"));
        assert!(!all_types().contains(&"string".to_string()));
    }

    #[test]
    fn an_unknown_type_is_named_with_the_closest_one() {
        let (problems, _) = check("number_interger", &json!(2), "USD");
        assert_eq!(problems[0].code, "unknown_metafield_type");
        assert_eq!(problems[0].hint, "did you mean \"number_integer\"?");
        assert!(is_known("list.weight"));
        assert!(!is_known("list.boolean"));
        // Shopify's list of data types gives `boolean` no list version.
        let (problems, _) = check("list.boolean", &json!([true, false]), "USD");
        assert_eq!(
            problems[0].hint,
            "Shopify has no list of boolean: use a json metafield for several values"
        );
    }

    #[test]
    fn references_are_collected_with_their_place() {
        let (problems, references) = check("list.product_reference", &json!(["a", "b"]), "USD");
        assert!(problems.is_empty());
        assert_eq!(references.len(), 2);
        assert_eq!(references[1].pointer, "/value/1");
        assert_eq!(references[1].value, json!("b"));
    }
}
