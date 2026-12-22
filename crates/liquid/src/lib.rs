//! A Liquid template engine that mirrors the behaviour of Shopify's reference implementation
//! (the `liquid` Ruby gem): lax parsing, whitespace control, the blank-block rule, Ruby number
//! and string semantics, and error messages rendered inline.
//!
//! ## Quickstart
//!
//! For one-shot rendering with standard Liquid tags and filters, call [`render`]:
//!
//! ```
//! use serde_json::json;
//!
//! let rendered = lsf_liquid::render(
//!     "Hello {{ user.name | upcase }}! Total: {{ 0.1 | plus: 0.2 }}",
//!     json!({ "user": { "name": "Ada" } }),
//! )?;
//! assert_eq!(rendered.output, "Hello ADA! Total: 0.3");
//! assert!(rendered.errors.is_empty());
//! # Ok::<(), lsf_liquid::Error>(())
//! ```
//!
//! ## Reusable environment
//!
//! When rendering many templates or registering custom tags and filters, build an
//! [`Environment`] once and reuse it across [`Template::parse`] and [`Context::builder`]:
//!
//! ```
//! use lsf_liquid::{Context, Environment, Template};
//! use serde_json::json;
//!
//! let env = Environment::standard_arc();
//! let template = Template::parse(&env, "Hi {{ user.name | upcase }}!")?;
//! let mut ctx = Context::builder(env)
//!     .assign_json(json!({ "user": { "name": "Ada" } }))
//!     .build();
//! assert_eq!(template.render(&mut ctx), "Hi ADA!");
//! assert!(ctx.errors().is_empty());
//! # Ok::<(), lsf_liquid::Error>(())
//! ```

use std::sync::{Arc, OnceLock};

pub mod ast;
pub(crate) mod condition;
pub mod context;
pub mod environment;
pub mod error;
pub mod expr;
pub mod filters;
mod lax;
#[doc(hidden)]
pub mod lexer;
mod limits;
#[doc(hidden)]
pub mod number;
pub mod parser;
pub mod profiler;
pub mod strict2;
pub mod tags;
pub mod template;
pub mod time;
pub(crate) mod tokenizer;
pub mod value;
pub mod variable;

pub use context::{Context, ContextBuilder, Interrupt, PartialLoader, RenderLimits, SelfDrop};
pub use environment::{Environment, FilterFn, TagParser};
pub use error::{Error, ErrorKind, Result};
pub use expr::Expr;
pub use limits::{ErrorMode, RenderBudget};
pub use parser::{EndTag, Parser, TagToken};
pub use profiler::{Profile, Profiler};
pub use template::{BlockBody, Node, Tag, Template};
pub use value::{Hash, Object, SafeHtml, Value};
pub use variable::{FilterArgs, Variable};

/// Output and diagnostics returned by [`render`].
#[derive(Clone, Debug)]
pub struct Rendered {
    /// The rendered template output.
    pub output: String,
    /// Runtime errors encountered during rendering (also printed inline, matching Ruby Liquid).
    pub errors: Vec<Error>,
    /// Non-fatal warnings recorded during rendering, such as unknown filters.
    pub warnings: Vec<String>,
}

impl Rendered {
    /// Whether any runtime error occurred while rendering.
    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }
}

/// Parses and renders a Liquid template with the standard environment and top-level variables
/// from `vars`.
///
/// When `vars` converts into a [`Value::Hash`] (for example a `serde_json::Value::Object`),
/// each entry is assigned as a top-level template variable. Other values (such as `Value::Nil`
/// or `serde_json::Value::Null`) render with no variables assigned.
pub fn render(source: &str, vars: impl Into<Value>) -> Result<Rendered> {
    static STANDARD: OnceLock<Arc<Environment>> = OnceLock::new();
    let env = Arc::clone(STANDARD.get_or_init(Environment::standard_arc));
    let template = Template::parse(&env, source)?;
    let mut builder = Context::builder(env);
    if let Value::Hash(map) = vars.into() {
        for (name, value) in map.iter() {
            builder = builder.assign(name.as_str(), value.clone());
        }
    }
    let mut ctx = builder.build();
    let output = template.render(&mut ctx);
    Ok(Rendered {
        output,
        errors: ctx.errors(),
        warnings: ctx.warnings(),
    })
}

/// Scanners for the loosely specified parts of tag markup, exposed for custom tags.
pub mod markup {
    pub use crate::lax::{
        find_quoted_fragment, is_blank, lstrip, quoted_fragment, rstrip, scan_tag_attributes,
        skip_space, strip,
    };
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn one_shot_render_supports_json_variables_and_diagnostics() {
        let rendered = render(
            "Hello {{ user.name | upcase }}! Items: {{ items | size }}",
            json!({ "user": { "name": "Ada" }, "items": [1, 2, 3] }),
        )
        .unwrap();
        assert_eq!(rendered.output, "Hello ADA! Items: 3");
        assert!(!rendered.has_errors());
        assert!(rendered.warnings.is_empty());

        let with_warning = render("{{ 'ok' | nonexistent_filter }}", Value::Nil).unwrap();
        assert_eq!(with_warning.output, "ok");
        assert!(!with_warning.has_errors());
        assert_eq!(with_warning.warnings.len(), 1);

        let with_runtime_error = render("{{ 1 | divided_by: 0 }}", json!(null)).unwrap();
        assert!(with_runtime_error.has_errors());
        assert_eq!(with_runtime_error.errors.len(), 1);

        assert!(render("{% if x %}", Value::Nil).is_err());
    }

    #[test]
    fn context_builder_assign_json_and_assigns() {
        let env = Environment::standard_arc();
        let template = Template::parse(&env, "{{ a }}-{{ b.c }}-{{ extra }}").unwrap();
        let mut ctx = Context::builder(env)
            .assign_json(json!({ "a": "one", "b": { "c": 2 } }))
            .assign_json(json!("ignored"))
            .assigns([("extra", "three")])
            .build();
        assert_eq!(template.render(&mut ctx), "one-2-three");
    }
}
