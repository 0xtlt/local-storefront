# lsf-core

Store data model, loading, and validation for a local Shopify store: products, collections, customers, markets, metaobjects, visitor sessions, cart resolution, and theme file management. Used by `lsf-theme` and `lsf-admin`.

Part of [local-storefront](https://github.com/0xtlt/local-storefront).

## Quickstart

Add `lsf-core` to your `Cargo.toml`:

```toml
[dependencies]
lsf-core = "0.4"
serde_json = "1"
```

Load the built-in demo store or construct one in memory from JSON:

```rust
use lsf_core::Store;
use serde_json::json;

let demo = Store::demo();
assert!(demo.product_by_handle("organic-cotton-t-shirt").is_some());

let (store, diagnostics) = Store::from_json(json!({
    "shop": { "name": "Acme Goods", "currency": "USD" },
    "products": [
        { "title": "Canvas Tote", "price": "24.00" }
    ]
}));
assert!(!diagnostics.has_errors(), "{diagnostics}");
let tote = store.product_by_handle("canvas-tote").unwrap();
assert_eq!(tote.price_min(), 2400);
```

## Features

- `validation` (enabled by default): structural JSON Schema store validation (`schemars` + `jsonschema`), schema generation (`store::validate::schema`), and JSON metafield definition `schema` checks. When disabled, `Store::from_json` and JSON metafield definition `schema` checks skip JSON Schema validation, assuming trusted valid JSON (valid fixtures produce identical stores and deterministic IDs, whereas invalid or unknown nested fields fail serde deserialization without per-field salvage diagnostics).
- `image-probe` (enabled by default): reads image dimensions from file headers in `files/` (`image`).

For lightweight in-memory embedding, disable default features (`default-features = false`) or use `Store::from_json_unchecked` / `Store::load_unchecked` to skip first-call JSON Schema validator compilation for trusted valid JSON even when `validation` is enabled.

## Documentation

- API reference: <https://docs.rs/lsf-core>
- Repository and guides: <https://github.com/0xtlt/local-storefront>

## License

Licensed under the MIT license. See [LICENSE](LICENSE).
