use super::*;
use futures::stream::{BoxStream, StreamExt};

const UPDATE_CACHE_FILENAME: &str = "skill-update-cache.json";
const UPDATE_CACHE_VERSION: u32 = 1;
const UPDATE_ARCHIVE_TTL: Duration = Duration::from_secs(30 * 60);

pub(super) type RemoteHashes = HashMap<String, Option<String>>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct CheckedRepo {
    pub(super) commit_sha: String,
    pub(super) remote_hashes: RemoteHashes,
}

#[derive(Serialize, Deserialize)]
struct DiskUpdateCache {
    version: u32,
    repos: Vec<(RepoCacheKey, CheckedRepo)>,
}

struct KeptArchive {
    commit_sha: String,
    file: Arc<Mutex<fs::File>>,
    kept_at: Instant,
}

#[derive(Default)]
pub(super) struct UpdateFetchState {
    archives: Arc<Mutex<HashMap<RepoCacheKey, KeptArchive>>>,
    #[cfg(test)]
    fixture_commit: Mutex<Option<String>>,
}

impl UpdateFetchState {
    fn kept_archive(&self, key: &RepoCacheKey, commit_sha: &str) -> Option<Arc<Mutex<fs::File>>> {
        self.archives
            .lock_recover()
            .get(key)
            .filter(|kept| kept.commit_sha == commit_sha)
            .map(|kept| Arc::clone(&kept.file))
    }

    fn keep_archive(
        &self,
        key: RepoCacheKey,
        commit_sha: &str,
        file: fs::File,
    ) -> Arc<Mutex<fs::File>> {
        let file = Arc::new(Mutex::new(file));
        self.archives.lock_recover().insert(
            key,
            KeptArchive {
                commit_sha: commit_sha.to_string(),
                file: Arc::clone(&file),
                kept_at: Instant::now(),
            },
        );
        let archives = Arc::downgrade(&self.archives);
        tokio::spawn(async move {
            tokio::time::sleep(UPDATE_ARCHIVE_TTL).await;
            if let Some(archives) = archives.upgrade() {
                archives
                    .lock_recover()
                    .retain(|_, kept| kept.kept_at.elapsed() < UPDATE_ARCHIVE_TTL);
            }
        });
        file
    }

    pub(super) fn forget_archive(&self, key: &RepoCacheKey) {
        self.archives.lock_recover().remove(key);
    }

    #[cfg(test)]
    pub(super) fn set_fixture_commit(&self, commit_sha: &str) {
        *self.fixture_commit.lock_recover() = Some(commit_sha.to_string());
    }
}

struct RepoHead {
    probed: ProbedGitRef,
    platform: RepoPlatform,
    token: Option<String>,
}

pub(super) struct RepoSnapshot {
    pub(super) temp_dir: tempfile::TempDir,
    pub(super) branch: String,
    pub(super) commit_sha: Option<String>,
}

pub(super) enum FetchedRepo {
    Unchanged(RemoteHashes),
    Changed(RepoSnapshot),
}

type FetchedRepoGroup = (
    RepoCacheKey,
    SkillRepo,
    Vec<InstalledSkill>,
    Result<FetchedRepo>,
);

impl SkillService {
    pub(super) fn fetch_repo_groups<'a>(
        &'a self,
        repo_groups: HashMap<RepoCacheKey, Vec<InstalledSkill>>,
        checked_repos: &HashMap<RepoCacheKey, CheckedRepo>,
    ) -> BoxStream<'a, FetchedRepoGroup> {
        let fetches: Vec<_> = repo_groups
            .into_iter()
            .map(|(key, skills)| {
                let checked_repo = checked_repos
                    .get(&key)
                    .filter(|checked| {
                        skills
                            .iter()
                            .all(|skill| checked.remote_hashes.contains_key(&skill.id))
                    })
                    .cloned();
                let (host, owner, name, branch) = key.clone();
                let repo = SkillRepo {
                    host,
                    owner,
                    name,
                    branch,
                    enabled: true,
                };
                async move {
                    let fetched = self.fetch_repo_if_changed(&repo, checked_repo).await;
                    (key, repo, skills, fetched)
                }
            })
            .collect();
        futures::stream::iter(fetches)
            .buffer_unordered(DISCOVERY_MAX_CONCURRENCY)
            .boxed()
    }

    async fn fetch_repo_if_changed(
        &self,
        repo: &SkillRepo,
        checked_repo: Option<CheckedRepo>,
    ) -> Result<FetchedRepo> {
        let head = self.probe_repo_head(repo).await?;
        match (&head, checked_repo) {
            (Some(head), Some(checked)) if head.probed.commit_sha == checked.commit_sha => {
                Ok(FetchedRepo::Unchanged(checked.remote_hashes))
            }
            _ => self
                .fetch_repo_snapshot(repo, head)
                .await
                .map(FetchedRepo::Changed),
        }
    }

    pub(super) async fn fetch_repo_for_update(
        &self,
        repo: &SkillRepo,
    ) -> Result<(tempfile::TempDir, String)> {
        let head = self.probe_repo_head(repo).await?;
        let snapshot = self.fetch_repo_snapshot(repo, head).await?;
        Ok((snapshot.temp_dir, snapshot.branch))
    }

    async fn probe_repo_head(&self, repo: &SkillRepo) -> Result<Option<RepoHead>> {
        Self::validate_repo(repo)?;

        #[cfg(test)]
        if self.repo_fixture.is_some() {
            let commit_sha = self.update_fetch.fixture_commit.lock_recover().clone();
            return Ok(commit_sha.map(|commit_sha| RepoHead {
                probed: ProbedGitRef {
                    branch: repo.branch.clone(),
                    commit_sha,
                    from_head_symref: false,
                },
                platform: RepoPlatform::GitHub,
                token: None,
            }));
        }

        let epoch = self.credential_epoch.load(Ordering::SeqCst);
        let token = self.repo_token(&repo.host).await?;
        let platform = self
            .resolve_platform(&repo.host, token.as_deref(), epoch)
            .await;
        let probed = self.probe_repo_ref(repo, platform, token.as_deref()).await;
        Ok(probed.map(|probed| RepoHead {
            probed,
            platform,
            token,
        }))
    }

    async fn fetch_repo_snapshot(
        &self,
        repo: &SkillRepo,
        head: Option<RepoHead>,
    ) -> Result<RepoSnapshot> {
        let Some(head) = head else {
            return self.fetch_repo_unpinned(repo).await;
        };
        let commit_sha = head.probed.commit_sha.as_str();
        let key = Self::discovery_cache_key(repo);
        let file = match self.update_fetch.kept_archive(&key, commit_sha) {
            Some(file) => file,
            None => match self.download_head_archive(repo, &head).await {
                Ok(file) => self
                    .update_fetch
                    .keep_archive(key.clone(), commit_sha, file),
                Err(e) if Self::is_branch_not_found(&e) => {
                    return self.fetch_repo_unpinned(repo).await;
                }
                Err(e) => return Err(e),
            },
        };

        let extracted = tokio::task::spawn_blocking(move || -> Result<tempfile::TempDir> {
            let temp_dir = tempfile::tempdir()?;
            let file = file.lock_recover();
            let archive = Self::open_downloaded_archive(&*file)?;
            Self::extract_repo_archive(archive, temp_dir.path())?;
            Ok(temp_dir)
        })
        .await
        .map_err(|e| anyhow!("解压归档任务异常中止: {e}"))?;
        match extracted {
            Ok(temp_dir) => Ok(RepoSnapshot {
                temp_dir,
                branch: head.probed.branch,
                commit_sha: Some(head.probed.commit_sha),
            }),
            Err(e) => {
                self.update_fetch.forget_archive(&key);
                Err(Self::with_repo_context(e, repo))
            }
        }
    }

    async fn fetch_repo_unpinned(&self, repo: &SkillRepo) -> Result<RepoSnapshot> {
        let (temp_dir, branch) = self.download_repo_bounded(repo).await?;
        Ok(RepoSnapshot {
            temp_dir,
            branch,
            commit_sha: None,
        })
    }

    async fn download_head_archive(&self, repo: &SkillRepo, head: &RepoHead) -> Result<fs::File> {
        #[cfg(test)]
        if let Some(fixture) = &self.repo_fixture {
            return Self::archive_fixture(fixture);
        }

        self.download_commit_archive_bounded(
            repo,
            head.platform,
            &head.probed.commit_sha,
            head.token.as_deref(),
        )
        .await
    }

    #[cfg(test)]
    fn archive_fixture(fixture: &Path) -> Result<fs::File> {
        let mut file_paths = Vec::new();
        Self::collect_files_for_hash(fixture, fixture, false, &mut file_paths)?;
        let mut archive = zip::ZipWriter::new(tempfile::tempfile()?);
        for file_path in file_paths {
            let relative_path = file_path.strip_prefix(fixture)?.to_string_lossy();
            archive.start_file(
                format!("repo/{}", relative_path.replace('\\', "/")),
                zip::write::SimpleFileOptions::default(),
            )?;
            std::io::copy(&mut fs::File::open(&file_path)?, &mut archive)?;
        }
        Ok(archive.finish()?)
    }

    pub(super) fn updates_from_known_hashes(
        ssot_dir: &Path,
        skills: &[InstalledSkill],
        remote_hashes: &RemoteHashes,
    ) -> Vec<SkillUpdateInfo> {
        let _state_guard = skill_state_read_guard();
        skills
            .iter()
            .filter_map(|skill| {
                let remote_hash = remote_hashes.get(&skill.id)?.clone()?;
                let current_hash = Self::local_hash_for_update_check(
                    ssot_dir,
                    &skill.directory,
                    skill.content_hash.as_deref(),
                )
                .map(|(hash, _)| hash);
                (current_hash.as_ref() != Some(&remote_hash)).then(|| SkillUpdateInfo {
                    id: skill.id.clone(),
                    name: skill.name.clone(),
                    current_hash,
                    remote_hash,
                })
            })
            .collect()
    }

    fn update_cache_path() -> PathBuf {
        get_app_config_dir().join(UPDATE_CACHE_FILENAME)
    }

    pub(super) fn load_checked_repos() -> HashMap<RepoCacheKey, CheckedRepo> {
        let path = Self::update_cache_path();
        let Ok(raw) = fs::read_to_string(&path) else {
            return HashMap::new();
        };
        match serde_json::from_str::<DiskUpdateCache>(&raw) {
            Ok(cache) if cache.version == UPDATE_CACHE_VERSION => cache.repos.into_iter().collect(),
            Ok(_) => HashMap::new(),
            Err(_) => {
                log::warn!("忽略损坏的技能更新缓存: {}", path.display());
                HashMap::new()
            }
        }
    }

    pub(super) fn save_checked_repos(checked_repos: &HashMap<RepoCacheKey, CheckedRepo>) {
        let path = Self::update_cache_path();
        let cache = DiskUpdateCache {
            version: UPDATE_CACHE_VERSION,
            repos: checked_repos.clone().into_iter().collect(),
        };
        let saved = serde_json::to_vec(&cache)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                crate::config::atomic_write_private(&path, &bytes).map_err(|e| e.to_string())
            });
        if let Err(e) = saved {
            log::warn!("保存技能更新缓存失败 ({}): {e}", path.display());
        }
    }
}
