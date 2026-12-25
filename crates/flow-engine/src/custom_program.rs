//! Pure static parser for Python `AGENT = {...}` declarations, framework detection,
//! breaking-contract diffing, and custom program stdout JSON envelope parsing.

use flow_contracts::{
    CustomAgentContractInput, CustomAgentContractOutput, CustomAgentKpi,
    CustomAgentReportedToolCall,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Protocol keys reserved on custom program stdout JSON envelopes.
pub const RESERVED_PROTOCOL_KEYS: [&str; 8] = [
    "type",
    "usage",
    "cost_usd",
    "tool_calls",
    "reasoning",
    "kpis",
    "brief",
    "decisions",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedPythonAgentDeclaration {
    pub name: String,
    pub role: String,
    pub description: Option<String>,
    pub inputs: Vec<CustomAgentContractInput>,
    pub outputs: Vec<CustomAgentContractOutput>,
    pub env_names: Vec<String>,
    pub timeout_secs: Option<u32>,
    pub model_hint: Option<String>,
    pub declaration_hash: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomProgramUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ParsedCustomProgramOutput {
    pub output_type: Option<String>,
    pub usage: Option<CustomProgramUsage>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// The counts as the program reported them: `None` is "not reported", never 0 (FTR-USAGE).
    pub reported_input_tokens: Option<u64>,
    pub reported_output_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
    pub tool_calls: Vec<CustomAgentReportedToolCall>,
    pub reasoning: Option<String>,
    pub kpis: Vec<CustomAgentKpi>,
    pub brief: Option<String>,
    pub decisions: Vec<String>,
    pub incomplete_metrics: bool,
    pub data: Map<String, Value>,
}

/// Validates a bare ASCII environment variable identifier (`^[A-Za-z_][A-Za-z0-9_]*$`).
#[must_use]
pub fn is_valid_env_var_name(name: &str) -> bool {
    let mut b = name.bytes();
    !name.is_empty()
        && name.len() <= 128
        && b.next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        && b.all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// Returns `true` if `new` removes/retypes an `old` output or adds a `required: true` input.
#[must_use]
pub fn has_breaking_contract_diff(
    old: &ParsedPythonAgentDeclaration,
    new: &ParsedPythonAgentDeclaration,
) -> bool {
    old.outputs.iter().any(|o| {
        !new.outputs
            .iter()
            .any(|n| n.name == o.name && n.field_type == o.field_type)
    }) || new
        .inputs
        .iter()
        .any(|n| n.required && !old.inputs.iter().any(|o| o.name == n.name && o.required))
}

/// Inspects top-level `import ...` and `from ... import ...` lines (ignoring comments/strings).
#[must_use]
pub fn detect_python_framework(source: &str) -> &'static str {
    let mut detected = None;
    scan_top_level(source, |_, line| {
        if detected.is_none() {
            detected = detect_import_framework(line);
        }
    });
    detected.unwrap_or("Python")
}

/// Statically parses a Python file's top-level (`column 0`) `AGENT = {...}` literal dict.
pub fn parse_python_agent_declaration(
    source: &str,
) -> Result<ParsedPythonAgentDeclaration, String> {
    let (mut found, mut dup) = (None, false);
    scan_top_level(source, |start, line| {
        if let Some(after) = line.strip_prefix("AGENT")
            && !after
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            let ws = after
                .bytes()
                .take_while(|b| *b == b' ' || *b == b'\t')
                .count();
            if after[ws..].starts_with('=') && !after[ws..].starts_with("==") {
                if found.is_some() {
                    dup = true;
                } else {
                    found = Some(start + 6 + ws);
                }
            }
        }
    });
    if dup {
        return Err("Multiple top-level AGENT assignments found".to_owned());
    }
    let rhs = found.ok_or_else(|| "Missing top-level AGENT = {...} declaration".to_owned())?;
    let mut p = PyParser {
        src: &source[rhs..],
        pos: 0,
    };
    p.skip_ws(false);
    let root = p.parse_dict()?;
    for ch in p.rem().chars() {
        match ch {
            ' ' | '\t' | '\r' => {}
            '\n' | ';' | '#' => break,
            _ => return Err(format!("Unexpected trailing token '{ch}' after AGENT dict")),
        }
    }
    extract_declaration(root)
}

fn scan_top_level(source: &str, mut on_line: impl FnMut(usize, &str)) {
    let (mut pos, mut depth, mut line_start, mut col) = (0usize, 0usize, true, false);
    let (mut line, mut start) = (String::new(), 0usize);
    while let Some(ch) = source[pos..].chars().next() {
        if line_start && depth == 0 && !col {
            line.clear();
            start = pos;
            col = true;
        }
        let rem = &source[pos..];
        if ch == '#' || ch == '\n' {
            if col {
                on_line(start, &line);
                col = false;
            }
            pos += if ch == '#' {
                rem.find('\n').map_or(rem.len(), |n| n + 1)
            } else {
                1
            };
            line_start = true;
        } else if let Some(len) = skip_string_len(rem) {
            if col {
                line.push(' ');
            }
            pos += len;
            line_start = false;
        } else {
            pos += ch.len_utf8();
            match ch {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                _ => {}
            }
            if col {
                line.push(ch);
            }
            line_start = false;
        }
    }
    if col {
        on_line(start, &line);
    }
}

fn skip_string_len(rem: &str) -> Option<usize> {
    let b = rem.as_bytes();
    let p = (0..2)
        .take_while(|&i| {
            b.get(i).is_some_and(|c| {
                matches!(*c, b'r' | b'R' | b'u' | b'U' | b'b' | b'B' | b'f' | b'F')
            })
        })
        .count();
    let q = ["\"\"\"", "'''", "\"", "'"]
        .into_iter()
        .find(|q| rem[p..].starts_with(q))?;
    let raw = rem[..p].bytes().any(|c| c == b'r' || c == b'R');
    let mut i = p + q.len();
    while let Some(ch) = rem[i..].chars().next() {
        if rem[i..].starts_with(q) {
            return Some(i + q.len());
        }
        i += ch.len_utf8();
        if ch == '\\'
            && let Some(e) = rem[i..].chars().next()
            && (!raw || e == '"' || e == '\'')
        {
            i += e.len_utf8();
        }
    }
    Some(rem.len())
}

fn detect_import_framework(line: &str) -> Option<&'static str> {
    let classify = |m: &str| {
        if m == "google.adk" || m.starts_with("google.adk.") {
            Some("ADK")
        } else if m == "crewai" || m.starts_with("crewai.") {
            Some("CrewAI")
        } else if m == "langgraph" || m.starts_with("langgraph.") {
            Some("LangGraph")
        } else {
            None
        }
    };
    let t = line.trim();
    if let Some(r) = t
        .strip_prefix("import")
        .filter(|r| r.starts_with([' ', '\t']))
    {
        return r
            .split(',')
            .find_map(|p| classify(p.split_whitespace().next().unwrap_or("")));
    }
    let rest = t
        .strip_prefix("from")
        .filter(|r| r.starts_with([' ', '\t']))?
        .trim_start();
    let i = rest.as_bytes().windows(6).position(|w| w == b"import")?;
    let (m, imp) = (
        rest.get(..i)?.trim(),
        rest.get(i + 6..)?.trim_start_matches([' ', '\t', '(']),
    );
    classify(m).or_else(|| {
        (m == "google"
            && imp
                .split(',')
                .any(|x| x.split_whitespace().next() == Some("adk")))
        .then_some("ADK")
    })
}

// ─── SINGLE-PASS PYTHON LITERAL PARSER ──────────────────────────────────────

#[derive(Clone, Debug)]
enum PyVal {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Seq(Vec<PyVal>),
    Dict(Vec<(String, PyVal)>),
}

struct PyParser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> PyParser<'a> {
    fn rem(&self) -> &'a str {
        &self.src[self.pos..]
    }
    fn peek(&self) -> Option<char> {
        self.rem().chars().next()
    }
    fn take(&mut self, pred: impl Fn(u8) -> bool) -> usize {
        let n = self.rem().bytes().take_while(|&b| pred(b)).count();
        self.pos += n;
        n
    }

    fn skip_ws(&mut self, multi: bool) {
        while let Some(ch) = self.peek() {
            match ch {
                ' ' | '\t' | '\r' => self.pos += 1,
                '\\' if self.rem()[1..].starts_with('\n') => self.pos += 2,
                '\\' if self.rem()[1..].starts_with("\r\n") => self.pos += 3,
                '\n' if multi => self.pos += 1,
                '#' if multi => self.pos += self.rem().find('\n').unwrap_or(self.rem().len()),
                _ => break,
            }
        }
    }

    fn parse_val(&mut self) -> Result<PyVal, String> {
        self.skip_ws(true);
        let ch = self.peek().ok_or("Unexpected end of AGENT declaration")?;
        match ch {
            '{' => self.parse_dict().map(PyVal::Dict),
            '[' => self.parse_seq(']').map(PyVal::Seq),
            '(' => self.parse_tuple(),
            '"' | '\'' => self.parse_strs(false, 0).map(PyVal::Str),
            '0'..='9' => self.parse_num(false),
            '.' if self.rem().as_bytes().get(1).is_some_and(u8::is_ascii_digit) => {
                self.parse_num(false)
            }
            '+' | '-' => {
                self.pos += 1;
                self.skip_ws(true);
                self.parse_num(ch == '-')
            }
            _ if ch.is_ascii_alphabetic() || ch == '_' => self.parse_ident_or_str(),
            _ => Err(format!("Unsupported token '{ch}' in static AGENT")),
        }
    }

    fn parse_ident_or_str(&mut self) -> Result<PyVal, String> {
        let (rem, b) = (self.rem(), self.rem().as_bytes());
        let p = (0..2)
            .take_while(|&i| b.get(i).is_some_and(u8::is_ascii_alphabetic))
            .count();
        if p > 0 && b.get(p).is_some_and(|c| *c == b'"' || *c == b'\'') {
            let lo = rem[..p].to_ascii_lowercase();
            if lo.contains('f') {
                return Err("f-strings are not allowed in static AGENT".to_owned());
            }
            return match lo.as_str() {
                "r" => self.parse_strs(true, p).map(PyVal::Str),
                "u" => self.parse_strs(false, p).map(PyVal::Str),
                _ => Err(format!("Unsupported string prefix '{}'", &rem[..p])),
            };
        }
        let len = self.take(|c| c.is_ascii_alphanumeric() || c == b'_');
        match &rem[..len] {
            "True" => Ok(PyVal::Bool(true)),
            "False" => Ok(PyVal::Bool(false)),
            "None" => Ok(PyVal::Null),
            id => Err(format!("Dynamic identifier '{id}' is not allowed in AGENT")),
        }
    }

    fn parse_strs(&mut self, mut raw: bool, mut skip: usize) -> Result<String, String> {
        let mut out = String::new();
        loop {
            self.pos += skip;
            let q = ["\"\"\"", "'''", "\"", "'"]
                .into_iter()
                .find(|q| self.rem().starts_with(q))
                .ok_or("Expected string")?;
            self.pos += q.len();
            while !self.rem().starts_with(q) {
                let ch = self.peek().ok_or("Unterminated string literal")?;
                if q.len() == 1 && (ch == '\n' || ch == '\r') {
                    return Err("Unterminated single-line string".to_owned());
                }
                if ch == '\\' {
                    self.pos += 1;
                    let esc = self.peek().ok_or("Unterminated escape")?;
                    if raw {
                        out.push('\\');
                        out.push(esc);
                        self.pos += esc.len_utf8();
                    } else {
                        self.pos += decode_escape(self.rem(), esc, &mut out)?;
                    }
                } else {
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
            self.pos += q.len();
            let saved = self.pos;
            self.skip_ws(true);
            if matches!(self.peek(), Some('"' | '\'')) {
                (raw, skip) = (false, 0);
            } else {
                self.pos = saved;
                return Ok(out);
            }
        }
    }

    fn parse_num(&mut self, neg: bool) -> Result<PyVal, String> {
        let start = self.pos;
        if let Some(pfx) = self.rem().get(..2)
            && matches!(pfx, "0x" | "0X" | "0o" | "0O" | "0b" | "0B")
        {
            let radix = match pfx.as_bytes().get(1) {
                Some(b'x' | b'X') => 16,
                Some(b'o' | b'O') => 8,
                _ => 2,
            };
            self.pos += 2;
            self.take(|b| b.is_ascii_alphanumeric() || b == b'_');
            let v = i64::from_str_radix(&self.src[start + 2..self.pos].replace('_', ""), radix)
                .map_err(|_| "Invalid int")?;
            return Ok(PyVal::Int(if neg { -v } else { v }));
        }
        self.take(|c| c.is_ascii_digit() || c == b'_');
        let mut is_float = self.peek() == Some('.');
        if is_float {
            self.pos += 1;
            self.take(|c| c.is_ascii_digit() || c == b'_');
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some('+' | '-')) {
                self.pos += 1;
            }
            if self.take(|c| c.is_ascii_digit() || c == b'_') == 0 {
                return Err("Invalid float exponent".to_owned());
            }
        }
        if self.pos == start
            || self
                .peek()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        {
            return Err("Invalid numeric literal".to_owned());
        }
        let clean = self.src[start..self.pos].replace('_', "");
        if is_float {
            let v = clean
                .parse::<f64>()
                .map_err(|_| format!("Invalid float '{clean}'"))?;
            if !v.is_finite() {
                return Err("Non-finite float".to_owned());
            }
            Ok(PyVal::Float(if neg { -v } else { v }))
        } else {
            let v = clean
                .parse::<i64>()
                .map_err(|_| format!("Invalid int '{clean}'"))?;
            Ok(PyVal::Int(if neg { -v } else { v }))
        }
    }

    fn parse_dict(&mut self) -> Result<Vec<(String, PyVal)>, String> {
        if self.peek() != Some('{') {
            return Err("Expected '{' for Python dict".to_owned());
        }
        self.pos += 1;
        let mut entries = Vec::new();
        loop {
            self.skip_ws(true);
            if self.peek() == Some('}') {
                self.pos += 1;
                return Ok(entries);
            }
            let PyVal::Str(k) = self.parse_val()? else {
                return Err("Dict keys must be strings".to_owned());
            };
            self.skip_ws(true);
            if self.peek() != Some(':') {
                return Err("Expected ':' after dict key".to_owned());
            }
            self.pos += 1;
            entries.push((k, self.parse_val()?));
            self.skip_ws(true);
            match self.peek() {
                Some(',') => self.pos += 1,
                Some('}') => {
                    self.pos += 1;
                    return Ok(entries);
                }
                _ => return Err("Expected ',' or '}' in dict".to_owned()),
            }
        }
    }

    fn parse_seq(&mut self, close: char) -> Result<Vec<PyVal>, String> {
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.skip_ws(true);
            if self.peek() == Some(close) {
                self.pos += 1;
                return Ok(items);
            }
            items.push(self.parse_val()?);
            self.skip_ws(true);
            match self.peek() {
                Some(',') => self.pos += 1,
                Some(c) if c == close => {
                    self.pos += 1;
                    return Ok(items);
                }
                _ => return Err(format!("Expected ',' or '{close}'")),
            }
        }
    }

    fn parse_tuple(&mut self) -> Result<PyVal, String> {
        self.pos += 1;
        self.skip_ws(true);
        if self.peek() == Some(')') {
            self.pos += 1;
            return Ok(PyVal::Seq(Vec::new()));
        }
        let first = self.parse_val()?;
        self.skip_ws(true);
        match self.peek() {
            Some(')') => {
                self.pos += 1;
                Ok(first)
            }
            Some(',') => {
                let mut v = vec![first];
                v.extend(self.parse_seq(')')?);
                Ok(PyVal::Seq(v))
            }
            _ => Err("Expected ',' or ')' in tuple".to_owned()),
        }
    }
}

fn decode_escape(rem: &str, esc: char, out: &mut String) -> Result<usize, String> {
    let ch = match esc {
        'n' => '\n',
        't' => '\t',
        'r' => '\r',
        '\\' => '\\',
        '"' => '"',
        '\'' => '\'',
        '0' => '\0',
        '\n' => return Ok(1),
        '\r' => return Ok(if rem.starts_with("\r\n") { 2 } else { 1 }),
        'x' | 'u' | 'U' => {
            let n = if esc == 'x' {
                2
            } else if esc == 'u' {
                4
            } else {
                8
            };
            let code = u32::from_str_radix(rem.get(1..1 + n).ok_or("Bad hex")?, 16)
                .map_err(|_| "Bad hex")?;
            out.push(char::from_u32(code).ok_or("Bad Unicode")?);
            return Ok(1 + n);
        }
        other => {
            out.push('\\');
            out.push(other);
            return Ok(other.len_utf8());
        }
    };
    out.push(ch);
    Ok(1)
}

// ─── DECLARATION EXTRACTION ─────────────────────────────────────────────────

struct ContractField {
    name: String,
    field_type: String,
    required: bool,
    description: Option<String>,
}

fn extract_declaration(
    entries: Vec<(String, PyVal)>,
) -> Result<ParsedPythonAgentDeclaration, String> {
    let (mut name, mut role_opt, mut desc, mut env_names, mut timeout_secs, mut model_hint) =
        (None, None, None, None, None, None);
    let (mut inputs, mut outputs) = (Vec::new(), Vec::new());

    for (k, v) in entries {
        match k.as_str() {
            "name" => name = Some(py_str(v, "name")?.trim().to_owned()).filter(|s| !s.is_empty()),
            "role" => role_opt = py_opt_str(v, "role")?,
            "description" => desc = py_opt_str(v, "description")?,
            "inputs" if !matches!(v, PyVal::Null) => {
                inputs = parse_io_fields(v, false)?
                    .into_iter()
                    .map(|f| CustomAgentContractInput {
                        name: f.name,
                        field_type: f.field_type,
                        required: f.required,
                        description: f.description,
                    })
                    .collect();
            }
            "outputs" if !matches!(v, PyVal::Null) => {
                outputs = parse_io_fields(v, true)?
                    .into_iter()
                    .map(|f| {
                        if RESERVED_PROTOCOL_KEYS.contains(&f.name.as_str()) {
                            return Err(format!(
                                "AGENT output '{}' uses reserved protocol key",
                                f.name
                            ));
                        }
                        Ok(CustomAgentContractOutput {
                            name: f.name,
                            field_type: f.field_type,
                            description: f.description,
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
            }
            "env" | "env_names" => {
                if env_names.is_some() {
                    return Err("Specify only one of 'env' or 'env_names'".to_owned());
                }
                env_names = Some(match v {
                    PyVal::Null => Vec::new(),
                    PyVal::Seq(xs) => xs
                        .into_iter()
                        .map(|e| {
                            let s = py_str(e, "env_names[]")?;
                            if !is_valid_env_var_name(&s) {
                                return Err(format!("Invalid env '{s}'"));
                            }
                            Ok(s)
                        })
                        .collect::<Result<Vec<_>, _>>()?,
                    PyVal::Bool(_)
                    | PyVal::Int(_)
                    | PyVal::Float(_)
                    | PyVal::Str(_)
                    | PyVal::Dict(_) => return Err("AGENT 'env_names' must be list".to_owned()),
                });
            }
            "timeout_secs" if !matches!(v, PyVal::Null) => match v {
                PyVal::Int(n) if n > 0 => {
                    timeout_secs =
                        Some(u32::try_from(n).map_err(|_| "'timeout_secs' overflows u32")?)
                }
                PyVal::Float(f) => return Err(format!("'timeout_secs' must be integer, got {f}")),
                PyVal::Null
                | PyVal::Bool(_)
                | PyVal::Int(_)
                | PyVal::Str(_)
                | PyVal::Seq(_)
                | PyVal::Dict(_) => {
                    return Err("'timeout_secs' must be positive integer".to_owned());
                }
            },
            "model" | "model_hint" => {
                if model_hint.is_some() {
                    return Err("Specify only one of 'model' or 'model_hint'".to_owned());
                }
                model_hint = py_opt_str(v, &k)?
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());
            }
            _ => {}
        }
    }

    let name = name.ok_or("AGENT declaration requires non-empty string 'name'")?;
    let role = role_opt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| desc.as_deref().map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("Custom Python Agent")
        .to_owned();
    let mut decl = ParsedPythonAgentDeclaration {
        name,
        role,
        description: desc,
        inputs,
        outputs,
        env_names: env_names.unwrap_or_default(),
        timeout_secs,
        model_hint,
        declaration_hash: String::new(),
    };
    let canonical = serde_json::to_vec(&(
        &decl.name,
        &decl.role,
        &decl.description,
        &decl.inputs,
        &decl.outputs,
        &decl.env_names,
        decl.timeout_secs,
        &decl.model_hint,
    ))
    .map_err(|e| format!("Failed to serialize AGENT: {e}"))?;
    decl.declaration_hash = deterministic_hash_hex(&canonical);
    Ok(decl)
}

fn py_str(v: PyVal, f: &str) -> Result<String, String> {
    let PyVal::Str(s) = v else {
        return Err(format!("AGENT '{f}' must be string"));
    };
    Ok(s)
}

fn py_opt_str(v: PyVal, f: &str) -> Result<Option<String>, String> {
    match v {
        PyVal::Null => Ok(None),
        PyVal::Str(s) => Ok(Some(s)),
        PyVal::Bool(_) | PyVal::Int(_) | PyVal::Float(_) | PyVal::Seq(_) | PyVal::Dict(_) => {
            Err(format!("AGENT '{f}' must be string or None"))
        }
    }
}

fn parse_io_fields(v: PyVal, is_output: bool) -> Result<Vec<ContractField>, String> {
    let one = |preset: Option<String>, item: PyVal| -> Result<ContractField, String> {
        match item {
            PyVal::Str(s) => match preset {
                Some(n) if !n.trim().is_empty() => Ok(ContractField {
                    name: n,
                    field_type: s,
                    required: true,
                    description: None,
                }),
                None if !s.trim().is_empty() => Ok(ContractField {
                    name: s,
                    field_type: "text".to_owned(),
                    required: true,
                    description: None,
                }),
                _ => Err("Contract field name must not be empty".to_owned()),
            },
            PyVal::Dict(entries) => {
                let (mut name, mut ft, mut required, mut description) = (preset, None, true, None);
                for (k, val) in entries {
                    match k.as_str() {
                        "name" => name = Some(py_str(val, "name")?),
                        "field_type" | "type" => ft = Some(py_str(val, "field_type")?),
                        "required" if !matches!(val, PyVal::Null) => match val {
                            PyVal::Bool(b) => required = b,
                            PyVal::Null
                            | PyVal::Int(_)
                            | PyVal::Float(_)
                            | PyVal::Str(_)
                            | PyVal::Seq(_)
                            | PyVal::Dict(_) => return Err("'required' must be bool".to_owned()),
                        },
                        "description" => description = py_opt_str(val, "description")?,
                        _ => {}
                    }
                }
                let name = name
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .ok_or("Contract entry missing 'name'")?;
                Ok(ContractField {
                    name,
                    field_type: ft.unwrap_or_else(|| "text".to_owned()),
                    required,
                    description,
                })
            }
            PyVal::Null | PyVal::Bool(_) | PyVal::Int(_) | PyVal::Float(_) | PyVal::Seq(_) => {
                Err("Contract entry must be string or dict".to_owned())
            }
        }
    };
    match v {
        PyVal::Seq(items) => items.into_iter().map(|x| one(None, x)).collect(),
        PyVal::Dict(entries) => {
            if is_output && let Some((_, fv)) = entries.iter().find(|(k, _)| k == "fields") {
                let PyVal::Seq(items) = fv.clone() else {
                    return Err("'outputs.fields' must be list".to_owned());
                };
                return items.into_iter().map(|x| one(None, x)).collect();
            }
            if is_output
                && entries.iter().any(|(k, val)| k == "kind" && matches!(val, PyVal::Str(s) if matches!(s.as_str(), "any" | "text" | "code" | "data" | "verdict" | "asset" | "cards")))
                && entries.iter().all(|(k, _)| matches!(k.as_str(), "kind" | "json_schema" | "expected_files" | "check_command" | "accepted_mimes" | "placeholder_note"))
            {
                return Ok(Vec::new());
            }
            entries
                .into_iter()
                .map(|(k, val)| one(Some(k), val))
                .collect()
        }
        PyVal::Null | PyVal::Bool(_) | PyVal::Int(_) | PyVal::Float(_) | PyVal::Str(_) => {
            Err("Contract must be list or dict".to_owned())
        }
    }
}

// ─── CUSTOM PROGRAM STDOUT PARSER ───────────────────────────────────────────

/// Parses the final non-empty JSON object from custom program `stdout`, separating reserved
/// protocol metadata keys from flat user data output fields.
pub fn parse_custom_program_stdout(stdout: &str) -> Result<ParsedCustomProgramOutput, String> {
    let mut map = extract_final_json_object(stdout)?;
    let output_type = json_opt_str(map.remove("type"), "type")?;
    let (usage, reported_input_tokens, reported_output_tokens, incomplete_metrics) = match map
        .remove("usage")
        .filter(|v| !v.is_null())
    {
        None => (None, None, None, true),
        Some(Value::Object(u)) => match (
            u.get("input_tokens").and_then(Value::as_u64),
            u.get("output_tokens").and_then(Value::as_u64),
        ) {
            (Some(i), Some(o)) => (
                Some(CustomProgramUsage {
                    input_tokens: i,
                    output_tokens: o,
                }),
                Some(i),
                Some(o),
                false,
            ),
            (i, o) => (None, i, o, true),
        },
        Some(
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_),
        ) => return Err("Protocol 'usage' must be object".to_owned()),
    };
    let cost_usd = match map.remove("cost_usd").filter(|v| !v.is_null()) {
        None => None,
        Some(Value::Number(n)) => Some(n.as_f64().ok_or("Invalid 'cost_usd'")?),
        Some(
            Value::Null | Value::Bool(_) | Value::String(_) | Value::Array(_) | Value::Object(_),
        ) => return Err("Protocol 'cost_usd' must be number".to_owned()),
    };
    let tool_calls = match map.remove("tool_calls").filter(|v| !v.is_null()) {
        None => Vec::new(),
        Some(v) => serde_json::from_value(v).map_err(|e| format!("Invalid 'tool_calls': {e}"))?,
    };
    let reasoning = match map.remove("reasoning").filter(|v| !v.is_null()) {
        None => None,
        Some(Value::String(s)) => Some(s),
        Some(Value::Array(items)) => Some(
            items
                .into_iter()
                .map(|v| match v {
                    Value::String(s) => Ok(s),
                    Value::Null
                    | Value::Bool(_)
                    | Value::Number(_)
                    | Value::Array(_)
                    | Value::Object(_) => {
                        Err("Protocol 'reasoning' items must be strings".to_owned())
                    }
                })
                .collect::<Result<Vec<_>, _>>()?
                .join("\n"),
        ),
        Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_)) => {
            return Err("Protocol 'reasoning' must be string or list".to_owned());
        }
    };
    let kpis = match map.remove("kpis").filter(|v| !v.is_null()) {
        None => Vec::new(),
        Some(Value::Array(items)) => serde_json::from_value(Value::Array(items))
            .map_err(|e| format!("Invalid 'kpis': {e}"))?,
        Some(Value::Object(kmap)) => kmap
            .into_iter()
            .map(|(label, entry)| match entry {
                Value::Number(n) => Ok(CustomAgentKpi {
                    label,
                    value: n.as_f64().ok_or("Invalid KPI")?,
                    unit: None,
                }),
                Value::Object(inner) => Ok(CustomAgentKpi {
                    label,
                    value: inner
                        .get("value")
                        .and_then(Value::as_f64)
                        .ok_or("KPI missing 'value'")?,
                    unit: inner.get("unit").and_then(Value::as_str).map(str::to_owned),
                }),
                Value::Null | Value::Bool(_) | Value::String(_) | Value::Array(_) => {
                    Err("Invalid KPI entry".to_owned())
                }
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => {
            return Err("Protocol 'kpis' must be array or object".to_owned());
        }
    };
    let brief = json_opt_str(map.remove("brief"), "brief")?;
    let decisions = match map.remove("decisions").filter(|v| !v.is_null()) {
        None => Vec::new(),
        Some(Value::Array(items)) => items
            .into_iter()
            .map(|item| match item {
                Value::String(s) => Ok(s),
                Value::Number(n) => Ok(n.to_string()),
                Value::Bool(b) => Ok(b.to_string()),
                Value::Null => Err("Protocol 'decisions' must not contain null".to_owned()),
                other @ (Value::Array(_) | Value::Object(_)) => {
                    serde_json::to_string(&other).map_err(|e| format!("Invalid decision: {e}"))
                }
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Object(_),
        ) => return Err("Protocol 'decisions' must be array".to_owned()),
    };
    Ok(ParsedCustomProgramOutput {
        output_type,
        usage,
        input_tokens: reported_input_tokens.unwrap_or(0),
        output_tokens: reported_output_tokens.unwrap_or(0),
        reported_input_tokens,
        reported_output_tokens,
        cost_usd,
        tool_calls,
        reasoning,
        kpis,
        brief,
        decisions,
        incomplete_metrics,
        data: map,
    })
}

fn json_opt_str(val: Option<Value>, f: &str) -> Result<Option<String>, String> {
    match val.filter(|v| !v.is_null()) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_),
        ) => Err(format!("Field '{f}' must be string")),
    }
}

fn extract_final_json_object(stdout: &str) -> Result<Map<String, Value>, String> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Err("Custom program produced empty stdout".to_owned());
    }
    for line in trimmed.lines().rev() {
        let c = line.trim();
        if !c.is_empty()
            && let Ok(Value::Object(m)) = serde_json::from_str::<Value>(c)
        {
            return Ok(m);
        }
    }
    if let Ok(Value::Object(m)) = serde_json::from_str::<Value>(trimmed) {
        return Ok(m);
    }
    let (mut offsets, mut off) = (Vec::new(), 0usize);
    for line in trimmed.split_inclusive('\n') {
        if line.trim_start().starts_with('{') {
            offsets.push(off);
        }
        off += line.len();
    }
    for start in offsets.into_iter().rev() {
        if let Ok(Value::Object(m)) = serde_json::from_str::<Value>(&trimmed[start..]) {
            return Ok(m);
        }
    }
    Err("No valid JSON object found in custom program stdout".to_owned())
}

fn deterministic_hash_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let seeds: [u64; 4] = [
        0xcbf2_9ce4_8422_2325,
        0xaf63_bd4c_8601_b7df,
        0x517c_c1b7_2722_0a95,
        0x9e37_79b9_7f4a_7c15,
    ];
    let mut out = String::with_capacity(64);
    for (idx, &seed) in seeds.iter().enumerate() {
        let mut h = seed ^ ((bytes.len() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        for &b in bytes {
            h = (h ^ u64::from(b).wrapping_add(idx as u64))
                .wrapping_mul(0x100_0000_01b3)
                .rotate_left(13);
        }
        h = (h ^ (h >> 33)).wrapping_mul(0xff51_afd7_ed55_8ccd);
        let _ = write!(out, "{:016x}", h ^ (h >> 33));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_python_agent_declaration_with_comments_and_escapes() -> Result<(), String> {
        let src = r#"
"""Module docstring with AGENT = {} ignored."""
from google.adk.agents import Agent

# Leading comment
AGENT = {
    "name": "Market Analyst",
    "description": "Analyzes market trends\nand summarizes findings.",
    "inputs": [
        "prompt",
        {"name": "region", "type": "text", "required": False, "description": "Target geo"},
    ],
    "outputs": {
        "summary": "text",
        "confidence": {"field_type": "number", "description": "0..1 score"},
    },
    "env_names": ["CUSTOM_ENDPOINT_URL", "_INTERNAL_FLAG"],
    "timeout_secs": 120,
    "model_hint": "gemini-2.5-pro",
}

def main():
    msg = f"Dynamic f-string outside AGENT is allowed: {1 + 2}"
"#;
        let parsed = parse_python_agent_declaration(src)?;
        assert_eq!(parsed.name, "Market Analyst");
        assert_eq!(
            parsed.role,
            "Analyzes market trends\nand summarizes findings."
        );
        assert_eq!(parsed.inputs.len(), 2);
        assert_eq!(parsed.inputs[0].name, "prompt");
        assert!(parsed.inputs[0].required);
        assert_eq!(parsed.inputs[1].name, "region");
        assert!(!parsed.inputs[1].required);
        assert_eq!(parsed.outputs.len(), 2);
        assert_eq!(parsed.outputs[0].name, "summary");
        assert_eq!(parsed.outputs[1].field_type, "number");
        assert_eq!(
            parsed.env_names,
            vec![
                "CUSTOM_ENDPOINT_URL".to_owned(),
                "_INTERNAL_FLAG".to_owned()
            ]
        );
        assert_eq!(parsed.timeout_secs, Some(120));
        assert_eq!(parsed.model_hint.as_deref(), Some("gemini-2.5-pro"));
        assert_eq!(parsed.declaration_hash.len(), 64);
        assert_eq!(
            parsed.declaration_hash,
            parse_python_agent_declaration(src)?.declaration_hash
        );
        Ok(())
    }

    #[test]
    fn parses_factory_agent_style_declaration() -> Result<(), String> {
        let src = r#"
from factory_agent import emit_output, log, read_input

AGENT = {
    "name": "Example Custom Agent",
    "inputs": ["prompt", "context"],
    "outputs": {"kind": "data"},
    "env_names": ["CUSTOM_ENDPOINT_URL"],  # Variable NAMES only
}
"#;
        let parsed = parse_python_agent_declaration(src)?;
        assert_eq!(parsed.name, "Example Custom Agent");
        assert_eq!(parsed.role, "Custom Python Agent");
        assert_eq!(parsed.inputs.len(), 2);
        assert!(parsed.outputs.is_empty());
        assert_eq!(parsed.env_names, vec!["CUSTOM_ENDPOINT_URL".to_owned()]);
        Ok(())
    }

    #[test]
    fn rejects_dynamic_expressions_in_agent_declaration() {
        for bad in [
            r#"AGENT = {"name": build_name()}"#,
            r#"AGENT = {"name": f"agent_{1}"}"#,
            r#"AGENT = {"name": "a" + "b"}"#,
            r#"AGENT = {"name": os.environ["NAME"]}"#,
            r#"AGENT = {"name": "x", "inputs": [x for x in items]}"#,
            r#"def run(): pass"#,
            "AGENT = {\"name\": \"A\"}\nAGENT = {\"name\": \"B\"}\n",
        ] {
            assert!(
                parse_python_agent_declaration(bad).is_err(),
                "should reject: {bad}"
            );
        }
    }

    #[test]
    fn rejects_reserved_output_fields_and_invalid_env_names() {
        for reserved in RESERVED_PROTOCOL_KEYS {
            let src = format!(r#"AGENT = {{"name": "Bad", "outputs": {{"{reserved}": "text"}}}}"#);
            assert!(parse_python_agent_declaration(&src).is_err());
        }
        for bad_env in [
            r#"AGENT = {"name": "BadEnv", "env_names": ["ENDPOINT_URL=https://example.invalid"]}"#,
            r#"AGENT = {"name": "EmptyEnv", "env_names": [""]}"#,
            r#"AGENT = {"name": "DigitEnv", "env_names": ["1BAD"]}"#,
        ] {
            assert!(parse_python_agent_declaration(bad_env).is_err());
        }
    }

    #[test]
    fn detects_python_frameworks_ignoring_comments_and_strings() {
        assert_eq!(
            detect_python_framework("from google.adk.agents import Agent\n"),
            "ADK"
        );
        assert_eq!(detect_python_framework("import crewai\n"), "CrewAI");
        assert_eq!(
            detect_python_framework("from langgraph.graph import StateGraph\n"),
            "LangGraph"
        );
        assert_eq!(
            detect_python_framework(
                "# from crewai import Agent\n\"\"\"import langgraph\"\"\"\nimport json\n"
            ),
            "Python"
        );
    }

    #[test]
    fn parses_custom_program_stdout_and_tracks_incomplete_metrics() -> Result<(), String> {
        let complete = r#"
progress line
{"type": "result", "summary": "done", "score": 99, "usage": {"input_tokens": 120, "output_tokens": 45}, "cost_usd": 0.004, "tool_calls": [{"name": "fetch", "summary": "ok", "duration_ms": 18}], "reasoning": "checked data", "kpis": [{"label": "accuracy", "value": 0.99, "unit": "ratio"}], "brief": "All good", "decisions": ["shipped"]}
"#;
        let parsed = parse_custom_program_stdout(complete)?;
        assert!(!parsed.incomplete_metrics);
        assert_eq!(parsed.output_type.as_deref(), Some("result"));
        assert_eq!(parsed.input_tokens, 120);
        assert_eq!(parsed.output_tokens, 45);
        assert_eq!(parsed.cost_usd, Some(0.004));
        assert_eq!(parsed.tool_calls.len(), 1);
        assert_eq!(parsed.reasoning.as_deref(), Some("checked data"));
        assert_eq!(parsed.kpis.len(), 1);
        assert_eq!(parsed.brief.as_deref(), Some("All good"));
        assert_eq!(parsed.decisions, vec!["shipped".to_owned()]);
        assert_eq!(
            parsed.data.get("summary"),
            Some(&Value::String("done".to_owned()))
        );
        assert!(!parsed.data.contains_key("usage"));
        assert!(!parsed.data.contains_key("type"));

        let incomplete = parse_custom_program_stdout(r#"{"summary": "partial"}"#)?;
        assert!(incomplete.incomplete_metrics);
        assert_eq!(incomplete.usage, None);
        assert_eq!(incomplete.input_tokens, 0);
        assert_eq!(incomplete.output_tokens, 0);
        assert_eq!(
            incomplete.data.get("summary"),
            Some(&Value::String("partial".to_owned()))
        );
        assert_eq!(
            (
                incomplete.reported_input_tokens,
                incomplete.reported_output_tokens
            ),
            (None, None)
        );
        // A count the program left out is not reported, never 0 (FTR-USAGE).
        let half = parse_custom_program_stdout(r#"{"usage": {"input_tokens": 12}}"#)?;
        assert_eq!(
            (
                half.reported_input_tokens,
                half.reported_output_tokens,
                half.incomplete_metrics
            ),
            (Some(12), None, true)
        );
        Ok(())
    }

    #[test]
    fn detects_breaking_contract_diffs() -> Result<(), String> {
        let base = parse_python_agent_declaration(
            r#"
AGENT = {
    "name": "ContractAgent",
    "inputs": [{"name": "prompt", "type": "text", "required": True}],
    "outputs": {"summary": "text", "score": "number"},
}
"#,
        )?;
        let non_breaking = parse_python_agent_declaration(
            r#"
AGENT = {
    "name": "ContractAgent",
    "inputs": [
        {"name": "prompt", "type": "text", "required": True},
        {"name": "locale", "type": "text", "required": False},
    ],
    "outputs": {"summary": "text", "score": "number", "notes": "text"},
}
"#,
        )?;
        assert!(!has_breaking_contract_diff(&base, &non_breaking));

        let removed_output = parse_python_agent_declaration(
            r#"
AGENT = {
    "name": "ContractAgent",
    "inputs": [{"name": "prompt", "type": "text", "required": True}],
    "outputs": {"summary": "text"},
}
"#,
        )?;
        assert!(has_breaking_contract_diff(&base, &removed_output));

        let changed_output_type = parse_python_agent_declaration(
            r#"
AGENT = {
    "name": "ContractAgent",
    "inputs": [{"name": "prompt", "type": "text", "required": True}],
    "outputs": {"summary": "text", "score": "text"},
}
"#,
        )?;
        assert!(has_breaking_contract_diff(&base, &changed_output_type));

        let added_required_input = parse_python_agent_declaration(
            r#"
AGENT = {
    "name": "ContractAgent",
    "inputs": [
        {"name": "prompt", "type": "text", "required": True},
        {"name": "workspace", "type": "text", "required": True},
    ],
    "outputs": {"summary": "text", "score": "number"},
}
"#,
        )?;
        assert!(has_breaking_contract_diff(&base, &added_required_input));
        Ok(())
    }
}
