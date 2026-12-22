//! String filters.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};

use super::{check_arity, ruby_args};
use crate::context::Context;
use crate::environment::Environment;
use crate::error::{Error, Result};
use crate::lax;
use crate::number::{is_ruby_space, render_integer};
use crate::value::Value;
use crate::variable::FilterArgs;

type Args<'a> = &'a FilterArgs;

fn no_args(args: Args<'_>) -> Result<()> {
    check_arity(&ruby_args(args), 0, 0)
}

/// Escapes `& < > " '` like Ruby's `CGI.escapeHTML`.
pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for c in input.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Percent-encodes like Ruby's `CGI.escape`: spaces become `+`.
pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// Size expanding transforms before constructing their result. The ordinary
/// path does no measuring pass.
fn transform(
    ctx: &Context,
    input: &Value,
    size: impl FnOnce(&str) -> usize,
    apply: impl FnOnce(&str) -> String,
) -> Result<Value> {
    let text = ctx.stringify(input)?;
    if ctx.checked() {
        ctx.reserve_string(size(&text))?;
    }
    ctx.string_value(apply(&text))
}

fn downcase(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    no_args(args)?;
    transform(
        ctx,
        input,
        |s| {
            s.chars()
                .flat_map(char::to_lowercase)
                .map(char::len_utf8)
                .sum()
        },
        str::to_lowercase,
    )
}

fn upcase(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    no_args(args)?;
    transform(
        ctx,
        input,
        |s| {
            s.chars()
                .flat_map(char::to_uppercase)
                .map(char::len_utf8)
                .sum()
        },
        str::to_uppercase,
    )
}

fn capitalize(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    no_args(args)?;
    let s = ctx.stringify(input)?;
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return Ok(Value::empty_string());
    };
    let chars = first
        .to_uppercase()
        .chain(chars.flat_map(char::to_lowercase));
    if ctx.checked() {
        ctx.reserve_string(chars.clone().map(char::len_utf8).sum())?;
    }
    ctx.string_value(chars.collect())
}

fn escaped_size(s: &str, once: bool) -> usize {
    s.bytes()
        .enumerate()
        .map(|(i, b)| match b {
            b'&' if !once || !starts_entity(&s[i + 1..]) => 5,
            b'<' | b'>' => 4,
            b'"' => 6,
            b'\'' => 5,
            _ => 1,
        })
        .sum()
}

fn escape(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    no_args(args)?;
    if input.is_nil() {
        return Ok(Value::Nil);
    }
    if ctx.auto_escape() && input.is_html() {
        return Ok(input.clone());
    }
    let text = ctx.stringify(input)?;
    if ctx.checked() {
        ctx.reserve_string(escaped_size(&text, false))?;
    }
    escaped_value(ctx, escape_html(&text))
}

fn escaped_value(ctx: &Context, text: String) -> Result<Value> {
    if ctx.auto_escape() {
        if ctx.checked() {
            ctx.reserve_string(text.len())?;
        }
        Ok(Value::escaped(text))
    } else {
        ctx.string_value(text)
    }
}

/// Escapes without touching entities that are already escaped:
/// /["><']|&(?!([a-zA-Z]+|(#\d+));)/.
fn escape_once(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    no_args(args)?;
    if ctx.auto_escape() && input.is_html() {
        return Ok(input.clone());
    }
    let s = ctx.stringify(input)?;
    if ctx.checked() {
        ctx.reserve_string(escaped_size(&s, true))?;
    }
    let mut out = String::with_capacity(s.len() + 8);
    for (i, c) in s.char_indices() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '&' if !starts_entity(&s[i + 1..]) => out.push_str("&amp;"),
            c => out.push(c),
        }
    }
    escaped_value(ctx, out)
}

fn starts_entity(rest: &str) -> bool {
    // Stop at the first non-entity byte. Searching to the end of the string for
    // every ampersand makes a run of ampersands quadratic.
    let (name, numeric) = rest.strip_prefix('#').map_or((rest, false), |s| (s, true));
    let end = name
        .bytes()
        .take_while(|b| {
            if numeric {
                b.is_ascii_digit()
            } else {
                b.is_ascii_alphabetic()
            }
        })
        .count();
    end > 0 && name.as_bytes().get(end) == Some(&b';')
}

fn url_encode_filter(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    no_args(args)?;
    if input.is_nil() {
        return Ok(Value::Nil);
    }
    transform(
        ctx,
        input,
        |s| {
            s.bytes()
                .map(|b| match b {
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' | b' ' => 1,
                    _ => 3,
                })
                .sum()
        },
        url_encode,
    )
}

fn url_decode(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    no_args(args)?;
    if input.is_nil() {
        return Ok(Value::Nil);
    }
    let s = ctx.stringify(input)?;
    if ctx.checked() {
        ctx.reserve_string(s.len())?;
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        i += 3;
                    }
                    None => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    ctx.string_value(
        String::from_utf8(out).map_err(|_| Error::argument("invalid byte sequence in UTF-8"))?,
    )
}

fn base64_encode(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    no_args(args)?;
    transform(
        ctx,
        input,
        |s| s.len().div_ceil(3).saturating_mul(4),
        |s| STANDARD.encode(s.as_bytes()),
    )
}

fn base64_decode(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    no_args(args)?;
    let s = ctx.stringify(input)?;
    if ctx.checked() {
        ctx.charge_memory(s.len())?;
    }
    let decoded = STANDARD
        .decode(s.as_bytes())
        .map_err(|_| Error::argument("invalid base64 provided to base64_decode"))?;
    if ctx.checked() {
        let len = decoded
            .utf8_chunks()
            .map(|chunk| chunk.valid().len() + if chunk.invalid().is_empty() { 0 } else { 3 })
            .sum();
        ctx.reserve_string(len)?;
    }
    ctx.string_value(String::from_utf8_lossy(&decoded).into_owned())
}

fn base64_url_safe_encode(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    no_args(args)?;
    transform(
        ctx,
        input,
        |s| s.len().div_ceil(3).saturating_mul(4),
        |s| URL_SAFE.encode(s.as_bytes()),
    )
}

fn base64_url_safe_decode(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    no_args(args)?;
    let s = ctx.stringify(input)?;
    if ctx.checked() {
        ctx.charge_memory(s.len())?;
    }
    let decoded = URL_SAFE
        .decode(s.as_bytes())
        .or_else(|_| URL_SAFE_NO_PAD.decode(s.trim_end_matches('=').as_bytes()))
        .map_err(|_| Error::argument("invalid base64 provided to base64_url_safe_decode"))?;
    if ctx.checked() {
        let len = decoded
            .utf8_chunks()
            .map(|chunk| chunk.valid().len() + if chunk.invalid().is_empty() { 0 } else { 3 })
            .sum();
        ctx.reserve_string(len)?;
    }
    ctx.string_value(String::from_utf8_lossy(&decoded).into_owned())
}

/// Ruby's `slice(offset, length)` bounds: `None` when the offset is out of range.
pub(crate) fn slice_bounds(len: usize, offset: i64, length: i64) -> Option<(usize, usize)> {
    let len = len as i64;
    let start = if offset < 0 { offset + len } else { offset };
    if start < 0 || start > len || length < 0 {
        return None;
    }
    let end = start.saturating_add(length).min(len);
    Some((start as usize, end as usize))
}

fn slice(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    let args = ruby_args(args);
    check_arity(&args, 1, 2)?;
    let offset = render_integer(ctx, &args[0])?;
    let length = match args.get(1) {
        Some(value) if value.is_truthy() => render_integer(ctx, value)?,
        _ => 1,
    };
    if let Value::Array(items) = input {
        return Ok(match slice_bounds(items.len(), offset, length) {
            Some((start, end)) => {
                if ctx.checked() {
                    ctx.charge_items::<Value>(end - start)?;
                }
                Value::array(items[start..end].to_vec())
            }
            None => Value::array(Vec::new()),
        });
    }
    if ctx.checked() {
        let text = ctx.stringify(input)?;
        let Some((start, end)) = slice_bounds(text.chars().count(), offset, length) else {
            return Ok(Value::empty_string());
        };
        let byte = |index| {
            text.char_indices()
                .nth(index)
                .map_or(text.len(), |(i, _)| i)
        };
        let slice = &text[byte(start)..byte(end)];
        ctx.reserve_string(slice.len())?;
        return Ok(Value::str(slice));
    }
    let chars: Vec<char> = input.to_str().chars().collect();
    Ok(match slice_bounds(chars.len(), offset, length) {
        Some((start, end)) => Value::from(chars[start..end].iter().collect::<String>()),
        None => Value::empty_string(),
    })
}

fn truncate(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    let args = ruby_args(args);
    check_arity(&args, 0, 2)?;
    if input.is_nil() {
        return Ok(Value::Nil);
    }
    let s = ctx.stringify(input)?;
    let length = match args.first() {
        Some(value) => render_integer(ctx, value)?,
        None => 50,
    };
    let ellipsis = args
        .get(1)
        .map(|v| ctx.stringify(v))
        .transpose()?
        .unwrap_or("...".into());
    let char_count = s.chars().count() as i64;
    if char_count <= length {
        if ctx.checked() {
            ctx.reserve_string(s.len())?;
        }
        return Ok(Value::str(s));
    }
    let keep = length
        .saturating_sub(ellipsis.chars().count() as i64)
        .max(0) as usize;
    // ActiveSupport's SafeBuffer escapes an untrusted suffix on concatenation.
    // In auto-escape mode the entire mutated string is escaped on output.
    let ellipsis = if !ctx.auto_escape()
        && input.downcast::<crate::SafeHtml>().is_some()
        && args.get(1).is_some_and(|suffix| !suffix.is_html())
    {
        if ctx.checked() {
            ctx.reserve_string(escaped_size(&ellipsis, false))?;
        }
        escape_html(&ellipsis).into()
    } else {
        ellipsis
    };
    if ctx.checked() {
        ctx.reserve_string(
            s.chars()
                .take(keep)
                .map(char::len_utf8)
                .sum::<usize>()
                .saturating_add(ellipsis.len()),
        )?;
    }
    let mut out: String = s.chars().take(keep).collect();
    out.push_str(&ellipsis);
    ctx.string_value(out)
}

/// Ruby's `split(" ", limit)`: whitespace-separated fields, the last one holding the remainder.
fn awk_split(input: &str, limit: Option<usize>) -> Vec<&str> {
    let mut fields = Vec::new();
    let mut rest = input.trim_start_matches(is_ruby_space);
    while !rest.is_empty() {
        if limit.is_some_and(|limit| fields.len() + 1 == limit) {
            fields.push(rest);
            return fields;
        }
        let end = rest.find(is_ruby_space).unwrap_or(rest.len());
        fields.push(&rest[..end]);
        let after = rest[end..].trim_start_matches(is_ruby_space);
        // With a limit, a trailing separator yields a final empty field.
        if after.is_empty() && end < rest.len() && limit.is_some() {
            fields.push(after);
        }
        rest = after;
    }
    fields
}

fn truncatewords(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    let args = ruby_args(args);
    check_arity(&args, 0, 2)?;
    if input.is_nil() {
        return Ok(Value::Nil);
    }
    let s = ctx.stringify(input)?;
    let words = match args.first() {
        Some(value) => render_integer(ctx, value)?.max(1) as usize,
        None => 15,
    };
    if ctx.checked() {
        ctx.charge_items::<&str>((words + 1).min(s.len().saturating_add(1)))?;
    }
    let mut fields = awk_split(&s, Some(words + 1));
    if fields.len() <= words {
        if ctx.checked() {
            ctx.reserve_string(s.len())?;
        }
        return Ok(Value::str(s));
    }
    fields.pop();
    let ellipsis = args
        .get(1)
        .map(|v| ctx.stringify(v))
        .transpose()?
        .unwrap_or("...".into());
    if ctx.checked() {
        let len =
            fields.iter().map(|field| field.len()).sum::<usize>() + fields.len().saturating_sub(1);
        ctx.reserve_string(len.saturating_add(ellipsis.len()))?;
    }
    let mut out = fields.join(" ");
    out.push_str(&ellipsis);
    ctx.string_value(out)
}

/// Ruby's `String#split(pattern)` for a string pattern.
pub(crate) fn ruby_split(input: &str, pattern: &str) -> Vec<String> {
    if input.is_empty() {
        return Vec::new();
    }
    let mut fields: Vec<String> = if pattern == " " {
        awk_split(input, None)
            .into_iter()
            .map(str::to_string)
            .collect()
    } else if pattern.is_empty() {
        input.chars().map(|c| c.to_string()).collect()
    } else {
        input.split(pattern).map(str::to_string).collect()
    };
    while fields.last().is_some_and(String::is_empty) {
        fields.pop();
    }
    fields
}

fn split(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    let args = ruby_args(args);
    check_arity(&args, 1, 1)?;
    if ctx.checked() {
        let s = ctx.stringify(input)?;
        let pattern = ctx.stringify(&args[0])?;
        let count = if pattern.is_empty() {
            s.chars().count()
        } else if pattern == " " {
            s.split(is_ruby_space).filter(|s| !s.is_empty()).count()
        } else {
            s.split(pattern.as_ref()).count()
        };
        ctx.charge_items::<Value>(count)?;
        ctx.check_time()?;
        let mut items = Vec::with_capacity(count);
        let mut push = |field: &str| -> Result<()> {
            if items.len() % 1024 == 0 {
                ctx.check_time()?;
            }
            ctx.reserve_string(field.len())?;
            items.push(Value::str(field));
            Ok(())
        };
        if pattern.is_empty() {
            for c in s.chars() {
                push(c.encode_utf8(&mut [0; 4]))?;
            }
        } else if pattern == " " {
            for field in s.split(is_ruby_space).filter(|s| !s.is_empty()) {
                push(field)?;
            }
        } else {
            for field in s.split(pattern.as_ref()) {
                push(field)?;
            }
            while items.last().and_then(Value::as_str) == Some("") {
                items.pop();
            }
        }
        return Ok(Value::array(items));
    }
    let fields = ruby_split(&input.to_str(), &args[0].to_str());
    Ok(Value::array(fields.into_iter().map(Value::from).collect()))
}

fn squish(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    no_args(args)?;
    if input.is_nil() {
        return Ok(Value::Nil);
    }
    let s = ctx.stringify(input)?;
    if ctx.checked() {
        ctx.charge_items::<&str>(s.len().div_ceil(2))?;
        ctx.reserve_string(s.len())?;
    }
    ctx.string_value(awk_split(lax::strip(&s), None).join(" "))
}

fn strip(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    no_args(args)?;
    let s = ctx.stringify(input)?;
    let text = lax::strip(&s);
    if ctx.checked() {
        ctx.reserve_string(text.len())?;
    }
    Ok(Value::str(text))
}

fn lstrip(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    no_args(args)?;
    let s = ctx.stringify(input)?;
    let text = lax::lstrip(&s);
    if ctx.checked() {
        ctx.reserve_string(text.len())?;
    }
    Ok(Value::str(text))
}

fn rstrip(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    no_args(args)?;
    let s = ctx.stringify(input)?;
    let text = lax::rstrip(&s);
    if ctx.checked() {
        ctx.reserve_string(text.len())?;
    }
    Ok(Value::str(text))
}

/// Remove the leftmost complete span at each step. All openers start with '<'.
fn remove_spans<const N: usize>(
    input: &str,
    spans: [(&str, &str); N],
    find: &mut impl FnMut(&str, &str) -> Result<Option<usize>>,
) -> Result<String> {
    let mut out = String::with_capacity(input.len());
    let mut exhausted = [false; N];
    let mut keep = 0;
    let mut cursor = 0;
    while let Some(offset) = find(&input[cursor..], "<")? {
        let start = cursor + offset;
        cursor = start + 1;
        for (i, (open, close)) in spans.iter().enumerate() {
            if exhausted[i] || !input[start..].starts_with(open) {
                continue;
            }
            let body = start + open.len();
            if let Some(end) = find(&input[body..], close)? {
                out.push_str(&input[keep..start]);
                cursor = body + end + close.len();
                keep = cursor;
            } else {
                // A failed search rules out every later opener of this kind.
                // Each kind can therefore scan the remaining suffix only once.
                exhausted[i] = true;
            }
            break;
        }
    }
    out.push_str(&input[keep..]);
    Ok(out)
}

/// `STRIP_HTML_BLOCKS` then `STRIP_HTML_TAGS`. Removing a block can join two
/// fragments of a tag, so the second pass must see the result of the first.
fn strip_html_str(
    input: &str,
    mut find: impl FnMut(&str, &str) -> Result<Option<usize>>,
) -> Result<String> {
    let blocks = [
        ("<script", "</script>"),
        ("<!--", "-->"),
        ("<style", "</style>"),
    ];
    let without_blocks = remove_spans(input, blocks, &mut find)?;
    remove_spans(&without_blocks, [("<", ">")], &mut find)
}

fn strip_html_timed(input: &str, ctx: &Context) -> Result<String> {
    // Count positions across searches, including long unterminated blocks.
    // All delimiters are ASCII, so matches always land on UTF-8 boundaries.
    let mut steps = 0usize;
    strip_html_str(input, |text, pattern| {
        for (i, window) in text.as_bytes().windows(pattern.len()).enumerate() {
            steps = steps.wrapping_add(1);
            if steps.is_multiple_of(4096) {
                ctx.check_time()?;
            }
            if window == pattern.as_bytes() {
                return Ok(Some(i));
            }
        }
        Ok(None)
    })
}

fn strip_html(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    no_args(args)?;
    let s = ctx.stringify(input)?;
    if ctx.checked() {
        ctx.charge_memory(s.len().saturating_mul(2))?;
    }
    let stripped = if ctx.checks_deadline() {
        strip_html_timed(&s, ctx)?
    } else {
        strip_html_str(&s, |text, pattern| Ok(text.find(pattern)))?
    };
    ctx.string_value(stripped)
}

fn strip_newlines(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    no_args(args)?;
    let s = ctx.stringify(input)?;
    if ctx.checked() {
        ctx.charge_memory(s.len().saturating_mul(2))?;
    }
    ctx.string_value(s.replace("\r\n", "").replace('\n', ""))
}

fn newline_to_br(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    no_args(args)?;
    let s = ctx.stringify(input)?;
    if ctx.checked() {
        ctx.charge_memory(s.len())?;
        let len = s.len() - s.matches("\r\n").count();
        ctx.reserve_string(len.saturating_add(s.matches('\n').count().saturating_mul(6)))?;
    }
    ctx.string_value(s.replace("\r\n", "\n").replace('\n', "<br />\n"))
}

/// Expands the back-references Ruby interprets in a `sub`/`gsub` replacement string, for the
/// match `input[start..end]` of a string pattern: `\0` and `\&` are the match, `` \` `` and
/// `\'` what precedes and follows it. A string pattern has no groups, so `\1` to `\9` and `\+`
/// are empty and `\k<name>` is the `IndexError` Ruby raises.
fn expand_replacement(
    replacement: &str,
    input: &str,
    start: usize,
    end: usize,
    write: &mut impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    if !replacement.contains('\\') {
        write(replacement)?;
        return Ok(());
    }
    let mut chars = replacement.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            write(c.encode_utf8(&mut [0; 4]))?;
            continue;
        }
        match chars.peek() {
            Some('0' | '&') => {
                write(&input[start..end])?;
                chars.next();
            }
            Some('`') => {
                write(&input[..start])?;
                chars.next();
            }
            Some('\'') => {
                write(&input[end..])?;
                chars.next();
            }
            Some('1'..='9' | '+') => {
                // Empty groups still cost a step for every match.
                write("")?;
                chars.next();
            }
            Some('k') => {
                chars.next();
                if chars.peek() == Some(&'<') {
                    return Err(Error::internal());
                }
                write("\\k")?;
            }
            Some('\\') => {
                write("\\")?;
                chars.next();
            }
            _ => write("\\")?,
        }
    }
    Ok(())
}

fn substitute(
    input: &str,
    pattern: &str,
    replacement: &str,
    first_only: bool,
    mut write: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    if pattern.is_empty() {
        // An empty pattern matches between every character.
        expand_replacement(replacement, input, 0, 0, &mut write)?;
        if first_only {
            write(input)?;
            return Ok(());
        }
        for (index, c) in input.char_indices() {
            write(c.encode_utf8(&mut [0; 4]))?;
            let at = index + c.len_utf8();
            expand_replacement(replacement, input, at, at, &mut write)?;
        }
        return Ok(());
    }
    let mut pos = 0;
    while let Some(index) = input[pos..].find(pattern) {
        let start = pos + index;
        let end = start + pattern.len();
        write(&input[pos..start])?;
        expand_replacement(replacement, input, start, end, &mut write)?;
        pos = end;
        if first_only {
            break;
        }
    }
    write(&input[pos..])?;
    Ok(())
}

fn gsub(input: &str, pattern: &str, replacement: &str, first_only: bool) -> Result<String> {
    let mut out = String::with_capacity(input.len());
    substitute(input, pattern, replacement, first_only, |text| {
        out.push_str(text);
        Ok(())
    })?;
    Ok(out)
}

fn replace_with(
    ctx: &Context,
    input: &Value,
    args: Args<'_>,
    remove: bool,
    first_only: bool,
) -> Result<Value> {
    let args = ruby_args(args);
    check_arity(&args, 1, if remove { 1 } else { 2 })?;
    let input = ctx.stringify(input)?;
    let pattern = ctx.stringify(&args[0])?;
    let replacement = args
        .get(1)
        .map(|v| ctx.stringify(v))
        .transpose()?
        .unwrap_or_default();
    if !ctx.checked() {
        return gsub(&input, &pattern, &replacement, first_only).map(Value::from);
    }
    // A replacement may expand to the prefix or suffix at *each* match.
    let mut out = String::new();
    let mut append = |text: &str| {
        if text.is_empty() {
            return Ok(());
        }
        ctx.append_string(&mut out, text)
    };
    if ctx.checks_deadline() {
        let mut writes = 0usize;
        substitute(&input, &pattern, &replacement, first_only, |text| {
            writes = writes.wrapping_add(1);
            if writes.is_multiple_of(1024) {
                ctx.check_time()?;
            }
            append(text)
        })?;
    } else {
        substitute(&input, &pattern, &replacement, first_only, append)?;
    }
    ctx.string_value(out)
}

fn replace(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    replace_with(ctx, input, args, false, false)
}

fn replace_first(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    replace_with(ctx, input, args, false, true)
}

fn replace_last_str(input: &str, pattern: &str, replacement: &str) -> String {
    match input.rfind(pattern) {
        Some(index) => {
            let mut out = String::with_capacity(input.len() - pattern.len() + replacement.len());
            out.push_str(&input[..index]);
            out.push_str(replacement);
            out.push_str(&input[index + pattern.len()..]);
            out
        }
        None => input.to_string(),
    }
}

fn replace_end(ctx: &Context, input: &Value, args: &[Value]) -> Result<Value> {
    let input = ctx.stringify(input)?;
    let pattern = ctx.stringify(&args[0])?;
    let replacement = args
        .get(1)
        .map(|v| ctx.stringify(v))
        .transpose()?
        .unwrap_or_default();
    if ctx.checked() {
        let size = if input.contains(pattern.as_ref()) {
            (input.len() - pattern.len()).saturating_add(replacement.len())
        } else {
            input.len()
        };
        ctx.reserve_string(size)?;
    }
    ctx.string_value(replace_last_str(&input, &pattern, &replacement))
}

fn replace_last(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    let args = ruby_args(args);
    check_arity(&args, 2, 2)?;
    replace_end(ctx, input, &args)
}

fn remove(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    replace_with(ctx, input, args, true, false)
}

fn remove_first(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    replace_with(ctx, input, args, true, true)
}

fn remove_last(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    let args = ruby_args(args);
    check_arity(&args, 1, 1)?;
    replace_end(ctx, input, &args)
}

fn concatenate(ctx: &Context, left: &Value, right: &Value) -> Result<Value> {
    if !ctx.checked() {
        let mut out = left.to_str().into_owned();
        out.push_str(&right.to_str());
        return Ok(Value::from(out));
    }
    let left = ctx.stringify(left)?;
    let right = ctx.stringify(right)?;
    let len = left.len().saturating_add(right.len());
    // Debit both the work buffer and the Arc<str> before allocating either.
    ctx.reserve_string(len)?;
    ctx.charge_memory(len)?;
    let mut out = String::with_capacity(len);
    ctx.append_string(&mut out, &left)?;
    ctx.append_string(&mut out, &right)?;
    ctx.check_time()?;
    Ok(Value::from(out))
}

fn append(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    let args = ruby_args(args);
    check_arity(&args, 1, 1)?;
    concatenate(ctx, input, &args[0])
}

fn prepend(input: &Value, args: Args<'_>, ctx: &Context) -> Result<Value> {
    let args = ruby_args(args);
    check_arity(&args, 1, 1)?;
    concatenate(ctx, &args[0], input)
}

pub(super) fn register(env: &mut Environment) {
    env.register_filter("downcase", downcase);
    env.register_filter("upcase", upcase);
    env.register_filter("capitalize", capitalize);
    env.register_filter("escape", escape);
    env.register_filter("h", escape);
    env.register_filter("escape_once", escape_once);
    env.register_filter("url_encode", url_encode_filter);
    env.register_filter("url_decode", url_decode);
    env.register_filter("base64_encode", base64_encode);
    env.register_filter("base64_decode", base64_decode);
    env.register_filter("base64_url_safe_encode", base64_url_safe_encode);
    env.register_filter("base64_url_safe_decode", base64_url_safe_decode);
    env.register_filter("slice", slice);
    env.register_filter("truncate", truncate);
    env.register_filter("truncatewords", truncatewords);
    env.register_filter("split", split);
    env.register_filter("squish", squish);
    env.register_filter("strip", strip);
    env.register_filter("lstrip", lstrip);
    env.register_filter("rstrip", rstrip);
    env.register_filter("strip_html", strip_html);
    env.register_filter("strip_newlines", strip_newlines);
    env.register_filter("newline_to_br", newline_to_br);
    env.register_filter("replace", replace);
    env.register_filter("replace_first", replace_first);
    env.register_filter("replace_last", replace_last);
    env.register_filter("remove", remove);
    env.register_filter("remove_first", remove_first);
    env.register_filter("remove_last", remove_last);
    env.register_filter("append", append);
    env.register_filter("prepend", prepend);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_like_ruby() {
        assert_eq!(ruby_split("a,b,,", ","), vec!["a", "b"]);
        assert_eq!(ruby_split(",a", ","), vec!["", "a"]);
        assert_eq!(ruby_split("  a  b ", " "), vec!["a", "b"]);
        assert_eq!(ruby_split("abc", ""), vec!["a", "b", "c"]);
        assert_eq!(awk_split(" a b  c d ", Some(3)), vec!["a", "b", "c d "]);
    }

    #[test]
    fn strips_html() {
        let ctx = Context::builder(Environment::standard_arc()).build();
        for (input, expected) in [
            ("<p>a <b>b</b></p>", "a b"),
            ("a<script>x</script>b<!-- c -->d<style>e</style>f", "abdf"),
            ("é<script>a<!--x-->b<style>c</style>", "éab"),
            ("x<style><!--</style>y-->z", "xy-->z"),
            ("a<b<!--x-->c>d<e", "ad<e"),
        ] {
            let stripped = strip_html_str(input, |s, pattern| Ok(s.find(pattern))).unwrap();
            assert_eq!(stripped, expected);
            assert_eq!(strip_html_timed(input, &ctx).unwrap(), expected);
        }
    }

    #[test]
    fn strip_html_checks_time_during_short_and_long_searches() {
        let ctx = Context::builder(Environment::standard_arc())
            .limits(crate::RenderLimits {
                time: Some(std::time::Duration::ZERO),
                ..Default::default()
            })
            .build();
        for input in ["<!---->".repeat(4096), "<script>".repeat(4096)] {
            let error = strip_html_timed(&input, &ctx).unwrap_err();
            assert_eq!(error.kind, crate::ErrorKind::ResourceLimit);
        }
    }

    #[test]
    fn substitutes() {
        let gsub = |input, pattern, replacement, first_only| {
            gsub(input, pattern, replacement, first_only).unwrap()
        };
        assert_eq!(gsub("a-b-c", "-", "+", false), "a+b+c");
        assert_eq!(gsub("a-b-c", "-", "+", true), "a+b-c");
        assert_eq!(gsub("abc", "", "-", false), "-a-b-c-");
        assert_eq!(gsub("abc", "b", "[\\0]", false), "a[b]c");
        assert_eq!(gsub("toto", "t", "\\'", false), "otoooo");
        assert_eq!(gsub("toto", "t", "\\`", false), "otoo");
        assert_eq!(gsub("toto", "t", "\\1\\+", false), "oo");
        assert_eq!(gsub("toto", "t", "\\k", false), "\\ko\\ko");
        assert_eq!(replace_last_str("a-b-c", "-", "+"), "a-b+c");
        assert!(super::gsub("toto", "t", "\\k<name>", false).is_err());
    }
}
