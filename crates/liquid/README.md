# lsf-liquid

A Liquid template engine in Rust that mirrors the semantics of Shopify's reference implementation (the `liquid` Ruby gem): lax parsing, whitespace control, the blank-block rule, Ruby number and string semantics, and inline error rendering.

Part of [local-storefront](https://github.com/0xtlt/local-storefront).

## Quickstart

Add `lsf-liquid` to your `Cargo.toml`:

```toml
[dependencies]
lsf-liquid = "0.4"
serde_json = "1"
```

Render a template with standard Liquid tags and filters:

```rust
use serde_json::json;

let rendered = lsf_liquid::render(
    "Hello {{ user.name | upcase }}! Total: {{ 0.1 | plus: 0.2 }}",
    json!({ "user": { "name": "Ada" } }),
)?;
assert_eq!(rendered.output, "Hello ADA! Total: 0.3");
assert!(rendered.errors.is_empty());
```

For repeated rendering or custom tags and filters, reuse an `Environment`:

```rust
use lsf_liquid::{Context, Environment, Template};
use serde_json::json;

let env = Environment::standard_arc();
let template = Template::parse(&env, "Hi {{ user.name | upcase }}!")?;
let mut ctx = Context::builder(env)
    .assign_json(json!({ "user": { "name": "Ada" } }))
    .build();
assert_eq!(template.render(&mut ctx), "Hi ADA!");
assert!(ctx.errors().is_empty());
```

## Features

`lsf-liquid` has no optional Cargo features.

## Documentation

- API reference: <https://docs.rs/lsf-liquid>
- Repository and guides: <https://github.com/0xtlt/local-storefront>

## License

Licensed under the MIT license. See [LICENSE](LICENSE).
