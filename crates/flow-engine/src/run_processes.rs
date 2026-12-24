//! The kind of a watched process (FTR-INSIDE), told from its program name alone.
//!
//! The process watch keeps a program's name and nothing of its command line: no argument and
//! no value of its environment is read, kept or sent (hard constraint 2). A kind that only the
//! arguments could tell (tests against a build under one runner) falls to the kind the name
//! allows, else [`ProcessKind::Program`].

use flow_contracts::{PROCESS_COMMAND_MAX_CHARS, ProcessKind};

use crate::orphan_reaper::command_basename;

/// One row of a table of kinds: a kind and the program names that are of it, in lower case,
/// without a folder or a Windows extension.
pub type ProcessKindRow<'a> = (ProcessKind, &'a [&'a str]);

/// The kinds every policy knows. A policy's own rows are read before these.
pub const DEFAULT_PROCESS_KINDS: &[ProcessKindRow<'static>] = &[
    (
        ProcessKind::Shell,
        &[
            "sh",
            "bash",
            "zsh",
            "fish",
            "dash",
            "ksh",
            "tcsh",
            "csh",
            "nu",
            "pwsh",
            "powershell",
            "cmd",
        ],
    ),
    (
        ProcessKind::Git,
        &["git", "git-lfs", "git-remote-http", "git-remote-https"],
    ),
    (
        ProcessKind::Tests,
        &[
            "pytest",
            "jest",
            "vitest",
            "mocha",
            "rspec",
            "phpunit",
            "ctest",
            "cargo-nextest",
        ],
    ),
    (
        ProcessKind::PackageManager,
        &[
            "npm", "npx", "pnpm", "yarn", "pip", "pip3", "uv", "uvx", "poetry", "gem", "bundle",
            "composer", "brew",
        ],
    ),
    (
        ProcessKind::Build,
        &[
            "cargo",
            "rustc",
            "make",
            "cmake",
            "ninja",
            "cc",
            "c++",
            "gcc",
            "g++",
            "clang",
            "clang++",
            "go",
            "tsc",
            "javac",
            "gradle",
            "mvn",
            "msbuild",
            "xcodebuild",
            "swiftc",
            "esbuild",
            "webpack",
        ],
    ),
    (
        ProcessKind::Server,
        &[
            "nginx",
            "httpd",
            "caddy",
            "postgres",
            "mysqld",
            "redis-server",
            "mongod",
            "uvicorn",
            "gunicorn",
        ],
    ),
];

/// The extensions a Windows program name may carry; the name is read without them.
const WINDOWS_PROGRAM_EXTENSIONS: &[&str] = &[".exe", ".cmd", ".bat", ".com"];

/// Pure. The kind of a process and the text kept for it, from `program` (its name as the OS
/// gives it, maybe with a folder) and `is_run_cli` (it is the run's own CLI, which is always
/// [`ProcessKind::Cli`]). The text kept is the program's name with its control characters
/// removed, without its folder or Windows extension, at most [`PROCESS_COMMAND_MAX_CHARS`]
/// characters. `kinds` are the policy's own rows, read before [`DEFAULT_PROCESS_KINDS`] and
/// matched without regard to case; a name no row holds is a [`ProcessKind::Program`].
#[must_use]
pub fn describe_process(
    program: &str,
    is_run_cli: bool,
    kinds: &[ProcessKindRow<'_>],
) -> (ProcessKind, String) {
    let name = program_name(program);
    let kind = if is_run_cli {
        ProcessKind::Cli
    } else {
        kinds
            .iter()
            .chain(DEFAULT_PROCESS_KINDS)
            .find(|(_, names)| names.iter().any(|known| known.eq_ignore_ascii_case(&name)))
            .map_or(ProcessKind::Program, |(kind, _)| *kind)
    };
    (kind, name)
}

fn program_name(program: &str) -> String {
    let printable: String = program.chars().filter(|c| !c.is_control()).collect();
    let base = command_basename(&printable).unwrap_or_default();
    let bare = WINDOWS_PROGRAM_EXTENSIONS
        .iter()
        .find_map(|extension| without_extension(base, extension))
        .unwrap_or(base);
    bare.chars().take(PROCESS_COMMAND_MAX_CHARS).collect()
}

fn without_extension<'a>(name: &'a str, extension: &str) -> Option<&'a str> {
    let stem = name.get(..name.len().checked_sub(extension.len())?)?;
    let tail = name.get(stem.len()..)?;
    (!stem.is_empty() && tail.eq_ignore_ascii_case(extension)).then_some(stem)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind_of(program: &str) -> (ProcessKind, String) {
        describe_process(program, false, &[])
    }

    #[test]
    fn every_default_row_gives_its_kind_and_keeps_the_name_only() {
        for (kind, names) in DEFAULT_PROCESS_KINDS {
            for name in *names {
                assert_eq!(kind_of(name), (*kind, (*name).to_owned()), "{name}");
            }
        }
    }

    #[test]
    fn the_run_cli_is_cli_whatever_its_name() {
        assert_eq!(
            describe_process("git", true, &[]),
            (ProcessKind::Cli, "git".to_owned())
        );
        assert_eq!(
            describe_process("/opt/bin/some-cli", true, &[]),
            (ProcessKind::Cli, "some-cli".to_owned())
        );
    }

    #[test]
    fn a_name_no_row_holds_is_a_program() {
        assert_eq!(
            kind_of("my-own-tool"),
            (ProcessKind::Program, "my-own-tool".to_owned())
        );
    }

    #[test]
    fn a_kind_only_arguments_could_tell_falls_to_what_the_name_allows() {
        // `cargo test` and `go test` run tests; the name alone says a build.
        assert_eq!(kind_of("cargo").0, ProcessKind::Build);
        assert_eq!(kind_of("go").0, ProcessKind::Build);
        // A runtime may run tests, a server or anything: the name says no more than a program.
        assert_eq!(kind_of("node").0, ProcessKind::Program);
        assert_eq!(kind_of("python3").0, ProcessKind::Program);
    }

    #[test]
    fn a_folder_a_windows_extension_and_case_are_read_as_the_bare_name() {
        let cases = [
            ("/usr/bin/node", ProcessKind::Program, "node"),
            ("C:\\Tools\\node.exe", ProcessKind::Program, "node"),
            (
                "C:\\Program Files\\Git\\cmd\\GIT.EXE",
                ProcessKind::Git,
                "GIT",
            ),
            ("/opt/homebrew/bin/cargo", ProcessKind::Build, "cargo"),
            ("npm.cmd", ProcessKind::PackageManager, "npm"),
            ("Bash", ProcessKind::Shell, "Bash"),
            ("PYTEST", ProcessKind::Tests, "PYTEST"),
            (".exe", ProcessKind::Program, ".exe"),
        ];
        for (program, kind, kept) in cases {
            assert_eq!(kind_of(program), (kind, kept.to_owned()), "{program}");
        }
    }

    #[test]
    fn an_empty_name_keeps_nothing() {
        for program in ["", "   ", "/", "\\\\", ".."] {
            assert_eq!(
                kind_of(program),
                (ProcessKind::Program, String::new()),
                "{program}"
            );
        }
        assert_eq!(
            describe_process("", true, &[]),
            (ProcessKind::Cli, String::new())
        );
    }

    #[test]
    fn a_name_over_the_bound_is_cut_at_a_character() {
        let (kind, kept) = kind_of(&"é".repeat(PROCESS_COMMAND_MAX_CHARS + 100));
        assert_eq!(kind, ProcessKind::Program);
        assert_eq!(kept, "é".repeat(PROCESS_COMMAND_MAX_CHARS));
    }

    #[test]
    fn control_characters_are_removed() {
        assert_eq!(kind_of("gi\u{0}t\n"), (ProcessKind::Git, "git".to_owned()));
        assert_eq!(
            kind_of("ba\tsh\r\u{1b}\u{7f}"),
            (ProcessKind::Shell, "bash".to_owned())
        );
    }

    #[test]
    fn the_policy_rows_win_over_the_default() {
        let own: &[ProcessKindRow<'_>] = &[
            (ProcessKind::Tests, &["cargo"]),
            (ProcessKind::ToolServer, &["tool-server"]),
        ];
        assert_eq!(describe_process("cargo", false, own).0, ProcessKind::Tests);
        assert_eq!(
            describe_process("/bin/Tool-Server.exe", false, own),
            (ProcessKind::ToolServer, "Tool-Server".to_owned())
        );
        assert_eq!(describe_process("git", false, own).0, ProcessKind::Git);
        assert_eq!(describe_process("cargo", true, own).0, ProcessKind::Cli);
    }
}
