//! The store data format: what you write in the data directory.
//!
//! These types are the single source of truth for the format. The JSON Schema used to validate
//! the data (`lsf schema`) and the reference documentation (`lsf docs`) are generated from them,
//! so every doc comment here is user-facing documentation.
//!
//! Conventions shared by all types:
//! - Unknown fields are rejected, to catch typos.
//! - `id` and `handle` are optional everywhere: a handle is derived from the title, an id from
//!   the handle. Both are stable, so URLs and ids do not change between runs.
//! - Money is either an integer number of cents (`1999`, the unit Liquid uses) or a decimal
//!   string in the shop currency (`"19.99"`).
//! - Dates are ISO 8601 strings (`2024-05-01` or `2024-05-01T10:00:00Z`).

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

/// An amount of money: an integer number of cents (`1999`) or a decimal string in the shop
/// currency (`"19.99"`). Floats such as `19.99` are rejected because they are ambiguous.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(untagged)]
pub enum Money {
    /// Cents, e.g. `1999` for 19.99.
    Cents(i64),
    /// Decimal amount, e.g. `"19.99"` or `"20"`.
    Decimal(String),
}

#[cfg(feature = "validation")]
impl schemars::JsonSchema for Money {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Money".into()
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "An amount of money: an integer number of cents (`1999`, the unit Liquid uses) or a decimal string in the shop currency (`\"19.99\"`). Floats such as `19.99` are rejected because they are ambiguous.",
            "anyOf": [
                { "type": "integer", "description": "Cents, e.g. 1999 for 19.99." },
                { "type": "string", "pattern": "^-?\\d+(\\.\\d{1,2})?$", "description": "Decimal amount, e.g. \"19.99\" or \"20\"." }
            ]
        })
    }
}

impl Money {
    pub fn cents(&self) -> Option<i64> {
        match self {
            Money::Cents(cents) => Some(*cents),
            Money::Decimal(text) => {
                let (negative, digits) = match text.strip_prefix('-') {
                    Some(rest) => (true, rest),
                    None => (false, text.as_str()),
                };
                let (units, fraction) = digits.split_once('.').unwrap_or((digits, ""));
                if units.is_empty()
                    || fraction.len() > 2
                    || !units
                        .bytes()
                        .chain(fraction.bytes())
                        .all(|b| b.is_ascii_digit())
                {
                    return None;
                }
                let cents = units
                    .parse::<i64>()
                    .ok()?
                    .checked_mul(100)?
                    .checked_add(format!("{fraction:0<2}").parse::<i64>().ok()?)?;
                Some(if negative { -cents } else { cents })
            }
        }
    }
}

/// An image: either just its source, or an object with more detail.
///
/// The source is a path inside the `files/` directory of the data directory
/// (`"shirt.jpg"` → `files/shirt.jpg`). When no such file exists a placeholder of the declared
/// size is generated, so fixtures work without shipping real images.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum ImageInput {
    Src(String),
    Detailed(ImageDetail),
}

/// An image with its metadata.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ImageDetail {
    /// Path of the image inside `files/`, e.g. `"products/shirt-front.jpg"`.
    pub src: String,
    /// Alternative text. Defaults to an empty string.
    #[serde(default)]
    pub alt: Option<String>,
    /// Width in pixels. Read from the file when it exists, otherwise defaults to 1200.
    #[serde(default)]
    pub width: Option<u32>,
    /// Height in pixels. Read from the file when it exists, otherwise defaults to 1200.
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub id: Option<u64>,
    /// The focal point as percentages from the top-left corner, e.g. `{"x": 50, "y": 20}`.
    #[serde(default)]
    pub focal_point: Option<FocalPoint>,
}

/// The point of an image that should stay visible when it is cropped.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct FocalPoint {
    /// Horizontal position, 0 (left) to 100 (right).
    pub x: f64,
    /// Vertical position, 0 (top) to 100 (bottom).
    pub y: f64,
}

impl ImageInput {
    pub fn detail(&self) -> ImageDetail {
        match self {
            ImageInput::Src(src) => ImageDetail {
                src: src.clone(),
                ..ImageDetail::default()
            },
            ImageInput::Detailed(detail) => detail.clone(),
        }
    }
}

/// A piece of product media. Images can be written as a plain string.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum MediaInput {
    Image(ImageInput),
    Other(MediaDetail),
}

/// A video, an external (YouTube/Vimeo) video or a 3D model.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MediaDetail {
    pub media_type: MediaType,
    #[serde(default)]
    pub id: Option<u64>,
    #[serde(default)]
    pub alt: Option<String>,
    /// The image shown before the media plays.
    #[serde(default)]
    pub preview_image: Option<ImageInput>,
    /// `video` and `model`: the files, by decreasing preference.
    #[serde(default)]
    pub sources: Vec<MediaSource>,
    /// `video`: length in milliseconds.
    #[serde(default)]
    pub duration: Option<u64>,
    /// `external_video`: `youtube` or `vimeo`.
    #[serde(default)]
    pub host: Option<VideoHost>,
    /// `external_video`: the id of the video on the host, e.g. `dQw4w9WgXcQ`.
    #[serde(default)]
    pub external_id: Option<String>,
    /// Width divided by height. Defaults to `1.77` for an external video, as Shopify gives a
    /// YouTube video, and otherwise to the preview image's ratio, or 16:9.
    #[serde(default)]
    pub aspect_ratio: Option<f64>,
}

/// The kind of a piece of media that is not an image.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum MediaType {
    Video,
    ExternalVideo,
    Model,
}

/// Where an external video is hosted.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum VideoHost {
    Youtube,
    Vimeo,
}

/// One file of a video or 3D model.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MediaSource {
    /// Path inside `files/` or an absolute URL.
    pub url: String,
    /// E.g. `video/mp4`, `model/gltf-binary`.
    #[serde(default)]
    pub mime_type: Option<String>,
    /// E.g. `mp4`, `m3u8`, `glb`, `usdz`.
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

/// A metafield value. Write the value directly and its type is inferred (string →
/// `single_line_text_field`, integer → `number_integer`, decimal → `number_decimal`, boolean →
/// `boolean`, anything else → `json`), or spell out `{"type": ..., "value": ...}`.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum MetafieldInput {
    Typed(TypedMetafield),
    Value(Json),
}

// Custom Deserialize so a two-element JSON array like `["cotton", "summer"]` is never misparsed
// as a tuple-form `TypedMetafield` by serde's default untagged struct visitor.
impl<'de> Deserialize<'de> for MetafieldInput {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Json::deserialize(deserializer)?;
        if let Json::Object(mut map) = raw {
            if map.len() == 2
                && map.get("type").is_some_and(Json::is_string)
                && map.contains_key("value")
            {
                let Some(Json::String(kind)) = map.remove("type") else {
                    unreachable!();
                };
                let value = map.remove("value").unwrap_or(Json::Null);
                return Ok(Self::Typed(TypedMetafield { kind, value }));
            }
            return Ok(Self::Value(Json::Object(map)));
        }
        Ok(Self::Value(raw))
    }
}

/// A metafield with an explicit type.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct TypedMetafield {
    /// A Shopify metafield type, e.g. `single_line_text_field`, `multi_line_text_field`,
    /// `rich_text_field`, `number_integer`, `number_decimal`, `boolean`, `color`, `date`,
    /// `date_time`, `url`, `json`, `money`, `rating`, `weight`, `volume`, `dimension` and the
    /// other measurements (`distance`, `temperature`, `duration`...), `product_reference`,
    /// `collection_reference`, `page_reference`, `article_reference` (`blog/article`, or the
    /// article's handle alone), `file_reference`, `metaobject_reference`, or a `list.` variant
    /// of those.
    #[serde(rename = "type")]
    pub kind: String,
    /// The value. Lists are JSON arrays. A reference is written as Shopify writes it, a GID
    /// (`"gid://shopify/Product/<id>"`, the id the entity has in the store), or by the key the
    /// store data gives the entity, an lsf convention: a handle (`"blue-shirt"`), `blog/article`,
    /// `type/handle` of a metaobject entry (`"faq/size"`), a SKU or an id of a variant. Files
    /// are paths inside `files/`. An object or a list may also be written as its JSON text, as
    /// the Admin API's `value` gives it.
    pub value: Json,
}

/// Metafields grouped by namespace then key: `{"custom": {"care": "Machine wash"}}`.
pub type Metafields = IndexMap<String, IndexMap<String, MetafieldInput>>;

/// A product option. Write just the name (`"Size"`); the values are collected from the variants.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum OptionInput {
    Name(String),
    Detailed(OptionDetail),
}

/// A product option with its values in a chosen order.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct OptionDetail {
    pub name: String,
    /// The values in display order. Defaults to the order they appear in the variants. A
    /// value is its name (`"White"`), or its name with a swatch
    /// (`{"name": "White", "swatch": "#ffffff"}`).
    #[serde(default)]
    pub values: Vec<OptionValueInput>,
}

/// A value of a product option: its name, or its name with a swatch.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum OptionValueInput {
    Name(String),
    Detailed(OptionValueDetail),
}

/// A value of a product option with its swatch (`product_option_value.swatch`).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct OptionValueDetail {
    pub name: String,
    /// The swatch of the value on this product. Defaults to the swatch the store's
    /// `swatches` give to this name.
    #[serde(default)]
    pub swatch: Option<SwatchInput>,
}

impl OptionValueInput {
    pub fn name(&self) -> &str {
        match self {
            OptionValueInput::Name(name) => name,
            OptionValueInput::Detailed(detail) => &detail.name,
        }
    }
}

/// How an option value is shown instead of its name: a CSS color (`"#f4f1ea"`), or an object
/// with a color, an image, or both.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum SwatchInput {
    Color(String),
    Detailed(SwatchDetail),
}

/// A swatch with a color, an image, or both (`swatch.color`, `swatch.image`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SwatchDetail {
    /// A CSS color: `"#f4f1ea"`, `"rgb(244, 241, 234)"`, ...
    #[serde(default)]
    pub color: Option<String>,
    /// An image, for a pattern that a single color cannot show.
    #[serde(default)]
    pub image: Option<ImageInput>,
}

impl OptionInput {
    pub fn name(&self) -> &str {
        match self {
            OptionInput::Name(name) => name,
            OptionInput::Detailed(detail) => &detail.name,
        }
    }
}

/// The quantities a variant can be bought in (`variant.quantity_rule`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct QuantityRule {
    /// Minimum quantity. Defaults to 1.
    #[serde(default)]
    pub min: Option<u32>,
    /// Maximum quantity. No maximum when omitted.
    #[serde(default)]
    pub max: Option<u32>,
    /// Quantities must be a multiple of this. Defaults to 1.
    #[serde(default)]
    pub increment: Option<u32>,
}

/// A volume price: the unit price from a given quantity.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct QuantityPriceBreak {
    pub minimum_quantity: u32,
    pub price: Money,
}

/// What a unit price refers to, e.g. 250 g priced per 100 g.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct UnitPriceMeasurement {
    /// `weight`, `volume`, `length` or `area`.
    #[serde(default)]
    pub measured_type: Option<String>,
    pub quantity_value: f64,
    /// E.g. `g`, `kg`, `ml`, `l`, `m`.
    pub quantity_unit: String,
    #[serde(default)]
    pub reference_value: Option<f64>,
    #[serde(default)]
    pub reference_unit: Option<String>,
}

/// What happens when a tracked variant is out of stock.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum InventoryPolicy {
    /// Stop selling when the stock reaches zero.
    #[default]
    Deny,
    /// Keep selling when out of stock.
    Continue,
}

/// A product variant.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct VariantInput {
    /// Generated from the product handle and the variant's position when omitted.
    #[serde(default)]
    pub id: Option<u64>,
    /// Defaults to the option values joined with ` / ` (`"Small / Blue"`).
    #[serde(default)]
    pub title: Option<String>,
    /// One value per product option, in the order of the product's `options`.
    #[serde(default)]
    pub options: Vec<String>,
    /// Defaults to the product's `price`.
    #[serde(default)]
    pub price: Option<Money>,
    /// The price before a sale. Must be higher than `price` to show as a discount.
    #[serde(default)]
    pub compare_at_price: Option<Money>,
    /// Also a convenient way to reference the variant from carts and orders.
    #[serde(default)]
    pub sku: Option<String>,
    #[serde(default)]
    pub barcode: Option<String>,
    /// Whether the variant can be bought. Derived from the inventory fields when omitted.
    /// `false` alone makes the variant tracked and out of stock, as a sold-out variant is on
    /// Shopify.
    #[serde(default)]
    pub available: Option<bool>,
    /// Units in stock. Setting it turns inventory tracking on.
    #[serde(default)]
    pub inventory_quantity: Option<i64>,
    /// Set to `false` to disable inventory tracking (the variant is then always available).
    /// Defaults to `true` when `inventory_quantity` is set or `available` is `false`, `false`
    /// otherwise.
    #[serde(default)]
    pub inventory_tracked: Option<bool>,
    #[serde(default)]
    pub inventory_policy: InventoryPolicy,
    /// Weight in grams.
    #[serde(default)]
    pub weight: Option<u64>,
    /// The unit the weight is displayed in: `g`, `kg`, `oz` or `lb`. Defaults to `kg`.
    #[serde(default)]
    pub weight_unit: Option<String>,
    /// Defaults to `true`.
    #[serde(default)]
    pub requires_shipping: Option<bool>,
    /// Defaults to `true`.
    #[serde(default)]
    pub taxable: Option<bool>,
    /// The `src` of the product image that shows this variant.
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub unit_price: Option<Money>,
    #[serde(default)]
    pub unit_price_measurement: Option<UnitPriceMeasurement>,
    #[serde(default)]
    pub quantity_rule: Option<QuantityRule>,
    #[serde(default)]
    pub quantity_price_breaks: Vec<QuantityPriceBreak>,
    /// The locations (from `locations`, by name) that stock this variant, and whether it is in
    /// stock there: `{"Portland": true, "Seattle": false}`. When omitted, every location stocks
    /// the variant, and it is in stock there when the variant is available.
    #[serde(default)]
    pub store_availabilities: Option<IndexMap<String, bool>>,
    /// The variants this variant is made of, which makes it a fixed bundle, as
    /// `productVariantRelationshipBulkUpdate` makes one: each with the quantity one bundle
    /// takes. The bundle's stock is the fewest bundles its tracked components make, and a cart
    /// line of it lists its components (`item_components`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<VariantComponentInput>,
    #[serde(default)]
    pub metafields: Metafields,
}

/// A component of a fixed bundle: a variant, and how many of it one bundle takes.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct VariantComponentInput {
    /// A variant, by id or SKU, or a product handle (its first variant).
    pub variant: VariantRef,
    /// Defaults to 1.
    #[serde(default = "one")]
    pub quantity: u32,
}

/// Where a product is in its life, as the Shopify admin shows it.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ProductStatus {
    /// For sale.
    #[default]
    Active,
    /// Being prepared: not on the storefront yet.
    Draft,
    /// No longer sold: not on the storefront.
    Archived,
}

impl ProductStatus {
    /// The value of the Admin API's `ProductStatus` enum: `ACTIVE`, `DRAFT`, `ARCHIVED`.
    pub fn admin_name(self) -> &'static str {
        match self {
            ProductStatus::Active => "ACTIVE",
            ProductStatus::Draft => "DRAFT",
            ProductStatus::Archived => "ARCHIVED",
        }
    }
}

/// A product.
///
/// The smallest valid product is `{"title": "Blue shirt", "price": 1999}`: it gets a single
/// default variant, like a product without options in the Shopify admin.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ProductInput {
    /// Lets editors validate and autocomplete the file, e.g. `"../schema/product.schema.json"`.
    #[serde(default, rename = "$schema", skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Generated from the handle when omitted.
    #[serde(default)]
    pub id: Option<u64>,
    pub title: String,
    /// The URL slug (`/products/<handle>`). Derived from the title when omitted. In a
    /// `products/<name>.json` file it defaults to the file name.
    #[serde(default)]
    pub handle: Option<String>,
    /// HTML description. Also exposed as `product.content`.
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub vendor: Option<String>,
    /// The product type, e.g. `"Shirts"`.
    #[serde(default, rename = "type")]
    pub product_type: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Option names, e.g. `["Size", "Color"]`. At most three. Omit for a product with a
    /// single default variant.
    #[serde(default)]
    pub options: Vec<OptionInput>,
    /// The variants. Each must give one value per option.
    #[serde(default)]
    pub variants: Vec<VariantInput>,
    /// Price of the variants that do not set their own, and of the default variant.
    #[serde(default)]
    pub price: Option<Money>,
    /// Compare-at price of the variants that do not set their own.
    #[serde(default)]
    pub compare_at_price: Option<Money>,
    /// Shorthand for image-only media. Use `media` for videos and 3D models.
    #[serde(default)]
    pub images: Vec<ImageInput>,
    /// Images, videos and models in display order. When set, `images` must be empty.
    #[serde(default)]
    pub media: Vec<MediaInput>,
    /// Shorthand to set availability on every variant that does not say otherwise.
    #[serde(default)]
    pub available: Option<bool>,
    /// Handles of the collections this product belongs to, in addition to the collections
    /// that list it in their own `products`.
    #[serde(default)]
    pub collections: Vec<String>,
    /// Selects `templates/product.<suffix>.json` instead of `templates/product.json`.
    #[serde(default)]
    pub template_suffix: Option<String>,
    /// Whether the product is a gift card (`product.gift_card?`).
    #[serde(default)]
    pub gift_card: bool,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub metafields: Metafields,
    /// Handles of the products returned by product recommendations for this product.
    /// Defaults to other products from the same collections.
    #[serde(default)]
    pub recommendations: Option<Vec<String>>,
    /// Names of the selling plan groups (from `selling_plan_groups`) this product is sold
    /// with, in addition to the groups that list it in their own `products`.
    #[serde(default)]
    pub selling_plan_groups: Vec<String>,
    /// Whether the product can only be bought with a selling plan, like a product sold by
    /// subscription only. Defaults to `false`.
    #[serde(default)]
    pub requires_selling_plan: bool,
    /// `active`, `draft` or `archived`. Defaults to `active`. Only an active product that is
    /// published is on the storefront: a draft, an archived product or one that is not
    /// published has no page, is in no collection, and cannot be bought, but the Admin API
    /// lists it. What names it (a collection, a menu, an order of the data) leaves it out
    /// without an error.
    #[serde(default)]
    pub status: ProductStatus,
    /// Whether the product is published on the Online Store. Defaults to `true`.
    #[serde(default)]
    pub published: Option<bool>,
}

/// How a price adjustment of a selling plan changes the price.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AdjustmentType {
    /// `value` percent off the price of the variant.
    Percentage,
    /// `value` (an amount of money) off the price of the variant.
    FixedAmount,
    /// `value` (an amount of money) is the price.
    Price,
}

/// A price adjustment of a selling plan (`selling_plan.price_adjustments`).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct PriceAdjustmentInput {
    pub value_type: AdjustmentType,
    /// With `percentage`: the percentage, e.g. `10`. With `fixed_amount` and `price`: an
    /// amount of money, e.g. `"2.00"` or `200`.
    pub value: Money,
    /// The number of orders the adjustment applies to. Every order when omitted.
    #[serde(default)]
    pub order_count: Option<u32>,
}

/// How the amount due at checkout is expressed.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CheckoutChargeType {
    /// `value` percent of the price.
    Percentage,
    /// `value` (an amount of money).
    Price,
}

/// What is paid at checkout, for plans that take a deposit (`selling_plan.checkout_charge`).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CheckoutChargeInput {
    pub value_type: CheckoutChargeType,
    /// With `percentage`: the percentage, e.g. `50`. With `price`: an amount of money.
    pub value: Money,
}

/// A selling plan: one way of buying a product, such as "Deliver every month, 10% off".
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SellingPlanInput {
    /// Generated from the names of the group and of the plan when omitted.
    #[serde(default)]
    pub id: Option<u64>,
    /// The name shown to customers, e.g. `"Deliver every month, 10% off"`.
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    /// One value per option of the group, e.g. `["Every month"]`. Defaults to the plan's name.
    #[serde(default)]
    pub options: Vec<String>,
    /// How the plan changes the price: at most two adjustments, the first one applies to the
    /// first orders. No adjustment means the price of the variant.
    #[serde(default)]
    pub price_adjustments: Vec<PriceAdjustmentInput>,
    /// Whether the plan delivers more than once. Defaults to `true`.
    #[serde(default)]
    pub recurring_deliveries: Option<bool>,
    /// What is paid at checkout. Defaults to the whole price (`percentage`, `100`).
    #[serde(default)]
    pub checkout_charge: Option<CheckoutChargeInput>,
}

/// A group of selling plans (`product.selling_plan_groups`): what a subscription app creates
/// for "Subscribe and save". Products are sold with a group when the group lists them in
/// `products`, or when they name the group in their own `selling_plan_groups`.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SellingPlanGroupInput {
    /// The name shown to customers, e.g. `"Subscribe and save"`. Products refer to the group
    /// by this name.
    pub name: String,
    /// The id of the app that created the group (`selling_plan_group.app_id`).
    #[serde(default)]
    pub app_id: Option<String>,
    /// The names of the options the plans differ by. Defaults to one option,
    /// `"Delivery frequency"`.
    #[serde(default)]
    pub options: Vec<String>,
    /// The plans of the group. At least one.
    pub selling_plans: Vec<SellingPlanInput>,
    /// Handles of the products sold with these plans.
    #[serde(default)]
    pub products: Vec<String>,
}

/// A place the store stocks products at, where customers can pick up their orders
/// (`variant.store_availabilities`, `store_availability.location`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LocationInput {
    #[serde(default)]
    pub id: Option<u64>,
    /// The name of the location. Variants refer to it by this name.
    pub name: String,
    #[serde(default)]
    pub address: Option<AddressInput>,
    /// Whether orders can be picked up at the location. Defaults to `true`.
    #[serde(default)]
    pub pick_up_enabled: Option<bool>,
    /// How long a pickup order takes to be ready. Defaults to `"Usually ready in 24 hours"`.
    #[serde(default)]
    pub pick_up_time: Option<String>,
    /// Whether the location is a shop that sells in person. Defaults to `true`.
    #[serde(default)]
    pub physical_storefront: Option<bool>,
    #[serde(default)]
    pub latitude: Option<f64>,
    #[serde(default)]
    pub longitude: Option<f64>,
    #[serde(default)]
    pub metafields: Metafields,
}

/// How a collection orders its products by default.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
pub enum SortOrder {
    #[default]
    #[serde(rename = "manual")]
    Manual,
    #[serde(rename = "best-selling")]
    BestSelling,
    #[serde(rename = "title-ascending")]
    TitleAscending,
    #[serde(rename = "title-descending")]
    TitleDescending,
    #[serde(rename = "price-ascending")]
    PriceAscending,
    #[serde(rename = "price-descending")]
    PriceDescending,
    #[serde(rename = "created-ascending")]
    CreatedAscending,
    #[serde(rename = "created-descending")]
    CreatedDescending,
}

impl SortOrder {
    pub fn as_str(self) -> &'static str {
        match self {
            SortOrder::Manual => "manual",
            SortOrder::BestSelling => "best-selling",
            SortOrder::TitleAscending => "title-ascending",
            SortOrder::TitleDescending => "title-descending",
            SortOrder::PriceAscending => "price-ascending",
            SortOrder::PriceDescending => "price-descending",
            SortOrder::CreatedAscending => "created-ascending",
            SortOrder::CreatedDescending => "created-descending",
        }
    }

    pub fn parse(value: &str) -> Option<SortOrder> {
        Some(match value {
            "manual" => SortOrder::Manual,
            "best-selling" => SortOrder::BestSelling,
            "title-ascending" => SortOrder::TitleAscending,
            "title-descending" => SortOrder::TitleDescending,
            "price-ascending" => SortOrder::PriceAscending,
            "price-descending" => SortOrder::PriceDescending,
            "created-ascending" => SortOrder::CreatedAscending,
            "created-descending" => SortOrder::CreatedDescending,
            _ => return None,
        })
    }
}

/// A rule of an automated collection: products matching it are included.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CollectionRule {
    /// What to look at: `tag`, `type`, `vendor`, `title`, `price` (cents) or
    /// `compare_at_price` (cents).
    pub column: RuleColumn,
    /// Defaults to `equals`.
    #[serde(default)]
    pub relation: RuleRelation,
    /// The value compared with, e.g. `"sale"` for a tag or `"5000"` for a price in cents.
    pub condition: String,
}

/// The product property an automated collection rule looks at.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RuleColumn {
    Tag,
    Type,
    Vendor,
    Title,
    Price,
    CompareAtPrice,
}

/// How an automated collection rule compares the property to its condition.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RuleRelation {
    #[default]
    Equals,
    NotEquals,
    Contains,
    NotContains,
    StartsWith,
    EndsWith,
    GreaterThan,
    LessThan,
}

/// A collection of products.
///
/// A collection named `all` containing every product always exists; define it yourself only
/// to change its title or order.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CollectionInput {
    /// Lets editors validate and autocomplete the file, e.g. `"../schema/collection.schema.json"`.
    #[serde(default, rename = "$schema", skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    #[serde(default)]
    pub id: Option<u64>,
    pub title: String,
    #[serde(default)]
    pub handle: Option<String>,
    /// HTML description.
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub image: Option<ImageInput>,
    /// Handles of the products in the collection, in manual order.
    #[serde(default)]
    pub products: Vec<String>,
    /// Makes the collection automated: products matching the rules are added after the ones
    /// listed in `products`.
    #[serde(default)]
    pub rules: Vec<CollectionRule>,
    /// With several rules: `true` to match any of them, `false` (default) to match all.
    #[serde(default)]
    pub disjunctive: bool,
    /// The default order of the products. Defaults to `manual`.
    #[serde(default)]
    pub sort_order: SortOrder,
    /// Selects `templates/collection.<suffix>.json`.
    #[serde(default)]
    pub template_suffix: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub metafields: Metafields,
}

/// A page (`/pages/<handle>`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct PageInput {
    /// Lets editors validate and autocomplete the file, e.g. `"../schema/page.schema.json"`.
    #[serde(default, rename = "$schema", skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    #[serde(default)]
    pub id: Option<u64>,
    pub title: String,
    #[serde(default)]
    pub handle: Option<String>,
    /// HTML content.
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub author: Option<String>,
    /// Selects `templates/page.<suffix>.json`, e.g. `"contact"`.
    #[serde(default)]
    pub template_suffix: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub metafields: Metafields,
}

/// A comment on an article.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CommentInput {
    #[serde(default)]
    pub id: Option<u64>,
    pub author: String,
    #[serde(default)]
    pub email: Option<String>,
    /// HTML content.
    pub content: String,
    #[serde(default)]
    pub created_at: Option<String>,
}

/// A blog post.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ArticleInput {
    #[serde(default)]
    pub id: Option<u64>,
    pub title: String,
    #[serde(default)]
    pub handle: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    /// HTML content.
    #[serde(default)]
    pub content: String,
    /// HTML excerpt. `article.excerpt_or_content` falls back to the content.
    #[serde(default)]
    pub excerpt: Option<String>,
    #[serde(default)]
    pub image: Option<ImageInput>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub comments: Vec<CommentInput>,
    #[serde(default)]
    pub template_suffix: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub metafields: Metafields,
}

/// A blog (`/blogs/<handle>`) and its articles.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct BlogInput {
    /// Lets editors validate and autocomplete the file, e.g. `"../schema/blog.schema.json"`.
    #[serde(default, rename = "$schema", skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    #[serde(default)]
    pub id: Option<u64>,
    pub title: String,
    #[serde(default)]
    pub handle: Option<String>,
    /// Articles, newest first unless they carry `published_at` dates.
    #[serde(default)]
    pub articles: Vec<ArticleInput>,
    /// Whether readers can comment. Defaults to `false`.
    #[serde(default)]
    pub comments_enabled: bool,
    /// Whether comments wait for approval. Defaults to `false`.
    #[serde(default)]
    pub moderated: bool,
    #[serde(default)]
    pub template_suffix: Option<String>,
    #[serde(default)]
    pub metafields: Metafields,
}

/// A link in a navigation menu.
///
/// Point it at a resource with exactly one of `url`, `collection`, `product`, `page`, `blog`,
/// `article` or `policy`; the URL and the link type follow from it. A link with none of them
/// points to `#`.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LinkInput {
    pub title: String,
    /// A literal URL: `/`, `/collections/all`, `/search`, `https://example.com`.
    #[serde(default)]
    pub url: Option<String>,
    /// Handle of a collection.
    #[serde(default)]
    pub collection: Option<String>,
    /// Handle of a product.
    #[serde(default)]
    pub product: Option<String>,
    /// Handle of a page.
    #[serde(default)]
    pub page: Option<String>,
    /// Handle of a blog.
    #[serde(default)]
    pub blog: Option<String>,
    /// An article as `<blog-handle>/<article-handle>`.
    #[serde(default)]
    pub article: Option<String>,
    /// A policy: `privacy-policy`, `refund-policy`, `shipping-policy`, `terms-of-service`.
    #[serde(default)]
    pub policy: Option<String>,
    /// Nested links (up to three levels, like the Shopify admin).
    #[serde(default)]
    pub links: Vec<LinkInput>,
}

/// A navigation menu (`linklists.<handle>`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MenuInput {
    /// Lets editors validate and autocomplete the file, e.g. `"../schema/menu.schema.json"`.
    #[serde(default, rename = "$schema", skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Defaults to the handle, title-cased.
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub links: Vec<LinkInput>,
}

/// A postal address. Every field is optional.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct AddressInput {
    #[serde(default)]
    pub id: Option<u64>,
    #[serde(default)]
    pub first_name: Option<String>,
    #[serde(default)]
    pub last_name: Option<String>,
    #[serde(default)]
    pub company: Option<String>,
    #[serde(default)]
    pub address1: Option<String>,
    #[serde(default)]
    pub address2: Option<String>,
    #[serde(default)]
    pub city: Option<String>,
    /// Province or state name, e.g. `"Ontario"`.
    #[serde(default)]
    pub province: Option<String>,
    /// E.g. `"ON"`.
    #[serde(default)]
    pub province_code: Option<String>,
    /// Country name, e.g. `"Canada"`.
    #[serde(default)]
    pub country: Option<String>,
    /// ISO 3166-1 alpha-2 code, e.g. `"CA"`.
    #[serde(default)]
    pub country_code: Option<String>,
    #[serde(default)]
    pub zip: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
}

/// A line of an order.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct OrderLineInput {
    /// A variant, by id or SKU, or a product handle (its first variant is used).
    pub variant: VariantRef,
    /// Defaults to 1.
    #[serde(default = "one")]
    pub quantity: u32,
}

fn one() -> u32 {
    1
}

/// An order of a customer, shown on account pages.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct OrderInput {
    #[serde(default)]
    pub id: Option<u64>,
    /// The order name, e.g. `"#1001"`. Generated when omitted.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    /// `paid`, `pending`, `refunded`, ... Defaults to `paid`.
    #[serde(default)]
    pub financial_status: Option<String>,
    /// `fulfilled`, `unfulfilled`, `partial`. Defaults to `unfulfilled`.
    #[serde(default)]
    pub fulfillment_status: Option<String>,
    #[serde(default)]
    pub line_items: Vec<OrderLineInput>,
    #[serde(default)]
    pub shipping_address: Option<AddressInput>,
    #[serde(default)]
    pub billing_address: Option<AddressInput>,
    #[serde(default)]
    pub shipping_price: Option<Money>,
    #[serde(default)]
    pub tax_price: Option<Money>,
    #[serde(default)]
    pub cancelled: bool,
    #[serde(default)]
    pub note: Option<String>,
    /// What the customer sent back, as the customer account shows it.
    #[serde(default)]
    pub returns: Vec<OrderReturnInput>,
}

/// A return of an order.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct OrderReturnInput {
    /// `requested`, `open` or `closed`. Defaults to `open`.
    #[serde(default)]
    pub status: Option<String>,
    /// The lines sent back, by their variant, and how many of each. Defaults to every line of
    /// the order.
    #[serde(default)]
    pub line_items: Vec<OrderLineInput>,
}

/// A customer. Sessions log in as a customer by email (see `session.customer`), and the checkout
/// of an app lists the customers as login profiles: "Log in" logs the checkout in as one of them,
/// with their addresses (the first is the default) and, for a B2B customer, their locations.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CustomerInput {
    /// Lets editors validate and autocomplete the file, e.g. `"../schema/customer.schema.json"`.
    #[serde(default, rename = "$schema", skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    #[serde(default)]
    pub id: Option<u64>,
    pub email: String,
    #[serde(default)]
    pub first_name: Option<String>,
    #[serde(default)]
    pub last_name: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub accepts_marketing: bool,
    /// Defaults to `true`.
    #[serde(default)]
    pub has_account: Option<bool>,
    #[serde(default)]
    pub tax_exempt: bool,
    /// The first address is the default one (`customer.default_address`).
    #[serde(default)]
    pub addresses: Vec<AddressInput>,
    #[serde(default)]
    pub orders: Vec<OrderInput>,
    /// The name of a company in `companies`: the customer buys for it (B2B).
    #[serde(default)]
    pub company: Option<String>,
    /// The names of the locations of the company the customer can buy for. Defaults to all
    /// of them.
    #[serde(default)]
    pub company_locations: Vec<String>,
    /// What the company knows of the customer as a buyer: their job title, language, dates.
    /// Checkout Functions read it as `purchasingCompany.contact`.
    #[serde(default)]
    pub company_contact: Option<CompanyContactInput>,
    #[serde(default)]
    pub metafields: Metafields,
}

/// A customer as a contact of their company (B2B): `purchasingCompany.contact` of a checkout
/// Function.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CompanyContactInput {
    /// The job title of the contact, e.g. `"Purchasing manager"`.
    #[serde(default)]
    pub title: Option<String>,
    /// The language of the contact, e.g. `"fr"`. None when absent.
    #[serde(default)]
    pub locale: Option<String>,
    /// Defaults to the creation date of the company.
    #[serde(default)]
    pub created_at: Option<String>,
    /// Defaults to `created_at`.
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// A place a company buys for (`customer.current_location`): a branch, a shop, a warehouse.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CompanyLocationInput {
    #[serde(default)]
    pub id: Option<u64>,
    pub name: String,
    /// The id the merchant gives the location in its own systems.
    #[serde(default)]
    pub external_id: Option<String>,
    /// Where orders of this location ship to.
    #[serde(default)]
    pub shipping_address: Option<AddressInput>,
    /// The tax number of the location, e.g. a VAT number.
    #[serde(default)]
    pub tax_registration_id: Option<String>,
    /// The preferred language of the location, e.g. `"fr"`. None when absent.
    #[serde(default)]
    pub locale: Option<String>,
    /// Defaults to the creation date of the company.
    #[serde(default)]
    pub created_at: Option<String>,
    /// Defaults to `created_at`.
    #[serde(default)]
    pub updated_at: Option<String>,
    /// The number of orders placed at the location, which checkout Functions read as
    /// `ordersCount`. The orders of the customers are not counted: defaults to 0.
    #[serde(default)]
    pub orders_count: Option<u32>,
    /// The amount spent at the location (`totalSpent`), e.g. `"1250.00"`. Defaults to 0.
    #[serde(default)]
    pub total_spent: Option<Money>,
    #[serde(default)]
    pub metafields: Metafields,
}

/// A company that buys from the store (B2B). A customer whose `company` names it is a B2B
/// customer: `customer.b2b?` is true, and `customer.current_company` is this company.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CompanyInput {
    #[serde(default)]
    pub id: Option<u64>,
    /// The name customers refer to the company by.
    pub name: String,
    /// The id the merchant gives the company in its own systems.
    #[serde(default)]
    pub external_id: Option<String>,
    /// The places the company buys for. The first one is selected when a customer logs in.
    #[serde(default)]
    pub locations: Vec<CompanyLocationInput>,
    /// Defaults to a fixed date, 2024-01-01 plus one day per company.
    #[serde(default)]
    pub created_at: Option<String>,
    /// Defaults to `created_at`.
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub metafields: Metafields,
}

/// A store policy (`shop.refund_policy`, `/policies/refund-policy`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct PolicyInput {
    /// Defaults to the standard title of the policy.
    #[serde(default)]
    pub title: Option<String>,
    /// HTML body.
    pub body: String,
}

/// The store policies. Each one that is set gets a page under `/policies/`.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct PoliciesInput {
    #[serde(default)]
    pub privacy_policy: Option<PolicyInput>,
    #[serde(default)]
    pub refund_policy: Option<PolicyInput>,
    #[serde(default)]
    pub shipping_policy: Option<PolicyInput>,
    #[serde(default)]
    pub terms_of_service: Option<PolicyInput>,
    #[serde(default)]
    pub subscription_policy: Option<PolicyInput>,
}

/// The brand assets of the store (`shop.brand`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct BrandInput {
    #[serde(default)]
    pub slogan: Option<String>,
    #[serde(default)]
    pub short_description: Option<String>,
    #[serde(default)]
    pub logo: Option<ImageInput>,
    #[serde(default)]
    pub square_logo: Option<ImageInput>,
    #[serde(default)]
    pub cover_image: Option<ImageInput>,
    #[serde(default)]
    pub favicon: Option<ImageInput>,
    /// Brand colors as CSS hex strings, e.g. `{"primary": ["#112233"], "secondary": []}`.
    #[serde(default)]
    pub colors: Option<Json>,
}

/// General store information (the `shop` object). Every field has a sensible default.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ShopInput {
    #[serde(default)]
    pub id: Option<u64>,
    /// Defaults to `"Local Store"`.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    /// The primary domain, without scheme. Defaults to the host the server is reached on.
    #[serde(default)]
    pub domain: Option<String>,
    /// The `*.myshopify.com` domain. Defaults to a value derived from the name.
    #[serde(default)]
    pub permanent_domain: Option<String>,
    /// ISO 4217 code of the store currency. Defaults to `USD`.
    #[serde(default)]
    pub currency: Option<String>,
    /// How `money` formats amounts, e.g. `"${{amount}}"` or `"{{amount_with_comma_separator}} €"`.
    /// Defaults to the usual format of the currency. Only for the store currency: a market in
    /// another currency has Shopify's format of that currency.
    #[serde(default)]
    pub money_format: Option<String>,
    /// How `money_with_currency` formats amounts, e.g. `"${{amount}} USD"`.
    #[serde(default)]
    pub money_with_currency_format: Option<String>,
    /// IANA time zone used to display dates, e.g. `"Europe/Paris"`. Defaults to `UTC`.
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub address: Option<AddressInput>,
    #[serde(default)]
    pub policies: PoliciesInput,
    /// Payment icons to show, e.g. `["visa", "master", "american_express", "paypal"]`.
    #[serde(default)]
    pub enabled_payment_types: Option<Vec<String>>,
    /// Whether customer accounts exist at all. Defaults to `true`.
    #[serde(default)]
    pub customer_accounts_enabled: Option<bool>,
    /// Whether checking out as a guest is possible. Defaults to `true`.
    #[serde(default)]
    pub customer_accounts_optional: Option<bool>,
    /// Whether prices include taxes. Defaults to `false`.
    #[serde(default)]
    pub taxes_included: bool,
    /// The message shown on the password page.
    #[serde(default)]
    pub password_message: Option<String>,
    /// The password the `/password` page accepts. Defaults to `"password"`. The storefront is
    /// never locked: the page is there to be worked on, and nothing leads to it.
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub brand: Option<BrandInput>,
    #[serde(default)]
    pub metafields: Metafields,
}

impl ShopInput {
    /// The shop's currency code, upper-cased: `USD` when the data gives none.
    pub fn currency(&self) -> String {
        self.currency.as_deref().unwrap_or("USD").to_uppercase()
    }
}

/// A country the store sells to.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CountryInput {
    /// ISO 3166-1 alpha-2 code, e.g. `"FR"`.
    pub iso_code: String,
    /// Defaults to the name Shopify gives the country in the language of the page: `United
    /// States`, `États-Unis` on `/fr/`. A name given here is the same in every language.
    #[serde(default)]
    pub name: Option<String>,
    /// ISO 4217 code of the currency its buyers pay in: prices, the cart and the checkout are
    /// in it. Defaults to the `currency` of its market, else the store currency.
    #[serde(default)]
    pub currency: Option<String>,
    /// `metric` or `imperial`. Defaults to `metric`.
    #[serde(default)]
    pub unit_system: Option<String>,
    /// Whether to list the country among the popular ones.
    #[serde(default)]
    pub popular: bool,
    /// The provinces the store ships to, by code (`["CA", "OR", "WA"]`): those a country
    /// selector offers (`data-provinces` of `country_option_tags`), sorted by name as Shopify
    /// lists them. Defaults to every province Shopify lists for the country (states, regions,
    /// prefectures); a country Shopify lists none for has none.
    #[serde(default)]
    pub provinces: Option<Vec<String>>,
}

/// A language the store is published in.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LanguageInput {
    /// Locale code, e.g. `"en"`, `"fr"`, `"pt-BR"`.
    pub iso_code: String,
    /// The language's name in English. Defaults to a built-in name.
    #[serde(default)]
    pub name: Option<String>,
    /// The language's name in that language. Defaults to a built-in name.
    #[serde(default)]
    pub endonym_name: Option<String>,
}

/// The countries and languages the store sells in (the `localization` object).
///
/// The first language is the primary one and is served at `/`; the others are served under
/// `/<iso_code>/`. Defaults to one country, the shop's (`shop.address.country_code`, else `US`),
/// and the theme's default language.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct LocalizationInput {
    #[serde(default)]
    pub countries: Vec<CountryInput>,
    #[serde(default)]
    pub languages: Vec<LanguageInput>,
    /// Groups of countries sold as one market. A country in none of them is a market of its
    /// own, named after the country.
    #[serde(default)]
    pub markets: Vec<MarketInput>,
}

/// A market: the countries the store sells to as one, as the theme sees it in
/// `localization.market` and `country.market`, and checkout Functions in `localization.market`
/// and `MailingAddress.market`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MarketInput {
    /// What the theme and the Functions call the market (its `handle`): `"europe"`.
    pub handle: String,
    /// The ISO 3166-1 alpha-2 codes of its countries, which are in `localization.countries`.
    pub countries: Vec<String>,
    /// The languages its countries are offered (`country.available_languages`, in this order),
    /// by ISO code, which are in `localization.languages`. The first is the market's default
    /// language: a visitor who switches to one of its countries in a language it does not offer
    /// gets it. Defaults to every language of the store.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub languages: Vec<String>,
    #[serde(default)]
    pub metafields: Metafields,
    /// Serves the market under subfolders of its own, as a Shopify market's web presence does:
    /// `"ca"` serves it at `/en-ca/`, `/fr-ca/`, one per language. Two letters at least. Without
    /// it, the market is served at `/`, with the primary market.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subfolder_suffix: Option<String>,
    /// The currency its countries pay in, by ISO 4217 code (`"EUR"`), as a Shopify market's
    /// base currency: prices, the cart and the checkout are in it. A country's own `currency`
    /// wins. Defaults to the store currency.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub currency: Option<String>,
    /// What one unit of the store currency is worth in the market's currency, as a decimal
    /// string (`"0.92"`): prices are converted with it, as with a manual exchange rate on
    /// Shopify. Defaults to 1, since lsf has no exchange rates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<String>,
    /// Fixed prices in the market's currency, as a Shopify price list has them, which are not
    /// converted: by variant (a SKU, an id, or a product handle for each of its variants), a
    /// price (`"25.00"`) or `{"price": "25.00", "compare_at_price": "30.00"}`.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub prices: IndexMap<String, FixedPriceInput>,
}

/// A fixed price of a market: a price, or a price and a compare-at price.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum FixedPriceInput {
    Price(Money),
    WithCompareAt(FixedPriceObject),
}

/// A fixed price with its compare-at price.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct FixedPriceObject {
    pub price: Money,
    /// None when omitted: a fixed price has the compare-at price it is given.
    #[serde(default)]
    pub compare_at_price: Option<Money>,
}

/// A file in `files/` that needs metadata. Files without an entry work too.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct FileInput {
    #[serde(default)]
    pub alt: Option<String>,
    /// Size to assume when the file itself is absent (a placeholder is generated).
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub focal_point: Option<FocalPoint>,
}

/// A metaobject entry (`metaobjects.<type>.<handle>`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MetaobjectInput {
    pub handle: String,
    /// Field values, with the same shorthand as metafields.
    #[serde(default)]
    pub fields: IndexMap<String, MetafieldInput>,
    /// The entry in the store's other languages, by language (an `iso_code` of
    /// `localization.languages`) then field key: `{"fr": {"question": "Combien ?"}}`. A value
    /// is written as the field's (a string, a rich text object, a list), and only the fields
    /// Shopify translates take one: text, rich text, JSON, links, URLs, files, and the lists
    /// of single line texts, links, URLs and files. On `/fr/...` a field shows its French
    /// value, else its own.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub translations: IndexMap<String, IndexMap<String, Json>>,
    /// Selects `templates/metaobject/<type>.<suffix>.json` instead of
    /// `templates/metaobject/<type>.json` for the page of the entry, which is
    /// `/pages/<url_handle>/<handle>` (`url_handle` of its definition, else its type).
    #[serde(default)]
    pub template_suffix: Option<String>,
}

/// The Shopify resource type a metafield definition belongs to (`MetafieldOwnerType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MetafieldOwnerType {
    ApiPermission,
    Article,
    Blog,
    #[serde(rename = "CARTTRANSFORM")]
    Carttransform,
    Collection,
    Company,
    CompanyLocation,
    Customer,
    DeliveryCustomization,
    Discount,
    #[serde(rename = "DRAFTORDER")]
    Draftorder,
    FulfillmentConstraintRule,
    GiftCardTransaction,
    Location,
    Market,
    Order,
    OrderRoutingLocationRule,
    Page,
    PaymentCustomization,
    Product,
    #[serde(rename = "PRODUCTVARIANT")]
    Productvariant,
    SellingPlan,
    Shop,
    Transfer,
    Validation,
}

impl MetafieldOwnerType {
    /// The Shopify GraphQL enum name (`PRODUCT`, `PRODUCTVARIANT`, `ORDER`, ...).
    pub fn as_str(self) -> &'static str {
        match self {
            MetafieldOwnerType::ApiPermission => "API_PERMISSION",
            MetafieldOwnerType::Article => "ARTICLE",
            MetafieldOwnerType::Blog => "BLOG",
            MetafieldOwnerType::Carttransform => "CARTTRANSFORM",
            MetafieldOwnerType::Collection => "COLLECTION",
            MetafieldOwnerType::Company => "COMPANY",
            MetafieldOwnerType::CompanyLocation => "COMPANY_LOCATION",
            MetafieldOwnerType::Customer => "CUSTOMER",
            MetafieldOwnerType::DeliveryCustomization => "DELIVERY_CUSTOMIZATION",
            MetafieldOwnerType::Discount => "DISCOUNT",
            MetafieldOwnerType::Draftorder => "DRAFTORDER",
            MetafieldOwnerType::FulfillmentConstraintRule => "FULFILLMENT_CONSTRAINT_RULE",
            MetafieldOwnerType::GiftCardTransaction => "GIFT_CARD_TRANSACTION",
            MetafieldOwnerType::Location => "LOCATION",
            MetafieldOwnerType::Market => "MARKET",
            MetafieldOwnerType::Order => "ORDER",
            MetafieldOwnerType::OrderRoutingLocationRule => "ORDER_ROUTING_LOCATION_RULE",
            MetafieldOwnerType::Page => "PAGE",
            MetafieldOwnerType::PaymentCustomization => "PAYMENT_CUSTOMIZATION",
            MetafieldOwnerType::Product => "PRODUCT",
            MetafieldOwnerType::Productvariant => "PRODUCTVARIANT",
            MetafieldOwnerType::SellingPlan => "SELLING_PLAN",
            MetafieldOwnerType::Shop => "SHOP",
            MetafieldOwnerType::Transfer => "TRANSFER",
            MetafieldOwnerType::Validation => "VALIDATION",
        }
    }
}

/// Admin API access level for a metafield or metaobject definition (`MetafieldAdminAccess` /
/// `MetaobjectAdminAccess`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DefinitionAdminAccess {
    MerchantRead,
    MerchantReadWrite,
    Private,
    PublicRead,
    PublicReadWrite,
}

impl DefinitionAdminAccess {
    pub fn as_str(self) -> &'static str {
        match self {
            DefinitionAdminAccess::MerchantRead => "MERCHANT_READ",
            DefinitionAdminAccess::MerchantReadWrite => "MERCHANT_READ_WRITE",
            DefinitionAdminAccess::Private => "PRIVATE",
            DefinitionAdminAccess::PublicRead => "PUBLIC_READ",
            DefinitionAdminAccess::PublicReadWrite => "PUBLIC_READ_WRITE",
        }
    }
}

/// Storefront API access level for a metafield or metaobject definition
/// (`MetafieldStorefrontAccess` / `MetaobjectStorefrontAccess`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DefinitionStorefrontAccess {
    None,
    PublicRead,
}

impl DefinitionStorefrontAccess {
    pub fn as_str(self) -> &'static str {
        match self {
            DefinitionStorefrontAccess::None => "NONE",
            DefinitionStorefrontAccess::PublicRead => "PUBLIC_READ",
        }
    }
}

/// Customer Account API access level for a metafield definition
/// (`MetafieldCustomerAccountAccess`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MetafieldCustomerAccountAccess {
    None,
    Read,
    ReadWrite,
}

impl MetafieldCustomerAccountAccess {
    pub fn as_str(self) -> &'static str {
        match self {
            MetafieldCustomerAccountAccess::None => "NONE",
            MetafieldCustomerAccountAccess::Read => "READ",
            MetafieldCustomerAccountAccess::ReadWrite => "READ_WRITE",
        }
    }
}

/// Customer Account API access level for a metaobject definition
/// (`MetaobjectCustomerAccountAccess`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MetaobjectCustomerAccountAccess {
    None,
    Read,
}

impl MetaobjectCustomerAccountAccess {
    pub fn as_str(self) -> &'static str {
        match self {
            MetaobjectCustomerAccountAccess::None => "NONE",
            MetaobjectCustomerAccountAccess::Read => "READ",
        }
    }
}

/// Access controls of a metafield definition (`MetafieldAccess`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MetafieldAccessInput {
    /// Admin API access. Only allowed on app-owned namespaces (`$app` or `$app:<name>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin: Option<DefinitionAdminAccess>,
    /// Storefront API access (`NONE` or `PUBLIC_READ`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storefront: Option<DefinitionStorefrontAccess>,
    /// Customer Account API access (`NONE`, `READ`, or `READ_WRITE`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub customer_account: Option<MetafieldCustomerAccountAccess>,
}

/// Access controls of a metaobject definition (`MetaobjectAccess`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MetaobjectAccessInput {
    /// Admin API access. Only allowed on app-owned types (`$app:<type>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin: Option<DefinitionAdminAccess>,
    /// Storefront API access (`NONE` or `PUBLIC_READ`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storefront: Option<DefinitionStorefrontAccess>,
    /// Customer Account API access (`NONE` or `READ`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub customer_account: Option<MetaobjectCustomerAccountAccess>,
}

/// Enables or disables a capability: a boolean (`true` / `false`) or `{"enabled": true}`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum CapabilityFlag {
    Bool(bool),
    Object(CapabilityEnabled),
}

impl CapabilityFlag {
    pub fn is_enabled(&self) -> bool {
        match self {
            CapabilityFlag::Bool(enabled) => *enabled,
            CapabilityFlag::Object(object) => object.enabled,
        }
    }
}

/// A capability toggle written as an object, matching Shopify's GraphQL input shape.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CapabilityEnabled {
    pub enabled: bool,
}

/// Capabilities of a metafield definition (`MetafieldCapabilities`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MetafieldCapabilitiesInput {
    /// Allows filtering by this metafield in the Shopify admin (`adminFilterable`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin_filterable: Option<CapabilityFlag>,
    /// Allows querying this metafield in ShopifyQL analytics (`analyticsQueryable`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analytics_queryable: Option<CapabilityFlag>,
    /// Copies matching cart metafields to orders (`cartToOrderCopyable`). Only valid for `ORDER`
    /// definitions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cart_to_order_copyable: Option<CapabilityFlag>,
    /// Allows using this metafield in automated collection conditions
    /// (`smartCollectionCondition`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smart_collection_condition: Option<CapabilityFlag>,
    /// Enforces unique values across owners (`uniqueValues`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique_values: Option<CapabilityFlag>,
}

/// A validation rule on a metafield definition or metaobject field definition
/// (`MetafieldDefinitionValidationInput`).
///
/// For `metaobject_definition_id` / `metaobject_definition_ids` (or the portable aliases
/// `metaobject_definition_type` / `metaobject_definition_types`), write portable metaobject type
/// names (e.g. `"look"`, `"$app:author"`, or `["look", "designer"]`) instead of shop-specific
/// GIDs; lsf validates them against the store's metaobject definitions and resolves them to the
/// local shop's definition GIDs in the Admin API.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MetafieldValidationInput {
    /// Validation rule name: `min`, `max`, `regex`, `choices`, `max_precision`, `scale_min`,
    /// `scale_max`, `schema`, `allowed_domains`, `file_type_options`, `list.min`, `list.max`,
    /// `metaobject_definition_id` (or `metaobject_definition_type`), `metaobject_definition_ids`
    /// (or `metaobject_definition_types`), `product_taxonomy_attribute_handle`.
    pub name: String,
    /// Rule value as a string (Shopify's format, e.g. `"500"`, `"[\"gold\",\"silver\"]"`,
    /// `"look"`), or as a JSON number, array or object.
    pub value: Json,
}

/// A metafield definition (`MetafieldDefinition`), declared in `metafield_definitions` of a data
/// file or one per file (or an array) in `metafield_definitions/`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MetafieldDefinitionInput {
    /// Lets editors validate and autocomplete the file, e.g.
    /// `"../schema/metafield-definition.schema.json"`.
    #[serde(default, rename = "$schema", skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// The Shopify resource type this definition applies to, e.g. `PRODUCT`, `PRODUCTVARIANT`,
    /// `COLLECTION`, `CUSTOMER`, `ORDER`, `SHOP`.
    pub owner_type: MetafieldOwnerType,
    /// Namespace (3–255 characters of letters, digits, `-`, `_`, or `$app` / `$app:<name>`).
    /// Defaults to `"$app"` when omitted, matching the Admin API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    /// Key (2–64 characters of letters, digits, `-`, `_`).
    pub key: String,
    /// Human-readable name shown in the Shopify admin. Defaults to a humanized form of `key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Description of the definition (at most 255 characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Shopify metafield type, e.g. `single_line_text_field`, `multi_line_text_field`,
    /// `number_integer`, `metaobject_reference`, `list.product_reference`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Validation rules for values of this metafield (`min`, `max`, `regex`, `choices`,
    /// `scale_min`, `scale_max`, `list.min`, `list.max`, `metaobject_definition_id`, ...).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub validations: Vec<MetafieldValidationInput>,
    /// Whether the definition is pinned in the Shopify admin. Pinned definitions get sequential
    /// `pinnedPosition` values starting from 1 per `owner_type` (at most 20).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    /// Explicit 1-based pinned position (1–20). Setting this pins the definition at that position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_position: Option<u32>,
    /// Access controls (`admin`, `storefront`, `customer_account`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<MetafieldAccessInput>,
    /// Definition capabilities (`admin_filterable`, `analytics_queryable`,
    /// `cart_to_order_copyable`, `smart_collection_condition`, `unique_values`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<MetafieldCapabilitiesInput>,
    /// Marks the definition as a Shopify standard metafield definition (e.g.
    /// `descriptors.care_guide`, `reviews.rating`). Allows reserved `shopify` / `shopify--*`
    /// namespaces and populates `standardTemplate` in the Admin API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standard_template: Option<bool>,
}

/// Capabilities of a metaobject field definition (`MetaobjectFieldDefinitionCapabilities`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MetaobjectFieldCapabilitiesInput {
    /// Allows filtering metaobject entries by this field in the admin (`adminFilterable`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admin_filterable: Option<CapabilityFlag>,
}

/// A field definition of a metaobject type (`MetaobjectFieldDefinition`).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MetaobjectFieldDefinitionInput {
    /// Field key (1–64 characters of letters, digits, `-`, `_`).
    pub key: String,
    /// Human-readable name. Defaults to a humanized form of `key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Description of the field (at most 255 characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Shopify metafield type, e.g. `single_line_text_field`, `list.product_reference`,
    /// `metaobject_reference`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Whether entries of this metaobject type must provide a value for this field.
    /// Defaults to `false`.
    #[serde(default)]
    pub required: bool,
    /// Validation rules for values of this field (`min`, `max`, `regex`, `choices`,
    /// `metaobject_definition_id`, ...).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub validations: Vec<MetafieldValidationInput>,
    /// Field capabilities (`admin_filterable`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<MetaobjectFieldCapabilitiesInput>,
}

/// Online Store capability data (`capabilities.onlineStore.data`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct OnlineStoreCapabilityDataInput {
    /// URL handle for the type's web pages (`/pages/<url_handle>/<handle>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_handle: Option<String>,
    /// Whether handle changes create redirects (`createRedirects` / `canCreateRedirects`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create_redirects: Option<bool>,
}

/// Online Store capability on a metaobject definition: a boolean, or an object with `url_handle`
/// and optional `enabled` / `create_redirects` / `data`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum OnlineStoreCapabilityInput {
    Bool(bool),
    Detailed(OnlineStoreCapabilityDetail),
}

/// Detailed Online Store capability configuration for a metaobject definition.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct OnlineStoreCapabilityDetail {
    /// Whether Online Store web pages are enabled. Defaults to `true` when this object is given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// URL handle for the type's web pages (`/pages/<url_handle>/<handle>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_handle: Option<String>,
    /// Whether handle changes create redirects (`canCreateRedirects`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create_redirects: Option<bool>,
    /// Nested `data` object (`{"url_handle": ..., "create_redirects": ...}`), matching Shopify's
    /// GraphQL input shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<OnlineStoreCapabilityDataInput>,
}

/// Renderable capability data (`capabilities.renderable.data`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct RenderableCapabilityDataInput {
    /// Key of the field holding the SEO meta title (`metaTitleKey`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta_title_key: Option<String>,
    /// Key of the field holding the SEO meta description (`metaDescriptionKey`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta_description_key: Option<String>,
}

/// Renderable capability on a metaobject definition: a boolean, or an object with SEO key fields.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum RenderableCapabilityInput {
    Bool(bool),
    Detailed(RenderableCapabilityDetail),
}

/// Detailed Renderable capability configuration for a metaobject definition.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct RenderableCapabilityDetail {
    /// Whether the renderable capability is enabled. Defaults to `true` when this object is given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Key of the field holding the SEO meta title (`metaTitleKey`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta_title_key: Option<String>,
    /// Key of the field holding the SEO meta description (`metaDescriptionKey`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta_description_key: Option<String>,
    /// Nested `data` object (`{"meta_title_key": ..., "meta_description_key": ...}`), matching
    /// Shopify's GraphQL input shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<RenderableCapabilityDataInput>,
}

/// Capabilities of a metaobject definition (`MetaobjectCapabilities`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MetaobjectCapabilitiesInput {
    /// Enables draft/active publish status on entries (`publishable`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publishable: Option<CapabilityFlag>,
    /// Enables translating entries (`translatable`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translatable: Option<CapabilityFlag>,
    /// Exposes entries as Online Store web pages (`onlineStore`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub online_store: Option<OnlineStoreCapabilityInput>,
    /// Enables SEO title and description metadata keys (`renderable`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderable: Option<RenderableCapabilityInput>,
}

/// The definition of a metaobject type (`metaobject_definitions.<type>`, or one per file in
/// `metaobject_definitions/`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct MetaobjectDefinitionInput {
    /// Lets editors validate and autocomplete the file, e.g.
    /// `"../schema/metaobject-definition.schema.json"`.
    #[serde(default, rename = "$schema", skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// The metaobject type (e.g. `"look"` or `"$app:author"`). Optional inside the
    /// `metaobject_definitions` map (where the map key is the type) and in a single-object
    /// `metaobject_definitions/<type>.json` file (where the file name is the default type);
    /// required in an array file.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Human-readable name shown in the Shopify admin. Defaults to a humanized form of the type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Description of the metaobject type (at most 255 characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Key of the field used as the display name for entries (`displayNameKey`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name_key: Option<String>,
    /// The handle of the type's web pages, Shopify's `capabilities.onlineStore.data.urlHandle`:
    /// the entries are served at `/pages/<url_handle>/<handle>`. Defaults to the type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_handle: Option<String>,
    /// Access controls (`admin`, `storefront`, `customer_account`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<MetaobjectAccessInput>,
    /// Capabilities (`publishable`, `translatable`, `online_store`, `renderable`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<MetaobjectCapabilitiesInput>,
    /// Marks the definition as a Shopify standard metaobject definition (e.g. `product_review`),
    /// populating `standardTemplate` in the Admin API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standard_template: Option<bool>,
    /// The fields of entries of this metaobject type (`fieldDefinitions`). When omitted, fields
    /// are inferred from the entries in `metaobjects`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_definitions: Option<Vec<MetaobjectFieldDefinitionInput>>,
}

/// A reference to a variant: its numeric id, its SKU, or a product handle (meaning that
/// product's first variant).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum VariantRef {
    Id(u64),
    SkuOrHandle(String),
}

/// A line of the cart a session starts with.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CartLineInput {
    /// A variant, by id or SKU, or a product handle (its first variant is used).
    pub variant: VariantRef,
    /// Defaults to 1.
    #[serde(default = "one")]
    pub quantity: u32,
    /// Line item properties, e.g. `{"Engraving": "Hello"}`.
    #[serde(default)]
    pub properties: IndexMap<String, String>,
    /// The selling plan the line is bought with: its name or its id. The product of the
    /// variant must be sold with it.
    #[serde(default)]
    pub selling_plan: Option<SellingPlanRef>,
}

/// A reference to a selling plan: its numeric id, or its name.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum SellingPlanRef {
    Id(u64),
    Name(String),
}

/// The cart a session starts with.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CartInput {
    #[serde(default)]
    pub items: Vec<CartLineInput>,
    #[serde(default)]
    pub note: Option<String>,
    /// Cart attributes.
    #[serde(default)]
    pub attributes: IndexMap<String, String>,
}

/// The state a browser session starts with. Tests can replace it per session through the
/// control API (`PUT /__lsf/session`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct SessionInput {
    /// Lets editors validate and autocomplete the file, e.g. `"../schema/session.schema.json"`.
    #[serde(default, rename = "$schema", skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Who is logged in: the email of a customer, `"default"` for the first customer of the
    /// data, or `"none"`. Nobody is logged in when omitted.
    #[serde(default)]
    pub customer: Option<String>,
    /// The content of the cart. Empty when omitted.
    #[serde(default)]
    pub cart: Option<CartInput>,
    /// ISO code of the selected country. When omitted, the visitor is in the shop's country
    /// (`shop.address.country_code`), the one of its primary market: the storefront shows it,
    /// and the checkout, until an address is entered, is in it (its Functions, its UI extensions
    /// and its address form read it). A shop in a country the store does not sell to uses the
    /// first country.
    #[serde(default)]
    pub country: Option<String>,
    /// For a B2B customer: the name of the company location they buy for. Defaults to the
    /// first one they have access to.
    #[serde(default)]
    pub company_location: Option<String>,
}

/// Who a gift card was sent to.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct GiftCardRecipientInput {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub nickname: Option<String>,
}

/// A URL redirect: a visit to `path` that finds nothing is sent to `target` with a `301`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct RedirectInput {
    /// The old path, `/old-tee.html`, matched whatever its case. A `/` is added in front of a
    /// path without one, as the Admin API adds it.
    pub path: String,
    /// Where it leads: a path of the store (`/products/tee`) or a URL.
    pub target: String,
}

/// An issued gift card, shown by `templates/gift_card.liquid` at the URL the `routes` command lists
/// (`/gift_cards/<shop id>/<token>`).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct GiftCardInput {
    /// The code customers redeem at checkout, e.g. `"WCGX7X97G74JGDGC"`.
    pub code: String,
    /// The value the card was issued with.
    pub initial_value: Money,
    /// What is left on the card. Defaults to `initial_value`.
    #[serde(default)]
    pub balance: Option<Money>,
    /// ISO 4217 code. Defaults to the shop's currency.
    #[serde(default)]
    pub currency: Option<String>,
    /// The day the card stops working, e.g. `"2026-12-31"`. A date before `now` makes the card
    /// `expired`.
    #[serde(default)]
    pub expires_on: Option<String>,
    /// `false` for a card the merchant disabled.
    #[serde(default)]
    pub enabled: Option<bool>,
    /// The email of the customer (from `customers`) the card belongs to.
    #[serde(default)]
    pub customer: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub recipient: Option<GiftCardRecipientInput>,
    /// When the card is scheduled to be sent to its recipient.
    #[serde(default)]
    pub send_on: Option<String>,
    /// The handle of the gift card product that was bought.
    #[serde(default)]
    pub product: Option<String>,
    /// Line item properties of the purchase.
    #[serde(default)]
    pub properties: IndexMap<String, String>,
    /// Selects `templates/gift_card.<suffix>.liquid`.
    #[serde(default)]
    pub template_suffix: Option<String>,
}

/// What kind of delivery a shipping rate is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CheckoutDeliveryKind {
    /// Delivered to the address.
    #[default]
    Shipping,
    /// Picked up in a store.
    PickUp,
    /// Delivered locally.
    Local,
}

/// A delivery option the local checkout offers to every address.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CheckoutShippingRateInput {
    /// What Functions and the page call the option: `"standard"`.
    pub handle: String,
    /// What the buyer sees. Defaults to the handle.
    #[serde(default)]
    pub title: Option<String>,
    /// The cost, e.g. `"4.90"`.
    pub price: Money,
    #[serde(default)]
    pub description: Option<String>,
    /// Defaults to `"shipping"`.
    #[serde(default)]
    pub kind: Option<CheckoutDeliveryKind>,
}

/// A payment method the local checkout offers.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CheckoutPaymentMethodInput {
    /// What payment customization Functions and the page call the method: `"card"`.
    pub handle: String,
    /// What the buyer sees. Defaults to the handle.
    #[serde(default)]
    pub name: Option<String>,
    /// Where the method is offered, which payment customization Functions read as
    /// `placements`. Defaults to `["PAYMENT_METHOD"]`: the list of the checkout.
    #[serde(default)]
    pub placements: Vec<CheckoutPaymentPlacement>,
}

/// Where a payment method is offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CheckoutPaymentPlacement {
    /// The list of payment methods of the checkout.
    PaymentMethod,
    /// The express buttons (Shop Pay, Apple Pay, ...).
    AcceleratedCheckout,
}

/// What a discount may reduce.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CheckoutDiscountClass {
    Product,
    Order,
    Shipping,
}

/// A discount backed by a discount Function of the app.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CheckoutDiscountInput {
    /// The number of the discount's id, which its Function reads
    /// (`gid://shopify/DiscountAutomaticNode/<id>`, or `DiscountCodeNode` with a code) and the
    /// Admin API gives it. Defaults to its position in the list, from 1.
    #[serde(default)]
    pub id: Option<u64>,
    /// The handle of the discount Function in the app.
    pub function: String,
    /// What the buyer sees. Defaults to the handle of the Function.
    #[serde(default)]
    pub title: Option<String>,
    /// The code that triggers the discount. Without one the discount is automatic.
    #[serde(default)]
    pub code: Option<String>,
    /// What the discount may reduce. All three when omitted.
    #[serde(default)]
    pub classes: Vec<CheckoutDiscountClass>,
    /// The metafields of the discount, which its Function's input query reads, by
    /// `"namespace.key"`: `{"$app.function-configuration": {"type": "json", "value":
    /// {"percentage": 10}}}` for `metafield(namespace: "$app", key: "function-configuration")`.
    /// Shopify's list of `{namespace, key, type, value}` is taken too.
    #[serde(default, deserialize_with = "owner_metafields")]
    #[cfg_attr(feature = "validation", schemars(with = "OwnerMetafields"))]
    pub metafields: IndexMap<String, MetafieldInput>,
}

/// The metafields of a discount or of the owner of a Function: by `"namespace.key"`, or as
/// Shopify's Admin API takes them (`metafieldsSet`, `discountAutomaticAppCreate`), a list of
/// `{namespace, key, type, value}`.
#[derive(Deserialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(untagged)]
#[allow(dead_code)]
enum OwnerMetafields {
    /// `{"$app.function-configuration": {"type": "json", "value": {…}}}`.
    ByName(IndexMap<String, MetafieldInput>),
    /// `[{"namespace": "$app", "key": "function-configuration", "type": "json", "value": {…}}]`.
    List(Vec<OwnerMetafield>),
}

/// A metafield as Shopify's Admin API takes it.
#[derive(Deserialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
struct OwnerMetafield {
    /// `$app`, `$app:<name>`, or another namespace.
    namespace: String,
    key: String,
    /// The metafield type: `json`, `single_line_text_field`, … Inferred from the value when
    /// omitted.
    #[serde(default, rename = "type")]
    kind: Option<String>,
    /// The value: JSON, or the text Shopify stores (`"{\"percentage\":10}"` for `json`).
    value: Json,
}

/// [`OwnerMetafields`], read as metafields by `"namespace.key"`.
fn owner_metafields<'de, D>(deserializer: D) -> Result<IndexMap<String, MetafieldInput>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(match OwnerMetafields::deserialize(deserializer)? {
        OwnerMetafields::ByName(map) => map,
        OwnerMetafields::List(list) => list
            .into_iter()
            .map(|field| {
                let value = match (field.kind.as_deref(), field.value) {
                    // Shopify takes a JSON value as its text.
                    (Some(kind), Json::String(text))
                        if kind == "json" || kind.starts_with("list.") =>
                    {
                        serde_json::from_str(&text).unwrap_or(Json::String(text))
                    }
                    (_, value) => value,
                };
                let input = match field.kind {
                    Some(kind) => MetafieldInput::Typed(TypedMetafield { kind, value }),
                    None => MetafieldInput::Value(value),
                };
                (format!("{}.{}", field.namespace, field.key), input)
            })
            .collect(),
    })
}

/// A Function that is not a discount (cart transform, delivery or payment customization,
/// validation): its owner in the shop, and its settings.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CheckoutFunctionInput {
    /// Whether the shop has an owner of the Function (the payment or delivery customization,
    /// validation or cart transform an app creates for it), and it is enabled. As on Shopify,
    /// the Function runs at the checkout only through an enabled owner: `true` runs it, `false`
    /// is an owner that is turned off. Without it, the shop has no owner of it, as after an
    /// install: the Function runs only for a scenario that names it in `extensions`, or for
    /// `app function run <handle>`, with these metafields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Whether a failed run of the Function blocks the checkout: the `blockOnFailure` of its
    /// owner, a cart and checkout validation or a cart transform. As on Shopify, `false` by
    /// default: a run that fails (a trap, an output out of its schema) is ignored and the
    /// checkout goes on without its output. Other Functions never block when they fail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_on_failure: Option<bool>,
    /// The metafields of the object the Function belongs to, by `"namespace.key"`:
    /// `{"$app.function-configuration": {"type": "json", "value": {…}}}` for
    /// `metafield(namespace: "$app", key: "function-configuration")`. Shopify's list of
    /// `{namespace, key, type, value}` is taken too.
    #[serde(default, deserialize_with = "owner_metafields")]
    #[cfg_attr(feature = "validation", schemars(with = "OwnerMetafields"))]
    pub metafields: IndexMap<String, MetafieldInput>,
}

/// A checkout or customer account UI extension of the app, as the merchant set it up.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CheckoutExtensionInput {
    /// The values of the fields of its `[extensions.settings]`, by `key`, as the merchant fills
    /// them in the checkout editor: `{"title": "Free gift", "threshold": 50, "show": true}`. A
    /// field left out has no value (`undefined`), as on Shopify.
    #[serde(default)]
    pub settings: IndexMap<String, Json>,
}

/// How the local checkout (`lsf app dev --app`) is set up. Every field has a default.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CheckoutInput {
    /// The delivery options offered to every address. Defaults to one, "Standard" at 5.00.
    #[serde(default)]
    pub shipping_rates: Option<Vec<CheckoutShippingRateInput>>,
    /// The payment methods. Defaults to "Credit card", "Cash on Delivery" and "Bank Deposit".
    #[serde(default)]
    pub payment_methods: Option<Vec<CheckoutPaymentMethodInput>>,
    /// Discounts backed by discount Functions of the app.
    #[serde(default)]
    pub discounts: Option<Vec<CheckoutDiscountInput>>,
    /// The settings of the other Functions, by the handle of the Function.
    #[serde(default)]
    pub functions: IndexMap<String, CheckoutFunctionInput>,
    /// What the merchant filled in for the UI extensions of the app, by the handle of the
    /// extension: the values its `shopify.settings` (`useSettings`) reads.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub extensions: IndexMap<String, CheckoutExtensionInput>,
    /// Tax in percent, added on top of the discounted subtotal: `20` for 20 %. No tax when
    /// omitted.
    #[serde(default)]
    pub tax_rate: Option<f64>,
}

/// A postal address the buyer already entered.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ScenarioAddressInput {
    #[serde(default)]
    pub first_name: Option<String>,
    #[serde(default)]
    pub last_name: Option<String>,
    #[serde(default)]
    pub company: Option<String>,
    #[serde(default)]
    pub address1: Option<String>,
    #[serde(default)]
    pub address2: Option<String>,
    #[serde(default)]
    pub city: Option<String>,
    /// ISO 3166-1 alpha-2 code of one of the store's countries: `"US"`.
    #[serde(default)]
    pub country_code: Option<String>,
    #[serde(default)]
    pub province_code: Option<String>,
    #[serde(default)]
    pub zip: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
}

/// What the buyer already typed and chose when a scenario opens.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ScenarioEnteredInput {
    /// The contact email. A logged-in customer has theirs already.
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    /// The delivery address. Its country is the country of the checkout.
    #[serde(default)]
    pub shipping_address: Option<ScenarioAddressInput>,
    /// The handle of the shipping rate chosen (`checkout.shipping_rates`), in every delivery
    /// group. The first one available is chosen when omitted.
    #[serde(default)]
    pub delivery: Option<String>,
    /// The handle of the payment method chosen (`checkout.payment_methods`).
    #[serde(default)]
    pub payment: Option<String>,
    /// The discount codes entered, in order. A code that no discount of `checkout.discounts`
    /// has is entered all the same, and refused as on Shopify.
    #[serde(default)]
    pub discount_codes: Vec<String>,
}

/// The look of the checkout page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ScenarioLook {
    /// Shopify's one-page checkout.
    Standard,
    /// The look of the Shop app and Shop Pay.
    Shop,
}

/// A named setup of the local checkout: a file of `checkouts/`. It sets what a checkout
/// depends on on top of the store data, and what it does not set stays as the store data says.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CheckoutScenarioInput {
    /// Lets editors validate and autocomplete the file, e.g.
    /// `"../schema/checkout-scenario.schema.json"`.
    #[serde(default, rename = "$schema", skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// The name shown on the home page. Defaults to the name of the file.
    #[serde(default)]
    pub title: Option<String>,
    /// What the scenario is for and what to look at, shown on the home page.
    #[serde(default)]
    pub description: Option<String>,
    /// Who buys and what is in the cart, written as the `session` of the store data and applied
    /// on top of it: `customer`, `cart` (lines, quantities, selling plans, note, attributes),
    /// `country`, `company_location`.
    #[serde(default)]
    pub session: Option<SessionInput>,
    /// What the buyer already entered: email, address, discount codes, delivery and payment.
    #[serde(default)]
    pub entered: Option<ScenarioEnteredInput>,
    /// The language of the buyer, by ISO code (`"fr"`): one of `localization.languages`. The
    /// checkout opens under its locale root. Defaults to the primary language.
    #[serde(default)]
    pub language: Option<String>,
    /// Overrides of the `checkout` section of the store data: every field that is present
    /// replaces the one of the store (`shipping_rates`, `payment_methods`, `discounts`,
    /// `tax_rate`), except `functions` and `extensions`, which replace the settings of the
    /// Functions and extensions they name.
    #[serde(default)]
    pub checkout: Option<CheckoutInput>,
    /// The look of the page. Defaults to the one of the server (`--variant`).
    #[serde(default)]
    pub variant: Option<ScenarioLook>,
    /// The handles of the extensions (Functions and checkout UI extensions) that run, among
    /// those of the app that `--extension` allows. When omitted, every UI extension shows and the
    /// Functions run as at the shop's checkout: a payment or delivery customization, validation or
    /// cart transform Function only through an enabled owner of it.
    #[serde(default)]
    pub extensions: Option<Vec<String>>,
    /// What the checkout must look like once the Functions ran: `lsf app check` fails when it
    /// does not, and says what it expected and what it got. Without it, `app check` only checks
    /// that the Functions run without an error.
    #[serde(default)]
    pub expect: Option<ScenarioExpectInput>,
}

/// What the checkout of a scenario must look like once its Functions ran, which
/// `lsf app check` checks. Each list (`payment_methods`, `express_methods`, `delivery_options`,
/// `discounts`, `lines`, `errors`) takes `includes`, `excludes` and `equals`; `totals` takes
/// exact amounts:
///
/// ```json
/// "expect": {
///   "express_methods": { "excludes": ["paypal"] },
///   "payment_methods": { "includes": ["paypal"] },
///   "totals": { "total": "120.00" }
/// }
/// ```
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ScenarioExpectInput {
    /// The step of the buyer journey the Functions run for: `completion` (the default), the
    /// order being placed, as `lsf app function run` runs them; `interaction`, the page as the
    /// buyer sees it before. Only a validation Function tells them apart
    /// (`buyerJourney.step`).
    #[serde(default)]
    pub step: Option<ScenarioStep>,
    /// The payment methods of the list of the checkout (`PAYMENT_METHOD`), in order, once the
    /// payment customizations ran. A string matches the handle or the name.
    #[serde(default)]
    pub payment_methods: Option<ExpectList<ExpectedPaymentMethod>>,
    /// The express buttons (`ACCELERATED_CHECKOUT`), in order, once the payment customizations
    /// ran. A method can be in both lists. A string matches the handle or the name.
    #[serde(default)]
    pub express_methods: Option<ExpectList<ExpectedPaymentMethod>>,
    /// The delivery options, in the order the buyer sees them, once the delivery customizations
    /// and the shipping discounts ran. A string matches the handle or the title.
    #[serde(default)]
    pub delivery_options: Option<ExpectList<ExpectedDeliveryOption>>,
    /// The discounts applied, product, order and shipping ones. A string matches the title (the
    /// message the Function gave) or the code.
    #[serde(default)]
    pub discounts: Option<ExpectList<ExpectedDiscount>>,
    /// The lines of the checkout once the cart transforms ran. A string matches the SKU or the
    /// title.
    #[serde(default)]
    pub lines: Option<ExpectList<ExpectedLine>>,
    /// The errors that block the order: those validation Functions report, and the failures of
    /// the validations and cart transforms that block on failure (`block_on_failure`). A string
    /// matches the message. `{"equals": []}`: no error.
    #[serde(default)]
    pub errors: Option<ExpectList<ExpectedError>>,
    /// The amounts of the checkout, each exactly.
    #[serde(default)]
    pub totals: Option<ExpectedTotals>,
}

/// The step of the buyer journey the Functions run for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ScenarioStep {
    /// The buyer places the order (`CHECKOUT_COMPLETION`).
    #[default]
    Completion,
    /// The buyer is on the page (`CHECKOUT_INTERACTION`).
    Interaction,
}

/// What a list of the checkout must hold. Each entry is a string, which matches an entry of the
/// list by its name (see the list), or an object of the fields the entry must have.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "validation", schemars(rename = "{T}s"))]
pub struct ExpectList<T> {
    /// Each of these matches an entry of the list, in any order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub includes: Vec<Expected<T>>,
    /// None of these matches an entry of the list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excludes: Vec<Expected<T>>,
    /// The whole list, in order: as many entries, the first matching the first, and so on.
    /// `[]` is an empty list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equals: Option<Vec<Expected<T>>>,
}

/// An entry of a list of `expect`: its name, or the fields it must have.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(untagged)]
#[cfg_attr(feature = "validation", schemars(inline))]
pub enum Expected<T> {
    /// What the entry is named by (see the list).
    Name(String),
    /// The fields the entry must have; those left out can be anything.
    Fields(T),
}

/// A payment method of `expect`: the fields it must have.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ExpectedPaymentMethod {
    /// Its handle (`checkout.payment_methods`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    /// Its name, as the buyer sees it: the one a payment customization gave it, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// A delivery option of `expect`: the fields it must have.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ExpectedDeliveryOption {
    /// Its handle (`checkout.shipping_rates`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    /// Its title, as the buyer sees it: the one a delivery customization gave it, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// What it costs once the shipping discounts ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<Money>,
}

/// A discount of `expect`: the fields it must have.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ExpectedDiscount {
    /// Its title: the message the Function gave, or the title of the discount.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The code it applied with. An automatic discount has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// What it reduced: `PRODUCT`, `ORDER` or `SHIPPING`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<CheckoutDiscountClass>,
    /// What it took off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<Money>,
}

/// A line of `expect`: the fields it must have.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ExpectedLine {
    /// The SKU of its variant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sku: Option<String>,
    /// Its title: the product's, or the one a cart transform gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// How many units it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantity: Option<u32>,
    /// The price of one unit, before discounts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<Money>,
    /// What the line costs once its discounts ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<Money>,
    /// The lines a cart transform made it of (merge) or split it into (expand), in order, each
    /// by its SKU or title. `[]`: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub components: Option<Vec<String>>,
    /// Attributes it must have, by key; it can have others.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attributes: Option<IndexMap<String, String>>,
}

/// An error of `expect`: the fields it must have.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ExpectedError {
    /// The message, exactly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The target the Function gave (`$.cart`, `$.cart.buyerIdentity.email`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

/// The amounts of the checkout `expect` checks, each exactly. Those left out are not checked.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ExpectedTotals {
    /// The lines before discounts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtotal: Option<Money>,
    /// The product and order discounts (the shipping discounts are in `shipping`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discounts: Option<Money>,
    /// The selected delivery option, once the shipping discounts ran. 0 before the address has
    /// a country.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shipping: Option<Money>,
    /// The tax (`checkout.tax_rate`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tax: Option<Money>,
    /// What the order costs in all, the part paid later included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<Money>,
    /// What the buyer pays now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_now: Option<Money>,
    /// What the selling plans leave to pay later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_later: Option<Money>,
}

/// A data file: any combination of the sections below. Every `*.json` file at the root of the
/// data directory is one of these, and they are merged, so you can split the data as you like
/// (`shop.json`, `catalog.json`, ...).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct StoreInput {
    /// Lets editors validate and autocomplete the file, e.g. `"./schema/store.schema.json"`.
    #[serde(default, rename = "$schema")]
    pub schema: Option<String>,
    /// General store information. At most one data file may define it.
    #[serde(default)]
    pub shop: Option<ShopInput>,
    /// Products. They can also live one per file in `products/`.
    #[serde(default)]
    pub products: Vec<ProductInput>,
    /// Collections. They can also live one per file in `collections/`.
    #[serde(default)]
    pub collections: Vec<CollectionInput>,
    /// Pages. They can also live one per file in `pages/`.
    #[serde(default)]
    pub pages: Vec<PageInput>,
    /// Blogs with their articles. They can also live one per file in `blogs/`.
    #[serde(default)]
    pub blogs: Vec<BlogInput>,
    /// Navigation menus by handle, e.g. `main-menu` and `footer`.
    #[serde(default)]
    pub menus: IndexMap<String, MenuInput>,
    /// Customers. They can also live one per file in `customers/`.
    #[serde(default)]
    pub customers: Vec<CustomerInput>,
    /// Companies that buy from the store (B2B). Customers join one with their `company`.
    #[serde(default)]
    pub companies: Vec<CompanyInput>,
    /// Issued gift cards, each with its own page.
    #[serde(default)]
    pub gift_cards: Vec<GiftCardInput>,
    /// URL redirects: an old path of the store that leads to a page of it, as Online Store >
    /// Navigation > URL redirects and the Admin API's `urlRedirectCreate` make them.
    #[serde(default)]
    pub redirects: Vec<RedirectInput>,
    /// Metafield definitions. They can also live one per file (or as an array) in
    /// `metafield_definitions/`.
    #[serde(default)]
    pub metafield_definitions: Vec<MetafieldDefinitionInput>,
    /// Metaobject entries by type.
    #[serde(default)]
    pub metaobjects: IndexMap<String, Vec<MetaobjectInput>>,
    /// The definitions of metaobject types, by type. They can also live one per file (or as an
    /// array) in `metaobject_definitions/`.
    #[serde(default)]
    pub metaobject_definitions: IndexMap<String, MetaobjectDefinitionInput>,
    /// The countries and languages of the store. At most one data file may define it.
    #[serde(default)]
    pub localization: Option<LocalizationInput>,
    /// The swatches of product option values, by the name of the value:
    /// `{"White": "#ffffff", "Floral": {"image": "swatches/floral.jpg"}}`. Every option value
    /// with one of these names gets the swatch, on products and in collection filters.
    #[serde(default)]
    pub swatches: IndexMap<String, SwatchInput>,
    /// The places the store stocks products at, for store pickup.
    #[serde(default)]
    pub locations: Vec<LocationInput>,
    /// Groups of selling plans: subscriptions, pre-orders and other purchase options.
    #[serde(default)]
    pub selling_plan_groups: Vec<SellingPlanGroupInput>,
    /// Metadata for files in `files/`, by path.
    #[serde(default)]
    pub files: IndexMap<String, FileInput>,
    /// What every new browser session starts with: a logged-in customer, a filled cart...
    #[serde(default)]
    pub session: Option<SessionInput>,
    /// The fake checkout of `lsf app dev --app`: shipping rates, payment methods, discounts
    /// and Function settings. At most one data file may define it.
    #[serde(default)]
    pub checkout: Option<CheckoutInput>,
    /// Freezes the clock: the instant `'now'` resolves to, e.g. `"2025-01-15T10:00:00Z"`.
    /// Set it to make renders reproducible; each `'now'` of a render is then one nanosecond
    /// after the previous one, so `%N` still differs between calls. Defaults to the real time,
    /// read at each `'now'`.
    #[serde(default)]
    pub now: Option<String>,
    /// Overrides for theme settings (`config/settings_data.json`), by setting id.
    #[serde(default)]
    pub theme_settings: IndexMap<String, Json>,
    /// The app of `--app` as this store has it installed: what its theme app extensions read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppInstallationInput>,
}

/// The app of `--app` as the store has it installed, for its theme app extensions: its
/// app-data metafields and the app embed blocks turned on.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct AppInstallationInput {
    /// The app-data metafields of the installation, by namespace then key:
    /// `{"conditions": {"reviews_enabled": true}}`. The Liquid of the app's blocks reads them as
    /// `app.metafields.conditions.reviews_enabled`, and an `available_if` of a block tests them.
    #[serde(default)]
    pub metafields: Metafields,
    /// App embed blocks turned on or off, by the name of their file in the extension's
    /// `blocks/` (`"chat-bubble"` for `blocks/chat-bubble.liquid`): `true` turns one on, with
    /// the settings `config/settings_data.json` gives it or else its defaults; `false` turns it
    /// off; `{"settings": {...}}` turns it on with these settings. The embeds of
    /// `config/settings_data.json` that this does not name stay as the theme has them.
    #[serde(default)]
    pub embeds: IndexMap<String, AppEmbedInput>,
}

/// An app embed block turned on (`true`) or off (`false`), or turned on with its settings.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum AppEmbedInput {
    Enabled(bool),
    Settings(AppEmbedSettings),
}

/// An app embed block turned on with settings of its own.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[cfg_attr(feature = "validation", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct AppEmbedSettings {
    /// The values of the settings of the block's schema, by setting id. The others have their
    /// defaults.
    #[serde(default)]
    pub settings: serde_json::Map<String, Json>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_money() {
        assert_eq!(Money::Cents(1999).cents(), Some(1999));
        // Past what 64 bits of cents hold: `None`, not an overflow.
        assert_eq!(
            Money::Decimal("92233720368547758.07".into()).cents(),
            Some(i64::MAX)
        );
        assert_eq!(Money::Decimal("92233720368547758.08".into()).cents(), None);
        assert_eq!(Money::Decimal("19.99".into()).cents(), Some(1999));
        assert_eq!(Money::Decimal("20".into()).cents(), Some(2000));
        assert_eq!(Money::Decimal("0.5".into()).cents(), Some(50));
        assert_eq!(Money::Decimal("-1.25".into()).cents(), Some(-125));
        assert_eq!(Money::Decimal("1.234".into()).cents(), None);
        assert_eq!(Money::Decimal("abc".into()).cents(), None);
    }

    #[test]
    fn minimal_product_parses() {
        let product: ProductInput =
            serde_json::from_str(r#"{"title": "Blue shirt", "price": "19.99"}"#).unwrap();
        assert_eq!(product.price.unwrap().cents(), Some(1999));
        assert!(serde_json::from_str::<ProductInput>(r#"{"title": "x", "prise": 1}"#).is_err());
    }
}
