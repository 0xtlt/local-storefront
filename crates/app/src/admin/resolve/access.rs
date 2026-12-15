//! Access scopes, field by field: what [`crate::admin::auth::scopes`] says each field requires in the
//! request's version, checked against the scopes of the request's token.
//!
//! - A root field requires its own `requiredAccess` text, or that of the type it answers
//!   (`products` -> `Product`: "`read_products` access scope.").
//! - A nested field requires its own text (`Shop.productTags`), and the text of the type it
//!   answers (`Order.customer` -> `Customer`: "`read_customers` access scope."), as Shopify denies
//!   a field that answers a record the token cannot read, with the field's name. Nested fields
//!   are read as fields of a query, in a mutation's payload too: reading is reading.
//! - `node` and `nodes` require what the type of the record they find requires.
//!
//! The error is Shopify's: "Access denied for customer field. Required access:
//! `read_customers` access scope.", with `extensions` `code: ACCESS_DENIED`, `documentation` and
//! `requiredAccess`.

use serde_json::{Map, Value};

use super::{Obj, ShopResolver};
use crate::admin::auth::scopes::{RequiredAccess, Root};
use crate::admin::graphql::{FieldContext, FieldError};

/// Refuses a field the token's scopes do not cover.
pub(super) fn check(
    resolver: &ShopResolver<'_>,
    ctx: &FieldContext<'_>,
    _object: &Obj,
) -> Result<(), FieldError> {
    let Some(grant) = resolver.grant else {
        return Ok(());
    };
    let schema = ctx.schema();
    let table = resolver.access_table();
    let parent = ctx.parent_type();
    let field = ctx.field_name();
    if parent == schema.query_type() {
        if let Some(access) = table.required_access_ref(Root::Query, field)
            && !grant.allows(access)
        {
            return Err(denied(access, field));
        }
    } else if Some(parent) == schema.mutation_type() {
        if let Some(access) = table.required_access_ref(Root::Mutation, field)
            && !grant.allows(access)
        {
            return Err(denied(access, field));
        }
    } else {
        if let Some(access) = table.field_access_ref(parent, field, Root::Query)
            && !grant.allows(access)
        {
            return Err(denied(access, field));
        }
        let named = ctx.ty().named();
        let answered = schema.connection_node(named).unwrap_or(named);
        if let Some(access) = table.type_access_ref(answered, Root::Query)
            && !grant.allows(access)
        {
            return Err(denied(access, field));
        }
    }
    Ok(())
}

/// Refuses a record found by `node` or `nodes` whose type the token cannot read.
pub(super) fn check_record(
    resolver: &ShopResolver<'_>,
    object: &Obj,
    field: &str,
) -> Result<(), FieldError> {
    let Some(grant) = resolver.grant else {
        return Ok(());
    };
    match resolver
        .access_table()
        .type_access_ref(resolver.type_of(object), Root::Query)
    {
        Some(access) if !grant.allows(access) => Err(denied(access, field)),
        _ => Ok(()),
    }
}

/// The `ACCESS_DENIED` error for `field`.
pub fn denied(access: &RequiredAccess, field: &str) -> FieldError {
    let extensions = match access.extensions() {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    FieldError {
        message: access.message(field),
        extensions: Some(extensions),
    }
}
