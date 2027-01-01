//! Pure rules of a Code node's program: what a flow may hold ([`validate_code_program`]), where
//! a named input's value comes from ([`resolve_code_inputs`]), how inputs reach the program's
//! environment ([`code_input_env`]) and how it is started ([`code_command_line`]).
//!
//! Nothing here reads a file or starts a process. An input never becomes an argument: the words
//! after the program are the flow author's fixed `args`, checked here, and the file is passed by
//! its full path, so no text can be read as an option of the launcher.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use flow_contracts::{
    CODE_INPUT_ENV_PREFIX, CONTEXT_NAME_MAX_CHARS, CodeInputDef, CodeLanguage, CodeProgramDef,
    CodeRunner, FlowValue, PortId, is_safe_relative_path, ports,
};
use serde_json::{Map, Value};

use crate::agent_profile_rules::is_valid_data_field_name;

/// The most named inputs of one Code node.
pub const CODE_INPUTS_MAX: usize = 32;
/// The most characters of an input's name.
pub const CODE_INPUT_NAME_MAX_CHARS: usize = 64;
/// The most fixed words after the program.
pub const CODE_ARGS_MAX: usize = 16;
/// The most characters of one fixed word.
pub const CODE_ARG_MAX_CHARS: usize = 512;
/// The most bytes of one input's value in the environment (what Windows holds); a longer one is
/// only on stdin.
pub const CODE_INPUT_ENV_MAX_BYTES: usize = 32 * 1024 - 1;
/// The most bytes of all inputs' values in the environment together; past it an input is only on
/// stdin.
pub const CODE_INPUT_ENV_TOTAL_MAX_BYTES: usize = 256 * 1024;

/// One thing a flow's Code node program breaks, with the sentence a person reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeProgramProblem {
    /// `code_program_path_invalid`, `code_program_empty`, `code_runner_needs_file`,
    /// `code_input_invalid` or `code_args_invalid`.
    pub code: &'static str,
    pub message: String,
}

/// At most [`CONTEXT_NAME_MAX_CHARS`] characters of `text`, for a sentence.
pub(crate) fn shown(text: &str) -> &str {
    match text.char_indices().nth(CONTEXT_NAME_MAX_CHARS) {
        Some((at, _)) => &text[..at],
        None => text,
    }
}

/// A name kept for the program's inputs (`PROMETHEON_IN_*`, any case): never one of the node's
/// `env_names`.
#[must_use]
pub fn is_code_input_env_name(name: &str) -> bool {
    (name.get(..CODE_INPUT_ENV_PREFIX.len()))
        .is_some_and(|start| start.eq_ignore_ascii_case(CODE_INPUT_ENV_PREFIX))
}

/// `[a-z][a-z0-9_]{0,63}`: the shape of a data field's name, so an input and the field of the
/// same name that a loop hands back always match.
#[must_use]
pub fn is_valid_code_input_name(name: &str) -> bool {
    name.len() <= CODE_INPUT_NAME_MAX_CHARS && is_valid_data_field_name(name)
}

/// What the fixed words break: more than [`CODE_ARGS_MAX`], one over [`CODE_ARG_MAX_CHARS`]
/// characters, a line break or NUL in one. Words are counted from 1.
fn args_problems(label: &str, args: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    if args.len() > CODE_ARGS_MAX {
        found.push(format!(
            "Code node '{label}' has more than {CODE_ARGS_MAX} fixed words"
        ));
    }
    for (at, word) in args.iter().enumerate() {
        let n = at + 1;
        if word.chars().count() > CODE_ARG_MAX_CHARS {
            found.push(format!(
                "Code node '{label}': fixed word {n} is longer than {CODE_ARG_MAX_CHARS} characters"
            ));
        }
        if word.contains(['\n', '\r', '\0']) {
            found.push(format!(
                "Code node '{label}': fixed word {n} holds a line break"
            ));
        }
    }
    found
}

/// What `program` breaks, as a flow is written: a file path that is empty, absolute, holds `..`
/// or a NUL; no file and blank `script`; `Direct` with no file; a bad or repeated input name, or
/// a 33rd input; bad fixed words. `label` names the node (its id when empty).
#[must_use]
pub fn validate_code_program(
    program: &CodeProgramDef,
    script: &str,
    label: &str,
) -> Vec<CodeProgramProblem> {
    let label = shown(label);
    let mut found = Vec::new();
    let mut push = |code: &'static str, message: String| {
        found.push(CodeProgramProblem { code, message });
    };
    match program.file.as_deref() {
        Some(file) if !is_safe_relative_path(file) => push(
            "code_program_path_invalid",
            format!(
                "Code node '{label}': the program file '{}' must be a relative path inside the project folder",
                shown(file)
            ),
        ),
        Some(_) => {}
        None => {
            if script.trim().is_empty() {
                push(
                    "code_program_empty",
                    format!("Code node '{label}' has no program: pick a file or write its text"),
                );
            }
            if program.runner == Some(CodeRunner::Direct) {
                push(
                    "code_runner_needs_file",
                    format!("Code node '{label}' starts its program by itself, so it needs a file"),
                );
            }
        }
    }
    let inputs = program.inputs.as_deref().unwrap_or(&[]);
    if inputs.len() > CODE_INPUTS_MAX {
        push(
            "code_input_invalid",
            format!("Code node '{label}' has more than {CODE_INPUTS_MAX} inputs"),
        );
    }
    let mut seen = BTreeSet::new();
    for input in inputs {
        if !is_valid_code_input_name(&input.name) {
            push(
                "code_input_invalid",
                format!(
                    "Code node '{label}': the input name '{}' must start with a small letter and hold only small letters, digits and '_', at most {CODE_INPUT_NAME_MAX_CHARS}",
                    shown(&input.name)
                ),
            );
        } else if !seen.insert(input.name.as_str()) {
            push(
                "code_input_invalid",
                format!("Code node '{label}' names the input '{}' twice", input.name),
            );
        }
    }
    for message in args_problems(label, program.args.as_deref().unwrap_or(&[])) {
        push("code_args_invalid", message);
    }
    found
}

/// An object handed on a port: a JSON object, or a text that is, as a whole, a JSON object.
fn handed_object(value: Option<&FlowValue>) -> Option<Map<String, Value>> {
    match value? {
        FlowValue::Json(Value::Object(map)) => Some(map.clone()),
        FlowValue::Text(text) => match serde_json::from_str(text.trim()) {
            Ok(Value::Object(map)) => Some(map),
            Ok(_) | Err(_) => None,
        },
        FlowValue::Json(_) | FlowValue::Asset(_) | FlowValue::Workspace(_) | FlowValue::Skip => {
            None
        }
    }
}

/// Each named input's value, first hit wins: the field of that name in what the node was
/// handed on `feedback` (in a loop, its own result of the round before), then on `prompt`, then
/// `given.<name>` (as text), then the input's fixed `value`. A `null` field counts as absent. A
/// required input with none fails the node before anything starts (`Input 'n' has no value`);
/// an optional one is left out.
///
/// # Errors
/// The sentence naming the first required input that has no value.
pub fn resolve_code_inputs(
    defs: &[CodeInputDef],
    handed: &BTreeMap<PortId, FlowValue>,
    given: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, Value>, String> {
    let feedback = handed_object(handed.get(&PortId::from(ports::HARNESS_IN_FEEDBACK)));
    let prompt = handed_object(handed.get(&PortId::from(ports::HARNESS_IN_PROMPT)));
    let field = |map: &Option<Map<String, Value>>, name: &str| {
        (map.as_ref()?.get(name)).filter(|v| !v.is_null()).cloned()
    };
    let mut named = BTreeMap::new();
    for def in defs {
        let found = field(&feedback, &def.name)
            .or_else(|| field(&prompt, &def.name))
            .or_else(|| given.get(&def.name).map(|t| Value::String(t.clone())))
            .or_else(|| def.value.clone().filter(|v| !v.is_null()));
        match found {
            Some(value) => {
                named.insert(def.name.clone(), value);
            }
            None if def.required != Some(false) => {
                return Err(format!("Input '{}' has no value", shown(&def.name)));
            }
            None => {}
        }
    }
    Ok(named)
}

/// The named inputs as environment variables, and the names left out of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CodeInputEnv {
    /// `PROMETHEON_IN_<NAME>` (the name in capitals) and its value: a text is the text itself,
    /// any other value its JSON.
    pub vars: Vec<(String, String)>,
    /// Inputs only on stdin: a value over [`CODE_INPUT_ENV_MAX_BYTES`] bytes, one holding a NUL,
    /// which no environment can carry, or one past [`CODE_INPUT_ENV_TOTAL_MAX_BYTES`] of values
    /// together (inputs in name order).
    pub left_out: Vec<String>,
}

impl CodeInputEnv {
    /// One sentence per input left out, naming it, for the node's log.
    #[must_use]
    pub fn notes(&self) -> Vec<String> {
        (self.left_out.iter())
            .map(|name| {
                format!(
                    "Input '{}' is only on stdin: the environment cannot carry its value",
                    shown(name)
                )
            })
            .collect()
    }
}

/// The environment variables of `named` ([`CodeInputEnv`]).
#[must_use]
pub fn code_input_env(named: &BTreeMap<String, Value>) -> CodeInputEnv {
    let mut env = CodeInputEnv::default();
    let mut total = 0usize;
    for (name, value) in named {
        let text = match value {
            Value::String(text) => text.clone(),
            Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::Array(_)
            | Value::Object(_) => value.to_string(),
        };
        if text.len() > CODE_INPUT_ENV_MAX_BYTES
            || text.contains('\0')
            || total + text.len() > CODE_INPUT_ENV_TOTAL_MAX_BYTES
        {
            env.left_out.push(name.clone());
        } else {
            total += text.len();
            let var = format!("{CODE_INPUT_ENV_PREFIX}{}", name.to_ascii_uppercase());
            env.vars.push((var, text));
        }
    }
    env
}

/// The system a program is started on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeHostOs {
    Unix,
    Windows,
}

impl CodeHostOs {
    /// The system this daemon runs on.
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Unix
        }
    }
}

/// What starts a program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeLauncher {
    Uv,
    Python3,
    Python,
    Node,
    Sh,
    Cmd,
    /// The file itself.
    TheFile,
}

impl CodeLauncher {
    /// The name looked up on `PATH`; `None` for the file itself. The daemon finds `uv` as it did.
    #[must_use]
    pub const fn program_name(self) -> Option<&'static str> {
        match self {
            Self::Uv => Some("uv"),
            Self::Python3 => Some("python3"),
            Self::Python => Some("python"),
            Self::Node => Some("node"),
            Self::Sh => Some("sh"),
            Self::Cmd => Some("cmd"),
            Self::TheFile => None,
        }
    }
}

/// A program's command: `launcher`, its own words, the file, then the author's fixed words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeCommandLine {
    pub launcher: CodeLauncher,
    /// The launcher's own words before the file (`run --no-project --script`, `/C`).
    pub before_file: Vec<&'static str>,
    /// The full path of the program.
    pub file: PathBuf,
    pub after_file: Vec<String>,
}

/// The runner in force: `runner`, else as before by `language` (Python through `uv`).
#[must_use]
pub const fn effective_runner(runner: Option<CodeRunner>, language: CodeLanguage) -> CodeRunner {
    match (runner, language) {
        (Some(runner), _) => runner,
        (None, CodeLanguage::Python) => CodeRunner::Uv,
        (None, CodeLanguage::Shell) => CodeRunner::Shell,
    }
}

/// The extension of the scratch file a node's own text is written to; `None` for `Direct`,
/// which needs a file.
#[must_use]
pub const fn inline_script_extension(runner: CodeRunner, os: CodeHostOs) -> Option<&'static str> {
    match (runner, os) {
        (CodeRunner::Python | CodeRunner::Uv, _) => Some("py"),
        // Not `.js`: the project's `package.json` would decide between `require` and `import`.
        (CodeRunner::Node, _) => Some("cjs"),
        (CodeRunner::Shell, CodeHostOs::Unix) => Some("sh"),
        (CodeRunner::Shell, CodeHostOs::Windows) => Some("cmd"),
        (CodeRunner::Direct, _) => None,
    }
}

/// Characters `cmd /C` reads as its own (quotes, variables, escapes, pipes and redirections).
const CMD_SPECIAL: [char; 7] = ['"', '%', '^', '&', '|', '<', '>'];

/// How `runner` starts `file` with the fixed words `args` on `os`.
///
/// # Errors
/// A sentence when `file` is not a full path (so it can never read as an option), when `args`
/// break the rules of [`validate_code_program`], when a `Shell` run on Windows would hand
/// `cmd` a character it reads as its own, or when `Direct` is asked to start a `.cmd` or
/// `.bat` file on Windows.
pub fn code_command_line(
    runner: CodeRunner,
    file: &Path,
    args: &[String],
    os: CodeHostOs,
) -> Result<CodeCommandLine, String> {
    if !file.is_absolute() {
        return Err(format!(
            "The program {} must be given by its full path",
            file.display()
        ));
    }
    if let Some(problem) = args_problems("program", args).into_iter().next() {
        return Err(problem);
    }
    let (launcher, before_file) = match (runner, os) {
        (CodeRunner::Python, CodeHostOs::Unix) => (CodeLauncher::Python3, vec![]),
        (CodeRunner::Python, CodeHostOs::Windows) => (CodeLauncher::Python, vec![]),
        (CodeRunner::Uv, _) => (CodeLauncher::Uv, vec!["run", "--no-project", "--script"]),
        (CodeRunner::Node, _) => (CodeLauncher::Node, vec![]),
        (CodeRunner::Shell, CodeHostOs::Unix) => (CodeLauncher::Sh, vec![]),
        (CodeRunner::Shell, CodeHostOs::Windows) => {
            let path = file.to_string_lossy();
            let words = std::iter::once(path.as_ref()).chain(args.iter().map(String::as_str));
            if words.into_iter().any(|w| w.contains(CMD_SPECIAL)) {
                return Err(format!(
                    "The program {} or its fixed words hold a character cmd reads as its own ({})",
                    file.display(),
                    CMD_SPECIAL.iter().collect::<String>()
                ));
            }
            (CodeLauncher::Cmd, vec!["/C"])
        }
        (CodeRunner::Direct, CodeHostOs::Windows)
            if file.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat")
            }) =>
        {
            return Err(format!(
                "The program {} is a .cmd or .bat file: start it with Shell",
                file.display()
            ));
        }
        (CodeRunner::Direct, _) => (CodeLauncher::TheFile, vec![]),
    };
    Ok(CodeCommandLine {
        launcher,
        before_file,
        file: file.to_path_buf(),
        after_file: args.to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn program(file: Option<&str>, runner: Option<CodeRunner>) -> CodeProgramDef {
        CodeProgramDef {
            file: file.map(str::to_owned),
            runner,
            args: None,
            inputs: None,
        }
    }

    fn input(name: &str, value: Option<Value>, required: Option<bool>) -> CodeInputDef {
        CodeInputDef {
            name: name.to_owned(),
            value,
            required,
        }
    }

    fn codes(found: &[CodeProgramProblem]) -> Vec<&'static str> {
        found.iter().map(|p| p.code).collect()
    }

    #[test]
    fn each_program_rule_is_refused_once_with_a_plain_sentence_naming_the_node() {
        let ok = validate_code_program(&program(Some("scripts/loop.py"), None), "", "Loop");
        assert!(ok.is_empty(), "{ok:?}");

        for bad in [
            "",
            "/etc/passwd",
            "../up.py",
            "a/../../b.py",
            "C:\\x.py",
            "a\0b.py",
        ] {
            let found = validate_code_program(&program(Some(bad), None), "", "Loop");
            assert_eq!(codes(&found), ["code_program_path_invalid"], "{bad:?}");
        }
        let found = validate_code_program(&program(Some("/etc/passwd"), None), "", "Loop");
        assert_eq!(
            found[0].message,
            "Code node 'Loop': the program file '/etc/passwd' must be a relative path inside the project folder"
        );

        let empty = validate_code_program(&program(None, Some(CodeRunner::Python)), " \n", "Loop");
        assert_eq!(codes(&empty), ["code_program_empty"]);
        assert_eq!(
            empty[0].message,
            "Code node 'Loop' has no program: pick a file or write its text"
        );
        let direct = validate_code_program(&program(None, Some(CodeRunner::Direct)), "x", "Loop");
        assert_eq!(codes(&direct), ["code_runner_needs_file"]);

        let mut named = program(Some("a.py"), None);
        named.inputs = Some(vec![
            input("n", None, None),
            input("n", None, None),
            input("Step", None, None),
            input("_n", None, None),
            input("9lives", None, None),
            input("with-dash", None, None),
            input(&"a".repeat(65), None, None),
            input(&"a".repeat(64), None, None),
        ]);
        let found = validate_code_program(&named, "", "Loop");
        assert_eq!(codes(&found), ["code_input_invalid"; 6]);
        assert_eq!(
            found[0].message,
            "Code node 'Loop' names the input 'n' twice"
        );
        assert_eq!(
            found[1].message,
            "Code node 'Loop': the input name 'Step' must start with a small letter and hold only small letters, digits and '_', at most 64"
        );
        named.inputs = Some(
            (0..33)
                .map(|i| input(&format!("in{i}"), None, None))
                .collect(),
        );
        let found = validate_code_program(&named, "", "Loop");
        assert_eq!(codes(&found), ["code_input_invalid"]);
        assert_eq!(found[0].message, "Code node 'Loop' has more than 32 inputs");

        let mut worded = program(Some("a.py"), None);
        worded.args = Some(vec![
            "--verbose".to_owned(),
            "x".repeat(513),
            "two\nlines".to_owned(),
        ]);
        let found = validate_code_program(&worded, "", "Loop");
        assert_eq!(codes(&found), ["code_args_invalid"; 2]);
        assert_eq!(
            found[1].message,
            "Code node 'Loop': fixed word 3 holds a line break"
        );
        worded.args = Some(vec!["a".to_owned(); 17]);
        assert_eq!(
            codes(&validate_code_program(&worded, "", "Loop")),
            ["code_args_invalid"]
        );
    }

    #[test]
    fn the_shared_program_cases_find_what_the_editor_finds() -> Result<(), serde_json::Error> {
        let cases: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/code-output-cases.json"
        ))?;
        for case in cases["program_cases"].as_array().into_iter().flatten() {
            let program: CodeProgramDef = serde_json::from_value(case["program"].clone())?;
            let script = case["script"].as_str().unwrap_or_default();
            let label = case["label"].as_str().unwrap_or_default();
            let found: Vec<(&str, String)> = (validate_code_program(&program, script, label))
                .into_iter()
                .map(|p| (p.code, p.message))
                .collect();
            let expected: Vec<(&str, String)> = (case["problems"].as_array().into_iter().flatten())
                .map(|p| {
                    let text = |k: &str| p[k].as_str().unwrap_or_default();
                    (text("code"), text("message").to_owned())
                })
                .collect();
            assert_eq!(found, expected, "{program:?}");
        }
        Ok(())
    }

    #[test]
    fn a_named_input_is_looked_up_on_feedback_then_prompt_then_given_then_its_fixed_value()
    -> Result<(), String> {
        let defs = [
            input("n", Some(json!(1)), None),
            input("names", None, None),
            input("times_asked", Some(json!(0)), None),
            input("topic", None, None),
            input("extra", None, Some(false)),
        ];
        let handed = BTreeMap::from([
            (
                PortId::from(ports::HARNESS_IN_FEEDBACK),
                FlowValue::Json(json!({"n": 5, "times_asked": null})),
            ),
            (
                PortId::from(ports::HARNESS_IN_PROMPT),
                // A text that is, as a whole, a JSON object is read as that object.
                FlowValue::Text(r#" {"n": 9, "names": ["pikachu"]} "#.to_owned()),
            ),
        ]);
        let given = BTreeMap::from([("topic".to_owned(), "10".to_owned())]);
        let named = resolve_code_inputs(&defs, &handed, &given)?;
        assert_eq!(
            named,
            BTreeMap::from([
                ("n".to_owned(), json!(5)),
                ("names".to_owned(), json!(["pikachu"])),
                ("times_asked".to_owned(), json!(0)),
                ("topic".to_owned(), json!("10")),
            ])
        );

        let text = BTreeMap::from([(
            PortId::from(ports::HARNESS_IN_PROMPT),
            FlowValue::Text("n: 5 is not an object".to_owned()),
        )]);
        assert_eq!(
            resolve_code_inputs(&[input("n", None, None)], &text, &BTreeMap::new()),
            Err("Input 'n' has no value".to_owned())
        );
        Ok(())
    }

    #[test]
    fn inputs_reach_the_environment_in_capitals_and_a_long_value_stays_on_stdin_only() {
        let named = BTreeMap::from([
            ("n".to_owned(), json!(10)),
            ("name".to_owned(), json!("pikachu")),
            ("names".to_owned(), json!(["a", "b"])),
            (
                "big".to_owned(),
                json!("x".repeat(CODE_INPUT_ENV_MAX_BYTES + 1)),
            ),
            ("nul".to_owned(), json!("a\0b")),
            (
                "edge".to_owned(),
                json!("x".repeat(CODE_INPUT_ENV_MAX_BYTES)),
            ),
        ]);
        let env = code_input_env(&named);
        assert_eq!(env.vars.len(), 4);
        assert_eq!(env.left_out, ["big", "nul"]);
        assert_eq!(
            env.notes()[0],
            "Input 'big' is only on stdin: the environment cannot carry its value"
        );
        // Past the total, the next inputs in name order stay on stdin only.
        let many: BTreeMap<String, Value> = (0..9)
            .map(|i| {
                (
                    format!("part{i}"),
                    json!("y".repeat(CODE_INPUT_ENV_MAX_BYTES)),
                )
            })
            .collect();
        let env = code_input_env(&many);
        assert_eq!(env.vars.len(), 8);
        assert_eq!(env.left_out, ["part8"]);
        let named: BTreeMap<String, Value> =
            (named.into_iter()).filter(|(n, _)| n != "edge").collect();
        let env = code_input_env(&named);
        assert_eq!(
            env.vars,
            [
                ("PROMETHEON_IN_N".to_owned(), "10".to_owned()),
                ("PROMETHEON_IN_NAME".to_owned(), "pikachu".to_owned()),
                ("PROMETHEON_IN_NAMES".to_owned(), r#"["a","b"]"#.to_owned()),
            ]
        );
        assert_eq!(env.left_out, ["big", "nul"]);
    }

    #[test]
    fn each_runner_starts_the_file_by_its_full_path_and_only_fixed_words_follow_it()
    -> Result<(), String> {
        let file = Path::new("/project/scripts/loop.py");
        let args = ["--rounds".to_owned(), "7".to_owned()];
        let line = |runner, os| code_command_line(runner, file, &args, os);
        let shape = |l: CodeCommandLine| (l.launcher, l.before_file, l.after_file);
        let after = args.to_vec();
        for (runner, os, launcher, before) in [
            (
                CodeRunner::Python,
                CodeHostOs::Unix,
                CodeLauncher::Python3,
                vec![],
            ),
            (
                CodeRunner::Python,
                CodeHostOs::Windows,
                CodeLauncher::Python,
                vec![],
            ),
            (
                CodeRunner::Uv,
                CodeHostOs::Unix,
                CodeLauncher::Uv,
                vec!["run", "--no-project", "--script"],
            ),
            (
                CodeRunner::Node,
                CodeHostOs::Windows,
                CodeLauncher::Node,
                vec![],
            ),
            (
                CodeRunner::Shell,
                CodeHostOs::Unix,
                CodeLauncher::Sh,
                vec![],
            ),
            (
                CodeRunner::Shell,
                CodeHostOs::Windows,
                CodeLauncher::Cmd,
                vec!["/C"],
            ),
            (
                CodeRunner::Direct,
                CodeHostOs::Unix,
                CodeLauncher::TheFile,
                vec![],
            ),
        ] {
            assert_eq!(shape(line(runner, os)?), (launcher, before, after.clone()));
        }
        assert_eq!(line(CodeRunner::Uv, CodeHostOs::Unix)?.file, file);
        assert_eq!(
            effective_runner(None, CodeLanguage::Python),
            CodeRunner::Uv,
            "a node written before runners keeps uv"
        );
        assert_eq!(
            effective_runner(None, CodeLanguage::Shell),
            CodeRunner::Shell
        );
        assert_eq!(
            inline_script_extension(CodeRunner::Node, CodeHostOs::Unix),
            Some("cjs")
        );
        assert_eq!(
            inline_script_extension(CodeRunner::Direct, CodeHostOs::Unix),
            None
        );

        // A file that is not a full path could read as an option (`-c`): refused.
        for relative in ["-c", "loop.py"] {
            let refused = code_command_line(
                CodeRunner::Python,
                Path::new(relative),
                &[],
                CodeHostOs::Unix,
            );
            assert!(refused.is_err(), "{relative}");
        }
        let bad_word = ["a\nb".to_owned()];
        assert!(code_command_line(CodeRunner::Node, file, &bad_word, CodeHostOs::Unix).is_err());
        let special = ["50%".to_owned()];
        assert!(code_command_line(CodeRunner::Shell, file, &special, CodeHostOs::Windows).is_err());
        assert!(code_command_line(CodeRunner::Shell, file, &special, CodeHostOs::Unix).is_ok());
        let batch = Path::new("/project/run.BAT");
        assert_eq!(
            code_command_line(CodeRunner::Direct, batch, &[], CodeHostOs::Windows),
            Err(
                "The program /project/run.BAT is a .cmd or .bat file: start it with Shell"
                    .to_owned()
            )
        );
        Ok(())
    }
}
