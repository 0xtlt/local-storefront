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

`lsf-core` has no optional Cargo features.

## Documentation

- API reference: <https://docs.rs/lsf-core>
- Repository and guides: <https://github.com/0xtlt/local-storefront>

## License

Licensed under the MIT license. See [LICENSE](LICENSE).
