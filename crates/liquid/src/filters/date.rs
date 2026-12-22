//! The `date` filter.

use super::{check_arity, ruby_args};
use crate::context::Context;
use crate::environment::Environment;
use crate::error::Result;
use crate::time::{strftime_for, to_time};
use crate::value::Value;
use crate::variable::FilterArgs;

fn date(input: &Value, args: &FilterArgs, ctx: &Context) -> Result<Value> {
    let args = ruby_args(args);
    check_arity(&args, 1, 1)?;
    let format = ctx.stringify(&args[0])?;
    if format.is_empty() {
        return Ok(input.clone());
    }
    if ctx.checked() {
        ctx.charge_memory(format.len())?;
        if let Some(s) = input.as_str() {
            ctx.check_string(s.len())?;
            ctx.charge_memory(s.len().saturating_mul(4))?;
        }
    }
    match to_time(input, ctx) {
        Some(time) => ctx.string_value(strftime_for(&time, &format, ctx.checked().then_some(ctx))?),
        None => Ok(input.clone()),
    }
}

pub(super) fn register(env: &mut Environment) {
    env.register_filter("date", date);
}
