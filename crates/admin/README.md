# lsf-admin

A local Shopify GraphQL Admin API, OAuth, Partner API, webhook, and store-sync engine built on `lsf-core`, without `wasmtime` or `oxc`. Constructing `AdminApi::new` spawns no background threads and performs no network I/O.

Part of [local-storefront](https://github.com/0xtlt/local-storefront).

## Quickstart

Add `lsf-admin` and `lsf-core` to your `Cargo.toml`:

```toml
[dependencies]
chrono = "0.4"
lsf-admin = "0.4"
lsf-core = "0.4"
serde_json = "1"
```

Run a GraphQL Admin API mutation in process with a deterministic clock and event subscription:

```rust
use std::sync::{Arc, Mutex};

use chrono::{TimeZone, Utc};
use lsf_admin::{AdminApi, AdminClock, AdminOptions, OpContext, ThrottleSetting};
use lsf_core::Store;
use serde_json::json;

let store = Store::demo();
let clock = AdminClock::frozen(Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap());
let api = AdminApi::new(
    &store,
    AdminOptions {
        clock: Some(clock),
        throttle: ThrottleSetting::Off,
        control_routes: false,
        ..AdminOptions::default()
    },
);

let seen = Arc::new(Mutex::new(Vec::new()));
let seen_cb = Arc::clone(&seen);
api.subscribe(move |ev| seen_cb.lock().unwrap().push((ev.seq, ev.topic.clone())));

let res = api
    .execute(
        &OpContext::all_scopes(),
        r#"mutation($input: ProductCreateInput!) {
            productCreate(product: $input) {
                product { id title }
                userErrors { message }
            }
        }"#,
        json!({ "input": { "title": "Widget" } }).as_object().unwrap().clone(),
    )
    .unwrap();
assert!(!res.has_errors());
assert_eq!(res.events[0].topic, "products/create");
assert!(seen.lock().unwrap().iter().any(|(_, topic)| topic == "products/create"));
```

## Features

- `network` (enabled by default): enables HTTP webhook delivery workers (`ureq` + `rustls`, started opt-in via `AdminApi::start_webhook_dispatcher` or `AdminApi::with_webhook_dispatcher`) and remote URL source prefetching.
- `embedded-ui` (enabled by default): embeds the local admin preview UI and offline GraphiQL assets.

For pure in-process embedding without HTTP clients or UI assets, depend on `lsf-admin` with `default-features = false`.

## Documentation

- API reference: <https://docs.rs/lsf-admin>
- Repository and guides: <https://github.com/0xtlt/local-storefront>

## License

Licensed under the MIT license. See [LICENSE](LICENSE).
