//! Static traversal during parsing. No branches are selected and no data, filters,
//! partials or tag renderers are evaluated.

use crate::expr::{Expr, Lookup, LookupName};
use crate::variable::{FilterCall, Variable};
use crate::{Environment, Parser, Result, TagToken, Template};

/// Receives the nodes of one document. Tag callbacks bracket every nested body,
/// including untaken branches. Parsed operands of a block are reported before
/// its end callback, after parsing its children. Lines are one-based.
///
/// The tag token exposes the original registered name and markup even for host
/// tags. Custom tags can expose their parsed operands through [`crate::Tag::visit`].
pub trait Visitor {
    fn text(&mut self, _text: &str, _line: u32) {}
    fn tag(&mut self, _token: &TagToken<'_>, _line: u32) {}
    fn end_tag(&mut self, _token: &TagToken<'_>, _line: u32) {}
    fn output(&mut self, _variable: &Variable, _line: u32) {}
    fn binding(&mut self, _name: &str, _line: u32) {}
    fn expression(&mut self, _expression: &Expr, _line: u32) {}
    fn filter(&mut self, _filter: &FilterCall, _line: u32) {}
}

/// Visit the document and return its parsed template for reuse. Discard any
/// partial analysis on parse failure. Referenced partials are separate documents.
pub fn walk(env: &Environment, source: &str, visitor: &mut dyn Visitor) -> Result<Template> {
    let mut parser = Parser::new(env, source);
    parser.visitor = Some(visitor);
    let root = parser
        .parse_document()
        .map_err(|error| error.with_line(parser.line_number()))?;
    Ok(Template { name: None, root })
}

/// Visit a filter pipeline, including all positional and keyword operands.
pub fn walk_variable(visitor: &mut dyn Visitor, variable: &Variable, line: u32) {
    if let Some(expr) = &variable.expr {
        walk_expr(visitor, expr, line);
    }
    for filter in &variable.filters {
        visitor.filter(filter, line);
        for expr in &filter.args {
            walk_expr(visitor, expr, line);
        }
        for (_, expr) in &filter.kwargs {
            walk_expr(visitor, expr, line);
        }
    }
}

/// A lookup carries all its static fields. Dynamic keys and range endpoints
/// are themselves expressions, each reported separately.
pub fn walk_expr(visitor: &mut dyn Visitor, expr: &Expr, line: u32) {
    visitor.expression(expr, line);
    match expr {
        Expr::Lookup(lookup) => {
            if let LookupName::Dynamic(name) = &lookup.name {
                walk_expr(visitor, name, line);
            }
            for part in &lookup.lookups {
                if let Lookup::Index(key) = part {
                    walk_expr(visitor, key, line);
                }
            }
        }
        Expr::Range(from, to) => {
            walk_expr(visitor, from, line);
            walk_expr(visitor, to, line);
        }
        _ => {}
    }
}
