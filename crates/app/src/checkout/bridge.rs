//! Adapters converting between `crate::checkout` types and `crate::admin::checkout_bridge` DTOs.

use crate::admin::checkout_bridge as bridge;
use crate::checkout::{
    Address, AllocationMethod, AppliedDiscount, CheckoutResult, CodeDiscountConfig,
    CodeDiscountEffect, CodeDiscountItems, CodeDiscountValue, Cost, DeliveryGroup, DeliveryOption,
    DiscountAllocation, DiscountCodeStatus, DiscountDetails, DiscountTarget, DiscountValue,
    KeyValue, LineSellingPlan, Metafield, MinimumRequirement, ResultLine, TargetSelection,
};

impl From<&Address> for bridge::Address {
    fn from(address: &Address) -> Self {
        Self {
            first_name: address.first_name.clone(),
            last_name: address.last_name.clone(),
            company: address.company.clone(),
            address1: address.address1.clone(),
            address2: address.address2.clone(),
            city: address.city.clone(),
            country_code: address.country_code.clone(),
            province_code: address.province_code.clone(),
            zip: address.zip.clone(),
            phone: address.phone.clone(),
        }
    }
}

impl From<Address> for bridge::Address {
    fn from(address: Address) -> Self {
        Self {
            first_name: address.first_name,
            last_name: address.last_name,
            company: address.company,
            address1: address.address1,
            address2: address.address2,
            city: address.city,
            country_code: address.country_code,
            province_code: address.province_code,
            zip: address.zip,
            phone: address.phone,
        }
    }
}

impl From<&Metafield> for bridge::Metafield {
    fn from(metafield: &Metafield) -> Self {
        Self {
            namespace: metafield.namespace.clone(),
            key: metafield.key.clone(),
            kind: metafield.kind.clone(),
            value: metafield.value.clone(),
        }
    }
}

impl From<Metafield> for bridge::Metafield {
    fn from(metafield: Metafield) -> Self {
        Self {
            namespace: metafield.namespace,
            key: metafield.key,
            kind: metafield.kind,
            value: metafield.value,
        }
    }
}

impl From<&KeyValue> for bridge::KeyValue {
    fn from(kv: &KeyValue) -> Self {
        Self {
            key: kv.key.clone(),
            value: kv.value.clone(),
        }
    }
}

impl From<&LineSellingPlan> for bridge::LineSellingPlan {
    fn from(plan: &LineSellingPlan) -> Self {
        Self {
            id: plan.id.clone(),
            name: plan.name.clone(),
            recurring_deliveries: plan.recurring_deliveries,
        }
    }
}

impl From<&DiscountAllocation> for bridge::DiscountAllocation {
    fn from(allocation: &DiscountAllocation) -> Self {
        Self {
            amount: allocation.amount,
            discount: allocation.discount,
        }
    }
}

impl From<AllocationMethod> for bridge::AllocationMethod {
    fn from(method: AllocationMethod) -> Self {
        match method {
            AllocationMethod::Across => Self::Across,
            AllocationMethod::Each => Self::Each,
        }
    }
}

impl From<TargetSelection> for bridge::TargetSelection {
    fn from(selection: TargetSelection) -> Self {
        match selection {
            TargetSelection::All => Self::All,
            TargetSelection::Entitled => Self::Entitled,
            TargetSelection::Explicit => Self::Explicit,
        }
    }
}

impl From<DiscountTarget> for bridge::DiscountTarget {
    fn from(target: DiscountTarget) -> Self {
        match target {
            DiscountTarget::LineItem => Self::LineItem,
            DiscountTarget::ShippingLine => Self::ShippingLine,
        }
    }
}

impl From<DiscountValue> for bridge::DiscountValue {
    fn from(value: DiscountValue) -> Self {
        match value {
            DiscountValue::Percentage(percentage) => Self::Percentage(percentage),
            DiscountValue::Fixed(cents) => Self::Fixed(cents),
        }
    }
}

impl From<&DiscountDetails> for bridge::DiscountDetails {
    fn from(details: &DiscountDetails) -> Self {
        Self {
            allocation_method: details.allocation_method.into(),
            target_selection: details.target_selection.into(),
            target_type: details.target_type.into(),
            value: details.value.into(),
        }
    }
}

impl From<&AppliedDiscount> for bridge::AppliedDiscount {
    fn from(discount: &AppliedDiscount) -> Self {
        Self {
            title: discount.title.clone(),
            code: discount.code.clone(),
            details: (&discount.details).into(),
            code_discount: discount.code_discount,
        }
    }
}

impl From<&DiscountCodeStatus> for bridge::DiscountCodeStatus {
    fn from(status: &DiscountCodeStatus) -> Self {
        Self {
            code: status.code.clone(),
            applicable: status.applicable,
            took_nothing: status.took_nothing,
        }
    }
}

impl From<&DeliveryOption> for bridge::DeliveryOption {
    fn from(option: &DeliveryOption) -> Self {
        Self {
            handle: option.handle.clone(),
            title: option.title.clone(),
            description: option.description.clone(),
            original_cost: option.original_cost,
            cost: option.cost,
        }
    }
}

impl From<&DeliveryGroup> for bridge::DeliveryGroup {
    fn from(group: &DeliveryGroup) -> Self {
        Self {
            line_ids: group.line_ids.clone(),
            options: group.options.iter().map(Into::into).collect(),
            selected: group.selected.clone(),
            discount_allocations: group.discount_allocations.iter().map(Into::into).collect(),
            location: group.location,
        }
    }
}

impl From<&Cost> for bridge::Cost {
    fn from(cost: &Cost) -> Self {
        Self {
            subtotal: cost.subtotal,
            discounts: cost.discounts,
            shipping: cost.shipping,
            tax: cost.tax,
            total: cost.total,
            due_now: cost.due_now,
            due_later: cost.due_later,
            currency_code: cost.currency_code.clone(),
        }
    }
}

impl From<&ResultLine> for bridge::ResultLine {
    fn from(line: &ResultLine) -> Self {
        Self {
            id: line.id.clone(),
            variant_id: line.variant_id,
            product_id: line.product_id,
            title: line.title.clone(),
            variant_title: line.variant_title.clone(),
            sku: line.sku.clone(),
            image: line.image.clone(),
            image_alt: line.image_alt.clone(),
            vendor: line.vendor.clone(),
            selling_plan: line.selling_plan.as_ref().map(Into::into),
            quantity: line.quantity,
            unit_price: line.unit_price,
            subtotal: line.subtotal,
            total: line.total,
            discount_allocations: line.discount_allocations.iter().map(Into::into).collect(),
            attributes: line.attributes.iter().map(Into::into).collect(),
            components: line.components.iter().map(Into::into).collect(),
            requires_shipping: line.requires_shipping,
        }
    }
}

impl From<&CheckoutResult> for bridge::CheckoutResult {
    fn from(result: &CheckoutResult) -> Self {
        Self {
            lines: result.lines.iter().map(Into::into).collect(),
            discounts: result.discounts.iter().map(Into::into).collect(),
            discount_codes: result.discount_codes.iter().map(Into::into).collect(),
            delivery_groups: result.delivery_groups.iter().map(Into::into).collect(),
            cost: (&result.cost).into(),
        }
    }
}

impl From<CheckoutResult> for bridge::CheckoutResult {
    fn from(result: CheckoutResult) -> Self {
        Self::from(&result)
    }
}

impl From<bridge::CodeDiscountValue> for CodeDiscountValue {
    fn from(value: bridge::CodeDiscountValue) -> Self {
        match value {
            bridge::CodeDiscountValue::Percentage(percentage) => Self::Percentage(percentage),
            bridge::CodeDiscountValue::Amount { cents, each } => Self::Amount { cents, each },
        }
    }
}

impl From<bridge::CodeDiscountItems> for CodeDiscountItems {
    fn from(items: bridge::CodeDiscountItems) -> Self {
        match items {
            bridge::CodeDiscountItems::All => Self::All,
            bridge::CodeDiscountItems::Listed { products, variants } => {
                Self::Listed { products, variants }
            }
        }
    }
}

impl From<bridge::CodeDiscountEffect> for CodeDiscountEffect {
    fn from(effect: bridge::CodeDiscountEffect) -> Self {
        match effect {
            bridge::CodeDiscountEffect::AmountOff { value, items } => Self::AmountOff {
                value: value.into(),
                items: items.into(),
            },
            bridge::CodeDiscountEffect::FreeShipping {
                maximum_price,
                countries,
            } => Self::FreeShipping {
                maximum_price,
                countries,
            },
        }
    }
}

impl From<bridge::MinimumRequirement> for MinimumRequirement {
    fn from(requirement: bridge::MinimumRequirement) -> Self {
        match requirement {
            bridge::MinimumRequirement::Subtotal(cents) => Self::Subtotal(cents),
            bridge::MinimumRequirement::Quantity(quantity) => Self::Quantity(quantity),
        }
    }
}

impl From<bridge::CodeDiscountConfig> for CodeDiscountConfig {
    fn from(config: bridge::CodeDiscountConfig) -> Self {
        Self {
            id: config.id,
            title: config.title,
            codes: config.codes,
            effect: config.effect.into(),
            minimum: config.minimum.map(Into::into),
            refused: config.refused,
        }
    }
}
