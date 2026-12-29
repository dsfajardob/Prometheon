use std::collections::HashMap;

use TestCaseState::{Failed, Passed, Skipped};
use TestRunnerFormat::{CargoTest, GoTest, Jest, JunitXml, Pytest, Vitest};
use flow_contracts::{TestCaseEntry, TestCaseState, TestIterationDelta, TestRunnerFormat};
use serde::Deserialize;

/// Pure parsed summary of a single test command execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedTestOutput {
    pub runner_format: Option<TestRunnerFormat>,
    pub passed: bool,
    pub parsed: bool,
    pub total_count: u32,
    pub passed_count: u32,
    pub failed_count: u32,
    pub skipped_count: u32,
    pub entries: Vec<TestCaseEntry>,
}

/// Parses optional JUnit XML or CLI output across six runners into failures-first entries.
/// `passed` is strictly authoritative from `exit_code == Some(0)`.
#[must_use]
pub fn parse_test_output(
    junit_xml: Option<&str>,
    stdout_stderr: &str,
    exit_code: Option<i32>,
) -> ParsedTestOutput {
    let xml = junit_xml.filter(|s| !s.trim().is_empty());
    if let Some(entries) = xml.and_then(parse_junit_xml) {
        return finalize(Some(JunitXml), true, entries, exit_code);
    }
    let clean = strip_ansi(stdout_stderr);
    let hit = parse_cargo_test(&clean)
        .map(|e| (CargoTest, e))
        .or_else(|| parse_go_test(&clean).map(|e| (GoTest, e)))
        .or_else(|| parse_pytest(&clean).map(|e| (Pytest, e)))
        .or_else(|| parse_js_tests(&clean));
    let (fmt, parsed, entries) = hit.map_or((None, false, Vec::new()), |(f, e)| (Some(f), true, e));
    finalize(fmt, parsed, entries, exit_code)
}

/// Computes fixed (`Failed -> Passed`) and broken (`Passed -> Failed`) counts across iterations.
#[must_use]
pub fn compute_test_delta(
    previous: &[TestCaseEntry],
    current: &[TestCaseEntry],
) -> TestIterationDelta {
    let prev: HashMap<_, _> = previous.iter().map(|e| (&e.name, e.state)).collect();
    let (mut fixed, mut broken) = (0_u32, 0_u32);
    for e in current {
        if let Some(&b) = prev.get(&e.name) {
            fixed = fixed.saturating_add(u32::from(b == Failed && e.state == Passed));
            broken = broken.saturating_add(u32::from(b == Passed && e.state == Failed));
        }
    }
    TestIterationDelta { fixed, broken }
}

/// Formats a non-zero iteration delta for display (e.g. `"2 fixed, 1 broke"`).
#[must_use]
pub fn format_test_delta(delta: &TestIterationDelta) -> Option<String> {
    match (delta.fixed, delta.broken) {
        (0, 0) => None,
        (f, 0) => Some(format!("{f} fixed")),
        (0, b) => Some(format!("{b} broke")),
        (f, b) => Some(format!("{f} fixed, {b} broke")),
    }
}

fn finalize(
    runner_format: Option<TestRunnerFormat>,
    parsed: bool,
    mut entries: Vec<TestCaseEntry>,
    exit_code: Option<i32>,
) -> ParsedTestOutput {
    entries.sort_by_key(|e| e.state);
    let cnt = |s| u32::try_from(entries.iter().filter(|e| e.state == s).count()).unwrap_or(0);
    ParsedTestOutput {
        runner_format,
        passed: exit_code == Some(0),
        parsed,
        total_count: u32::try_from(entries.len()).unwrap_or(u32::MAX),
        passed_count: cnt(Passed),
        failed_count: cnt(Failed),
        skipped_count: cnt(Skipped),
        entries,
    }
}

fn mk(name: &str, state: TestCaseState, dur: Option<u64>, msg: Option<String>) -> TestCaseEntry {
    TestCaseEntry {
        name: name.to_owned(),
        state,
        duration_ms: dur,
        message: msg,
    }
}

fn strip_ansi(input: &str) -> String {
    let (mut out, mut it) = (String::with_capacity(input.len()), input.chars().peekable());
    while let Some(ch) = it.next() {
        if ch != '\u{1b}' {
            out.push(ch);
        } else if it.next_if_eq(&'[').is_some() {
            let _ = it.by_ref().find(|c| ('@'..='~').contains(c));
        } else if it.next_if_eq(&']').is_some() {
            while let Some(c) = it.next() {
                if c == '\u{07}' || (c == '\u{1b}' && it.next_if_eq(&'\\').is_some()) {
                    break;
                }
            }
        } else {
            let _ = it.next();
        }
    }
    out
}

fn parse_ms(raw: &str, bare_secs: bool) -> Option<u64> {
    let s = raw.trim().trim_matches(['(', ')']).trim();
    let (num, mult) = match (s.strip_suffix("ms"), s.strip_suffix('s')) {
        (Some(v), _) => (v, 1.0),
        (_, Some(v)) => (v, 1000.0),
        _ if bare_secs => (s, 1000.0),
        _ => return None,
    };
    let v: f64 = num.trim().parse().ok()?;
    (v.is_finite() && v >= 0.0).then(|| format!("{:.0}", v * mult).parse().ok())?
}

fn strip_dur(raw: &str) -> (&str, Option<u64>) {
    let t = raw.trim_end();
    let p = t.rsplit_once('(').filter(|(_, x)| x.ends_with(')'));
    let sp = p.or_else(|| t.rsplit_once(char::is_whitespace));
    match sp.and_then(|(h, x)| parse_ms(x, false).map(|ms| (h.trim_end(), ms))) {
        Some((h, ms)) => (h, Some(ms)),
        None => (t, None),
    }
}

fn add_line(slot: &mut Option<String>, line: &str) {
    let l = line.trim_end();
    if !l.is_empty() {
        match slot {
            Some(s) => {
                s.push('\n');
                s.push_str(l);
            }
            None => *slot = Some(l.to_owned()),
        }
    }
}

fn flush(cur: &mut Option<(String, Option<String>)>, map: &mut HashMap<String, String>) {
    if let Some((k, Some(v))) = cur.take() {
        map.insert(k, v);
    }
}

fn attach(entries: &mut [TestCaseEntry], msgs: &HashMap<String, String>, sep: &str) {
    for e in entries
        .iter_mut()
        .filter(|e| e.state == Failed && e.message.is_none())
    {
        let suf = format!("{sep}{}", e.name);
        e.message = msgs
            .get(&e.name)
            .or_else(|| {
                msgs.iter()
                    .find(|(k, _)| k.ends_with(&suf) || e.name.ends_with(&format!("{sep}{k}")))
                    .map(|(_, v)| v)
            })
            .cloned();
    }
}

fn parse_junit_xml(xml: &str) -> Option<Vec<TestCaseEntry>> {
    if !xml.contains("<testsuite") && !xml.contains("<testcase") {
        return None;
    }
    let (mut entries, mut rest) = (Vec::new(), xml);
    while let Some((open, body, next)) = next_xml(rest, "testcase") {
        rest = next;
        let name = match (xml_attr(open, "classname"), xml_attr(open, "name")) {
            (Some(c), Some(n)) if !c.is_empty() && !n.is_empty() => format!("{c}::{n}"),
            (Some(c), _) if !c.is_empty() => c,
            (_, Some(n)) if !n.is_empty() => n,
            _ => continue,
        };
        let dur = xml_attr(open, "time").and_then(|t| parse_ms(&t, true));
        let mut st_msg = (Passed, None);
        for (tag, st) in [("failure", Failed), ("error", Failed), ("skipped", Skipped)] {
            if let Some((co, cb, _)) = next_xml(body, tag) {
                let a = xml_attr(co, "message").filter(|s| !s.is_empty());
                let b = Some(unescape_xml(cb)).filter(|s| !s.is_empty());
                let m = match (a, b) {
                    (Some(x), Some(y)) if !y.contains(&x) => Some(format!("{x}\n{y}")),
                    (x, y) => y.or(x),
                };
                st_msg = (st, m);
                break;
            }
        }
        entries.push(mk(&name, st_msg.0, dur, st_msg.1));
    }
    Some(entries)
}

fn next_xml<'a>(s: &'a str, tag: &str) -> Option<(&'a str, &'a str, &'a str)> {
    let pat = format!("<{tag}");
    let ok = |&(p, _): &(usize, &str)| {
        b" \t\n\r>/".contains(s.as_bytes().get(p + pat.len()).unwrap_or(&0))
    };
    let from = &s[s.match_indices(&pat).find(ok)?.0..];
    let mut q = 0_u8;
    let end = from.bytes().position(|b| {
        if q == 0 && (b == b'"' || b == b'\'') {
            q = b;
            false
        } else if q == b {
            q = 0;
            false
        } else {
            q == 0 && b == b'>'
        }
    })?;
    let (open, after) = (&from[..=end], &from[end + 1..]);
    if open[..end].trim_end().ends_with('/') {
        return Some((open, "", after));
    }
    let close = format!("</{tag}>");
    let (body, next) = after.split_once(&close).unwrap_or(("", after));
    Some((open, body, next))
}

fn xml_attr(open: &str, name: &str) -> Option<String> {
    let t = open.trim_matches(['<', '>', '/']);
    let mut r = t.split_once(char::is_whitespace)?.1;
    while let Some((k, tail)) = r.trim_start().split_once('=') {
        let tail = tail.trim_start();
        let q = tail.chars().next().filter(|&c| c == '"' || c == '\'')?;
        let (val, rest) = tail[1..].split_once(q)?;
        if k.trim() == name {
            return Some(unescape_xml(val));
        }
        r = rest;
    }
    None
}

fn unescape_xml(raw: &str) -> String {
    let t = raw.trim();
    if let Some(c) = t.strip_prefix("<![CDATA[")
        && let Some(c) = c.strip_suffix("]]>")
    {
        return c.trim().to_owned();
    }
    let s = t.replace("&lt;", "<").replace("&gt;", ">");
    let s = s.replace("&quot;", "\"").replace("&apos;", "'");
    s.replace("&amp;", "&")
}

fn parse_cargo_test(text: &str) -> Option<Vec<TestCaseEntry>> {
    let (mut entries, mut msgs, mut cur) = (Vec::new(), HashMap::new(), None);
    for line in text.lines() {
        let t = line.trim();
        if let Some(n) = t.strip_prefix("---- ")
            && let Some(n) = n.strip_suffix(" stdout ----")
        {
            flush(&mut cur, &mut msgs);
            cur = Some((n.trim().to_owned(), None));
        } else if t == "failures:" || t.starts_with("test result:") {
            flush(&mut cur, &mut msgs);
        } else if let Some((_, buf)) = &mut cur {
            add_line(buf, line);
        } else if let Some(r) = t.strip_prefix("test ")
            && let Some((raw, out)) = r.rsplit_once(" ... ")
        {
            let st = match out.trim().split([' ', ',']).next().unwrap_or("") {
                "ok" => Passed,
                "FAILED" => Failed,
                "ignored" => Skipped,
                _ => continue,
            };
            entries.push(mk(
                raw.trim().trim_end_matches(" - should panic"),
                st,
                None,
                None,
            ));
        }
    }
    flush(&mut cur, &mut msgs);
    attach(&mut entries, &msgs, "::");
    (!entries.is_empty()).then_some(entries)
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct GoEvent {
    action: String,
    test: Option<String>,
    output: Option<String>,
    elapsed: Option<f64>,
}

fn parse_go_test(text: &str) -> Option<Vec<TestCaseEntry>> {
    let mut rows: Vec<(bool, TestCaseEntry)> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| l.starts_with('{')) {
        if let Ok(ev) = serde_json::from_str::<GoEvent>(line)
            && let Some(test) = ev.test.filter(|s| !s.is_empty())
        {
            let i = rows
                .iter()
                .position(|(_, e)| e.name == test)
                .unwrap_or_else(|| {
                    rows.push((false, mk(&test, Passed, None, None)));
                    rows.len() - 1
                });
            let (done, e) = &mut rows[i];
            let o = ev.output.as_deref().unwrap_or("").trim();
            match ev.action.as_str() {
                "pass" => (*done, e.state, e.message) = (true, Passed, None),
                "fail" => (*done, e.state) = (true, Failed),
                "skip" => (*done, e.state) = (true, Skipped),
                "output" if !o.starts_with("=== ") && !o.starts_with("--- ") => {
                    add_line(&mut e.message, o);
                }
                _ => {}
            }
            if let Some(s) = ev.elapsed {
                e.duration_ms = parse_ms(&s.to_string(), true).or(e.duration_ms);
            }
        }
    }
    rows.retain(|(d, _)| *d);
    if !rows.is_empty() {
        return Some(rows.into_iter().map(|(_, e)| e).collect());
    }
    let (mut entries, mut pre, mut tail) = (Vec::new(), None::<(String, Option<String>)>, None);
    for line in text.lines() {
        let t = line.trim();
        if let Some(r) = t.strip_prefix("=== RUN") {
            (pre, tail) = (Some((r.trim().to_owned(), None)), None);
        } else if let Some((k, rest)) = t.strip_prefix("--- ").and_then(|s| s.split_once(':')) {
            let st = match k {
                "PASS" => Passed,
                "FAIL" => Failed,
                "SKIP" => Skipped,
                _ => continue,
            };
            let (raw, dur) = strip_dur(rest.trim());
            let name = raw.trim();
            if !name.is_empty() {
                let p = pre.take().filter(|(r, _)| r == name && st != Passed);
                tail = (st != Passed).then_some(entries.len());
                entries.push(mk(name, st, dur, p.and_then(|(_, m)| m)));
            }
        } else if line.starts_with([' ', '\t']) && !t.is_empty() {
            if let Some(e) = tail.and_then(|i| entries.get_mut(i)) {
                add_line(&mut e.message, t);
            } else if let Some((_, b)) = &mut pre {
                add_line(b, t);
            }
        } else if !t.is_empty() {
            tail = None;
        }
    }
    (!entries.is_empty()).then_some(entries)
}

fn parse_pytest(text: &str) -> Option<Vec<TestCaseEntry>> {
    let (mut entries, mut msgs, mut cur) = (Vec::<TestCaseEntry>::new(), HashMap::new(), None);
    for line in text.lines() {
        let t = line.trim();
        if let Some(n) = t.strip_prefix("___").and_then(|s| s.strip_suffix("___")) {
            flush(&mut cur, &mut msgs);
            let n = n.trim_matches('_').trim();
            cur = (!n.is_empty()).then(|| (n.to_owned(), None));
        } else if t.starts_with("===") {
            flush(&mut cur, &mut msgs);
        } else if let Some((_, buf)) = &mut cur {
            if let Some(e) = t.strip_prefix("E   ") {
                add_line(buf, e.trim());
            }
        } else if let Some(r) = t
            .strip_prefix("FAILED ")
            .or_else(|| t.strip_prefix("ERROR "))
            && let Some((id, m)) = r.split_once(" - ")
            && id.contains("::")
        {
            let id = id.trim();
            if !entries.iter().any(|e| e.name == id) {
                entries.push(mk(id, Failed, None, None));
            }
            msgs.insert(id.to_owned(), m.trim().to_owned());
        } else if let Some((id, rest)) = t.split_once(char::is_whitespace)
            && id.contains("::")
        {
            let rest = rest.trim();
            let (st_s, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            let st = match st_s {
                "PASSED" | "XPASS" => Passed,
                "FAILED" | "ERROR" => Failed,
                "SKIPPED" | "XFAIL" => Skipped,
                _ => continue,
            };
            let tail = tail
                .rsplit_once('[')
                .map_or(tail, |(h, x)| if x.ends_with("%]") { h } else { tail });
            let (left, dur) = strip_dur(tail.trim());
            let skip = left.trim_matches(['(', ')']).trim();
            entries.push(mk(
                id,
                st,
                dur,
                (st == Skipped && !skip.is_empty()).then(|| skip.to_owned()),
            ));
        }
    }
    flush(&mut cur, &mut msgs);
    attach(&mut entries, &msgs, "::");
    (!entries.is_empty()).then_some(entries)
}

fn parse_js_tests(text: &str) -> Option<(TestRunnerFormat, Vec<TestCaseEntry>)> {
    let lines: Vec<&str> = text.lines().collect();
    let j_hdr = |t: &str| (t.starts_with("PASS ") || t.starts_with("FAIL ")) && !t.contains(" > ");
    let has = |ps: &str| {
        lines
            .iter()
            .any(|l| ps.split('|').any(|p| l.trim().starts_with(p)))
    };
    let jest_ex = has("Test Suites:|● |○ ");
    let v_fail = lines
        .iter()
        .any(|l| l.trim().starts_with("FAIL ") && l.contains(" > "));
    let jest = jest_ex
        || (lines.iter().any(|l| j_hdr(l.trim())) && !has("Test Files|↓ |❯ |→ ") && !v_fail);
    let stop =
        "Test Suites:|Test Files|Tests:|Tests |Snapshots:|Time:|Ran all |Start at|Duration|⎯|RUN ";
    let (mut entries, mut msgs, mut cur) = (Vec::<TestCaseEntry>::new(), HashMap::new(), None);
    let (mut stack, mut file) = (Vec::<(usize, String)>::new(), None::<String>);
    for &line in &lines {
        let t = line.trim();
        if stop.split('|').any(|p| t.starts_with(p)) || (jest && j_hdr(t)) {
            flush(&mut cur, &mut msgs);
            stack.clear();
        } else if let Some(target) = t.strip_prefix(if jest { "● " } else { "FAIL " }) {
            flush(&mut cur, &mut msgs);
            cur = (!target.trim().is_empty()).then(|| (target.trim().to_owned(), None));
        } else if let Some((_, buf)) = &mut cur {
            add_line(buf, line);
        } else if !jest && let Some(a) = t.strip_prefix("→ ").or_else(|| t.strip_prefix("-> ")) {
            if let Some(e) = entries.iter_mut().rev().find(|e| e.state == Failed) {
                add_line(&mut e.message, a.trim());
            }
        } else if !jest && let Some(f) = t.strip_prefix("❯ ").and_then(vitest_hdr) {
            file = Some(f);
        } else if !t.is_empty() {
            let indent = line.len().saturating_sub(line.trim_start().len());
            if let Some((st, rest)) = js_marker(t, jest) {
                if !jest && let Some(f) = vitest_hdr(rest) {
                    file = Some(f);
                    continue;
                }
                let mut c = rest.trim_end().trim_end_matches("[skipped]");
                if jest && st == Skipped {
                    c = c.strip_prefix("skipped ").unwrap_or(c);
                }
                let (raw, dur) = strip_dur(c);
                let base = raw.trim();
                if !base.is_empty() {
                    let name = if jest {
                        stack.retain(|s| s.0 < indent);
                        let p: Vec<_> = stack.iter().map(|s| s.1.as_str()).chain([base]).collect();
                        p.join(" › ")
                    } else {
                        let f = file
                            .as_deref()
                            .filter(|f| !base.starts_with(f) && !base.contains(" > "));
                        f.map_or_else(|| base.to_owned(), |f| format!("{f} > {base}"))
                    };
                    entries.push(mk(&name, st, dur, None));
                }
            } else if jest && indent > 0 && !t.starts_with("console.") {
                stack.retain(|s| s.0 < indent);
                stack.push((indent, t.to_owned()));
            }
        }
    }
    flush(&mut cur, &mut msgs);
    attach(&mut entries, &msgs, if jest { " › " } else { " > " });
    (!entries.is_empty()).then_some((if jest { Jest } else { Vitest }, entries))
}

fn js_marker(t: &str, jest: bool) -> Option<(TestCaseState, &str)> {
    let mut cs = t.chars();
    let st = match cs.next()? {
        '✓' | '√' => Passed,
        '×' | '✕' | '✗' | '✖' => Failed,
        '○' if jest => Skipped,
        '↓' if !jest => Skipped,
        _ => return None,
    };
    Some((st, cs.as_str().strip_prefix(' ')?.trim()))
}

fn vitest_hdr(rest: &str) -> Option<String> {
    let (f, after) = rest.split_once(" (").filter(|_| !rest.contains(" > "))?;
    let (f, d) = (
        f.trim(),
        after.bytes().take_while(u8::is_ascii_digit).count(),
    );
    let ok = !f.is_empty() && !f.contains(' ') && f.contains(['.', '/']) && d > 0;
    (ok && [" test", ")", " |"]
        .iter()
        .any(|p| after[d..].starts_with(p)))
    .then(|| f.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_six_runner_formats_failures_first() {
        let junit = r#"<?xml version="1.0"?>
<testsuites>
  <testsuite name="suite" tests="3">
    <testcase classname="pkg.Auth" name="passes" time="0.012"/>
    <testcase classname="pkg.Auth" name="skips" time="0.000"><skipped message="slow"/></testcase>
    <testcase classname="pkg.Auth" name="fails" time="0.045">
      <failure message="a &lt; b &amp; &quot;c&quot;">trace &apos;x&apos; &gt; 0</failure>
    </testcase>
  </testsuite>
</testsuites>"#;
        let parsed = parse_test_output(Some(junit), "", Some(1));
        assert_eq!(parsed.runner_format, Some(JunitXml));
        assert!(!parsed.passed && parsed.parsed);
        assert_eq!(
            (
                parsed.total_count,
                parsed.passed_count,
                parsed.failed_count,
                parsed.skipped_count
            ),
            (3, 1, 1, 1)
        );
        assert_eq!(
            (
                parsed.entries[0].name.as_str(),
                parsed.entries[0].state,
                parsed.entries[0].duration_ms
            ),
            ("pkg.Auth::fails", Failed, Some(45))
        );
        assert_eq!(
            parsed.entries[0].message.as_deref(),
            Some("a < b & \"c\"\ntrace 'x' > 0")
        );
        assert_eq!(
            (parsed.entries[1].state, parsed.entries[2].state),
            (Passed, Skipped)
        );

        let pytest = "tests/test_a.py::test_ok PASSED (0.01s) [ 33%]\ntests/test_a.py::test_skip SKIPPED (todo) [ 66%]\ntests/test_a.py::test_bad FAILED [100%]\nFAILED tests/test_a.py::test_bad - AssertionError: 1 != 2";
        let vitest = "\x1b[32m✓\x1b[39m src/math.test.ts (3 tests | 1 failed) 15ms\n  \x1b[32m✓\x1b[39m adds 2ms\n  \x1b[33m↓\x1b[39m pending\n  \x1b[31m×\x1b[39m divides 5ms\n    \x1b[31m→\x1b[39m expected Infinity to be 0\n\x1b[31mFAIL\x1b[39m  src/math.test.ts > divides\nAssertionError: divide by zero";
        let jest = "PASS src/math.test.ts\n  Math\n    ✓ adds (2 ms)\n    ○ skipped pending\nFAIL src/math.test.ts\n  Math\n    ✕ divides (5 ms)\n\n  ● Math › divides\n    Expected: 0\nTest Suites: 1 failed, 1 passed, 2 total";
        let go_text = "=== RUN   TestOk\n--- PASS: TestOk (0.01s)\n=== RUN   TestSkip\n--- SKIP: TestSkip (0.00s)\n=== RUN   TestBad\n--- FAIL: TestBad (0.02s)\n    math_test.go:12: want 2, got 3";
        let go_json = "{\"Action\":\"output\",\"Test\":\"TestBad\",\"Output\":\"math_test.go:12: bad\\n\"}\n{\"Action\":\"pass\",\"Test\":\"TestOk\",\"Elapsed\":0.01}\n{\"Action\":\"skip\",\"Test\":\"TestSkip\",\"Elapsed\":0}\n{\"Action\":\"fail\",\"Test\":\"TestBad\",\"Elapsed\":0.02}";
        let cargo = "running 3 tests\ntest m::ok ... ok\ntest m::skip ... ignored\ntest m::bad ... FAILED\n\n---- m::bad stdout ----\nassertion failed: 1 == 2\nfailures:\ntest result: FAILED. 1 passed; 1 failed; 1 ignored";

        for (fmt, raw, msg_part) in [
            (Pytest, pytest, "AssertionError: 1 != 2"),
            (Vitest, vitest, "expected Infinity to be 0"),
            (Jest, jest, "Expected: 0"),
            (GoTest, go_text, "want 2, got 3"),
            (GoTest, go_json, "math_test.go:12: bad"),
            (CargoTest, cargo, "assertion failed: 1 == 2"),
        ] {
            let res = parse_test_output(None, raw, Some(1));
            assert_eq!(res.runner_format, Some(fmt));
            assert!(res.parsed && !res.passed);
            assert_eq!(
                (
                    res.total_count,
                    res.failed_count,
                    res.passed_count,
                    res.skipped_count
                ),
                (3, 1, 1, 1),
                "{fmt:?}"
            );
            assert_eq!(
                (
                    res.entries[0].state,
                    res.entries[1].state,
                    res.entries[2].state
                ),
                (Failed, Passed, Skipped)
            );
            assert!(
                res.entries[0]
                    .message
                    .as_deref()
                    .is_some_and(|m| m.contains(msg_part)),
                "{fmt:?}: {:?}",
                res.entries[0].message
            );
        }
        let pytest_sec = "tests/test_b.py::test_sec FAILED\n___ test_sec ___\nE   ValueError: bad input\n=== short ===";
        let parsed_sec = parse_test_output(None, pytest_sec, Some(1));
        assert_eq!(parsed_sec.runner_format, Some(Pytest));
        assert_eq!(
            parsed_sec.entries[0].message.as_deref(),
            Some("ValueError: bad input")
        );

        let vitest_blk = "✓ src/v.test.ts (2 tests | 1 failed) 8ms\n  ✓ ok 1ms\n  × auth.login (4ms)\nFAIL  src/v.test.ts > auth.login\nError: exploded";
        let parsed_vb = parse_test_output(None, vitest_blk, Some(1));
        assert_eq!(parsed_vb.runner_format, Some(Vitest));
        assert_eq!(parsed_vb.total_count, 2);
        assert_eq!(
            (
                parsed_vb.entries[0].name.as_str(),
                parsed_vb.entries[0].duration_ms,
                parsed_vb.entries[0].message.as_deref()
            ),
            (
                "src/v.test.ts > auth.login",
                Some(4),
                Some("Error: exploded")
            )
        );

        let junit_gt = r#"<testsuite><testcase name="Math > divides /> fast" time="0.005"><failure message="a > b">x > y</failure></testcase></testsuite>"#;
        let parsed_gt = parse_test_output(Some(junit_gt), "", Some(1));
        assert_eq!(
            (
                parsed_gt.entries[0].name.as_str(),
                parsed_gt.entries[0].state,
                parsed_gt.entries[0].message.as_deref()
            ),
            ("Math > divides /> fast", Failed, Some("a > b\nx > y"))
        );

        let pytest_quiet = ".F\n=== short test summary info ===\nFAILED tests/test_q.py::test_quiet - AssertionError: quiet fail";
        let parsed_pq = parse_test_output(None, pytest_quiet, Some(1));
        assert_eq!(
            (
                parsed_pq.runner_format,
                parsed_pq.failed_count,
                parsed_pq.entries[0].message.as_deref()
            ),
            (Some(Pytest), 1, Some("AssertionError: quiet fail"))
        );
    }

    #[test]
    fn exit_code_overrides_parsed_pass_and_unrecognized_falls_back() {
        let all_pass = "test a ... ok\ntest b ... ok\n";
        let nonzero = parse_test_output(None, all_pass, Some(1));
        assert!(nonzero.parsed && !nonzero.passed && nonzero.passed_count == 2);
        assert!(!parse_test_output(None, all_pass, None).passed);

        let fallback_ok = parse_test_output(None, "custom script completed cleanly\n", Some(0));
        assert_eq!(fallback_ok.runner_format, None);
        assert!(!fallback_ok.parsed && fallback_ok.passed && fallback_ok.entries.is_empty());
        assert!(!parse_test_output(None, "boom", Some(2)).passed);

        let empty_junit = parse_test_output(Some("<testsuite tests=\"0\"/>"), "", Some(0));
        assert_eq!(empty_junit.runner_format, Some(JunitXml));
        assert!(empty_junit.parsed && empty_junit.passed && empty_junit.entries.is_empty());
    }

    #[test]
    fn computes_and_formats_two_fixed_one_broke_delta() {
        let item = |n: &str, s: TestCaseState| mk(n, s, None, None);
        let prev = vec![
            item("t_fix_1", Failed),
            item("t_fix_2", Failed),
            item("t_broke", Passed),
            item("t_same", Passed),
            item("t_skip", Skipped),
        ];
        let curr = vec![
            item("t_fix_1", Passed),
            item("t_fix_2", Passed),
            item("t_broke", Failed),
            item("t_same", Passed),
            item("t_skip", Passed),
            item("t_new_fail", Failed),
        ];
        let delta = compute_test_delta(&prev, &curr);
        assert_eq!(
            delta,
            TestIterationDelta {
                fixed: 2,
                broken: 1
            }
        );
        assert_eq!(
            format_test_delta(&delta).as_deref(),
            Some("2 fixed, 1 broke")
        );
        assert_eq!(
            format_test_delta(&TestIterationDelta {
                fixed: 0,
                broken: 0
            }),
            None
        );
        assert_eq!(
            format_test_delta(&TestIterationDelta {
                fixed: 2,
                broken: 0
            })
            .as_deref(),
            Some("2 fixed")
        );
        assert_eq!(
            format_test_delta(&TestIterationDelta {
                fixed: 0,
                broken: 1
            })
            .as_deref(),
            Some("1 broke")
        );
    }
}
