//! The schema of the GraphQL Admin API, parsed once from the SDL that
//! `tools/admin/admin_schema.mjs` writes from Shopify's own introspection
//! (`schemas/admin/<version>/admin.graphql`): every type, field, argument, default value,
//! deprecation and description, in the order Shopify's introspection lists them.
//!
//! The executor validates queries against it and answers introspection from it; resolvers use it
//! to read the type of a field ([`Schema::field`]), to tell a connection from a list
//! ([`Schema::connection_node`]), or to list the values of an enum ([`Schema::enum_values`]).

mod binary;
mod model;
pub(crate) mod sdl;

use std::sync::OnceLock;

pub use model::{
    DirectiveDef, DirectiveLocation, EnumValue, Field, InputValue, Kind, Schema, TypeDef, TypeRef,
};

use crate::version::{self, ApiVersion};

/// The schema of a version of the Admin API, decoded the first time a request of the version
/// asks for it from the compile-time pre-parsed binary built by `build.rs` from
/// `schemas/admin/<version>/admin.graphql.br` and `introspection.graphql`. Validation,
/// execution, introspection and cost of a request use the schema of its version.
pub fn for_version(version: ApiVersion) -> &'static Schema {
    static PARSED: [OnceLock<Schema>; version::COUNT] = [const { OnceLock::new() }; version::COUNT];
    PARSED[version.index()].get_or_init(|| {
        let compressed = version.files().schema;
        let raw = decompress_lz4(compressed).unwrap_or_else(|error| {
            panic!("the Admin schema {version} of lsf decompresses: {error}")
        });
        if binary::is_delta(&raw) {
            let base_version = ApiVersion::all()
                .next()
                .expect("at least one Admin API version is registered");
            let base_raw = decompress_lz4(base_version.files().schema).unwrap_or_else(|error| {
                panic!("the base Admin schema {base_version} of lsf decompresses: {error}")
            });
            binary::decode_delta(&base_raw, &raw)
        } else {
            binary::decode(&raw)
        }
        .unwrap_or_else(|error| panic!("the Admin schema {version} of lsf decodes: {error}"))
    })
}

/// The schema of the default version ([`crate::version::DEFAULT`]): what code that does not know
/// the version of its request uses. A resolver uses the schema of its request
/// (`ShopResolver::schema`, `FieldContext::schema`).
pub fn admin() -> &'static Schema {
    for_version(ApiVersion::default_version())
}

/// Decodes a standalone LZ4-compressed pre-parsed schema binary built by `build.rs`.
pub(crate) fn decode_preparsed(compressed: &[u8]) -> Result<Schema, String> {
    let raw = decompress_lz4(compressed)?;
    binary::decode(&raw)
}

/// Decodes a delta LZ4-compressed pre-parsed schema binary built by `build.rs` on top of its
/// LZ4-compressed base binary.
#[cfg(feature = "rc-version")]
pub(crate) fn decode_preparsed_delta(
    base_compressed: &[u8],
    delta_compressed: &[u8],
) -> Result<Schema, String> {
    let base_raw = decompress_lz4(base_compressed)?;
    let delta_raw = decompress_lz4(delta_compressed)?;
    binary::decode_delta(&base_raw, &delta_raw)
}

fn decompress_lz4(compressed: &[u8]) -> Result<Vec<u8>, String> {
    lz4_flex::block::decompress_size_prepended(compressed).map_err(|error| error.to_string())
}

impl Schema {
    /// Parses a schema: the SDL of its types, and the SDL of its introspection types.
    pub fn parse(sdl: &str, introspection: &str) -> Result<Schema, String> {
        sdl::build(sdl, introspection)
    }

    /// The description of the schema (`__Schema.description`).
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    /// The name of the root type of queries: `QueryRoot`.
    pub fn query_type(&self) -> &str {
        &self.query_type
    }

    /// The name of the root type of mutations: `Mutation`.
    pub fn mutation_type(&self) -> Option<&str> {
        self.mutation_type.as_deref()
    }

    pub fn subscription_type(&self) -> Option<&str> {
        self.subscription_type.as_deref()
    }

    /// A type by name.
    pub fn get(&self, name: &str) -> Option<&TypeDef> {
        self.types.get(name)
    }

    /// Every type, in the order introspection lists them.
    pub fn types(&self) -> impl Iterator<Item = &TypeDef> {
        self.types.values()
    }

    /// A field of an object or an interface type.
    pub fn field(&self, type_name: &str, field: &str) -> Option<&Field> {
        self.types.get(type_name)?.fields.get(field)
    }

    /// A field a query may select on a type: one of the type, or `__typename`, or `__schema`
    /// and `__type` on the query root.
    pub fn lookup_field(&self, type_name: &str, field: &str) -> Option<&Field> {
        let [typename, schema, ty] = &self.meta;
        match field {
            "__typename" if self.get(type_name).is_some_and(TypeDef::is_composite) => {
                Some(typename)
            }
            "__schema" if type_name == self.query_type => Some(schema),
            "__type" if type_name == self.query_type => Some(ty),
            _ => self.field(type_name, field),
        }
    }

    /// The type of a field: `ProductConnection!` for `QueryRoot.products`.
    pub fn field_type(&self, type_name: &str, field: &str) -> Option<&TypeRef> {
        Some(&self.field(type_name, field)?.ty)
    }

    /// A directive by name.
    pub fn directive(&self, name: &str) -> Option<&DirectiveDef> {
        self.directives.get(name)
    }

    /// Every directive, in the order introspection lists them.
    pub fn directives(&self) -> impl Iterator<Item = &DirectiveDef> {
        self.directives.values()
    }

    /// The object types a value of a type can be: those of an interface or a union, the type
    /// itself for an object, none for the others.
    pub fn possible_types<'s>(&'s self, name: &'s str) -> &'s [String] {
        match self.types.get(name) {
            Some(def) if def.is_abstract() => &def.possible_types,
            Some(def) if def.kind == Kind::Object => std::slice::from_ref(&def.name),
            _ => &[],
        }
    }

    /// Whether an object of type `object` is a value of type `of`: the same type, or an
    /// interface it implements, or a union it is a member of.
    pub fn is_possible(&self, of: &str, object: &str) -> bool {
        of == object || self.possible_types(of).iter().any(|name| name == object)
    }

    /// The values of an enum, `None` when the type is not an enum.
    pub fn enum_values(&self, name: &str) -> Option<impl Iterator<Item = &EnumValue>> {
        let def = self.types.get(name).filter(|def| def.kind == Kind::Enum)?;
        Some(def.enum_values.values())
    }

    /// Whether a type is a connection: an object with `edges` (whose items have a `node`) and
    /// `pageInfo`, as Relay defines them.
    pub fn is_connection(&self, name: &str) -> bool {
        self.connections.contains_key(name)
    }

    /// The type of the nodes of a connection type: `Product` for `ProductConnection`. `None`
    /// when the type is not a connection.
    pub fn connection_node(&self, name: &str) -> Option<&str> {
        self.connections.get(name).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::Value;

    use super::*;

    fn decompress_brotli(compressed: &[u8]) -> String {
        let mut sdl = Vec::with_capacity(compressed.len() * 11);
        brotli_decompressor::BrotliDecompress(&mut std::io::Cursor::new(compressed), &mut sdl)
            .expect("the Admin schema of lsf decompresses");
        String::from_utf8(sdl).expect("the Admin schema of lsf is UTF-8")
    }

    fn assert_json_exact_eq(a: &Value, b: &Value) {
        assert_eq!(a, b);
        match (a, b) {
            (Value::Array(la), Value::Array(lb)) => {
                assert_eq!(la.len(), lb.len());
                for (xa, xb) in la.iter().zip(lb.iter()) {
                    assert_json_exact_eq(xa, xb);
                }
            }
            (Value::Object(ma), Value::Object(mb)) => {
                assert_eq!(
                    ma.keys().collect::<Vec<_>>(),
                    mb.keys().collect::<Vec<_>>(),
                    "JSON object key order diverged"
                );
                for ((_, va), (_, vb)) in ma.iter().zip(mb.iter()) {
                    assert_json_exact_eq(va, vb);
                }
            }
            _ => {}
        }
    }

    fn assert_input_values_exact_eq(
        a: &indexmap::IndexMap<String, InputValue>,
        b: &indexmap::IndexMap<String, InputValue>,
        context: &str,
    ) {
        assert_eq!(
            a.keys().collect::<Vec<_>>(),
            b.keys().collect::<Vec<_>>(),
            "input value insertion order diverged in {context}"
        );
        for (va, vb) in a.values().zip(b.values()) {
            assert_eq!(va, vb, "input value diverged in {context}");
            if let (Some(da), Some(db)) = (&va.default_value, &vb.default_value) {
                assert_json_exact_eq(da, db);
            }
        }
    }

    /// Asserts full structural equality AND exact `IndexMap` insertion order at every nesting
    /// level (`IndexMap::eq` alone ignores insertion order).
    fn assert_schema_exact_eq(preparsed: &Schema, parsed: &Schema, label: &str) {
        assert_eq!(preparsed, parsed, "schema mismatch for {label}");

        assert_eq!(
            preparsed.types.keys().collect::<Vec<_>>(),
            parsed.types.keys().collect::<Vec<_>>(),
            "type insertion order diverged for {label}"
        );
        for (ta, tb) in preparsed.types.values().zip(parsed.types.values()) {
            assert_eq!(
                ta.fields.keys().collect::<Vec<_>>(),
                tb.fields.keys().collect::<Vec<_>>(),
                "field order diverged on type {} ({label})",
                ta.name
            );
            for (fa, fb) in ta.fields.values().zip(tb.fields.values()) {
                assert_input_values_exact_eq(
                    &fa.args,
                    &fb.args,
                    &format!("{label} {}.{}", ta.name, fa.name),
                );
            }
            assert_eq!(
                ta.enum_values.keys().collect::<Vec<_>>(),
                tb.enum_values.keys().collect::<Vec<_>>(),
                "enum value order diverged on type {} ({label})",
                ta.name
            );
            assert_input_values_exact_eq(
                &ta.input_fields,
                &tb.input_fields,
                &format!("{label} {}", ta.name),
            );
        }

        assert_eq!(
            preparsed.directives.keys().collect::<Vec<_>>(),
            parsed.directives.keys().collect::<Vec<_>>(),
            "directive insertion order diverged for {label}"
        );
        for (da, db) in preparsed
            .directives
            .values()
            .zip(parsed.directives.values())
        {
            assert_input_values_exact_eq(&da.args, &db.args, &format!("{label} @{}", da.name));
        }
    }

    #[test]
    fn the_embedded_schema_of_each_version_is_its_generated_sdl() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        for version in ApiVersion::all() {
            let br = std::fs::read(root.join(format!("schemas/admin/{version}/admin.graphql.br")))
                .expect("admin.graphql.br is present");
            let sdl = decompress_brotli(&br);
            let path = root.join(format!("schemas/admin/{version}/admin.graphql"));
            let Ok(generated) = std::fs::read_to_string(&path) else {
                eprintln!(
                    "skipped: {} is absent (excluded from packaged crates)",
                    path.display()
                );
                continue;
            };
            assert!(
                sdl == generated,
                "schemas/admin/{version}/admin.graphql.br is not admin.graphql: run `mise run admin:schema -- --version {version}`"
            );
        }
    }

    #[test]
    fn preparsed_admin_schemas_match_runtime_sdl_parse() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        for version in ApiVersion::all() {
            let dir = root.join(format!("schemas/admin/{version}"));
            let br =
                std::fs::read(dir.join("admin.graphql.br")).expect("admin.graphql.br is present");
            let sdl = decompress_brotli(&br);
            let introspection = std::fs::read_to_string(dir.join("introspection.graphql"))
                .expect("introspection.graphql is present");
            let parsed = Schema::parse(&sdl, &introspection)
                .unwrap_or_else(|e| panic!("runtime Schema::parse failed for {version}: {e}"));
            let preparsed = for_version(version);
            assert_schema_exact_eq(preparsed, &parsed, &format!("admin {version}"));
        }
    }

    #[test]
    fn preparsed_partner_schemas_match_runtime_sdl_parse() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let versions: &[&str] = if cfg!(feature = "rc-version") {
            &["2026-10", "2027-01"]
        } else {
            &["2026-10"]
        };
        for &version in versions {
            let dir = root.join(format!("schemas/partner/{version}"));
            let sdl = std::fs::read_to_string(dir.join("partner.graphql"))
                .expect("partner.graphql is present");
            let introspection = std::fs::read_to_string(dir.join("introspection.graphql"))
                .expect("introspection.graphql is present");
            let parsed = Schema::parse(&sdl, &introspection).unwrap_or_else(|e| {
                panic!("runtime Schema::parse failed for partner {version}: {e}")
            });
            let preparsed = crate::partner::schema_for(version);
            assert_schema_exact_eq(preparsed, &parsed, &format!("partner {version}"));
        }
    }

    #[test]
    fn reads_the_admin_schema() {
        let schema = admin();
        assert_eq!(schema.query_type(), "QueryRoot");
        assert_eq!(schema.mutation_type(), Some("Mutation"));
        assert_eq!(schema.subscription_type(), None);
        assert_eq!(schema.types().count(), 3699);
        assert_eq!(schema.get("QueryRoot").unwrap().fields.len(), 298);
        assert_eq!(schema.get("Mutation").unwrap().fields.len(), 532);
        // The order of Shopify's introspection, its introspection types last.
        let names: Vec<&str> = schema
            .types()
            .map(|def| def.name.as_str())
            .take(3)
            .collect();
        assert_eq!(names, ["ARN", "AbandonedCheckout", "String"]);
        assert_eq!(schema.types().last().unwrap().name, "__DirectiveLocation");

        let products = schema.field("QueryRoot", "products").unwrap();
        assert_eq!(products.ty.to_string(), "ProductConnection!");
        assert!(
            products
                .description
                .as_deref()
                .unwrap()
                .starts_with("Retrieves a list of")
        );
        assert_eq!(
            products.arg("reverse").unwrap().default_value,
            Some(Value::Bool(false))
        );
        assert_eq!(
            products.arg("sortKey").unwrap().default_literal.as_deref(),
            Some("ID")
        );
        assert_eq!(products.arg("first").unwrap().ty.to_string(), "Int");
        assert!(schema.is_connection("ProductConnection"));
        assert_eq!(schema.connection_node("ProductConnection"), Some("Product"));
        assert!(!schema.is_connection("Product"));

        let node = schema.get("Node").unwrap();
        assert_eq!(node.kind, Kind::Interface);
        assert!(
            schema
                .possible_types("Node")
                .iter()
                .any(|name| name == "Product")
        );
        assert!(schema.is_possible("Node", "Product"));
        assert!(!schema.is_possible("Node", "MoneyV2"));
        let statuses: Vec<&str> = schema
            .enum_values("ProductStatus")
            .unwrap()
            .map(|value| value.name.as_str())
            .collect();
        assert_eq!(statuses, ["ACTIVE", "ARCHIVED", "DRAFT", "UNLISTED"]);
        assert!(schema.get("ProductIdentifierInput").unwrap().one_of);
        assert!(!schema.get("ProductSetInput").unwrap().one_of);

        let idempotent = schema.directive("idempotent").unwrap();
        assert_eq!(idempotent.locations, [DirectiveLocation::Field]);
        assert!(idempotent.args["key"].is_required());
        assert_eq!(
            schema.directive("deprecated").unwrap().args["reason"]
                .default_literal
                .as_deref(),
            Some("\"No longer supported\"")
        );
        assert!(schema.get("__Type").unwrap().field("isOneOf").is_some());
    }

    #[test]
    fn delta_codec_preserves_reordered_members_and_arguments() {
        let base_sdl = "
            schema { query: QueryRoot }
            type QueryRoot { a: String b: String f(x: Int, y: Int): Int }
            enum E { ONE TWO }
        ";
        let target_sdl = "
            schema { query: QueryRoot }
            type QueryRoot { b: String a: String f(y: Int, x: Int): Int }
            enum E { TWO ONE }
        ";
        let intro = "directive @stub on QUERY";
        let base = Schema::parse(base_sdl, intro).expect("base parses");
        let target = Schema::parse(target_sdl, intro).expect("target parses");

        // IndexMap::eq ignores insertion order, so PartialEq considers these equal while
        // order-sensitive comparison detects the reorder.
        assert_eq!(base, target);
        assert!(!binary::schema_order_eq(&base, &target));

        let base_bytes = binary::encode("test-base", &base);
        let delta_bytes = binary::encode_delta(&base, &base_bytes, &target);
        let decoded = binary::decode_delta(&base_bytes, &delta_bytes).expect("delta decodes");

        let query_fields: Vec<&str> = decoded
            .get("QueryRoot")
            .unwrap()
            .fields
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(query_fields, ["b", "a", "f"]);

        let f_args: Vec<&str> = decoded
            .field("QueryRoot", "f")
            .unwrap()
            .args
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(f_args, ["y", "x"]);

        let enum_values: Vec<&str> = decoded
            .get("E")
            .unwrap()
            .enum_values
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(enum_values, ["TWO", "ONE"]);

        assert!(binary::schema_order_eq(&decoded, &target));
        assert!(!binary::schema_order_eq(&decoded, &base));
        assert_schema_exact_eq(&decoded, &target, "reordered fields/args/enum");

        // Also verify input object field order and JSON default object key order.
        let base_input_sdl = "
            schema { query: QueryRoot }
            input Filter { p: Int q: Int }
            type QueryRoot { search(filter: Filter = { p: 1, q: 2 }): String }
        ";
        let target_input_sdl = "
            schema { query: QueryRoot }
            input Filter { q: Int p: Int }
            type QueryRoot { search(filter: Filter = { p: 1, q: 2 }): String }
        ";
        let base_in = Schema::parse(base_input_sdl, intro).expect("base input parses");
        let mut target_in = Schema::parse(target_input_sdl, intro).expect("target input parses");
        // graphql-parser uses BTreeMap for SDL object literals; construct a reordered
        // serde_json::Map directly to verify order-sensitive JSON default comparison too.
        let mut reordered_default = serde_json::Map::new();
        reordered_default.insert("q".to_string(), Value::from(2));
        reordered_default.insert("p".to_string(), Value::from(1));
        target_in
            .types
            .get_mut("QueryRoot")
            .unwrap()
            .fields
            .get_mut("search")
            .unwrap()
            .args
            .get_mut("filter")
            .unwrap()
            .default_value = Some(Value::Object(reordered_default));
        assert_eq!(base_in, target_in);
        assert!(!binary::schema_order_eq(&base_in, &target_in));

        let base_in_bytes = binary::encode("test-input-base", &base_in);
        let delta_in_bytes = binary::encode_delta(&base_in, &base_in_bytes, &target_in);
        let decoded_in =
            binary::decode_delta(&base_in_bytes, &delta_in_bytes).expect("input delta decodes");

        let input_fields: Vec<&str> = decoded_in
            .get("Filter")
            .unwrap()
            .input_fields
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(input_fields, ["q", "p"]);

        let default_keys: Vec<&str> = decoded_in
            .field("QueryRoot", "search")
            .unwrap()
            .arg("filter")
            .unwrap()
            .default_value
            .as_ref()
            .and_then(Value::as_object)
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(default_keys, ["q", "p"]);
        assert_schema_exact_eq(&decoded_in, &target_in, "reordered input/default");
    }

    #[test]
    fn delta_decode_rejects_mismatched_base_version() {
        let base_sdl = "schema { query: QueryRoot } type QueryRoot { a: String }";
        let target_sdl = "schema { query: QueryRoot } type QueryRoot { a: String b: Int }";
        let other_sdl = "schema { query: QueryRoot } type QueryRoot { a: String c: Boolean }";

        let intro = "directive @stub on QUERY";
        let base = Schema::parse(base_sdl, intro).expect("base parses");
        let target = Schema::parse(target_sdl, intro).expect("target parses");
        let other = Schema::parse(other_sdl, intro).expect("other parses");

        let base_bytes = binary::encode("admin-2026-10", &base);
        let delta_bytes = binary::encode_delta(&base, &base_bytes, &target);

        let wrong_version_base = binary::encode("admin-2026-07", &base);
        let err = binary::decode_delta(&wrong_version_base, &delta_bytes)
            .expect_err("wrong base version tag must fail");
        assert!(err.contains("delta schema base mismatch"), "{err}");
        assert!(err.contains("admin-2026-10"), "{err}");
        assert!(err.contains("admin-2026-07"), "{err}");

        let wrong_content_base = binary::encode("admin-2026-10", &other);
        let err = binary::decode_delta(&wrong_content_base, &delta_bytes)
            .expect_err("wrong base payload fingerprint must fail");
        assert!(err.contains("delta schema base mismatch"), "{err}");
    }

    #[test]
    fn deprecations_keep_their_reason() {
        let schema = admin();
        let deprecated = schema
            .types()
            .flat_map(|def| def.fields.values())
            .find(|field| field.deprecation.is_some())
            .unwrap();
        assert!(!deprecated.deprecation.as_deref().unwrap().is_empty());
    }
}
