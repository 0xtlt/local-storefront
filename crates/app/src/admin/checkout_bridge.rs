//! Boundary DTOs shared between the Admin API and a checkout implementation.
//!
//! Admin records checkouts, placed orders, review drafts, and code discount redemptions using
//! these plain data types without depending on the checkout runtime, Functions, or Wasm.

/// An amount in minor units of the shop's currency (cents).
pub type Cents = i64;

/// A mailing address from checkout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Address {
    pub first_name: Option<String>,
    pub last_name: Option<String>,
    pub company: Option<String>,
    pub address1: Option<String>,
    pub address2: Option<String>,
    pub city: Option<String>,
    /// ISO 3166-1 alpha-2.
    pub country_code: Option<String>,
    pub province_code: Option<String>,
    pub zip: Option<String>,
    pub phone: Option<String>,
}

impl Address {
    /// Returns the address with blank fields dropped and the country code uppercased.
    pub fn normalized(mut self) -> Address {
        for field in [
            &mut self.first_name,
            &mut self.last_name,
            &mut self.company,
            &mut self.address1,
            &mut self.address2,
            &mut self.city,
            &mut self.country_code,
            &mut self.province_code,
            &mut self.zip,
            &mut self.phone,
        ] {
            if field.as_deref().is_some_and(|text| text.trim().is_empty()) {
                *field = None;
            }
        }
        if let Some(code) = &mut self.country_code {
            *code = code.to_ascii_uppercase();
        }
        self
    }
}

/// A metafield carried from checkout onto an order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metafield {
    pub namespace: String,
    pub key: String,
    pub kind: String,
    pub value: String,
}

/// A key-value custom attribute on a cart or checkout line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyValue {
    pub key: String,
    pub value: String,
}

/// The selling plan attached to a checkout line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineSellingPlan {
    /// `gid://shopify/SellingPlan/<n>`.
    pub id: String,
    pub name: String,
    pub recurring_deliveries: bool,
}

/// A discount allocation on a line item or delivery group.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiscountAllocation {
    pub amount: Cents,
    /// Index into [`CheckoutResult::discounts`].
    pub discount: usize,
}

/// `DiscountApplicationAllocationMethod`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AllocationMethod {
    #[default]
    Across,
    Each,
}

impl AllocationMethod {
    pub fn graphql(self) -> &'static str {
        match self {
            Self::Across => "ACROSS",
            Self::Each => "EACH",
        }
    }
}

/// `DiscountApplicationTargetSelection`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TargetSelection {
    #[default]
    All,
    Entitled,
    Explicit,
}

impl TargetSelection {
    pub fn graphql(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Entitled => "ENTITLED",
            Self::Explicit => "EXPLICIT",
        }
    }
}

/// `DiscountApplicationTarget`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiscountTarget {
    #[default]
    LineItem,
    ShippingLine,
}

impl DiscountTarget {
    pub fn graphql(self) -> &'static str {
        match self {
            Self::LineItem => "LINE_ITEM",
            Self::ShippingLine => "SHIPPING_LINE",
        }
    }
}

/// `PricingValue`: what a discount takes off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DiscountValue {
    /// A percentage: `10.0` is 10 %.
    Percentage(f64),
    Fixed(Cents),
}

impl Default for DiscountValue {
    fn default() -> Self {
        Self::Fixed(0)
    }
}

/// `DiscountApplication` details preserved for recorded orders.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiscountDetails {
    pub allocation_method: AllocationMethod,
    pub target_selection: TargetSelection,
    pub target_type: DiscountTarget,
    pub value: DiscountValue,
}

/// A discount applied during checkout.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppliedDiscount {
    pub title: String,
    pub code: Option<String>,
    pub details: DiscountDetails,
    /// The `DiscountCodeNode` numeric id when backed by a Shopify native code discount.
    pub code_discount: Option<u64>,
}

/// The status of a discount code entered at checkout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiscountCodeStatus {
    pub code: String,
    pub applicable: bool,
    pub took_nothing: bool,
}

/// A delivery option in a delivery group.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeliveryOption {
    pub handle: String,
    pub title: String,
    pub description: Option<String>,
    pub original_cost: Cents,
    pub cost: Cents,
}

/// A delivery group computed at checkout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeliveryGroup {
    pub line_ids: Vec<String>,
    pub options: Vec<DeliveryOption>,
    pub selected: Option<String>,
    pub discount_allocations: Vec<DiscountAllocation>,
    pub location: Option<u64>,
}

impl DeliveryGroup {
    /// What the selected option costs, after shipping discounts (0 when none is selected).
    pub fn selected_cost(&self) -> Cents {
        self.selected
            .as_ref()
            .and_then(|selected| {
                self.options
                    .iter()
                    .find(|option| &option.handle == selected)
            })
            .map_or(0, |option| option.cost)
    }
}

/// Totals computed for a checkout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cost {
    pub subtotal: Cents,
    pub discounts: Cents,
    pub shipping: Cents,
    pub tax: Cents,
    pub total: Cents,
    pub due_now: Cents,
    pub due_later: Cents,
    pub currency_code: String,
}

/// A single line item computed at checkout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResultLine {
    pub id: String,
    pub variant_id: u64,
    pub product_id: u64,
    pub title: String,
    pub variant_title: Option<String>,
    pub sku: Option<String>,
    pub image: Option<String>,
    pub image_alt: Option<String>,
    pub vendor: String,
    pub selling_plan: Option<LineSellingPlan>,
    pub quantity: u32,
    pub unit_price: Cents,
    pub subtotal: Cents,
    pub total: Cents,
    pub discount_allocations: Vec<DiscountAllocation>,
    pub attributes: Vec<KeyValue>,
    pub components: Vec<ResultLine>,
    pub requires_shipping: bool,
}

/// The checkout snapshot needed by Admin to record checkouts, orders, and review drafts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CheckoutResult {
    pub lines: Vec<ResultLine>,
    pub discounts: Vec<AppliedDiscount>,
    pub discount_codes: Vec<DiscountCodeStatus>,
    pub delivery_groups: Vec<DeliveryGroup>,
    pub cost: Cost,
}

/// A Shopify native code discount exported by Admin for checkout pricing.
#[derive(Clone, Debug, PartialEq)]
pub struct CodeDiscountConfig {
    /// The number of its `DiscountCodeNode` GID.
    pub id: u64,
    pub title: String,
    /// Its codes, matched ignoring case.
    pub codes: Vec<String>,
    pub effect: CodeDiscountEffect,
    pub minimum: Option<MinimumRequirement>,
    pub refused: Option<String>,
}

/// What a native code discount does.
#[derive(Clone, Debug, PartialEq)]
pub enum CodeDiscountEffect {
    AmountOff {
        value: CodeDiscountValue,
        items: CodeDiscountItems,
    },
    FreeShipping {
        maximum_price: Option<Cents>,
        countries: Option<Vec<String>>,
    },
}

/// `DiscountCustomerGetsValue` of an amount off discount.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CodeDiscountValue {
    /// Percentage in percent: `10.0` is 10 %.
    Percentage(f64),
    Amount {
        cents: Cents,
        each: bool,
    },
}

/// `DiscountItems`: what an amount off discount applies to.
#[derive(Clone, Debug, PartialEq)]
pub enum CodeDiscountItems {
    All,
    Listed {
        products: Vec<u64>,
        variants: Vec<u64>,
    },
}

/// `DiscountMinimumRequirement`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MinimumRequirement {
    Subtotal(Cents),
    Quantity(u32),
}
