use crate::components::manifest::validate_repo_name;
use crate::error::SkillManageError;
use crate::utils::atomicity::write_file_atomic;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const PIN_LOCK_FILE_NAME: &str = ".skills-bank.lock.json";

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PinnedRepo {
    pub name: String,
    pub url: String,
    pub branch: Option<String>,
    pub sha: String,
    pub partial: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PinLock {
    pub version: u32,
    pub repos: BTreeMap<String, PinnedRepo>,
}

impl Default for PinLock {
    fn default() -> Self {
        Self {
            version: 1,
            repos: BTreeMap::new(),
        }
    }
}

impl PinLock {
    pub fn load(project_root: &Path) -> Result<Self, SkillManageError> {
        let path = project_root.join(PIN_LOCK_FILE_NAME);
        if !path.exists() {
            return Err(SkillManageError::ConfigError(format!(
                "No pin lock found at {}. Run 'skills-bank fetch' first.",
                path.display()
            )));
        }
        let content = std::fs::read_to_string(&path)?;
        let lock: Self = serde_json::from_str(&content).map_err(|e| {
            SkillManageError::ConfigError(format!(
                "Failed to parse pin lock at {}: {}",
                path.display(),
                e
            ))
        })?;
        // Ingestion boundary: a tampered/crafted lock must not be able to
        // smuggle a traversal repo name (`..`, `a/b`) into cache paths that
        // later feed destructive cleanup.
        for (key, repo) in &lock.repos {
            validate_repo_name(key).map_err(|_| {
                SkillManageError::ConfigError(format!(
                    "Invalid repository name '{key}' in pin lock at {}",
                    path.display()
                ))
            })?;
            validate_repo_name(&repo.name).map_err(|_| {
                SkillManageError::ConfigError(format!(
                    "Invalid repository name '{}' in pin lock at {}",
                    repo.name,
                    path.display()
                ))
            })?;
        }
        Ok(lock)
    }

    pub fn save(&self, project_root: &Path) -> Result<(), SkillManageError> {
        let data = serde_json::to_string_pretty(self)
            .map_err(|e| SkillManageError::ConfigError(format!("Failed to serialize JSON: {}", e)))?;
        write_file_atomic(&project_root.join(PIN_LOCK_FILE_NAME), data.as_bytes())
    }

    pub fn get(&self, repo: &str) -> Option<&PinnedRepo> {
        self.repos.get(repo)
    }

    pub fn upsert(&mut self, repo: PinnedRepo) -> Result<(), SkillManageError> {
        validate_repo_name(&repo.name).map_err(|_| {
            SkillManageError::ConfigError(format!(
                "invalid repository name '{}': must be a single path segment (no '/', '\\', '.' or '..')",
                repo.name
            ))
        })?;
        let name = repo.name.clone();
        self.repos.insert(name, repo);
        Ok(())
    }
}
