//! What a version shows differently from the records: its adapters.
//!
//! The shops keep one set of records, in one shape: that of [`super::DEFAULT`], which the seed,
//! the mutations and the payload builders write and read. A version is a view of them:
//!
//! - **What exists** is its schema's business: a field, an argument, an enum value or a mutation
//!   the version does not have is refused by validation, as Shopify refuses it (`Field
//!   'automaticDiscounts' doesn't exist on type 'QueryRoot'`), before any resolver runs. A
//!   resolver or a mutation registered for something only some versions have is only reached in
//!   those; nothing to gate by hand.
//! - **What reads differently** is an [`Adapter`] of the version, declared in its entry of
//!   `KNOWN` (`super::KNOWN`): a field renamed or reshaped, an enum value removed, an input given in
//!   another shape, a webhook payload with other keys. The resolvers and the builders stay those of
//!   the records.
//! - **What behaves differently** (a mutation whose rules changed) reads the request's version:
//!   `m.version().since("2027-01")`. Rare; an adapter is preferred when the difference is one of
//!   shape.
//!
//! An adapter maps any record to the version's view, whatever version wrote it: it is total
//! (a value the version has passes through), so that it holds when the default version moves.

use serde_json::{Map, Value, json};

use crate::admin::state::Record;

/// What 2027-01 shows differently from the records (written in 2026-10).
///
/// - `MetaobjectAdminAccess` loses `PRIVATE` and `PUBLIC_READ` in 2027-01; 2026-10 deprecates
///   both with "Use MERCHANT_READ instead. Removed in API version 2027-01." A definition kept
///   with one of them (made before 2027-01) reads `MERCHANT_READ` there, rather than a value the
///   enum of the version does not have, which the executor would refuse. Shopify does not say
///   what it answers for such a definition in 2027-01: lsf reads the deprecation reason as the
///   mapping.
/// - `CollectionSourceInclusionConditionMetafieldInteger` is removed in 2027-01: 2026-10 says
///   `CollectionSourceInclusionConditionMetafieldInt` "replaces this one entirely". A condition
///   made with `metafieldInteger` reads as one of those there (its `value` a `String`, as the
///   new type has it), not as the first possible type of the interface, which was
///   `…MetafieldBoolean`. Its `id` is the one it was made with.
/// - `rollouts/create` and `rollouts/update` add `change_types` after `schedule`,
///   `rollouts/resource_change_{added,removed,updated}` add `change_type` after `change_id`, and
///   `shop/update` adds `market_driven_shipping` at the end.
pub const V2027_01: &[Adapter] = &[
    Adapter::Field {
        type_name: "MetaobjectAccess",
        field: "admin",
        read: metaobject_admin_access_2027_01,
    },
    Adapter::Typename {
        from: "CollectionSourceInclusionConditionMetafieldInteger",
        to: "CollectionSourceInclusionConditionMetafieldInt",
    },
    Adapter::Field {
        type_name: "CollectionSourceInclusionConditionMetafieldInt",
        field: "value",
        read: integer_as_string,
    },
    Adapter::Payload {
        topic: "rollouts/create",
        write: rollout_payload_2027_01,
    },
    Adapter::Payload {
        topic: "rollouts/update",
        write: rollout_payload_2027_01,
    },
    Adapter::Payload {
        topic: "rollouts/resource_change_added",
        write: rollout_change_payload_2027_01,
    },
    Adapter::Payload {
        topic: "rollouts/resource_change_removed",
        write: rollout_change_payload_2027_01,
    },
    Adapter::Payload {
        topic: "rollouts/resource_change_updated",
        write: rollout_change_payload_2027_01,
    },
    Adapter::Payload {
        topic: "shop/update",
        write: shop_update_payload_2027_01,
    },
];

/// `MetaobjectAccess.admin` in 2027-01: `PRIVATE` and `PUBLIC_READ` are `MERCHANT_READ`.
fn metaobject_admin_access_2027_01(access: &Record) -> Option<Value> {
    let admin = access.get("admin")?;
    Some(match admin.as_str() {
        Some("PRIVATE" | "PUBLIC_READ") => json!("MERCHANT_READ"),
        _ => admin.clone(),
    })
}

/// `value` as a string: the `Int` of a `…MetafieldInteger` condition read as the `String` of a
/// `…MetafieldInt` one; a string passes through.
fn integer_as_string(condition: &Record) -> Option<Value> {
    let value = condition.get("value")?;
    Some(match value {
        Value::Number(number) => json!(number.to_string()),
        _ => value.clone(),
    })
}

/// Inserts `key: value` right after `after` in a JSON object (or at the end if `after` is absent),
/// doing nothing if `key` is already present.
fn insert_after(payload: &mut Value, after: &str, key: &str, value: Value) {
    let Some(map) = payload.as_object_mut() else {
        return;
    };
    if map.contains_key(key) {
        return;
    }
    let old = std::mem::take(map);
    let mut inserted = false;
    for (k, v) in old {
        let is_after = k == after;
        map.insert(k, v);
        if is_after {
            map.insert(key.to_string(), value.clone());
            inserted = true;
        }
    }
    if !inserted {
        map.insert(key.to_string(), value);
    }
}

/// `rollouts/create` and `rollouts/update` in 2027-01: add `change_types` after `schedule`.
///
/// The payload adapter only sees the webhook payload (not the rollout's resource changes), so
/// `change_types: []` is lsf's conservative fallback.
fn rollout_payload_2027_01(payload: &mut Value) {
    insert_after(payload, "schedule", "change_types", json!([]));
}

/// `rollouts/resource_change_*` in 2027-01: add `change_type` (the GID type of `change_id`)
/// right after `change_id`.
fn rollout_change_payload_2027_01(payload: &mut Value) {
    let change_type = payload
        .get("change_id")
        .and_then(Value::as_str)
        .and_then(|gid| gid.strip_prefix("gid://shopify/"))
        .and_then(|rest| rest.split('/').next())
        .filter(|kind| !kind.is_empty())
        .map_or(Value::Null, |kind| json!(kind));
    insert_after(payload, "change_id", "change_type", change_type);
}

/// `shop/update` in 2027-01: add `market_driven_shipping` at the end.
fn shop_update_payload_2027_01(payload: &mut Value) {
    if let Some(map) = payload.as_object_mut()
        && !map.contains_key("market_driven_shipping")
    {
        map.insert("market_driven_shipping".into(), json!(false));
    }
}

/// One difference between a version's view and the records.
#[derive(Clone, Copy, Debug)]
pub enum Adapter {
    /// `type_name.field` in this version is `read` of the record (or inline object) it is a
    /// field of, rather than its value under `field`: the value that is then converted by the
    /// field's type, as a stored one is (a GID becomes its record, an object an inline one), or
    /// `None` when there is none. A renamed field reads the record's name for it, a reshaped one
    /// computes its value, a removed enum value maps to the one that replaced it.
    Field {
        type_name: &'static str,
        field: &'static str,
        read: fn(&Record) -> Option<Value>,
    },
    /// The arguments of `type_name.field` (a mutation's input) as this version gives them,
    /// rewritten into the shape the records' resolver reads before it runs.
    Arguments {
        type_name: &'static str,
        field: &'static str,
        write: fn(&mut Map<String, Value>),
    },
    /// The payload of a webhook `topic` in this version, from the one the builders make.
    Payload {
        topic: &'static str,
        write: fn(&mut Value),
    },
    /// A type the records hold that this version does not have, read as `to`, the type that
    /// replaced it: the `__typename` of a record or an inline object, which picks its type
    /// among the possible ones of an interface or a union, and which type's fields it has.
    Typename {
        from: &'static str,
        to: &'static str,
    },
}

/// The type `type_name` of a record is in this version: itself, or what replaced it.
pub fn typename<'n>(adapters: &[Adapter], type_name: &'n str) -> &'n str {
    adapters
        .iter()
        .find_map(|adapter| match adapter {
            Adapter::Typename { from, to } if *from == type_name => Some(*to),
            _ => None,
        })
        .unwrap_or(type_name)
}

/// The adapter of `type_name.field` that reads it from the record, if any.
pub fn field(
    adapters: &[Adapter],
    type_name: &str,
    field: &str,
) -> Option<fn(&Record) -> Option<Value>> {
    adapters.iter().find_map(|adapter| match adapter {
        Adapter::Field {
            type_name: of,
            field: name,
            read,
        } if *of == type_name && *name == field => Some(*read),
        _ => None,
    })
}

/// The adapter of the arguments of `type_name.field`, if any.
pub fn arguments(
    adapters: &[Adapter],
    type_name: &str,
    field: &str,
) -> Option<fn(&mut Map<String, Value>)> {
    adapters.iter().find_map(|adapter| match adapter {
        Adapter::Arguments {
            type_name: of,
            field: name,
            write,
        } if *of == type_name && *name == field => Some(*write),
        _ => None,
    })
}

/// The payload of `topic` as this version sends it: `payload` with its adapters applied. The
/// same value when the version has none for the topic.
pub fn payload(adapters: &[Adapter], topic: &str, payload: &Value) -> Value {
    let mut payload = payload.clone();
    for adapter in adapters {
        if let Adapter::Payload { topic: of, write } = adapter
            && *of == topic
        {
            write(&mut payload);
        }
    }
    payload
}

/// Whether the version has an adapter for the payload of `topic`.
pub fn adapts_payload(adapters: &[Adapter], topic: &str) -> bool {
    adapters
        .iter()
        .any(|adapter| matches!(adapter, Adapter::Payload { topic: of, .. } if *of == topic))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The type names the code writes as literals (`"__typename": "Product"`, `Obj::built(..)`,
    /// `new_gid(..)`), outside its tests.
    fn literal_type_names() -> std::collections::BTreeSet<String> {
        fn walk(directory: &std::path::Path, names: &mut std::collections::BTreeSet<String>) {
            for entry in std::fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, names);
                    continue;
                }
                let file = path.file_name().unwrap().to_string_lossy().to_string();
                // The types of the Partner API (`admin::partner`, `api::partner`,
                // `domains::app::partner`) are of its own schema, not the Admin API's.
                if !file.ends_with(".rs") || file.contains("test") || file == "partner.rs" {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let code = text
                    .split("#[cfg(test)]\nmod tests")
                    .next()
                    .unwrap_or_default();
                for marker in [
                    "\"__typename\": \"",
                    "\"__typename\".into(), json!(\"",
                    "Obj::built(\"",
                    "Obj::inline(\"",
                    "new_gid(\"",
                ] {
                    for (at, _) in code.match_indices(marker) {
                        let rest = &code[at + marker.len()..];
                        let name: String = rest
                            .chars()
                            .take_while(char::is_ascii_alphanumeric)
                            .collect();
                        if rest[name.len()..].starts_with('"') && !name.is_empty() {
                            names.insert(name);
                        }
                    }
                }
            }
        }
        let mut names = std::collections::BTreeSet::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/admin"),
            &mut names,
        );
        names
    }

    /// Every `__typename` of a value, nested ones included.
    fn nested_type_names(value: &Value, names: &mut std::collections::BTreeSet<String>) {
        match value {
            Value::Object(map) => {
                if let Some(Value::String(name)) = map.get("__typename") {
                    names.insert(name.clone());
                }
                map.values()
                    .for_each(|value| nested_type_names(value, names));
            }
            Value::Array(items) => items
                .iter()
                .for_each(|value| nested_type_names(value, names)),
            _ => {}
        }
    }

    /// A type the records hold that a served version does not have answered as the first
    /// possible type of an interface (a `…MetafieldInteger` condition read as `…MetafieldBoolean`
    /// in 2027-01), or not at all: each must exist in every version, as itself or through a
    /// [`Adapter::Typename`] of the version.
    #[test]
    fn every_type_the_records_hold_exists_in_every_version() {
        let mut names = literal_type_names();
        for source in [
            lsf_core::store::load::DataSource::Demo,
            lsf_core::store::load::DataSource::Directory(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rich"),
            ),
        ] {
            let (store, _) = lsf_core::store::load::load(&source, &Default::default());
            let shop = crate::admin::state::ShopState::seeded(&store, None);
            for (key, record) in shop.iter() {
                if let Some(type_name) = shop.type_of(key) {
                    names.insert(type_name.to_string());
                }
                nested_type_names(&Value::Object(record.clone()), &mut names);
            }
        }
        names.extend(crate::admin::domains::catalog::collection_sources::condition_type_names());
        assert!(names.contains("CollectionSourceInclusionConditionMetafieldInteger"));
        assert!(names.len() > 300, "{} types found", names.len());
        // What no version answers as a GraphQL type: snapshots of events and GID types.
        const INTERNAL: &[&str] = &[
            // The snapshot of `admin_api_activities/create` (`api::audit`).
            "AdminApiActivity",
            // The GID types of the images of articles and collections, whose records are
            // `Image`s.
            "ArticleImage",
            "CollectionImage",
            // The storefront's cart of `carts/*` (`domains::checkouts`): the Admin API has none.
            "Cart",
            // The snapshot of `customers/purchasing_summary`.
            "CustomerPurchasingSummary",
            // The snapshot of a product feed's sync events, and the GID of a full sync.
            "ProductFeedSync",
            "ProductFullSync",
        ];
        let versions: Vec<_> = crate::admin::version::ApiVersion::all().collect();
        let mut missing = Vec::new();
        let mut unknown = Vec::new();
        for name in &names {
            let has = |version: &crate::admin::version::ApiVersion| {
                version
                    .schema()
                    .get(typename(version.adapters(), name))
                    .is_some()
            };
            if !versions.iter().any(has) {
                if !INTERNAL.contains(&name.as_str()) {
                    unknown.push(name.clone());
                }
                continue;
            }
            for version in versions.iter().filter(|version| !has(version)) {
                missing.push(format!("{version}: {name}"));
            }
        }
        assert!(
            missing.is_empty(),
            "types a version does not have, without an adapter:\n{}",
            missing.join("\n")
        );
        assert!(
            unknown.is_empty(),
            "types no version has (a typo, or an internal one to list): {unknown:?}"
        );
    }

    fn renamed(payload: &mut Value) {
        if let Some(map) = payload.as_object_mut()
            && let Some(title) = map.remove("title")
        {
            map.insert("name".into(), title);
        }
    }

    const ADAPTERS: &[Adapter] = &[Adapter::Payload {
        topic: "products/update",
        write: renamed,
    }];

    #[test]
    fn a_payload_is_adapted_for_its_topic_only() {
        let payload = json!({"id": 1, "title": "Rain Jacket"});
        assert!(adapts_payload(ADAPTERS, "products/update"));
        assert_eq!(
            super::payload(ADAPTERS, "products/update", &payload),
            json!({"id": 1, "name": "Rain Jacket"})
        );
        assert!(!adapts_payload(ADAPTERS, "products/create"));
        assert_eq!(
            super::payload(ADAPTERS, "products/create", &payload),
            payload
        );
    }

    #[test]
    fn the_adapter_of_2027_01_maps_the_removed_admin_access_and_keeps_the_others() {
        let read = field(V2027_01, "MetaobjectAccess", "admin").unwrap();
        let access = |admin: &str| {
            json!({"admin": admin, "storefront": "NONE"})
                .as_object()
                .unwrap()
                .clone()
        };
        assert_eq!(read(&access("PUBLIC_READ")), Some(json!("MERCHANT_READ")));
        assert_eq!(read(&access("PRIVATE")), Some(json!("MERCHANT_READ")));
        assert_eq!(
            read(&access("PUBLIC_READ_WRITE")),
            Some(json!("PUBLIC_READ_WRITE"))
        );
        assert_eq!(read(&Record::new()), None);
        assert!(field(V2027_01, "MetaobjectAccess", "storefront").is_none());
        assert!(arguments(V2027_01, "Mutation", "metaobjectDefinitionCreate").is_none());
    }

    #[test]
    fn the_payload_adapters_of_2027_01_insert_new_fields_in_order() {
        let change = json!({
            "admin_graphql_api_id": "gid://shopify/Rollout/1",
            "treatment_id": "gid://shopify/RolloutTreatment/2",
            "change_id": "gid://shopify/RolloutThemePublishChange/abc",
            "resource_id": "gid://shopify/OnlineStoreTheme/3",
            "occurred_at": "2026-09-21T16:00:00.000000Z",
        });
        let adapted = super::payload(V2027_01, "rollouts/resource_change_added", &change);
        let keys: Vec<&str> = adapted
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "admin_graphql_api_id",
                "treatment_id",
                "change_id",
                "change_type",
                "resource_id",
                "occurred_at",
            ]
        );
        assert_eq!(adapted["change_type"], json!("RolloutThemePublishChange"));

        let shop = json!({"id": 1, "transactional_sms_disabled": false});
        let adapted_shop = super::payload(V2027_01, "shop/update", &shop);
        assert_eq!(adapted_shop["market_driven_shipping"], json!(false));
    }
}
