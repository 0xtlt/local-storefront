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

## Embedding templates

Create a fresh context for each render. All policies are optional. The default score is
10,000,000, the timeout is ten seconds, and all byte ceilings are unset. Existing
`RenderLimits { score, time }` literals still work.

```rust
use std::time::Duration;
use lsf_liquid::{Context, Environment, ErrorMode, RenderLimits, Template, Value};

let env = Environment::standard_arc();
let template = Template::parse(&env, "{{ title }} {{ icon }}")?;
let limits = RenderLimits {
    score: 100_000,
    time: Some(Duration::from_millis(50)),
}
.max_output_bytes(256 * 1024)
.max_string_bytes(64 * 1024)
.max_memory_bytes(4 * 1024 * 1024);
let mut ctx = Context::builder(env)
    .limits(limits)
    .auto_escape(true)
    .error_mode(ErrorMode::Strict)
    .collect_diagnostics(true)
    .assign("title", "A & B")
    .assign("icon", Value::safe_html("<span>✓</span>"))
    .build();

assert_eq!(template.try_render(&mut ctx)?, "A &amp; B <span>✓</span>");
```

### Budgets and errors

- The output ceiling counts UTF-8 bytes after escaping, including an existing destination
  prefix. The string ceiling also applies to intermediate values and captures. If only
  the output ceiling is set, it doubles as the intermediate string ceiling. Set a larger
  string ceiling explicitly if a filter needs a larger input than the final output.
- The memory budget charges render data cumulatively, including string copies, buffer
  growth, array slots, assignments, filter arguments and diagnostics. Replacing a value
  gives no credit back. Partials share the budget. Process memory also includes
  parsing, input data, allocator overhead, profiling and host code. Bound template size
  before parsing and use process isolation when a hard operating-system memory or time
  limit is required.
- A custom timeout or byte budget enables deadline checks at node and filter boundaries
  and during large copies. `deadline_check_bytes(n)` controls copy chunks (64 KiB by
  default, at least four bytes) and enables these checks with the default timeout.
  Checks are cooperative. Long host operations should call `ctx.check_time()?`.
  A short deadline can still allow large allocations. Pair it with byte ceilings.
- `Template::try_render` returns an `Error` on a spent budget or strict failure.
  `try_render_to` rolls back appended output on failure. Strict mode stops at the first
  error, including an unknown filter or a failed assignment, without printing a
  diagnostic. Parsing still uses the normal Shopify grammar and returns syntax errors
  directly. Inline mode retains the usual output and `ctx.errors()` / `ctx.warnings()`.
- `collect_diagnostics(true)` also records suppressed errors and warnings in
  `ctx.diagnostics()`, with template names and lines when available. It works in either
  error mode. `fixed_now(instant)` gives every read of `now` and `today` the same UTC
  instant. The existing `now(instant)` advances one nanosecond per read.

### HTML and extensions

Auto-escaping covers HTML text and quoted attributes in interpolations, `echo` and
`cycle`. It does not sanitize literal template markup, validate URL schemes, or escape
JavaScript or CSS. Restrict or sanitize the markup itself when authors are untrusted.

Only host code can construct `SafeHtml`. String transformations such as `append` and
`replace` return ordinary text. The built-in escape filters and captures preserve
already escaped output without granting it host trust. Inside a capture, literal text
and raw blocks are escaped too, so they cannot introduce trusted markup.

Register tags and filters on the environment and share host data with
`ContextBuilder::register`. A tag can use `ctx.write_raw(out, markup)?` for trusted
markup, `ctx.write_value(out, &value)?` for interpolations and `ctx.write_escaped(out, text)?`
for attribute text. Use these writers for preflight checks. The existing `&mut String`
tag API permits direct writes, which can only be checked after the callback returns.
Host filters can call `ctx.check_string(len)?` and `ctx.charge_memory(bytes)?` before
allocating their own buffers.

For static analysis, `ast::walk(&env, source, &mut visitor)` visits the whole document
during parsing and returns a reusable template. Implement `ast::Visitor` to inspect
tags, bindings, expressions, fields and filter calls in every branch. A custom tag can
expose its own operands through `Tag::visit`. Analyze partials separately.
See [the embedding tests](tests/embedding.rs) for complete examples.

## Features

`lsf-liquid` has no optional Cargo features.

## Documentation

- API reference: <https://docs.rs/lsf-liquid>
- Repository and guides: <https://github.com/0xtlt/local-storefront>

## License

Licensed under the MIT license. See [LICENSE](LICENSE).
