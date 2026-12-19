//! Shared by the daemon's integration tests (`mod support;`).

use std::{path::PathBuf, sync::OnceLock};

/// The fixed commit identity of every test daemon.
pub const TEST_GIT_CONFIG: &str =
    "[user]\n\tname = Prometheon Test\n\temail = test@prometheon.invalid\n";

/// A sandbox global Git config holding [`TEST_GIT_CONFIG`], for
/// `DaemonConfig::git_config_global`, so no test reads the developer's own Git identity. One per
/// test process.
/// Panics when the sandbox cannot be written: a test must never fall back to the developer's
/// own Git configuration. Always `Some`, for the `Option` field.
#[must_use]
pub fn test_git_config() -> Option<PathBuf> {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    let path = PATH.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("prometheon-test-git-{}", std::process::id()));
        let file = dir.join(".gitconfig");
        if let Err(err) =
            std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&file, TEST_GIT_CONFIG))
        {
            panic!(
                "cannot write the sandbox Git config {}: {err}",
                file.display()
            );
        }
        file
    });
    Some(path.clone())
}
