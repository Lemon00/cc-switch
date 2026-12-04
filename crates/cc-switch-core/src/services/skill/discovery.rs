//! Repository discovery and its bounded in-memory cache. Installation and storage
//! commits stay in the Skills service.

use super::*;
use futures::{stream, StreamExt};
use std::sync::Weak;
use std::time::Instant;

pub(super) const DISCOVERY_CONCURRENCY: usize = 3;
const DISCOVERY_CACHE_TTL: Duration = Duration::from_secs(10 * 60);
const DISCOVERY_CACHE_MAX_REPOS: usize = 64;
// Approximate retained payload, including String contents and Skill structs.
const DISCOVERY_CACHE_MAX_BYTES: usize = 16 * 1024 * 1024;
type RepoCacheKey = (String, String, String);

struct CachedRepo {
    started_at: Instant,
    skills: Vec<DiscoverableSkill>,
    bytes: usize,
}

#[derive(Default)]
pub(super) struct DiscoveryCache {
    entries: HashMap<RepoCacheKey, CachedRepo>,
    bytes: usize,
    in_flight: HashMap<RepoCacheKey, Weak<tokio::sync::Mutex<()>>>,
}

impl DiscoveryCache {
    fn repo_lock(&mut self, key: &RepoCacheKey) -> Arc<tokio::sync::Mutex<()>> {
        // Weak entries do not retain completed operations or an ever-growing
        // history of repository names. Waiting callers keep their lock alive.
        self.in_flight.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = self.in_flight.get(key).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        self.in_flight.insert(key.clone(), Arc::downgrade(&lock));
        lock
    }

    fn prune(&mut self, now: Instant) {
        self.entries.retain(|_, entry| {
            now.saturating_duration_since(entry.started_at) < DISCOVERY_CACHE_TTL
        });
        self.bytes = self.entries.values().map(|entry| entry.bytes).sum();
    }

    fn get(&mut self, key: &RepoCacheKey, now: Instant) -> Option<Vec<DiscoverableSkill>> {
        self.prune(now);
        self.entries.get(key).map(|entry| entry.skills.clone())
    }

    fn insert(
        &mut self,
        key: RepoCacheKey,
        started_at: Instant,
        skills: &[DiscoverableSkill],
        now: Instant,
    ) {
        self.prune(now);
        if now.saturating_duration_since(started_at) >= DISCOVERY_CACHE_TTL
            || self
                .entries
                .get(&key)
                .is_some_and(|entry| entry.started_at > started_at)
        {
            return;
        }
        let bytes = key.0.len()
            + key.1.len()
            + key.2.len()
            + std::mem::size_of_val(skills)
            + skills
                .iter()
                .map(|skill| {
                    skill.key.len()
                        + skill.name.len()
                        + skill.description.len()
                        + skill.directory.len()
                        + skill.repo_owner.len()
                        + skill.repo_name.len()
                        + skill.repo_branch.len()
                        + skill.readme_url.as_ref().map_or(0, String::len)
                })
                .sum::<usize>();
        if let Some(previous) = self.entries.remove(&key) {
            self.bytes -= previous.bytes;
        }
        // Return oversized results to the caller, but do not retain a second copy.
        if bytes > DISCOVERY_CACHE_MAX_BYTES {
            return;
        }
        while self.entries.len() >= DISCOVERY_CACHE_MAX_REPOS
            || self.bytes + bytes > DISCOVERY_CACHE_MAX_BYTES
        {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.started_at)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(evicted) = self.entries.remove(&oldest) {
                self.bytes -= evicted.bytes;
            }
        }
        self.entries.insert(
            key,
            CachedRepo {
                started_at,
                skills: skills.to_vec(),
                bytes,
            },
        );
        self.bytes += bytes;
    }
}

impl SkillService {
    // ========== 发现功能（保留原有逻辑）==========

    /// 列出所有可发现的技能（从仓库获取）
    pub async fn discover_available(
        &self,
        repos: Vec<SkillRepo>,
    ) -> Result<Vec<DiscoverableSkill>> {
        Ok(self.discover_available_report(repos, false).await?.skills)
    }

    /// 发现可安装的 Skill，并逐仓库报告没读到的仓库（停用的仓库不读也不报）。
    ///
    /// `force_refresh` 为 false 时，有效期内的仓库直接用缓存，不重新下载。
    pub async fn discover_available_report(
        &self,
        repos: Vec<SkillRepo>,
        force_refresh: bool,
    ) -> Result<SkillDiscoveryResult> {
        let mut skills = Vec::new();
        let mut failures = Vec::new();

        // 仅使用启用的仓库
        let enabled_repos: Vec<SkillRepo> = repos.into_iter().filter(|repo| repo.enabled).collect();

        let fetch_tasks = enabled_repos.into_iter().map(|repo| async move {
            let result = self.fetch_repo_skills_cached(&repo, force_refresh).await;
            (repo, result)
        });

        // Limit both active futures in a full discovery and overlapping calls
        // through the shared service. Keep repository failure ordering stable.
        let results: Vec<_> = stream::iter(fetch_tasks)
            .buffered(DISCOVERY_CONCURRENCY)
            .collect()
            .await;

        for (repo, result) in results {
            match result {
                Ok(repo_skills) => skills.extend(repo_skills),
                Err(e) => {
                    log::warn!("获取仓库 {}/{} 技能失败: {}", repo.owner, repo.name, e);
                    failures.push(Self::repo_failure(&repo, e.to_string()));
                }
            }
        }

        // 去重并排序
        Self::deduplicate_discoverable_skills(&mut skills);
        skills.sort_by_key(|skill| skill.name.to_lowercase());

        Ok(SkillDiscoveryResult { skills, failures })
    }

    /// 列出所有技能（兼容旧 API）
    pub async fn list_skills(
        &self,
        repos: Vec<SkillRepo>,
        db: &Arc<Database>,
    ) -> Result<Vec<Skill>> {
        // 获取可发现的技能
        let discoverable = self.discover_available(repos).await?;

        let db = Arc::clone(db);
        tokio::task::spawn_blocking(move || {
            Ok(Self::merge_legacy_list(
                discoverable,
                db.get_all_installed_skills()?,
            ))
        })
        .await?
    }

    fn merge_legacy_list(
        discoverable: Vec<DiscoverableSkill>,
        installed: indexmap::IndexMap<String, InstalledSkill>,
    ) -> Vec<Skill> {
        fn install_name(directory: &str) -> &str {
            Path::new(directory)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(directory)
        }
        let installed_dirs: HashSet<_> = installed.values().map(|s| s.directory.as_str()).collect();
        let mut listed_dirs = HashSet::new();
        let mut skills: Vec<Skill> = discoverable
            .into_iter()
            .map(|d| {
                let directory = install_name(&d.directory);
                let is_installed = installed_dirs.contains(directory);
                listed_dirs.insert(directory.to_owned());
                Skill {
                    key: d.key,
                    name: d.name,
                    description: d.description,
                    directory: d.directory,
                    readme_url: d.readme_url,
                    installed: is_installed,
                    repo_owner: Some(d.repo_owner),
                    repo_name: Some(d.repo_name),
                    repo_branch: Some(d.repo_branch),
                }
            })
            .collect();
        for skill in installed.into_values() {
            if !listed_dirs.contains(&skill.directory) {
                listed_dirs.insert(install_name(&skill.directory).to_owned());
                skills.push(Skill {
                    key: skill.id,
                    name: skill.name,
                    description: skill.description.unwrap_or_default(),
                    directory: skill.directory,
                    readme_url: skill.readme_url,
                    installed: true,
                    repo_owner: skill.repo_owner,
                    repo_name: skill.repo_name,
                    repo_branch: skill.repo_branch,
                });
            }
        }
        skills.sort_by_cached_key(|skill| skill.name.to_lowercase());
        skills
    }

    /// 只发现一个仓库（添加、重新启用仓库时用），不碰其它仓库。
    pub async fn discover_repo(&self, repo: &SkillRepo) -> SkillDiscoveryResult {
        if !repo.enabled {
            return SkillDiscoveryResult::default();
        }
        match self.fetch_repo_skills_cached(repo, false).await {
            Ok(mut skills) => {
                Self::deduplicate_discoverable_skills(&mut skills);
                skills.sort_by_key(|skill| skill.name.to_lowercase());
                SkillDiscoveryResult {
                    skills,
                    failures: Vec::new(),
                }
            }
            Err(e) => {
                log::warn!("获取仓库 {}/{} 技能失败: {}", repo.owner, repo.name, e);
                SkillDiscoveryResult {
                    skills: Vec::new(),
                    failures: vec![Self::repo_failure(repo, e.to_string())],
                }
            }
        }
    }

    fn discovery_cache_key(repo: &SkillRepo) -> RepoCacheKey {
        (repo.owner.clone(), repo.name.clone(), repo.branch.clone())
    }

    /// 先查缓存，过期或 `force_refresh` 时再下载；下载成功才写回缓存。
    ///
    /// 同仓库请求串行准备：普通请求复用前一个成功结果；强制刷新仍重新下载。
    /// 缓存时间记的是开始下载的时刻，淘汰缓存也不会让旧下载覆盖较新的刷新。
    async fn fetch_repo_skills_cached(
        &self,
        repo: &SkillRepo,
        force_refresh: bool,
    ) -> Result<Vec<DiscoverableSkill>> {
        let key = Self::discovery_cache_key(repo);
        if !force_refresh {
            let mut cache = self
                .discovery_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(skills) = cache.get(&key, Instant::now()) {
                return Ok(skills);
            }
        }

        let repo_lock = self
            .discovery_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .repo_lock(&key);
        let _repo_guard = repo_lock.lock().await;
        // A request for this repository may have filled the cache while we waited.
        if !force_refresh {
            let mut cache = self
                .discovery_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(skills) = cache.get(&key, Instant::now()) {
                return Ok(skills);
            }
        }
        let _permit = self
            .discovery_slots
            .acquire()
            .await
            .map_err(|error| anyhow!("Skill discovery unavailable: {error}"))?;
        let started_at = Instant::now();
        let skills = self.fetch_repo_skills(repo).await?;
        let mut cache = self
            .discovery_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache.insert(key, started_at, &skills, Instant::now());
        Ok(skills)
    }

    /// 从仓库获取技能列表
    async fn fetch_repo_skills(&self, repo: &SkillRepo) -> Result<Vec<DiscoverableSkill>> {
        let (temp_guard, resolved_branch) = self.download_repo_bounded(repo).await?;

        let mut resolved_repo = repo.clone();
        resolved_repo.branch = resolved_branch;
        tokio::task::spawn_blocking(move || {
            let mut skills = Vec::new();
            let scan_dir = temp_guard.path();
            Self::scan_dir_recursive(scan_dir, scan_dir, &resolved_repo, &mut skills)?;
            Self::keep_one_per_install_name(&mut skills);
            Ok(skills)
        })
        .await?
    }

    /// 递归扫描目录查找 SKILL.md
    pub(super) fn scan_dir_recursive(
        current_dir: &Path,
        base_dir: &Path,
        repo: &SkillRepo,
        skills: &mut Vec<DiscoverableSkill>,
    ) -> Result<()> {
        let mut budget = ScanBudget::default();
        let base_dir = base_dir.canonicalize()?;
        Self::scan_dir_bounded(current_dir, &base_dir, repo, skills, &mut budget, 0)
    }

    fn scan_dir_bounded(
        current_dir: &Path,
        base_dir: &Path,
        repo: &SkillRepo,
        skills: &mut Vec<DiscoverableSkill>,
        budget: &mut ScanBudget,
        depth: usize,
    ) -> Result<()> {
        budget.entries += 1;
        if depth > 64
            || budget.entries > MAX_ARCHIVE_ENTRIES
            || budget.started.elapsed() > Duration::from_secs(15)
        {
            return Err(anyhow!("Skill repository scan exceeds limit"));
        }
        let canonical = current_dir.canonicalize()?;
        if !canonical.starts_with(base_dir) || !budget.visited.insert(canonical.clone()) {
            return Ok(());
        }
        // Canonicalize both sides before stripping the repository root. Windows
        // adds a verbatim path prefix; mixing that with the original path would
        // leak absolute temporary paths into persisted Skill source locations.
        let current_dir = canonical.as_path();
        let skill_md = current_dir.join("SKILL.md");

        if skill_md.exists() {
            budget.metadata_bytes = budget
                .metadata_bytes
                .saturating_add(fs::metadata(&skill_md)?.len());
            if budget.metadata_bytes > DISCOVERY_CACHE_MAX_BYTES as u64 {
                return Err(anyhow!("Skill metadata exceeds scan limit"));
            }
            let directory = if current_dir == base_dir {
                repo.name.clone()
            } else {
                current_dir
                    .strip_prefix(base_dir)
                    .unwrap_or(current_dir)
                    .to_string_lossy()
                    .replace('\\', "/")
            };

            let doc_path = skill_md
                .strip_prefix(base_dir)
                .unwrap_or(skill_md.as_path())
                .to_string_lossy()
                .replace('\\', "/");

            if let Ok(skill) =
                Self::build_skill_from_metadata(&skill_md, &directory, &doc_path, repo)
            {
                skills.push(skill);
            }

            return Ok(());
        }

        for entry in fs::read_dir(current_dir)? {
            let entry = entry?;
            let path = entry.path();

            if path.is_dir() {
                Self::scan_dir_bounded(&path, base_dir, repo, skills, budget, depth + 1)?;
            }
        }

        Ok(())
    }

    /// 从 SKILL.md 构建技能对象
    fn build_skill_from_metadata(
        skill_md: &Path,
        directory: &str,
        doc_path: &str,
        repo: &SkillRepo,
    ) -> Result<DiscoverableSkill> {
        let meta = Self::parse_skill_metadata_static(skill_md)?;

        Ok(DiscoverableSkill {
            key: format!("{}/{}:{}", repo.owner, repo.name, directory),
            name: meta.name.unwrap_or_else(|| directory.to_string()),
            description: meta.description.unwrap_or_default(),
            directory: directory.to_string(),
            readme_url: Self::build_skill_doc_url(&repo.owner, &repo.name, &repo.branch, doc_path),
            repo_owner: repo.owner.clone(),
            repo_name: repo.name.clone(),
            repo_branch: repo.branch.clone(),
        })
    }
}

struct ScanBudget {
    entries: usize,
    metadata_bytes: u64,
    started: Instant,
    visited: std::collections::HashSet<PathBuf>,
}

impl Default for ScanBudget {
    fn default() -> Self {
        Self {
            entries: 0,
            metadata_bytes: 0,
            started: Instant::now(),
            visited: Default::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_catalog_indexes_basenames_without_collapsing_remote_entries() {
        let mut remote = vec![skill("first"), skill("second"), skill("other")];
        remote[0].directory = "a/nested".into();
        remote[1].directory = "b/nested".into();
        let installed = ["nested", "LOCAL"]
            .into_iter()
            .map(|dir| {
                let s: InstalledSkill = serde_json::from_value(serde_json::json!({
                    "id": dir, "directory": dir, "name": dir, "apps": {}, "installedAt": 1
                }))
                .unwrap();
                (s.id.clone(), s)
            })
            .collect();
        let list = SkillService::merge_legacy_list(remote, installed);
        assert_eq!(
            list.iter()
                .map(|s| (s.name.as_str(), s.installed))
                .collect::<Vec<_>>(),
            [
                ("first", true),
                ("LOCAL", true),
                ("other", false),
                ("second", true)
            ]
        );
    }

    #[test]
    fn discovery_future_can_cross_the_host_executor_boundary() {
        fn require_send<T: Send>(_: T) {}
        let service = SkillService::new();
        require_send(service.discover_available_report(Vec::new(), false));
    }
    use std::task::Poll;

    fn repo(name: &str) -> SkillRepo {
        SkillRepo {
            owner: "owner".into(),
            name: name.into(),
            branch: "main".into(),
            enabled: true,
        }
    }

    fn key(name: &str) -> RepoCacheKey {
        SkillService::discovery_cache_key(&repo(name))
    }

    fn skill(name: &str) -> DiscoverableSkill {
        DiscoverableSkill {
            key: format!("owner/repo:{name}"),
            name: name.into(),
            description: String::new(),
            directory: name.into(),
            readme_url: None,
            repo_owner: "owner".into(),
            repo_name: "repo".into(),
            repo_branch: "main".into(),
        }
    }

    #[test]
    fn cache_prunes_expired_repositories_on_access() {
        let mut cache = DiscoveryCache::default();
        let now = Instant::now();
        cache.insert(key("first"), now, &[skill("a")], now);
        cache.insert(key("second"), now, &[skill("b")], now);
        assert!(cache
            .get(&key("first"), now + DISCOVERY_CACHE_TTL)
            .is_none());
        assert!(cache.entries.is_empty());
        assert_eq!(cache.bytes, 0);
    }

    #[test]
    fn cache_bounds_repository_count_and_keeps_the_newest() {
        let mut cache = DiscoveryCache::default();
        let now = Instant::now();
        for index in 0..=DISCOVERY_CACHE_MAX_REPOS {
            let started = now + Duration::from_millis(index as u64);
            cache.insert(key(&index.to_string()), started, &[skill("pdf")], started);
        }
        assert_eq!(cache.entries.len(), DISCOVERY_CACHE_MAX_REPOS);
        assert!(!cache.entries.contains_key(&key("0")));
        assert!(cache
            .entries
            .contains_key(&key(&DISCOVERY_CACHE_MAX_REPOS.to_string())));
        assert_eq!(
            cache.bytes,
            cache
                .entries
                .values()
                .map(|entry| entry.bytes)
                .sum::<usize>()
        );
    }

    #[test]
    fn cache_bounds_bytes_and_does_not_keep_an_oversized_replacement() {
        let mut cache = DiscoveryCache::default();
        let now = Instant::now();
        let mut large = skill("large");
        large.description = "x".repeat(DISCOVERY_CACHE_MAX_BYTES / 2);
        cache.insert(key("first"), now, &[large.clone()], now);
        let later = now + Duration::from_millis(1);
        cache.insert(key("second"), later, &[large], later);
        assert!(!cache.entries.contains_key(&key("first")));
        assert!(cache.entries.contains_key(&key("second")));
        assert!(cache.bytes <= DISCOVERY_CACHE_MAX_BYTES);

        let mut oversized = skill("oversized");
        oversized.description = "x".repeat(DISCOVERY_CACHE_MAX_BYTES);
        cache.insert(key("second"), later, &[oversized], later);
        assert!(cache.entries.is_empty());
        assert_eq!(cache.bytes, 0);
    }

    #[test]
    fn cache_preserves_newer_results_and_separates_branches() {
        let mut cache = DiscoveryCache::default();
        let old = Instant::now();
        let now = old + Duration::from_millis(1);
        cache.insert(key("repo"), now, &[skill("new")], now);
        cache.insert(key("repo"), old, &[skill("old")], now);
        let mut other_branch = key("repo");
        other_branch.2 = "dev".into();
        cache.insert(other_branch.clone(), now, &[skill("dev")], now);
        assert_eq!(cache.get(&key("repo"), now).unwrap()[0].name, "new");
        assert_eq!(cache.get(&other_branch, now).unwrap()[0].name, "dev");
    }

    #[test]
    fn repository_locks_are_shared_only_while_callers_need_them() {
        let mut cache = DiscoveryCache::default();
        let first = cache.repo_lock(&key("repo"));
        let second = cache.repo_lock(&key("repo"));
        assert!(Arc::ptr_eq(&first, &second));
        drop(first);
        drop(second);
        let _other = cache.repo_lock(&key("other"));
        assert_eq!(cache.in_flight.len(), 1);
        assert!(!cache.in_flight.contains_key(&key("repo")));
    }

    #[tokio::test]
    async fn overlapping_discoveries_share_the_limit_and_release_cancelled_slots() {
        let remote = tempfile::tempdir().unwrap();
        let service = SkillService {
            repo_fixture: Some(remote.path().to_path_buf()),
            ..SkillService::new()
        };
        let repos: Vec<_> = (0..=DISCOVERY_CONCURRENCY)
            .map(|i| repo(&format!("repo-{i}")))
            .collect();
        let mut requests: Vec<_> = repos
            .iter()
            .map(|repo| Box::pin(service.discover_repo(repo)))
            .collect();
        for request in &mut requests {
            assert!(matches!(futures::poll!(request.as_mut()), Poll::Pending));
        }
        assert_eq!(service.discovery_slots.available_permits(), 0);
        drop(requests.remove(0));
        // The semaphore may hand the released permit straight to the queued caller.
        assert!(matches!(
            futures::poll!(requests.last_mut().unwrap().as_mut()),
            Poll::Pending
        ));
        assert_eq!(service.discovery_slots.available_permits(), 0);
        drop(requests);
        assert_eq!(
            service.discovery_slots.available_permits(),
            DISCOVERY_CONCURRENCY
        );
    }

    #[tokio::test]
    async fn concurrent_requests_for_one_repository_reuse_the_completed_download() {
        let remote = tempfile::tempdir().unwrap();
        fs::write(remote.path().join("SKILL.md"), "---\nname: original\n---\n").unwrap();
        let service = SkillService {
            repo_fixture: Some(remote.path().to_path_buf()),
            ..SkillService::new()
        };
        let repo = repo("repo");
        let mut first = Box::pin(service.discover_repo(&repo));
        let mut second = Box::pin(service.discover_repo(&repo));
        assert!(futures::poll!(first.as_mut()).is_pending());
        assert!(futures::poll!(second.as_mut()).is_pending());
        assert_eq!(
            service.discovery_slots.available_permits(),
            DISCOVERY_CONCURRENCY - 1
        );
        let first = first.await;
        assert!(first.failures.is_empty());
        fs::write(remote.path().join("SKILL.md"), "---\nname: changed\n---\n").unwrap();
        let second = second.await;
        assert!(second.failures.is_empty());
        assert_eq!(first.skills[0].name, "original");
        assert_eq!(second.skills[0].name, "original");
        assert_eq!(
            service.discovery_slots.available_permits(),
            DISCOVERY_CONCURRENCY
        );

        let refreshed = service
            .discover_available_report(vec![repo], true)
            .await
            .unwrap();
        assert_eq!(refreshed.skills[0].name, "changed");
    }
}
