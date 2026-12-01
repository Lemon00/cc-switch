//! Update checks prepare immutable remote hashes before acquiring the local
//! Skills lock. Blocking workers own extracted trees and the entire commit.

use super::*;

struct Candidate {
    observed: InstalledSkill,
    remote_hash: String,
    legacy_hash_matches: bool,
}

impl SkillService {
    pub async fn check_updates_report(&self, db: &Arc<Database>) -> Result<SkillUpdateCheckResult> {
        let database = Arc::clone(db);
        let skills =
            tokio::task::spawn_blocking(move || database.get_all_installed_skills()).await??;
        let mut groups: HashMap<(String, String, String), Vec<InstalledSkill>> = HashMap::new();
        for skill in skills.into_values() {
            let (Some(owner), Some(name)) = (&skill.repo_owner, &skill.repo_name) else {
                continue;
            };
            groups
                .entry((
                    owner.clone(),
                    name.clone(),
                    skill.repo_branch.clone().unwrap_or_else(|| "main".into()),
                ))
                .or_default()
                .push(skill);
        }
        let mut result = SkillUpdateCheckResult {
            updates: Vec::new(),
            failures: Vec::new(),
        };
        for ((owner, name, branch), skills) in groups {
            let repo = SkillRepo {
                owner,
                name,
                branch,
                enabled: true,
            };
            let (directory, _) = match self.download_repo_bounded(&repo).await {
                Ok(download) => download,
                Err(error) => {
                    result
                        .failures
                        .push(Self::repo_failure(&repo, error.to_string()));
                    continue;
                }
            };
            let database = Arc::clone(db);
            let (updates, failure) = tokio::task::spawn_blocking(move || {
                let (candidates, failure) =
                    Self::prepare_update_candidates(&directory, &repo, skills);
                // No remote traversal, hashing or downloaded tree remains under this lock.
                drop(directory);
                let _guard = skill_state_write_guard();
                let updates =
                    Self::compare_update_candidates(&database, &Self::get_ssot_dir()?, candidates)?;
                Ok::<_, anyhow::Error>((updates, failure))
            })
            .await??;
            result.updates.extend(updates);
            result.failures.extend(failure);
        }
        result.updates.sort_by(|a, b| a.id.cmp(&b.id));
        result
            .failures
            .sort_by(|a, b| (&a.owner, &a.name, &a.branch).cmp(&(&b.owner, &b.name, &b.branch)));
        Ok(result)
    }

    fn prepare_update_candidates(
        directory: &tempfile::TempDir,
        repo: &SkillRepo,
        skills: Vec<InstalledSkill>,
    ) -> (Vec<Candidate>, Option<SkillRepoFailure>) {
        let root = directory.path();
        let mut remote = Vec::new();
        let failure = Self::scan_dir_recursive(root, root, repo, &mut remote)
            .err()
            .map(|error| Self::repo_failure(repo, error.to_string()));
        let candidates = skills
            .into_iter()
            .filter_map(|skill| {
                let found = Self::find_remote_skill_for_install(
                    &remote,
                    &skill.directory,
                    skill.readme_url.as_deref(),
                )?;
                let source = Self::resolve_skill_source_dir(root, &found.directory)?;
                let remote_hash = match Self::compute_dir_hash(&source) {
                    Ok(hash) => hash,
                    Err(error) => {
                        log::warn!("计算远程哈希失败 {}: {error}", skill.id);
                        return None;
                    }
                };
                let legacy_hash_matches = skill.content_hash.as_ref().is_some_and(|hash| {
                    hash != &remote_hash && Self::is_legacy_hash_of(hash, &source)
                });
                Some(Candidate {
                    observed: skill,
                    remote_hash,
                    legacy_hash_matches,
                })
            })
            .collect();
        (candidates, failure)
    }

    /// Caller owns the Skills write guard. Revalidate the download-time snapshot
    /// with one DB read per repository, preserving concurrent toggles/updates/removals.
    fn compare_update_candidates(
        db: &Database,
        root: &Path,
        candidates: Vec<Candidate>,
    ) -> Result<Vec<SkillUpdateInfo>> {
        let ids: Vec<_> = candidates
            .iter()
            .map(|candidate| candidate.observed.id.as_str())
            .collect();
        let current = db.get_installed_skills_by_ids(&ids)?;
        let mut updates = Vec::new();
        for candidate in candidates {
            let skill = candidate.observed;
            let Some(now) = current.get(&skill.id) else {
                continue;
            };
            if now.installed_at != skill.installed_at
                || now.directory != skill.directory
                || now.repo_owner != skill.repo_owner
                || now.repo_name != skill.repo_name
                || now.repo_branch != skill.repo_branch
                || now.content_hash != skill.content_hash
                || now.updated_at != skill.updated_at
                || now.readme_url != skill.readme_url
            {
                continue;
            }
            let local_hash = match Self::local_hash_for_update_check(
                root,
                &skill.directory,
                skill.content_hash.as_deref(),
            ) {
                Some((hash, fresh)) => {
                    if fresh {
                        db.update_skill_hash(&skill.id, &hash, skill.updated_at)?;
                    }
                    if !fresh && candidate.legacy_hash_matches {
                        db.update_skill_hash(&skill.id, &candidate.remote_hash, skill.updated_at)?;
                        Some(candidate.remote_hash.clone())
                    } else {
                        Some(hash)
                    }
                }
                None => None,
            };
            if local_hash.as_deref() != Some(&candidate.remote_hash) {
                updates.push(SkillUpdateInfo {
                    id: skill.id,
                    name: now.name.clone(),
                    current_hash: local_hash,
                    remote_hash: candidate.remote_hash,
                });
            }
        }
        Ok(updates)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill() -> InstalledSkill {
        InstalledSkill {
            id: "owner/repo:skill".into(),
            name: "original".into(),
            description: None,
            directory: "skill".into(),
            repo_owner: Some("owner".into()),
            repo_name: Some("repo".into()),
            repo_branch: Some("main".into()),
            readme_url: None,
            apps: SkillApps::only(&AppType::Claude),
            installed_at: 1,
            content_hash: Some("old".into()),
            updated_at: 0,
        }
    }

    fn candidate(observed: &InstalledSkill) -> Candidate {
        Candidate {
            observed: observed.clone(),
            remote_hash: "new".into(),
            legacy_hash_matches: false,
        }
    }

    #[test]
    fn delayed_update_check_never_revives_removed_or_replaced_installations() {
        let db = Database::memory().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let original = skill();
        db.save_skill(&original).unwrap();
        db.delete_skill(&original.id).unwrap();
        assert!(SkillService::compare_update_candidates(
            &db,
            directory.path(),
            vec![candidate(&original)]
        )
        .unwrap()
        .is_empty());
        assert!(db.get_installed_skill(&original.id).unwrap().is_none());

        for changed in 0..5 {
            let mut replacement = original.clone();
            match changed {
                0 => replacement.installed_at += 1,
                1 => replacement.content_hash = Some("updated".into()),
                2 => replacement.repo_branch = Some("next".into()),
                3 => replacement.updated_at += 1,
                _ => replacement.readme_url = Some("https://example.com/new".into()),
            }
            db.save_skill(&replacement).unwrap();
            assert!(SkillService::compare_update_candidates(
                &db,
                directory.path(),
                vec![candidate(&original)]
            )
            .unwrap()
            .is_empty());
            assert_eq!(
                db.get_installed_skill(&original.id)
                    .unwrap()
                    .unwrap()
                    .content_hash,
                replacement.content_hash
            );
        }
    }

    #[test]
    fn update_check_preserves_concurrent_app_toggles_and_uses_current_name() {
        let db = Database::memory().unwrap();
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir(directory.path().join("skill")).unwrap();
        let original = skill();
        let mut current = original.clone();
        current.name = "renamed".into();
        current.apps = SkillApps::only(&AppType::Codex);
        db.save_skill(&current).unwrap();
        let updates = SkillService::compare_update_candidates(
            &db,
            directory.path(),
            vec![candidate(&original)],
        )
        .unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].name, "renamed");
        assert_eq!(
            db.get_installed_skill(&original.id).unwrap().unwrap().apps,
            current.apps
        );
    }
}
