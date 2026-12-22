//! The parsed form of a template and how it renders.

use std::sync::Arc;

use crate::context::Context;
use crate::environment::Environment;
use crate::error::{Error, ErrorKind, Result};
use crate::parser::Parser;
use crate::variable::Variable;

/// A tag instance in a parsed template.
pub trait Tag: Send + Sync {
    fn render(&self, ctx: &mut Context, out: &mut String) -> Result<()>;

    /// Expose custom operands to static analysis with ast::walk_expr or
    /// ast::walk_variable. The parser visits nested bodies automatically.
    fn visit(&self, _visitor: &mut dyn crate::ast::Visitor, _line: u32) {}

    /// Blank tags produce no output of their own (`assign`, `comment`, ...). A block whose
    /// children are all blank drops its whitespace-only text, and errors raised by blank tags
    /// are recorded but not printed.
    fn blank(&self) -> bool {
        false
    }
}

pub enum Node {
    Text(Box<str>),
    Output { variable: Variable, line: u32 },
    Tag { tag: Box<dyn Tag>, line: u32 },
}

/// A sequence of nodes: the body of a template or of a block tag.
#[derive(Default)]
pub struct BlockBody {
    pub nodes: Vec<Node>,
    blank: bool,
}

impl BlockBody {
    pub fn new() -> Self {
        BlockBody {
            nodes: Vec::new(),
            blank: true,
        }
    }

    pub fn is_blank(&self) -> bool {
        self.blank
    }

    pub(crate) fn mark_not_blank(&mut self) {
        self.blank = false;
    }

    pub(crate) fn update_blank(&mut self, node_is_blank: bool) {
        self.blank = self.blank && node_is_blank;
    }

    /// Drops text nodes. Only meaningful on a blank body, where they are all whitespace.
    pub fn remove_blank_strings(&mut self) {
        self.nodes.retain(|node| !matches!(node, Node::Text(_)));
    }

    pub fn render(&self, ctx: &mut Context, out: &mut String) {
        // Dispatch once per body. The usual loop has no escaping, deadline or
        // byte-accounting work on its text and output nodes.
        if ctx.guarded() {
            let previous = ctx.current_line;
            self.render_nodes::<true>(ctx, out);
            ctx.current_line = previous;
        } else {
            self.render_nodes::<false>(ctx, out);
        }
    }

    fn render_nodes<const GUARDED: bool>(&self, ctx: &mut Context, out: &mut String) {
        if GUARDED && ctx.budget_exceeded() {
            return;
        }
        let charge = ctx.charge(self.nodes.len() as u64);
        if charge.is_err() || (GUARDED && ctx.checked() && ctx.check_time().is_err()) {
            let line = self.nodes.iter().find_map(|node| match node {
                Node::Output { line, .. } | Node::Tag { line, .. } => Some(*line),
                Node::Text(_) => None,
            });
            Self::report(ctx, out, Error::resource_limit(), line.unwrap_or(0), false);
            return;
        }
        let profiler = ctx.profiler().cloned();
        for node in &self.nodes {
            let line = match node {
                Node::Text(text) => {
                    if GUARDED {
                        if let Err(error) = ctx.write_literal(out, text) {
                            Self::report(ctx, out, error, 0, false);
                            break;
                        }
                    } else {
                        out.push_str(text);
                    }
                    continue;
                }
                Node::Output { line, .. } | Node::Tag { line, .. } => *line,
            };
            // A profile counts every tag and every output, and when it is one of lines it
            // names each by its template and its line.
            let _span = profiler.as_ref().and_then(|profiler| {
                let span = profiler.lines().then(|| {
                    let template = ctx.template_name.as_deref().unwrap_or("(template)");
                    profiler.span(template, Some(line))
                });
                profiler.node();
                span
            });
            if GUARDED {
                ctx.current_line = line;
            }
            let result = match node {
                Node::Text(_) => Ok(()),
                Node::Output { variable, .. } => variable.evaluate(ctx).and_then(|value| {
                    if GUARDED {
                        ctx.write_value(out, &value)
                    } else {
                        value.render_to(out);
                        Ok(())
                    }
                }),
                Node::Tag { tag, .. } => {
                    let start = out.len();
                    let result = tag.render(ctx, out);
                    // Existing tags may write directly into the String. Only the
                    // checked writers can preflight growth inside a host callback.
                    if GUARDED
                        && ctx.checked()
                        && let Err(error) = ctx.check_buffer(out.len())
                    {
                        out.truncate(start);
                        Err(error)
                    } else {
                        result
                    }
                }
            };
            if let Err(error) = result {
                if !GUARDED && matches!(node, Node::Output { .. }) {
                    out.push_str(&ctx.handle_error(error, line));
                } else {
                    let blank = matches!(node, Node::Tag { tag, .. } if tag.blank());
                    Self::report(ctx, out, error, line, blank);
                }
            }
            if (GUARDED || matches!(node, Node::Tag { .. })) && ctx.budget_exceeded() {
                break;
            }
            if GUARDED
                && ctx.checked()
                && let Err(error) = ctx.check_time()
            {
                Self::report(ctx, out, error, line, false);
                break;
            }
            if ctx.has_interrupt() {
                break;
            }
        }
    }

    #[cold]
    fn report(ctx: &Context, out: &mut String, error: Error, line: u32, blank: bool) {
        let message = if error.kind == ErrorKind::ResourceLimit {
            ctx.budget_error(line).unwrap_or_default()
        } else {
            let message = ctx.handle_error(error, line);
            if blank {
                return;
            }
            message
        };
        if !message.is_empty() {
            let result = if ctx.auto_escape() {
                ctx.write_escaped(out, &message)
            } else {
                ctx.write_raw(out, &message)
            };
            if let Err(error) = result {
                ctx.handle_error(error, line);
            }
        }
    }

    pub(crate) fn capture(&self, ctx: &mut Context, capturing: bool) -> String {
        let buffering = std::mem::replace(&mut ctx.buffering, true);
        let previous = ctx.capturing;
        ctx.capturing |= capturing;
        let mut out = String::new();
        self.render(ctx, &mut out);
        ctx.buffering = buffering;
        ctx.capturing = previous;
        out
    }

    pub fn render_to_string(&self, ctx: &mut Context) -> String {
        self.capture(ctx, false)
    }
}

pub struct Template {
    /// The name used in error messages, e.g. `snippets/price`.
    pub name: Option<Arc<str>>,
    pub root: BlockBody,
}

impl Template {
    pub fn parse(env: &Environment, source: &str) -> Result<Template> {
        Self::parse_named(env, source, None)
    }

    pub fn parse_named(env: &Environment, source: &str, name: Option<&str>) -> Result<Template> {
        let name: Option<Arc<str>> = name.map(Arc::from);
        let mut parser = Parser::new(env, source);
        match parser.parse_document() {
            Ok(root) => Ok(Template { name, root }),
            Err(error) => Err(error.with_line(parser.line_number()).with_template(name)),
        }
    }

    pub fn render(&self, ctx: &mut Context) -> String {
        let mut out = String::new();
        self.render_to(ctx, &mut out);
        out
    }

    /// Render, returning the first strict failure or a spent budget as an error.
    /// Ordinary inline diagnostics remain available through Context::errors.
    pub fn try_render(&self, ctx: &mut Context) -> Result<String> {
        let mut out = String::new();
        self.try_render_to(ctx, &mut out)?;
        Ok(out)
    }

    /// Like try_render, appending to an existing buffer. Discard newly appended
    /// output on failure.
    pub fn try_render_to(&self, ctx: &mut Context, out: &mut String) -> Result<()> {
        let start = out.len();
        ctx.check_buffer(start)?;
        self.render_to(ctx, out);
        if let Some(error) = ctx.failure() {
            out.truncate(start);
            return Err(error);
        }
        Ok(())
    }

    /// Renders with this template's name as the current template, restoring the previous one
    /// afterwards.
    pub fn render_to(&self, ctx: &mut Context, out: &mut String) {
        let previous = std::mem::replace(&mut ctx.template_name, self.name.clone());
        // A template that has a name is a frame of the profile, when there is one.
        let span = match (ctx.profiler(), &self.name) {
            (Some(profiler), Some(name)) => Some(profiler.span(name, None)),
            _ => None,
        };
        self.root.render(ctx, out);
        drop(span);
        ctx.template_name = previous;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ErrorMode;

    #[test]
    fn try_render_returns_the_body_failure_before_the_host_tag_error() {
        struct Wrapper(BlockBody);

        impl Tag for Wrapper {
            fn render(&self, ctx: &mut Context, out: &mut String) -> Result<()> {
                self.0.render(ctx, out);
                Err(Error::standard("wrapper failed"))
            }
        }

        let mut env = Environment::standard();
        env.register_tag("wrapper", |parser, _| {
            Ok(Box::new(Wrapper(parser.parse_block("wrapper")?)))
        });
        let template = Template::parse(
            &env,
            "{% wrapper %}\n{{ 1 | divided_by: 0 }}\n{% endwrapper %}",
        )
        .unwrap();
        let mut ctx = Context::builder(Arc::new(env))
            .error_mode(ErrorMode::Strict)
            .build();
        let error = template.try_render(&mut ctx).unwrap_err();
        assert_eq!((error.kind, error.line), (ErrorKind::ZeroDivision, Some(2)));
        assert_eq!(ctx.errors()[1].message, "wrapper failed");
    }
}
