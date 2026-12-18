//! Shared by the daemon's integration tests (`mod support;`).

use std::{path::PathBuf, sync::OnceLock};

/// The fixed commit identity of every test daemon.
pub const TEST_GIT_CONFIG: &str =
    "[user]\n\tname = Prometheon Test\n\temail = test@prometheon.invalid\n";

/// A sandbox global Git config holding [`TEST_GIT_CONFIG`], for
/// `DaemonConfig::git_config_global`, so no test reads the developer's own Git identity. One per
/// test process.
#[must_use]
pub fn test_git_config() -> Option<PathBuf> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("prometheon-test-git-{}", std::process::id()));
        let file = dir.join(".gitconfig");
        std::fs::create_dir_all(&dir).ok()?;
        std::fs::write(&file, TEST_GIT_CONFIG).ok()?;
        Some(file)
    })
    .clone()
}
