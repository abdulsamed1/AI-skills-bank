use std::path::PathBuf;

/// Expand `~` to the user's home directory.
pub fn expand_home(path: &str) -> PathBuf {
    if path.starts_with("~/") || path == "~" {
        if let Some(home_dir) = home::home_dir() {
            if path == "~" {
                return home_dir;
            }
            return home_dir.join(&path[2..]);
        }
    }
    PathBuf::from(path)
}

/// Get the default destination path: `~/.agent/skills/`
pub fn get_default_destination() -> PathBuf {
    expand_home("~/.agent/skills")
}

/// Get the skills-bank cache directory.
///
/// Resolution order:
/// 1. `$SKILLS_BANK_CACHE_DIR` (with `~` expanded)
/// 2. `$XDG_CACHE_HOME/skills-bank`
/// 3. `~/.cache/skills-bank`
pub fn skills_bank_cache_dir() -> PathBuf {
    if let Ok(val) = std::env::var("SKILLS_BANK_CACHE_DIR") {
        if !val.trim().is_empty() {
            return expand_home(&val);
        }
    }
    if let Ok(val) = std::env::var("XDG_CACHE_HOME") {
        if !val.trim().is_empty() {
            return expand_home(&val).join("skills-bank");
        }
    }
    expand_home("~/.cache/skills-bank")
}
