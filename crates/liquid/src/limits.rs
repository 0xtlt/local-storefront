//! Optional render policies. All contexts of a render draw on the same budget.

use std::borrow::Cow;
use std::mem::size_of;
use std::sync::atomic::Ordering;

use crate::context::{Context, RENDER_TIME_LIMIT, RenderLimits};
use crate::{Error, ErrorKind, Result, Value};

/// How to report failures raised during evaluation. Parsing always returns a Result.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ErrorMode {
    /// Match Shopify, including the suppression of errors in assignments.
    #[default]
    Inline,
    /// Stop at the first failure. Use [`crate::Template::try_render`] to retrieve it.
    Strict,
}

/// Optional byte ceilings alongside the original score and wall-clock limits.
/// Keeping these separate allows existing `RenderLimits { score, time }` literals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderBudget {
    pub limits: RenderLimits,
    /// Bytes in the final UTF-8 output, including any prefix in the destination.
    pub max_output_bytes: Option<usize>,
    /// Bytes in one intermediate string or capture. Falls back to the output ceiling
    /// when set, so that constructing the output cannot first require a larger string.
    pub max_string_bytes: Option<usize>,
    /// Cumulative render data, including scratch buffers, array slots and assignments.
    /// No credit is returned for overwritten variables or discarded intermediate values.
    pub max_memory_bytes: Option<usize>,
    /// Maximum bytes per copy between wall-clock checks. Setting this enables
    /// per-node and per-filter deadline checks even for the default timeout.
    pub deadline_check_bytes: Option<usize>,
}

impl From<RenderLimits> for RenderBudget {
    fn from(limits: RenderLimits) -> Self {
        Self {
            limits,
            ..Self::default()
        }
    }
}

impl RenderLimits {
    pub fn deadline_check_bytes(self, bytes: usize) -> RenderBudget {
        RenderBudget::from(self).deadline_check_bytes(bytes)
    }

    pub fn max_output_bytes(self, bytes: usize) -> RenderBudget {
        RenderBudget::from(self).max_output_bytes(bytes)
    }

    pub fn max_string_bytes(self, bytes: usize) -> RenderBudget {
        RenderBudget::from(self).max_string_bytes(bytes)
    }

    pub fn max_memory_bytes(self, bytes: usize) -> RenderBudget {
        RenderBudget::from(self).max_memory_bytes(bytes)
    }
}

impl RenderBudget {
    pub fn max_output_bytes(mut self, bytes: usize) -> Self {
        self.max_output_bytes = Some(bytes);
        self
    }

    pub fn max_string_bytes(mut self, bytes: usize) -> Self {
        self.max_string_bytes = Some(bytes);
        self
    }

    pub fn max_memory_bytes(mut self, bytes: usize) -> Self {
        self.max_memory_bytes = Some(bytes);
        self
    }

    pub fn deadline_check_bytes(mut self, bytes: usize) -> Self {
        self.deadline_check_bytes = Some(bytes.max(4));
        self
    }

    pub(crate) fn checked(&self) -> bool {
        self.deadline_check_bytes.is_some()
            || self.max_output_bytes.is_some()
            || self.max_string_bytes.is_some()
            || self.max_memory_bytes.is_some()
            || self
                .limits
                .time
                .is_some_and(|time| time != RENDER_TIME_LIMIT)
    }
}

fn memory_error() -> Error {
    Error::new(
        ErrorKind::MemoryLimitExceeded,
        "Render memory limit exceeded",
    )
}

impl Context {
    /// Check the wall-clock deadline, including during work that earns no render score.
    pub fn check_time(&self) -> Result<()> {
        let budget = &self.shared().budget;
        if let Some(time) = budget.config.limits.time
            && budget.started.elapsed() >= time
        {
            budget.exceeded.store(true, Ordering::Relaxed);
            return Err(Error::resource_limit());
        }
        Ok(())
    }

    #[inline]
    pub(crate) fn checked(&self) -> bool {
        self.shared().budget.checked
    }

    /// Whether long-running filters should check the clock between operations.
    #[inline]
    pub(crate) fn checks_deadline(&self) -> bool {
        self.checked() && self.shared().budget.config.limits.time.is_some()
    }

    #[inline]
    pub(crate) fn guarded(&self) -> bool {
        self.shared().guarded
    }

    /// Charge render-owned data before allocating it. Custom tags and filters can
    /// participate in the same budget. Existing host data and allocator overhead are excluded.
    pub fn charge_memory(&self, bytes: usize) -> Result<()> {
        let budget = &self.shared().budget;
        if let Some(max) = budget.config.max_memory_bytes {
            let mut used = budget.memory.load(Ordering::Relaxed);
            loop {
                let total = used
                    .checked_add(bytes)
                    .filter(|total| *total <= max)
                    .ok_or_else(memory_error)?;
                match budget.memory.compare_exchange_weak(
                    used,
                    total,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => break,
                    Err(current) => used = current,
                }
            }
        }
        Ok(())
    }

    pub(crate) fn charge_items<T>(&self, count: usize) -> Result<()> {
        let size = count.checked_mul(size_of::<T>()).ok_or_else(memory_error)?;
        if size > isize::MAX as usize {
            return Err(memory_error());
        }
        self.charge_memory(size)
    }

    /// Materialise an already charged range, checking the clock while filling it.
    pub(crate) fn range_items(&self, first: i64, last: i64, len: usize) -> Result<Vec<Value>> {
        let mut items = Vec::with_capacity(len);
        for (i, n) in (first..=last).take(len).enumerate() {
            if i.is_multiple_of(1024) {
                self.check_time()?;
            }
            items.push(Value::Int(n));
        }
        Ok(items)
    }

    pub(crate) fn charge_binding(&self, key: &str) -> Result<()> {
        self.charge_memory(size_of::<(String, Value)>().saturating_add(key.len()))
    }

    /// Check one string's UTF-8 byte length, without charging for shared storage.
    pub fn check_string(&self, len: usize) -> Result<()> {
        let limits = &self.shared().budget.config;
        if let Some(max) = limits.max_string_bytes {
            if len > max {
                return Err(Error::new(
                    ErrorKind::StringLimitExceeded,
                    "String limit exceeded",
                ));
            }
        } else {
            self.check_output(len)?;
        }
        Ok(())
    }

    fn check_output(&self, len: usize) -> Result<()> {
        if self
            .shared()
            .budget
            .config
            .max_output_bytes
            .is_some_and(|max| len > max)
        {
            return Err(Error::new(
                ErrorKind::OutputLimitExceeded,
                "Output limit exceeded",
            ));
        }
        Ok(())
    }

    pub(crate) fn check_buffer(&self, len: usize) -> Result<()> {
        if self.buffering {
            self.check_string(len)
        } else {
            self.check_output(len)
        }
    }

    pub(crate) fn reserve_string(&self, len: usize) -> Result<()> {
        self.check_string(len)?;
        self.charge_memory(len)
    }

    /// Moving a String into Arc<str> copies its payload into a second allocation.
    #[inline]
    pub(crate) fn string_value(&self, text: String) -> Result<Value> {
        if self.checked() {
            self.reserve_string(text.len())?;
            self.check_time()?;
        }
        Ok(Value::from(text))
    }

    // Grow geometrically, bounded by the ceiling. Charging each increase in capacity
    // covers spare space too, without making character-at-a-time writes quadratic.
    fn extend(&self, out: &mut String, text: &str, intermediate: bool) -> Result<()> {
        let len = out.len().checked_add(text.len()).ok_or_else(memory_error)?;
        let limits = &self.shared().budget.config;
        let ceiling = if intermediate {
            self.check_string(len)?;
            limits.max_string_bytes.or(limits.max_output_bytes)
        } else {
            self.check_output(len)?;
            limits.max_output_bytes
        };
        let interval = limits.deadline_check_bytes.unwrap_or(65536).max(4);
        if out.len() / interval != len / interval {
            self.check_time()?;
        }
        if len > out.capacity() {
            let capacity = out
                .capacity()
                .saturating_mul(2)
                .max(8)
                .min(ceiling.unwrap_or(usize::MAX))
                .max(len);
            let growth = capacity - out.capacity();
            let capacity = if self.charge_memory(growth).is_ok() {
                capacity
            } else {
                self.charge_memory(len - out.capacity())?;
                len
            };
            out.try_reserve_exact(capacity - out.len())
                .map_err(|_| memory_error())?;
        }
        if text.len() >= interval && limits.limits.time.is_some() {
            let mut rest = text;
            while !rest.is_empty() {
                self.check_time()?;
                let end = rest.floor_char_boundary(interval);
                out.push_str(&rest[..end]);
                rest = &rest[end..];
            }
        } else {
            out.push_str(text);
        }
        Ok(())
    }

    pub(crate) fn append_string(&self, out: &mut String, text: &str) -> Result<()> {
        self.extend(out, text, true)
    }

    pub(crate) fn inspect(&self, value: &Value) -> Result<String> {
        if !self.checked() {
            return Ok(value.inspect());
        }
        let mut out = String::new();
        value.inspect_to(&mut |text| self.append_string(&mut out, text))?;
        Ok(out)
    }

    #[inline]
    pub(crate) fn stringify<'a>(&self, value: &'a Value) -> Result<Cow<'a, str>> {
        if !self.checked() {
            return Ok(value.to_str());
        }
        if matches!(value, Value::Array(_) | Value::Hash(_)) {
            return self.inspect(value).map(Cow::Owned);
        }
        let text = value.to_str();
        self.check_string(text.len())?;
        if matches!(text, Cow::Owned(_)) {
            self.charge_memory(text.len())?;
        }
        Ok(text)
    }

    // A capture can be interpolated later. Its literal and raw nodes come from
    // the template author, unlike markup written by a trusted host tag.
    pub(crate) fn write_literal(&self, out: &mut String, text: &str) -> Result<()> {
        if self.capturing && self.auto_escape() {
            self.write_escaped(out, text)
        } else {
            self.write_raw(out, text)
        }
    }

    /// Write trusted markup, observing the current output or capture budget.
    pub fn write_raw(&self, out: &mut String, text: &str) -> Result<()> {
        if !self.checked() {
            out.push_str(text);
            return Ok(());
        }
        self.extend(out, text, self.buffering)
    }

    /// Write a dynamic value using the same escaping and budgets as `{{ value }}`.
    pub fn write_value(&self, out: &mut String, value: &Value) -> Result<()> {
        if !self.guarded() {
            value.render_to(out);
            return Ok(());
        }
        if let Value::Array(items) = value {
            for item in items.iter() {
                self.write_value(out, item)?;
            }
            return Ok(());
        }
        self.write_scalar(out, value)
    }

    pub(crate) fn write_scalar(&self, out: &mut String, value: &Value) -> Result<()> {
        let text = self.stringify(value)?;
        if self.auto_escape() && !value.is_html() {
            self.write_escaped(out, &text)
        } else {
            self.write_raw(out, &text)
        }
    }

    /// Write text escaped for HTML text or a quoted attribute, even in a raw template.
    pub fn write_escaped(&self, out: &mut String, text: &str) -> Result<()> {
        let mut start = 0;
        for (i, byte) in text.bytes().enumerate() {
            let entity = match byte {
                b'&' => "&amp;",
                b'<' => "&lt;",
                b'>' => "&gt;",
                b'"' => "&quot;",
                b'\'' => "&#39;",
                _ => continue,
            };
            self.write_raw(out, &text[start..i])?;
            self.write_raw(out, entity)?;
            start = i + 1;
        }
        self.write_raw(out, &text[start..])
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::Environment;

    #[test]
    fn original_limits_leave_all_checks_off_the_fast_path() {
        let limits = RenderLimits::default();
        assert_eq!(limits.score, 10_000_000);
        assert_eq!(limits.time, Some(Duration::from_secs(10)));
        let budget = RenderBudget::from(limits);
        assert_eq!(budget.max_output_bytes, None);
        assert_eq!(budget.max_string_bytes, None);
        assert_eq!(budget.max_memory_bytes, None);
        let ctx = Context::builder(Environment::standard_arc())
            .limits(limits)
            .build();
        assert!(!ctx.guarded());
        assert!(!ctx.checked());
        assert!(!ctx.auto_escape());
        assert_eq!(ctx.error_mode(), ErrorMode::Inline);
    }

    #[test]
    fn overflow_and_oversized_writes_fail_before_reserving() {
        let ctx = Context::builder(Environment::standard_arc())
            .limits(
                RenderLimits::default()
                    .max_memory_bytes(usize::MAX)
                    .max_output_bytes(3),
            )
            .build();
        let mut out = String::new();
        assert_eq!(
            ctx.write_raw(&mut out, "four").unwrap_err().kind,
            ErrorKind::OutputLimitExceeded
        );
        assert_eq!(out.capacity(), 0);
        ctx.charge_memory(usize::MAX).unwrap();
        let child = ctx.isolated().unwrap();
        assert_eq!(
            child.charge_memory(1).unwrap_err().kind,
            ErrorKind::MemoryLimitExceeded
        );
        assert_eq!(
            ctx.write_raw(&mut out, "a").unwrap_err().kind,
            ErrorKind::MemoryLimitExceeded
        );
        assert_eq!(out.capacity(), 0);
    }
}
