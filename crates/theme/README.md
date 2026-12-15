# lsf-theme

Renders Shopify themes locally from `lsf-core` store data without calling Shopify: theme directory loading, JSON templates, locales, settings, and Shopify's Liquid objects, filters, and tags.

Part of [local-storefront](https://github.com/0xtlt/local-storefront).

## Quickstart

Add `lsf-theme` and `lsf-core` to your `Cargo.toml`:

```toml
[dependencies]
lsf-core = "0.4"
lsf-theme = "0.4"
```

Load a theme directory and render a page against the built-in demo store:

```rust
use std::sync::Arc;
use lsf_core::Store;
use lsf_theme::{Renderer, Request, Theme};

let theme = Theme::from_dir("./my-theme")?;
let store = Arc::new(Store::demo());
let renderer = Renderer::new(theme);

let page = renderer.render_path(&store, "/products/organic-cotton-t-shirt");
assert_eq!(page.status, 200);
assert!(page.errors.is_empty());

let request = Request::from_path("shop.test", "/products/organic-cotton-t-shirt?variant=1");
let custom = renderer.render_request(&store, request);
assert_eq!(custom.status, 200);
```

## Features

- `image-cdn` (off by default): enables the `images` module for local image resizing, cropping, WebP/AVIF encoding, and placeholder generation.

## Documentation

- API reference: <https://docs.rs/lsf-theme>
- Repository and guides: <https://github.com/0xtlt/local-storefront>

## License

Licensed under the MIT license. See [LICENSE](LICENSE).
