//! Exercise the embedding API from outside the crate.

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{TimeZone, Utc};
use lsf_liquid::ast::{self, Visitor};
use lsf_liquid::variable::FilterCall;
use lsf_liquid::{
    Context, Environment, ErrorKind, ErrorMode, Expr, FilterArgs, Parser, PartialLoader,
    RenderBudget, RenderLimits, Result, SafeHtml, Tag, TagToken, Template, Value, Variable,
};

fn limited(source: &str, budget: impl Into<RenderBudget>) -> Result<String> {
    let env = Environment::standard_arc();
    let template = Template::parse(&env, source)?;
    let mut ctx = Context::builder(env).limits(budget).build();
    template.try_render(&mut ctx)
}

// Only 28 appends would create a 256 MiB string, even without any output nodes.
const DOUBLE: &str =
    "{% assign s = 'x' %}{% for i in (1..28) %}{% assign s = s | append: s %}{% endfor %}{{ s }}";

#[test]
fn doubling_stops_before_the_next_allocation() {
    let limits = RenderLimits {
        score: 10_000_000,
        time: None,
    };
    for (budget, kind) in [
        (
            limits.max_string_bytes(1024),
            ErrorKind::StringLimitExceeded,
        ),
        (
            limits.max_memory_bytes(4096),
            ErrorKind::MemoryLimitExceeded,
        ),
        (
            limits.max_output_bytes(1024),
            ErrorKind::OutputLimitExceeded,
        ),
    ] {
        let start = Instant::now();
        assert_eq!(limited(DOUBLE, budget).unwrap_err().kind, kind);
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}

#[test]
fn deadlines_do_not_require_4096_points() {
    let env = Environment::standard_arc();
    let template = Template::parse(&env, DOUBLE).unwrap();
    let mut ctx = Context::builder(env)
        .limits(RenderLimits {
            score: u64::MAX,
            time: Some(Duration::from_micros(100)),
        })
        .build();
    let start = Instant::now();
    assert_eq!(
        template.try_render(&mut ctx).unwrap_err().kind,
        ErrorKind::ResourceLimit
    );
    assert!(ctx.render_score() < 4096);
    assert!(start.elapsed() < Duration::from_secs(1));
}

fn example_budget() -> RenderBudget {
    RenderLimits {
        score: 100_000,
        time: Some(Duration::from_millis(50)),
    }
    .max_output_bytes(256 * 1024)
    .max_string_bytes(64 * 1024)
    .max_memory_bytes(4 * 1024 * 1024)
}

#[test]
fn empty_back_references_still_check_the_deadline() {
    let source = r#"{% assign a = 'aaaa' %}{% for i in (1..14) %}{% assign a = a | append: a %}{% endfor %}
{% assign r = '\1' %}{% for i in (1..15) %}{% assign r = r | append: r %}{% endfor %}
{{ a | replace: 'a', r }}"#;
    let start = Instant::now();
    let error = limited(source, example_budget()).unwrap_err();
    let elapsed = start.elapsed();
    assert_eq!(error.kind, ErrorKind::ResourceLimit);
    assert!(elapsed < Duration::from_millis(500), "{elapsed:?}");
}

#[test]
fn strip_html_handles_repeated_comments_within_the_budget() {
    let env = Environment::standard_arc();
    let template = Template::parse(&env, "{{ html | strip_html }}").unwrap();
    let comment = "<!---->";
    let count = (64 * 1024 - 2) / comment.len();
    let mut ctx = Context::builder(env)
        .assign("html", format!("a{}b", comment.repeat(count)))
        .limits(example_budget())
        .build();
    assert_eq!(template.try_render(&mut ctx).unwrap(), "ab");
}

#[test]
fn byte_boundaries_are_inclusive_and_count_utf8_and_entities() {
    let limits = RenderLimits::default();
    assert_eq!(limited("éé", limits.max_output_bytes(4)).unwrap(), "éé");
    assert_eq!(
        limited("éé", limits.max_output_bytes(3)).unwrap_err().kind,
        ErrorKind::OutputLimitExceeded
    );
    assert_eq!(
        limited("{{ 'é' | append: 'é' }}", limits.max_string_bytes(4)).unwrap(),
        "éé"
    );
    assert_eq!(
        limited(
            "{{ 'é' | append: 'é' | slice: 1 }}",
            limits.max_output_bytes(2).max_string_bytes(4)
        )
        .unwrap(),
        "é"
    );
    let env = Environment::standard_arc();
    let template = Template::parse(&env, "{{ '<' }}").unwrap();
    let mut ctx = Context::builder(env)
        .auto_escape(true)
        .limits(limits.max_output_bytes(4))
        .build();
    let mut output = String::from("!");
    assert_eq!(
        template
            .try_render_to(&mut ctx, &mut output)
            .unwrap_err()
            .kind,
        ErrorKind::OutputLimitExceeded
    );
    assert_eq!(output, "!");
}

#[test]
fn checked_writes_cover_the_standard_tags() {
    for source in [
        "{% raw %}abcd{% endraw %}",
        "{% echo 'abcd' %}",
        "{% cycle 'abcd', 'x' %}",
        "abc{% increment n %}",
        "{% ifchanged %}abcd{% endifchanged %}",
        "{% tablerow n in (1..2) %}x{% endtablerow %}",
        "{{ 'a,b,c,d' | split: ',' }}",
        "abc{{ 1 | divided_by: 0 }}",
    ] {
        assert_eq!(
            limited(
                source,
                RenderLimits::default()
                    .max_output_bytes(3)
                    .max_string_bytes(128)
            )
            .unwrap_err()
            .kind,
            ErrorKind::OutputLimitExceeded,
            "{source}"
        );
    }
}

#[test]
fn strings_captures_formatting_and_expanding_replacements_are_bounded() {
    for source in [
        "{% capture a %}12{{ '345' }}{% endcapture %}",
        "{% assign x = '123' | prepend: '45' %}",
        "{{ '1234' | replace_first: '1', 'aa' }}",
        "{{ '1234' | replace_last: '2', 'aa' }}",
        "{{ 'aaaa' | replace: 'a', 'aa' }}",
        "{{ 'abcd' | replace: '', 'x' }}",
        r#"{{ 'aaaa' | replace: 'a', "\'" }}"#,
        "{{ 'abc' | split: '' | join: '-' }}",
        "{{ 'abc' | split: '' | append: '' }}",
        "{{ '&&' | escape }}",
        "{{ 'éé' | url_encode }}",
        "{{ 'abcd' | base64_encode }}",
        "{{ 'İİ' | downcase }}",
        "{{ 'now' | date: '%50Y' }}",
    ] {
        assert_eq!(
            limited(source, RenderLimits::default().max_string_bytes(4))
                .unwrap_err()
                .kind,
            ErrorKind::StringLimitExceeded,
            "{source}"
        );
    }
    let huge = "{{ 'now' | date: '%9999999999999999999999999N' }}";
    assert_eq!(
        limited(huge, RenderLimits::default().max_memory_bytes(2048))
            .unwrap_err()
            .kind,
        ErrorKind::MemoryLimitExceeded
    );
}

#[test]
fn arrays_ranges_and_overwritten_variables_consume_a_shared_budget() {
    for source in [
        "{{ (1..1000000000) | join: '' }}",
        "{% for i in (1..99999999) %}x{% endfor %}",
        "{% assign a = 'x' | split: ',' %}{% for n in (1..28) %}{% assign a = a | concat: a %}{% endfor %}",
        "{% for n in (1..40) %}{% assign s = 'abc' | append: n %}{% endfor %}",
        "{% for n in (1..40) %}{% capture x %}12345678{% endcapture %}{% endfor %}",
    ] {
        assert_eq!(
            limited(source, RenderLimits::default().max_memory_bytes(2048))
                .unwrap_err()
                .kind,
            ErrorKind::MemoryLimitExceeded,
            "{source}"
        );
    }
}

fn escaped(source: &str) -> String {
    let env = Environment::standard_arc();
    let template = Template::parse(&env, source).unwrap();
    let mut ctx = Context::builder(env)
        .assign("safe", Value::safe_html("<em>ok</em>"))
        .assign("payload", "<script>&\"'")
        .auto_escape(true)
        .build();
    template.try_render(&mut ctx).unwrap()
}

const ESCAPED: &str = "&lt;script&gt;&amp;&quot;&#39;";

#[test]
fn only_trusted_markup_bypasses_escaping() {
    for source in [
        "{{ payload }}",
        "{% echo payload %}",
        "{% cycle payload %}",
        "{{ payload | escape }}",
        "{{ payload | escape_once }}",
        "{{ payload | raw }}",
        "{% capture x %}{{ payload }}{% endcapture %}{{ x }}",
    ] {
        assert_eq!(escaped(source), ESCAPED, "{source}");
    }
    assert_eq!(
        escaped("{% assign a = safe %}{{ a | escape }}"),
        "<em>ok</em>"
    );
    assert_eq!(
        escaped(
            "{% capture x %}<img>{{ safe }}{{ payload }}{% raw %}<i>{% endraw %}{% endcapture %}{{ x }}"
        ),
        format!("&lt;img&gt;<em>ok</em>{ESCAPED}&lt;i&gt;")
    );
    assert_eq!(
        escaped("{{ safe | append: payload }}"),
        format!("&lt;em&gt;ok&lt;/em&gt;{ESCAPED}")
    );
    assert_eq!(
        escaped("{{ safe | replace: 'ok', payload }}"),
        format!("&lt;em&gt;{ESCAPED}&lt;/em&gt;")
    );
    assert_eq!(
        escaped("{% capture x %}{{ safe }}{% endcapture %}{{ x | prepend: payload }}"),
        format!("{ESCAPED}&lt;em&gt;ok&lt;/em&gt;")
    );
    assert_eq!(
        escaped("{{ '&lt;img&gt;' | escape_once | replace: '&lt;', '<' }}"),
        "&lt;img&amp;gt;"
    );
}

struct Assets(&'static str);
struct Image(Variable);
impl Tag for Image {
    fn visit(&self, visitor: &mut dyn Visitor, line: u32) {
        ast::walk_variable(visitor, &self.0, line);
    }

    fn render(&self, ctx: &mut Context, out: &mut String) -> Result<()> {
        let assets = ctx.register::<Assets>().unwrap();
        ctx.write_raw(out, "<img src=\"")?;
        ctx.write_escaped(out, assets.0)?;
        ctx.write_raw(out, "\" alt=\"")?;
        ctx.write_escaped(out, &self.0.evaluate(ctx)?.to_str())?;
        ctx.write_raw(out, "\">")
    }
}

fn image(_: &mut Parser<'_, '_>, token: &TagToken<'_>) -> Result<Box<dyn Tag>> {
    Ok(Box::new(Image(Variable::parse(token.markup))))
}

fn rich_text(input: &Value, _: &FilterArgs, _: &Context) -> Result<Value> {
    Ok(Value::safe_html(format!(
        "<b>{}</b>",
        lsf_liquid::filters::escape_html(&input.to_str())
    )))
}

fn trusted(input: &Value, _: &FilterArgs, _: &Context) -> Result<Value> {
    Ok(Value::Bool(input.downcast::<SafeHtml>().is_some()))
}

fn environment() -> Arc<Environment> {
    let mut env = Environment::standard();
    env.register_tag("image", image);
    env.register_filter("rich_text", rich_text);
    env.register_filter("trusted", trusted);
    Arc::new(env)
}

#[test]
fn registered_tag_and_filter_control_their_markup() {
    let env = environment();
    let template = Template::parse(&env, "{% image title %}{{ title | rich_text }}{% capture x %}{{ title }}{% endcapture %}{{ x | trusted }}{{ title | escape | trusted }}").unwrap();
    let mut ctx = Context::builder(env)
        .register(Arc::new(Assets("/a?x&y")))
        .assign("title", "\" onerror=\"<bad>")
        .auto_escape(true)
        .error_mode(ErrorMode::Strict)
        .limits(
            RenderLimits::default()
                .max_output_bytes(512)
                .max_memory_bytes(4096),
        )
        .build();
    assert_eq!(
        template.try_render(&mut ctx).unwrap(),
        r#"<img src="/a?x&amp;y" alt="&quot; onerror=&quot;&lt;bad&gt;"><b>&quot; onerror=&quot;&lt;bad&gt;</b>falsefalse"#
    );
}

#[test]
fn strict_stops_in_blank_tags_loops_and_filters_without_inline_errors() {
    let env = Environment::standard_arc();
    for (source, kind) in [
        ("{{ 1 | divided_by: 0 }}", ErrorKind::ZeroDivision),
        (
            "{% assign x = 1 | divided_by: 0 %}",
            ErrorKind::ZeroDivision,
        ),
        (
            "{% capture x %}{{ 1 | divided_by: 0 }}{% endcapture %}",
            ErrorKind::ZeroDivision,
        ),
        (
            "{% for i in (1..4) %}{{ i | unknown }}{% endfor %}",
            ErrorKind::Argument,
        ),
        ("{% render 'missing' %}", ErrorKind::FileSystem),
    ] {
        let template =
            Template::parse_named(&env, &format!("before\n{source}after"), Some("page")).unwrap();
        let mut ctx = Context::builder(env.clone())
            .error_mode(ErrorMode::Strict)
            .build();
        assert_eq!(template.render(&mut ctx), "before\n");
        let errors = ctx.errors();
        assert_eq!(errors.len(), 1);
        assert_eq!(
            (
                errors[0].kind,
                errors[0].line,
                errors[0].template_name.as_deref()
            ),
            (kind, Some(2), Some("page"))
        );
        let mut ctx = Context::builder(env.clone())
            .error_mode(ErrorMode::Strict)
            .build();
        assert_eq!(template.try_render(&mut ctx).unwrap_err().kind, kind);
    }
    assert!(Template::parse(&env, "{% if x %}").is_err());
}

#[test]
fn inline_diagnostics_do_not_mask_a_later_limit() {
    let error = limited(
        "{{ 1 | divided_by: 0 }}",
        RenderLimits::default().max_output_bytes(4),
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::OutputLimitExceeded);
}

#[test]
fn diagnostics_include_suppressed_errors_without_changing_inline_output() {
    let env = Environment::standard_arc();
    let template = Template::parse_named(&env, "Hello {{ x }}\n{% assign x = 1 | divided_by: 0 %}\n{{ x | missing }}\n{{ 1 | divided_by: 0 }}!", Some("page")).unwrap();
    let builder = || Context::builder(env.clone()).assign("x", "<p>");
    let mut ordinary = builder().build();
    let inline = template.render(&mut ordinary);
    assert!(inline.starts_with("Hello <p>\n\n<p>\nLiquid error"));
    assert!(ordinary.diagnostics().is_empty());
    let mut ctx = builder().collect_diagnostics(true).build();
    assert_eq!(template.try_render(&mut ctx).unwrap(), inline);
    assert_eq!((ctx.errors().len(), ctx.warnings().len()), (1, 1));
    let diagnostics = ctx.diagnostics();
    assert_eq!(
        diagnostics
            .iter()
            .map(|d| d.line.unwrap())
            .collect::<Vec<_>>(),
        [2, 3, 4]
    );
    assert!(
        diagnostics
            .iter()
            .all(|d| d.template_name.as_deref() == Some("page"))
    );
}

struct Snippet(Arc<Template>);
impl PartialLoader for Snippet {
    fn load(&self, _: &str) -> Result<Arc<Template>> {
        Ok(self.0.clone())
    }
}

#[test]
fn isolated_partials_share_policy_budget_diagnostics_and_clock() {
    let env = Environment::standard_arc();
    let root = Template::parse(&env, "{{ 'now' | date: '%N' }}{% render 'x' %}after").unwrap();
    let child = Template::parse_named(
        &env,
        "{{ 'today' | date: '%N' }}{{ '<' }}\n{{ 1 | divided_by: 0 }}",
        Some("x"),
    )
    .unwrap();
    let snippet = Arc::new(Snippet(Arc::new(child)));
    let builder = || {
        Context::builder(env.clone())
            .partials(snippet.clone())
            .fixed_now(Utc.with_ymd_and_hms(2024, 1, 2, 3, 4, 5).unwrap())
            .auto_escape(true)
            .collect_diagnostics(true)
            .error_mode(ErrorMode::Strict)
    };
    let mut ctx = builder().build();
    assert_eq!(root.render(&mut ctx), "000000000000000000&lt;\n");
    assert_eq!(ctx.diagnostics()[0].template_name.as_deref(), Some("x"));
    let mut ctx = builder()
        .limits(RenderLimits::default().max_output_bytes(16))
        .build();
    assert_eq!(
        root.try_render(&mut ctx).unwrap_err().kind,
        ErrorKind::OutputLimitExceeded
    );
    let mut ctx = builder()
        .limits(RenderLimits::default().max_memory_bytes(32))
        .build();
    assert_eq!(
        root.try_render(&mut ctx).unwrap_err().kind,
        ErrorKind::MemoryLimitExceeded
    );
}

#[test]
fn traversal_visits_every_branch_and_custom_operands_before_rendering() {
    #[derive(Default)]
    struct Analysis {
        tags: Vec<String>,
        fields: Vec<String>,
        filters: Vec<String>,
        depth: usize,
    }
    impl Visitor for Analysis {
        fn tag(&mut self, token: &TagToken<'_>, _: u32) {
            self.tags.push(token.name.to_owned());
            self.depth += 1;
        }
        fn end_tag(&mut self, _: &TagToken<'_>, _: u32) {
            self.depth -= 1;
        }
        fn expression(&mut self, expr: &Expr, _: u32) {
            if let Expr::Lookup(lookup) = expr
                && let Some(path) = lookup.static_path()
            {
                self.fields.push(path);
            }
        }
        fn filter(&mut self, filter: &FilterCall, _: u32) {
            self.filters.push(filter.name.clone());
        }
    }
    let source = "{% if user.admin and enabled %}{% image item.alt | upcase %}\n\
        {% elsif user.staff %}{% assign title = page.title | default: fallback %}\n\
        {% else %}{% case section.kind %}{% when config.hero %}{{ rows[idx].title | rich_text }}\n\
        {% else %}{% for p in products limit: settings.count %}{% image p.alt %}\n\
        {% else %}{% render 'empty', message: store.message %}{% endfor %}{% endcase %}{% endif %}";
    let mut analysis = Analysis::default();
    ast::walk(&environment(), source, &mut analysis).unwrap();
    assert_eq!(analysis.depth, 0);
    assert_eq!(
        analysis.tags,
        ["if", "image", "assign", "case", "for", "image", "render"]
    );
    assert_eq!(analysis.filters, ["upcase", "default", "rich_text"]);
    for name in [
        "user.admin",
        "enabled",
        "user.staff",
        "item.alt",
        "page.title",
        "fallback",
        "idx",
        "section.kind",
        "config.hero",
        "products",
        "settings.count",
        "p.alt",
        "store.message",
    ] {
        assert!(
            analysis.fields.iter().any(|field| field == name),
            "{name} missing from {:?}",
            analysis.fields
        );
    }
}

#[test]
fn short_budgets_fail_before_collecting_or_emitting_another_value() {
    let env = Environment::standard_arc();
    let source = "{% for n in (1..10) %}{% assign x = n | divided_by: 0 %}{% endfor %}";
    let template = Template::parse(&env, source).unwrap();
    let mut ctx = Context::builder(env)
        .collect_diagnostics(true)
        .limits(RenderLimits::default().max_memory_bytes(1024))
        .build();
    assert_eq!(
        template.try_render(&mut ctx).unwrap_err().kind,
        ErrorKind::MemoryLimitExceeded
    );
    assert!(ctx.diagnostics().len() < 10);
    assert_eq!(ctx.errors().len(), 1);
}

#[test]
fn limits_do_not_change_in_budget_string_and_array_operations() {
    let generous = RenderLimits::default()
        .max_memory_bytes(32768)
        .max_string_bytes(256)
        .max_output_bytes(1024)
        .deadline_check_bytes(4);
    for source in [
        "{{ 'éœ🚀中' | slice: -3, 2 | append: '!' | prepend: '123' }}",
        "{{ 'B a  c' | split: ' ' | sort_natural | join: '-' }}",
        "{{ 'x,x,y,' | split: ',' | uniq | reverse | slice: 0, 3 | join }}",
        "{{ (1..3) | join: ' 🚀' }}",
        "{% for i in (2..12) offset: 2 limit: 3 %}{{ i }}{% endfor %}",
        "{{ '汉字' | base64_encode | base64_decode | url_encode | url_decode }}",
        "{{ 'one two three' | truncatewords: 2 | capitalize | replace_first: 'e', 'xx' }}",
        r"{{ 'aa' | replace_first: 'a', '\1\9\+' | replace_last: 'a', '\1' }}",
        "{{ '2021-06-07' | date: '%F %5Y' }}",
    ] {
        let original = limited(source, RenderLimits::default()).unwrap();
        assert_eq!(limited(source, generous).unwrap(), original, "{source}");
    }
}

#[test]
fn strict_score_failure_is_returned_once_without_inline_text() {
    let env = Environment::standard_arc();
    let template =
        Template::parse(&env, "start{% for i in (1..100) %}{{ i }}{% endfor %}end").unwrap();
    let mut ctx = Context::builder(env)
        .limits(RenderLimits {
            score: 10,
            time: None,
        })
        .error_mode(ErrorMode::Strict)
        .build();
    let mut out = "prefix".to_owned();
    assert_eq!(
        template.try_render_to(&mut ctx, &mut out).unwrap_err().kind,
        ErrorKind::ResourceLimit
    );
    assert_eq!(out, "prefix");
    assert_eq!(ctx.errors().len(), 1);
}
