//! Project roots used to authorize local images. Cache only metadata whose
//! complete dependency is the validated source; canonicalize roots on every use.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use super::cache::{source_fingerprint, source_lock, CacheKey, Fingerprint};
use super::content::{SourceLocation, ValidatedSource};
use super::providers::{agy, claude, codex, dsh, opencode};

const MAX_ENTRIES: usize = 128;
const MAX_BYTES: usize = 256 * 1024;

struct Entry {
    key: CacheKey,
    version: Fingerprint,
    project: Option<String>,
}

impl Entry {
    fn bytes(&self) -> usize {
        self.key.0.len() + self.key.1.len() + self.project.as_ref().map_or(0, String::len)
    }
}

static CACHE: LazyLock<Mutex<VecDeque<Entry>>> = LazyLock::new(Default::default);

pub(super) fn invalidate(provider: &str, source: &str) {
    CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|entry| entry.key.0 != provider || entry.key.1 != source);
}

pub(super) fn get(source: &ValidatedSource) -> Option<PathBuf> {
    let key = (source.provider_id.clone(), source.raw.clone());
    let lock = source_lock(&key);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    // OpenCode and Agy also store project metadata outside the transcript.
    // Do not authorize from a cache that cannot observe those dependencies.
    let cacheable = matches!(source.provider_id.as_str(), "claude" | "codex" | "dsh");
    let before = source_fingerprint(source).ok()?;
    if cacheable {
        let hit = {
            let mut entries = CACHE.lock().unwrap_or_else(|e| e.into_inner());
            entries
                .iter()
                .position(|entry| entry.key == key)
                .and_then(|index| entries.remove(index))
                .filter(|entry| entry.version == before)
                .map(|entry| {
                    let project = entry.project.clone();
                    entries.push_back(entry);
                    project
                })
        };
        if let Some(project) = hit {
            return canonical_project(project.as_deref());
        }
    }
    let project = read_project(source).ok()?;
    // A changed source must not grant access using a root from an earlier read.
    if source_fingerprint(source).ok() != Some(before) {
        return None;
    }
    if cacheable {
        let mut entries = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|entry| entry.key != key);
        let entry = Entry {
            key,
            version: before,
            project: project.clone(),
        };
        if entry.bytes() <= MAX_BYTES {
            entries.push_back(entry);
            let mut bytes: usize = entries.iter().map(Entry::bytes).sum();
            while entries.len() > MAX_ENTRIES || bytes > MAX_BYTES {
                if let Some(entry) = entries.pop_front() {
                    bytes -= entry.bytes();
                }
            }
        }
    }
    canonical_project(project.as_deref())
}

fn canonical_project(project: Option<&str>) -> Option<PathBuf> {
    let dir = Path::new(project?).canonicalize().ok()?;
    dir.parent()?; // Never authorize the entire filesystem.
    dir.is_dir().then_some(dir)
}

fn read_project(source: &ValidatedSource) -> Result<Option<String>, String> {
    if let SourceLocation::Path { path, .. } = &source.location {
        match source.provider_id.as_str() {
            "claude" => return claude::project_dir(path),
            "codex" => return codex::project_dir(path),
            "dsh" => return dsh::project_dir(path),
            _ => {}
        }
    }
    let sessions = match source.provider_id.as_str() {
        "opencode" => opencode::scan_sessions(),
        "agy" => agy::scan_sessions(),
        _ => return Ok(None),
    };
    Ok(sessions
        .into_iter()
        .find(|meta| {
            let Some(path) = meta.source_path.as_deref() else {
                return false;
            };
            if path == source.raw {
                return true;
            }
            match &source.location {
                SourceLocation::Path {
                    path: validated, ..
                } => Path::new(path).canonicalize().ok().as_ref() == Some(validated),
                SourceLocation::Sqlite { db, session_id } => opencode::parse_sqlite_source(path)
                    .is_some_and(|(path, id)| {
                        id == *session_id && path.canonicalize().ok().as_ref() == Some(db)
                    }),
            }
        })
        .and_then(|meta| meta.project_dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_changes_revoke_old_roots_without_scanning_other_sessions() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        let file = temp.path().join("session.jsonl");
        let write = |project: &Path, extra: &str| {
            std::fs::write(
                &file,
                format!(
                    "{}\n{extra}",
                    serde_json::json!({
                        "sessionId": "test", "type": "user", "cwd": project,
                        "message": {"role": "user", "content": "hello"}
                    })
                ),
            )
            .unwrap();
        };
        write(&first, "");
        let source = ValidatedSource {
            provider_id: "claude".into(),
            raw: file.to_string_lossy().into_owned(),
            location: SourceLocation::Path {
                path: file.clone(),
                root: temp.path().into(),
            },
        };
        assert_eq!(get(&source), first.canonicalize().ok());
        write(&second, "\n");
        assert_eq!(get(&source), second.canonicalize().ok());
        std::fs::remove_file(&file).unwrap();
        assert_eq!(get(&source), None);
    }

    #[test]
    fn projects_are_recanonicalized_and_root_is_rejected() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_string_lossy();
        assert!(canonical_project(Some(&dir)).is_some());
        let root = temp.path().ancestors().last().unwrap().to_string_lossy();
        assert_eq!(canonical_project(Some(&root)), None);
        assert_eq!(canonical_project(None), None);
        let file = temp.path().join("not-a-project");
        std::fs::write(&file, "file").unwrap();
        assert_eq!(canonical_project(file.to_str()), None);
    }
}
