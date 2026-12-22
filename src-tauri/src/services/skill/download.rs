//! 下载仓库归档并在预算内解压；在解压出的仓库里定位技能目录。

use super::submodules::SubmoduleBudget;
use super::*;

pub(super) struct RepoArchive {
    pub(super) zip: zip::ZipArchive<fs::File>,
    pub(super) budget: Arc<SubmoduleBudget>,
}

pub(super) type ArchiveSymlinks = Vec<(PathBuf, String)>;

impl RepoArchive {
    pub(super) async fn open(file: fs::File, budget: Arc<SubmoduleBudget>) -> Result<Self> {
        tokio::task::spawn_blocking(move || {
            Ok(Self {
                zip: SkillService::open_downloaded_archive(file)?,
                budget,
            })
        })
        .await?
    }

    pub(super) fn has_submodules(&self) -> bool {
        self.zip
            .name_for_index(0)
            .and_then(|name| name.split('/').next())
            .is_some_and(|root| {
                self.zip
                    .index_for_name(&format!("{root}/.gitmodules"))
                    .is_some()
            })
    }

    pub(super) fn extract(self) -> Result<(tempfile::TempDir, ArchiveSymlinks)> {
        let snapshot = tempfile::tempdir()?;
        let links = SkillService::extract_repo_entries_with_budget(
            self.zip,
            snapshot.path(),
            &mut self.budget.expanded.lock_recover(),
        )?;
        Ok((snapshot, links))
    }
}

impl SkillService {
    /// 在目录树中查找名称匹配且包含 SKILL.md 的子目录
    ///
    /// 用于 skills.sh 安装回退：API 只返回 skillId（如 "find-skills"），
    /// 但实际文件可能在仓库子目录中（如 "skills/find-skills"）。
    ///
    /// 先只走非隐藏目录（保持既有选择顺序）；找不到再放开点开头目录，
    /// 因为不少仓库只把技能放在 `.claude/skills/<name>`、`.agents/skills/<name>`
    /// 这类客户端目录里（#10040）。`.git` 始终跳过。
    pub(super) fn find_skill_dir_by_name(root: &Path, target_name: &str) -> Option<PathBuf> {
        fn walk(dir: &Path, target: &str, depth: usize, include_hidden: bool) -> Option<PathBuf> {
            if depth > 3 {
                return None;
            }
            let entries = fs::read_dir(dir).ok()?;
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if name_str.starts_with('.') && (!include_hidden || name_str == ".git") {
                    continue;
                }
                if name_str.eq_ignore_ascii_case(target) && path.join("SKILL.md").exists() {
                    return Some(path);
                }
                if let Some(found) = walk(&path, target, depth + 1, include_hidden) {
                    return Some(found);
                }
            }
            None
        }
        walk(root, target_name, 0, false).or_else(|| walk(root, target_name, 0, true))
    }

    /// Prefer the saved source, but disambiguate repeated mounts by install name.
    /// Fall back to the directory name, then to a unique metadata name.
    pub(super) fn find_remote_skill_for_install<'a>(
        &self,
        remote_skills: &'a [DiscoverableSkill],
        install_directory: &str,
        installed_display_name: &str,
        stored_readme_url: Option<&str>,
    ) -> Option<&'a DiscoverableSkill> {
        let stored_doc_path = stored_readme_url.and_then(|url| self.extract_doc_path_from_url(url));
        let catalog = remote_skills.first()?.catalog();
        let stored_source = stored_readme_url.and_then(|url| self.document_source(url, &catalog));
        let same_repo = remote_skills.iter().filter(|skill| {
            stored_source.as_ref().is_none_or(|stored| {
                skill
                    .readme_url
                    .as_deref()
                    .and_then(|url| self.document_source(url, &catalog))
                    .is_some_and(|source| source.same_repository(stored))
            })
        });
        let has_install_name = |skill: &&DiscoverableSkill| {
            skill
                .directory
                .rsplit('/')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(install_directory))
        };
        if let Some(doc_path) = stored_doc_path.as_deref() {
            let matches: Vec<_> = same_repo
                .clone()
                .filter(|skill| {
                    skill
                        .readme_url
                        .as_deref()
                        .and_then(|url| self.extract_doc_path_from_url(url))
                        .as_deref()
                        == Some(doc_path)
                })
                .collect();
            match matches.as_slice() {
                [only] => return Some(only),
                [] => {}
                _ => {
                    let mut named = matches.into_iter().filter(has_install_name);
                    let found = named.next()?;
                    // Search installs lack a catalog path. Directory aliases of
                    // the same pinned document still identify identical content.
                    return named
                        .all(|other| other.readme_url == found.readme_url)
                        .then_some(found);
                }
            }
        }
        // A saved document can identify a nested skill. Name-based moves must
        // stop at the same SKILL.md boundaries as discovery, including the root.
        let directories: HashSet<_> = remote_skills
            .iter()
            .map(|skill| {
                if Self::is_repo_root_skill(skill) {
                    Path::new("")
                } else {
                    Path::new(&skill.directory)
                }
            })
            .collect();
        let visible = same_repo.filter(|skill| {
            Self::is_repo_root_skill(skill)
                || !Path::new(&skill.directory)
                    .ancestors()
                    .skip(1)
                    .any(|dir| directories.contains(dir))
        });
        // A root skill borrows the repository name for installation. A missing
        // child with that basename can move to the root only if its metadata matches.
        let was_child = stored_doc_path
            .as_deref()
            .is_some_and(|path| path != "SKILL.md");
        let mut named = visible
            .clone()
            .filter(has_install_name)
            .filter(|skill| !was_child || !Self::is_repo_root_skill(skill));
        if let Some(found) = named.next() {
            return named.next().is_none().then_some(found);
        }
        let mut matches = visible.filter(|skill| {
            let expected = if was_child && Self::is_repo_root_skill(skill) {
                installed_display_name.trim()
            } else {
                install_directory
            };
            !expected.is_empty() && skill.name.trim().eq_ignore_ascii_case(expected)
        });
        let found = matches.next()?;
        matches.next().is_none().then_some(found)
    }

    /// A root skill uses the repository name as its install alias, not its source path.
    pub(super) fn is_repo_root_skill(skill: &DiscoverableSkill) -> bool {
        let Some(readme_url) = skill.readme_url.as_deref() else {
            return false;
        };
        skill.directory == skill.repo_name
            && [
                RepoPlatform::GitHub,
                RepoPlatform::GitLab,
                RepoPlatform::Gitea,
            ]
            .into_iter()
            .any(|platform| {
                Self::build_skill_doc_url(
                    platform,
                    &skill.repo_host,
                    &skill.repo_owner,
                    &skill.repo_name,
                    &skill.repo_branch,
                    "SKILL.md",
                )
                .as_deref()
                    == Some(readme_url)
            })
    }

    pub(super) fn resolve_discoverable_skill_source_dir(
        root: &Path,
        skill: &DiscoverableSkill,
    ) -> Option<PathBuf> {
        if Self::is_repo_root_skill(skill) && root.join("SKILL.md").is_file() {
            return Some(root.to_path_buf());
        }
        let source = Self::resolve_skill_source_dir(root, &skill.directory)?;
        // skills.sh supplies a skill ID and the repository homepage, so a matching
        // directory name alone can identify the wrong skill in a submodule catalog.
        if source != root
            && skill.repo_host == GITHUB_HOST
            && Self::sanitize_install_name(&skill.directory).is_some()
            && skill.readme_url.as_deref()
                == Some(Self::skills_sh_repo_homepage(&skill.repo_owner, &skill.repo_name).as_str())
        {
            let matches_search_result = |dir: &Path| {
                Self::read_bounded_skill_metadata(&dir.join("SKILL.md"), &mut 0)
                    .ok()
                    .and_then(|metadata| metadata.name)
                    .is_some_and(|name| {
                        let name = name.trim();
                        !name.is_empty()
                            && (name.eq_ignore_ascii_case(skill.name.trim())
                                || name.eq_ignore_ascii_case(skill.directory.trim()))
                    })
            };
            if matches_search_result(root) && !matches_search_result(&source) {
                return Some(root.to_path_buf());
            }
        }
        Some(source)
    }

    /// 将 discoverable skill 的目录信息重新解析为解压目录中的真实源目录。
    ///
    /// **核心原则：返回的目录必定含 `SKILL.md`**（以 SKILL.md 为锚点）。解析顺序：
    /// 1. 直接相对路径命中（如 `skills/foo`），校验含 `SKILL.md`——明确路径优先；
    /// 2. 按安装名递归查找名字匹配 **且** 含 `SKILL.md` 的目录；
    /// 3. 按 `SKILL.md` 的 metadata name 查找唯一匹配；
    /// 4. 兜底：仓库根本身含 `SKILL.md`。
    pub(super) fn resolve_skill_source_dir(root: &Path, raw_directory: &str) -> Option<PathBuf> {
        let source_rel = Self::sanitize_skill_source_path(raw_directory)?;
        let install_name = source_rel
            .file_name()
            .map(|n| n.to_string_lossy().to_string())?;

        // 1. 直接相对路径命中（明确路径优先）——必须校验 SKILL.md，否则同名空壳目录
        //    （如 ast-grep/agent-skill 根下的 plugin 包目录 ast-grep/）会被误判为源目录。
        let direct = root.join(&source_rel);
        if direct.is_dir() && direct.join("SKILL.md").is_file() {
            return Some(direct);
        }

        // 2. 按名字递归查找（find_skill_dir_by_name 已校验 SKILL.md）
        if let Some(found) = Self::find_skill_dir_by_name(root, &install_name) {
            log::info!(
                "Skill directory '{}' not found at direct path, using fallback: {}",
                install_name,
                found.display()
            );
            return Some(found);
        }

        // 3. skills.sh 的 skillId 可能与目录名不同；仅接受唯一 metadata 匹配，
        //    避免同名 skill 因文件系统遍历顺序不同而随机安装。
        if let Ok(skill_dirs) = Self::scan_skills_in_dir(root) {
            let mut metadata_matches = skill_dirs.into_iter().filter(|path| {
                Self::parse_skill_metadata_static(&path.join("SKILL.md"))
                    .ok()
                    .and_then(|metadata| metadata.name)
                    .is_some_and(|name| name.trim().eq_ignore_ascii_case(install_name.as_str()))
            });
            if let Some(found) = metadata_matches.next() {
                if metadata_matches.next().is_some() {
                    log::warn!(
                        "Multiple skill directories declare metadata name '{}'; refusing ambiguous install",
                        install_name
                    );
                    return None;
                }
                log::info!(
                    "Skill directory '{}' resolved from SKILL.md metadata: {}",
                    install_name,
                    found.display()
                );
                return Some(found);
            }
        }

        // 4. 兜底：仓库根本身是 skill
        if root.join("SKILL.md").is_file() {
            log::info!(
                "Skill directory '{}' not found, but SKILL.md exists at root, using repo root",
                install_name,
            );
            return Some(root.to_path_buf());
        }

        None
    }

    /// 由真实解析出的源目录推导 SKILL.md 在仓库内的相对文档路径（正斜杠）。
    /// 两个参数都应是已 canonicalize 的路径（安装流程已做包含性校验）。
    pub(super) fn doc_path_for_source(repo_root: &Path, source: &Path) -> Option<String> {
        let rel = source.strip_prefix(repo_root).ok()?;
        let mut parts: Vec<String> = rel
            .components()
            .filter_map(|component| match component {
                std::path::Component::Normal(part) => Some(part.to_string_lossy().to_string()),
                _ => None,
            })
            .collect();
        parts.push("SKILL.md".to_string());
        Some(parts.join("/"))
    }

    /// 选择 readme_url 使用的仓库内文档路径：真实解析出的源目录优先，其次是
    /// 旧 readme_url 中保存的路径，最后才按 directory 拼接。skills.sh 的
    /// `directory` 只是 skillId（末级目录名），嵌套目录场景直接拼接会丢路径、
    /// 文档链接 404（#6111），所以真实源目录必须排第一优先级。
    pub(super) fn choose_doc_path(
        &self,
        resolved_source_doc_path: Option<String>,
        readme_url: Option<&str>,
        directory: &str,
    ) -> String {
        if let Some(path) = resolved_source_doc_path {
            return path;
        }
        if let Some(path) = readme_url.and_then(|url| self.extract_doc_path_from_url(url)) {
            if path.ends_with("/SKILL.md") || path == "SKILL.md" {
                return path;
            }
            return format!("{}/SKILL.md", path.trim_end_matches('/'));
        }
        format!("{}/SKILL.md", directory.trim_end_matches('/'))
    }

    /// 去重技能列表（基于完整 key，不同仓库的同名 skill 分开显示）
    pub(super) fn deduplicate_discoverable_skills(skills: &mut Vec<DiscoverableSkill>) {
        let mut seen = HashMap::new();
        skills.retain(|skill| {
            // 使用完整 key（owner/repo:directory）作为唯一标识
            // 这样不同仓库的同名 skill 会分开显示
            let unique_key = skill.key.to_lowercase();
            if let std::collections::hash_map::Entry::Vacant(e) = seen.entry(unique_key) {
                e.insert(true);
                true
            } else {
                false
            }
        });
    }

    /// 下载仓库
    ///
    /// 这里是仓库坐标进入 URL 的**唯一收敛点**——`fetch_repo_skills`、`install`、
    /// `check_updates`、`update_skill` 四条路径都经过它，而 `skill_repos` / `skills`
    /// 两张表都会被同步导入的远端快照整表覆盖，入库校验管不住它们。所以主防线放这里。
    pub(super) async fn download_repo(
        &self,
        repo: &SkillRepo,
    ) -> Result<(
        tempfile::TempDir,
        String,
        super::submodules::SubmoduleSources,
    )> {
        Self::validate_repo(repo)?;

        // Exercise the real install/update flow without network access in unit tests.
        #[cfg(test)]
        if let Some(fixture) = &self.repo_fixture {
            let temp_dir = tempfile::tempdir()?;
            Self::copy_dir_recursive(fixture, temp_dir.path())?;
            return Ok((temp_dir, repo.branch.clone(), Default::default()));
        }

        let epoch = self.credential_epoch.load(Ordering::SeqCst);
        let token = self.repo_token(&repo.host).await?;
        let token = token.as_deref();
        let platform = self.resolve_platform(&repo.host, token, epoch).await;
        let probed = self.probe_repo_ref(repo, platform, token).await;
        let (archive, branch, revision, _) = self
            .download_resolved_archive(repo, platform, token, probed.as_ref())
            .await?;
        let (snapshot, mounts) = if archive.has_submodules() {
            let mut resolved = repo.clone();
            resolved.branch = branch.clone();
            self.unpack_with_submodules(&resolved, platform, token, archive, revision.as_deref())
                .await
                .map_err(Self::submodule_load_error)?
        } else {
            let snapshot = tokio::task::spawn_blocking(move || {
                let budget = Arc::clone(&archive.budget);
                let (snapshot, links) = archive.extract()?;
                Self::resolve_symlinks_in_dir(
                    snapshot.path(),
                    &links,
                    &mut budget.expanded.lock_recover(),
                )?;
                Ok::<_, anyhow::Error>(snapshot)
            })
            .await??;
            (snapshot, Default::default())
        };
        Ok((snapshot, branch, mounts))
    }

    pub(super) async fn download_resolved_archive(
        &self,
        repo: &SkillRepo,
        platform: RepoPlatform,
        token: Option<&str>,
        probed: Option<&ProbedGitRef>,
    ) -> Result<(RepoArchive, String, Option<String>, bool)> {
        let budget = Arc::new(SubmoduleBudget::default());
        // 优先按探测到的不可变 commit SHA 下载归档，确保扫描结果与缓存 SHA 严格对应；
        // 仅当 commit 归档 404（如探测与下载间隙被 force-push）或未探测到时才回退分支下载，
        // 且分支回退结果不绑定未校验的 SHA。
        let (archive_file, resolved_branch, verified_sha, from_head_symref) = match probed {
            Some(probed) => match self
                .download_commit_archive_bounded(repo, platform, &probed.commit_sha, token, &budget)
                .await
            {
                Ok(file) => (
                    file,
                    probed.branch.clone(),
                    Some(probed.commit_sha.clone()),
                    probed.from_head_symref,
                ),
                Err(e) if Self::is_branch_not_found(&e) => {
                    let mut fallback_repo = repo.clone();
                    fallback_repo.branch = probed.branch.clone();
                    let (file, branch) = self
                        .download_repo_archive_bounded(&fallback_repo, platform, token, &budget)
                        .await?;
                    let trusted_symref = probed.from_head_symref && branch == probed.branch;
                    (file, branch, None, trusted_symref)
                }
                Err(e) => return Err(e),
            },
            None => {
                let (file, branch) = self
                    .download_repo_archive_bounded(repo, platform, token, &budget)
                    .await?;
                (file, branch, None, false)
            }
        };

        Ok((
            RepoArchive::open(archive_file, budget).await?,
            resolved_branch,
            verified_sha,
            from_head_symref,
        ))
    }

    /// 这台主机的访问令牌。读钥匙串在 macOS 上会起子进程，放到阻塞线程里做。
    pub(super) async fn repo_token(&self, host: &str) -> Result<Option<String>> {
        let store = Arc::clone(&self.repo_tokens);
        let host = host.to_string();
        tokio::task::spawn_blocking(move || store.get(&host)).await?
    }

    /// 设置了访问令牌的主机，给仓库管理面板看（不含令牌本身）。
    pub fn repo_token_list(&self) -> Result<RepoTokenList> {
        self.repo_tokens.list()
    }

    /// 保存一台主机的访问令牌（覆盖旧的），返回规范化后的主机名。
    pub fn set_repo_token(&self, host: &str, token: &str) -> Result<String> {
        let host = self.repo_tokens.set(host, token)?;
        self.forget_platform(&host);
        Ok(host)
    }

    /// 删除一台主机的访问令牌，返回规范化后的主机名。
    pub fn delete_repo_token(&self, host: &str) -> Result<String> {
        let host = self.repo_tokens.remove(host)?;
        self.forget_platform(&host);
        Ok(host)
    }

    /// 令牌变了，平台要按新身份重新探测：没令牌时强制登录的 Gitea 会被认成 GitLab。
    /// 这台主机的发现缓存也作废：删了令牌，私有仓库的技能列表不该再显示或留在磁盘缓存里。
    pub(super) fn forget_platform(&self, host: &str) {
        {
            let mut cache = self.platform_cache.lock_recover();
            self.credential_epoch.fetch_add(1, Ordering::SeqCst);
            cache.remove(host);
        }
        let had_disk_cache = self.discovery_cache_loaded.load(Ordering::Acquire)
            || Self::discovery_cache_path().exists();
        if had_disk_cache {
            self.ensure_discovery_cache_loaded();
        }
        let removed = {
            let mut cache = self.discovery_cache.lock_recover();
            let before = cache.len();
            cache.retain(|key, entry| key.0 != host && !entry.submodule_hosts.contains(host));
            cache.len() != before
        };
        if had_disk_cache && removed {
            self.persist_discovery_cache();
        }
    }

    #[cfg(test)]
    pub(crate) fn with_repo_tokens(mut self, store: RepoTokenStore) -> Self {
        self.repo_tokens = Arc::new(store);
        self
    }

    /// 依次尝试「配置分支 → main → master」，返回第一个下载成功的结果及真实分支。
    ///
    /// 只有「分支不存在」（HTTP 404）才换下一个分支：超时、超过体积上限、解压失败、
    /// 网络错误换个分支也不会好，继续试只会让 master 的 404 盖掉真实原因，界面变成
    /// 「仓库或分支不存在」。抽成接收 `attempt` 的函数是为了不联网也能单测这条规则。
    pub(super) async fn try_repo_branches<T, F, Fut>(
        repo: &SkillRepo,
        platform: RepoPlatform,
        authenticated: bool,
        mut attempt: F,
    ) -> Result<(T, String)>
    where
        F: FnMut(String) -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        let mut branches = Vec::new();
        if !Self::is_default_branch_sentinel(&repo.branch) {
            branches.push(repo.branch.as_str());
        }
        if !branches.contains(&"main") {
            branches.push("main");
        }
        if !branches.contains(&"master") {
            branches.push("master");
        }

        let mut last_error = None;
        for branch in branches {
            let url = Self::build_archive_url(repo, platform, branch, authenticated)?;

            match attempt(url).await {
                Ok(value) => return Ok((value, branch.to_string())),
                Err(e) if Self::is_branch_not_found(&e) => {
                    last_error = Some(e);
                }
                Err(e) => return Err(Self::with_repo_context(e, repo)),
            }
        }

        Err(last_error
            .map(|e| Self::with_repo_context(e, repo))
            .unwrap_or_else(|| anyhow::anyhow!("所有分支下载失败")))
    }

    /// 探测仓库目标分支及最新 commit SHA（Git Smart HTTP `info/refs`）。
    ///
    /// 请求头与整段响应共用同一个 `PLATFORM_PROBE_TIMEOUT` 截止时间，防止慢速代理滴流阻塞。
    /// 失败、非 200、超时或超过上限一律返回 `None`，由调用方无感回退到归档下载。
    pub(super) async fn probe_repo_ref(
        &self,
        repo: &SkillRepo,
        platform: RepoPlatform,
        token: Option<&str>,
    ) -> Option<ProbedGitRef> {
        let url = Self::build_git_info_refs_url(repo).ok()?;
        #[cfg(test)]
        if let Some(responses) = &self.submodule_http_fixture {
            return match Self::parse_git_info_refs(responses.get(&url)?, &repo.branch, true) {
                repo::GitRefParseOutcome::Complete(result) => result,
                _ => None,
            };
        }
        let client = Self::http_client(token.is_some()).ok()?;
        let mut request = client
            .get(&url)
            .header(reqwest::header::USER_AGENT, SKILL_DOWNLOAD_USER_AGENT);
        if let Some(token) = token {
            let username = match platform {
                RepoPlatform::GitLab => "oauth2",
                RepoPlatform::GitHub | RepoPlatform::Gitea => "x-access-token",
            };
            request = Self::with_basic_auth(request, username, token).ok()?;
        }

        timeout(PLATFORM_PROBE_TIMEOUT, async {
            let mut response = request.send().await.ok()?;
            if !response.status().is_success() {
                return None;
            }

            let mut buf = Vec::new();
            loop {
                match response.chunk().await {
                    Ok(Some(chunk)) => {
                        let remaining = GIT_INFO_REFS_MAX_BYTES.saturating_sub(buf.len());
                        let take = chunk.len().min(remaining);
                        buf.extend_from_slice(&chunk[..take]);
                        let hit_cap = buf.len() >= GIT_INFO_REFS_MAX_BYTES;
                        // 传 `eof = false`：命中分支或越过 `refs/heads/` 立即返回 Complete；
                        // 达到 512 KiB 上限仍未越过 `refs/heads/` 时返回 NeedMore，由下一分支回退。
                        match Self::parse_git_info_refs(&buf, &repo.branch, false) {
                            repo::GitRefParseOutcome::Complete(res) => return res,
                            repo::GitRefParseOutcome::Invalid => return None,
                            repo::GitRefParseOutcome::NeedMore if hit_cap => return None,
                            repo::GitRefParseOutcome::NeedMore => {}
                        }
                    }
                    Ok(None) => {
                        return match Self::parse_git_info_refs(&buf, &repo.branch, true) {
                            repo::GitRefParseOutcome::Complete(res) => res,
                            repo::GitRefParseOutcome::Invalid
                            | repo::GitRefParseOutcome::NeedMore => None,
                        };
                    }
                    Err(_) => return None,
                }
            }
        })
        .await
        .ok()
        .flatten()
    }

    /// 按不可变 commit SHA 下载仓库归档到匿名临时文件，保证内容与缓存 SHA 严格一致。
    pub(super) async fn download_commit_archive_bounded(
        &self,
        repo: &SkillRepo,
        platform: RepoPlatform,
        commit_sha: &str,
        token: Option<&str>,
        budget: &SubmoduleBudget,
    ) -> Result<fs::File> {
        let url = Self::build_commit_archive_url(repo, platform, commit_sha, token.is_some())?;
        timeout(
            DOWNLOAD_TOTAL_TIMEOUT,
            self.download_archive_file(repo, &url, token, budget),
        )
        .await
        .map_err(|_| anyhow!(Self::download_timeout_error(repo)))?
        .map_err(|e| Self::with_repo_context(e, repo))
    }

    /// 仅下载仓库归档到匿名临时文件（不解压落盘），供发现阶段在内存中只读 `SKILL.md`。
    pub(super) async fn download_repo_archive_bounded(
        &self,
        repo: &SkillRepo,
        platform: RepoPlatform,
        token: Option<&str>,
        budget: &SubmoduleBudget,
    ) -> Result<(fs::File, String)> {
        Self::validate_repo(repo)?;
        timeout(
            DOWNLOAD_TOTAL_TIMEOUT,
            Self::try_repo_branches(repo, platform, token.is_some(), |url| async move {
                self.download_archive_file(repo, &url, token, budget).await
            }),
        )
        .await
        .map_err(|_| anyhow!(Self::download_timeout_error(repo)))?
    }

    /// 归档地址返回 404，即这个分支（或整个仓库）不存在。
    pub(super) fn is_branch_not_found(error: &anyhow::Error) -> bool {
        serde_json::from_str::<serde_json::Value>(&error.to_string())
            .is_ok_and(|v| v["code"] == "DOWNLOAD_FAILED" && v["context"]["status"] == "404")
    }

    /// 给结构化错误补上仓库坐标。
    ///
    /// 下载 / 解压这一层只拿到 URL，报出的错误不带 owner / name；而前端文案
    /// （如 `skills.error.downloadTimeout`）要插值 `{{owner}}/{{name}}`，缺了就会把
    /// 占位符原样显示出来。已有的键不覆盖，非结构化错误原样返回。
    pub(super) fn with_repo_context(error: anyhow::Error, repo: &SkillRepo) -> anyhow::Error {
        let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&error.to_string()) else {
            return error;
        };
        let Some(context) = value
            .get_mut("context")
            .and_then(serde_json::Value::as_object_mut)
        else {
            return error;
        };
        for (key, val) in [("owner", &repo.owner), ("name", &repo.name)] {
            context
                .entry(key)
                .or_insert_with(|| serde_json::Value::String(val.clone()));
        }
        anyhow::anyhow!(value.to_string())
    }

    /// 流式下载归档到匿名临时文件，按实际字节数卡住上限。
    pub(super) async fn download_archive_file(
        &self,
        repo: &SkillRepo,
        url: &str,
        token: Option<&str>,
        budget: &SubmoduleBudget,
    ) -> Result<fs::File> {
        #[cfg(test)]
        if let Some(responses) = &self.submodule_http_fixture {
            let bytes = responses
                .get(url)
                .ok_or_else(|| anyhow!("Missing archive fixture: {url}"))?;
            budget.charge_download(bytes.len() as u64)?;
            let mut file = tempfile::tempfile()?;
            std::io::Write::write_all(&mut file, bytes)?;
            return Ok(file);
        }
        let client = Self::http_client(token.is_some())?;
        // 共享客户端不带默认 User-Agent；GitHub 归档下载对无 UA 请求更容易被限流成 429（#8813）
        let mut request = client
            .get(url)
            .header(reqwest::header::USER_AGENT, SKILL_DOWNLOAD_USER_AGENT);
        if let Some(token) = token {
            request = Self::with_bearer(request, token)?;
        }
        let response = timeout(DOWNLOAD_STALL_TIMEOUT, request.send())
            .await
            .map_err(|_| Self::download_stalled_error(repo))??;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let github = url::Url::parse(url)
                .is_ok_and(|u| matches!(u.host_str(), Some("github.com" | "api.github.com")));
            let status = status.to_string();
            return Err(anyhow::anyhow!(format_skill_error(
                "DOWNLOAD_FAILED",
                &[("status", &status)],
                Some(Self::download_failure_hint(
                    &status,
                    token.is_some(),
                    github
                )),
            )));
        }

        // 逐块读并卡住压缩体大小：`response.bytes()` 会先把攻击者控制的整个归档
        // 收进内存，之后才轮到 ZipArchive 和解压预算——那时候堆已经被吃光了。
        // 不能只信 Content-Length（可以撒谎或缺失），必须按实际收到的字节数算。
        // 归档写进匿名临时文件（关闭即删，失败路径也不留残留），内存只占一个块。
        let mut response = response;
        let mut body = std::io::BufWriter::new(tempfile::tempfile()?);
        while let Some(chunk) = timeout(DOWNLOAD_STALL_TIMEOUT, response.chunk())
            .await
            .map_err(|_| Self::download_stalled_error(repo))??
        {
            budget.charge_download(chunk.len() as u64)?;
            std::io::Write::write_all(&mut body, &chunk)?;
        }

        body.into_inner()
            .map_err(|e| anyhow::Error::from(e.into_error()))
    }

    /// 打开下载到的归档。不兼容 GitHub / GitLab / Gitea 接口的站点（如 cnb.cool，#9812）
    /// 对任何地址都回 200 的网页，拿到的不是 ZIP：报成结构化错误，让仓库显示「没有读到」
    /// 和原因，而不是 zip 库的原文。
    pub(super) fn open_downloaded_archive<R: std::io::Read + std::io::Seek>(
        reader: R,
    ) -> Result<zip::ZipArchive<R>> {
        zip::ZipArchive::new(reader).map_err(|e| {
            log::warn!("下载到的内容不是 ZIP 归档: {e}");
            anyhow::anyhow!(format_skill_error(
                "ARCHIVE_INVALID",
                &[],
                Some("checkRepoUrl"),
            ))
        })
    }

    /// Report the repository whose archive or API request stalled, including nested submodules.
    pub(super) fn download_stalled_error(repo: &SkillRepo) -> anyhow::Error {
        let seconds = DOWNLOAD_STALL_TIMEOUT.as_secs().to_string();
        anyhow!(format_skill_error(
            "DOWNLOAD_STALLED",
            &[
                ("owner", &repo.owner),
                ("name", &repo.name),
                ("timeout", &seconds)
            ],
            Some("checkNetwork"),
        ))
    }

    /// 归档下载失败时给前端的提示键。带没带令牌要分开说：私有仓库不带令牌时 GitHub、
    /// GitLab 都回 404，只说「仓库不存在」会把人引到检查地址上；带了令牌还被拒，
    /// 就是令牌本身的问题。强制登录的 Gitea 对匿名请求回 401 / 403。
    pub(super) fn download_failure_hint(
        status: &str,
        authenticated: bool,
        github: bool,
    ) -> &'static str {
        match (status, authenticated) {
            ("401", true) => "http401Token",
            ("403", true) => "http403Token",
            ("404", true) => "http404Token",
            ("401", false) => "httpAuthRequired",
            // GitHub 匿名 403 多半是限流（#8813），别的主机匿名 403 是要求登录
            ("403", false) if github => "http403",
            ("403", false) => "httpAuthRequired",
            ("404", false) => "http404",
            ("429", _) => "http429",
            _ => "checkNetwork",
        }
    }

    /// 按预算把单个归档条目写出，累计超限即中止。
    ///
    /// 逐块累加而非读取归档头里声明的 size：那个值由归档作者填写，压缩炸弹会撒谎。
    pub(super) fn copy_entry_within_budget<R: std::io::Read, W: std::io::Write>(
        reader: &mut R,
        writer: &mut W,
        total_bytes: &mut u64,
    ) -> Result<()> {
        let mut buffer = [0u8; 16 * 1024];
        loop {
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                return Ok(());
            }
            Self::charge_archive_budget(total_bytes, read as u64)?;
            writer.write_all(&buffer[..read])?;
        }
    }

    /// 把单个文件条目写到 `dest` 并计入归档预算，不足一个磁盘块的按一块补齐。
    ///
    /// 解压路径（远端归档、本地 ZIP）与 symlink 物化都经这里落盘，保证"一个文件
    /// 至少一块"的计费只有一处定义。
    pub(super) fn write_file_within_budget<R: std::io::Read>(
        reader: &mut R,
        dest: &Path,
        total_bytes: &mut u64,
    ) -> Result<()> {
        let mut writer = fs::File::create(dest)?;
        let before = *total_bytes;
        Self::copy_entry_within_budget(reader, &mut writer, total_bytes)?;
        let written = total_bytes.saturating_sub(before);
        if written < FILE_ENTRY_BUDGET_COST {
            Self::charge_archive_budget(total_bytes, FILE_ENTRY_BUDGET_COST - written)?;
        }
        Ok(())
    }

    /// 读取 symlink 条目声明的目标路径。
    ///
    /// 这条分支曾是唯一一处不经预算的解压：`read_to_string` 直接把整条解压流吞进
    /// 内存，而 zip 2.4.2 的 `make_reader`（read.rs:437-449）只叠了 CRC 校验，
    /// **没有**按声明的 uncompressed_size 截断。于是一个打着 symlink 标志、
    /// deflate 后能膨胀到数 GB 的条目就是一颗内存炸弹，且预算读数全程为 0。
    ///
    /// 超长或非 UTF-8 一律返回 `None` 让调用方跳过：合法的 symlink 目标是一条
    /// 路径，这两种形状都不可能是真实数据。
    pub(super) fn read_symlink_target<R: std::io::Read>(
        reader: &mut R,
        total_bytes: &mut u64,
    ) -> Result<Option<String>> {
        let mut raw = Vec::new();
        // 多读一个字节，用来区分"正好到上限"和"被截断"
        let mut limited = std::io::Read::take(reader, MAX_SYMLINK_TARGET_BYTES + 1);
        std::io::Read::read_to_end(&mut limited, &mut raw)?;
        if raw.len() as u64 > MAX_SYMLINK_TARGET_BYTES {
            return Ok(None);
        }
        Self::charge_archive_budget(total_bytes, raw.len() as u64)?;
        Ok(String::from_utf8(raw)
            .ok()
            .map(|target| target.trim().to_string()))
    }

    /// 建目录并按**实际新建的层数**计费。
    ///
    /// `create_dir_all` 会一次性把缺失的父目录全建出来，所以一个条目名
    /// `a/a/…/a/f.txt` 可以隐式造出几百层目录。只在 symlink 物化那条路径上给目录
    /// 计费是不够的：常规解压这条路上，不到 10_000 个条目照样能造出数百万目录，
    /// 而内容字节几乎为零。
    pub(super) fn create_dir_all_within_budget(path: &Path, total_bytes: &mut u64) -> Result<()> {
        let missing = path.ancestors().take_while(|p| !p.exists()).count() as u64;
        if missing > 0 {
            Self::charge_archive_budget(total_bytes, missing * DIRECTORY_BUDGET_COST)?;
        }
        fs::create_dir_all(path)?;
        Ok(())
    }

    /// 归档预算的唯一扣费点。
    ///
    /// 抽出来是因为「写文件内容」不是归档能消耗的唯一资源：symlink 物化出来的
    /// 目录一个字节都不写，但每一个都要占 inode 与一个目录块，而第二遍的
    /// symlink 解析可以让目录数量按层数指数增长。只按内容字节计费时，一个全是
    /// 空目录的归档能把预算读数一直停在 0。
    pub(super) fn charge_archive_budget(total_bytes: &mut u64, amount: u64) -> Result<()> {
        if total_bytes.saturating_add(amount) > MAX_ARCHIVE_TOTAL_BYTES {
            let limit_mb = (MAX_ARCHIVE_TOTAL_BYTES / 1024 / 1024).to_string();
            return Err(anyhow::anyhow!(format_skill_error(
                "ARCHIVE_TOO_LARGE",
                &[("limit_mb", &limit_mb)],
                Some("checkZipContent"),
            )));
        }
        *total_bytes += amount;
        Ok(())
    }

    /// 把 GitHub 仓库归档解压到 `dest`（剥掉归档自带的一层根目录）。
    ///
    /// 与 `download_and_extract` 分离，使 zip-slip 防护可在不联网的情况下被单测覆盖。
    #[cfg(test)]
    pub(super) fn extract_repo_archive<R: std::io::Read + std::io::Seek>(
        archive: zip::ZipArchive<R>,
        dest: &Path,
    ) -> Result<()> {
        let mut bytes = 0;
        let links = Self::extract_repo_entries_with_budget(archive, dest, &mut bytes)?;
        Self::resolve_symlinks_in_dir(dest, &links, &mut bytes)
    }

    pub(super) fn extract_repo_entries_with_budget<R: std::io::Read + std::io::Seek>(
        mut archive: zip::ZipArchive<R>,
        dest: &Path,
        total_bytes: &mut u64,
    ) -> Result<ArchiveSymlinks> {
        let root_name = if !archive.is_empty() {
            let first_file = archive.by_index(0)?;
            let name = first_file.name();
            name.split('/').next().unwrap_or("").to_string()
        } else {
            return Err(anyhow::anyhow!(format_skill_error(
                "EMPTY_ARCHIVE",
                &[],
                Some("checkRepoUrl"),
            )));
        };

        // 归档字节完全由第三方控制（仓库可经 deeplink 添加），所以解压必须限量，
        // 否则一个几 MB 的压缩炸弹就能塞满磁盘。webdav_sync/archive.rs 早有同款
        // 双重上限，这条下载路径一直没有。
        if archive.len() > MAX_ARCHIVE_ENTRIES {
            let count = archive.len().to_string();
            let limit = MAX_ARCHIVE_ENTRIES.to_string();
            return Err(anyhow::anyhow!(format_skill_error(
                "ARCHIVE_TOO_MANY_ENTRIES",
                &[("count", &count), ("limit", &limit)],
                Some("checkZipContent"),
            )));
        }
        // 第一遍：解压普通文件和目录，收集 symlink 条目
        let mut symlinks: Vec<(PathBuf, String)> = Vec::new();

        for i in 0..archive.len() {
            let mut file = archive.by_index(i)?;
            // 第一道：enclosed_name() 拒绝绝对路径、盘符前缀，以及净深度为负
            // （即逃出归档自身根目录）的条目。skill 仓库可由 deeplink 添加，
            // 压缩包内容属第三方可控输入。
            let Some(safe_path) = file.enclosed_name() else {
                log::warn!("跳过不安全的压缩包条目: {}", file.name());
                continue;
            };

            // GitHub 归档统一带一层 `<repo>-<branch>/` 根目录，需剥掉后再落盘。
            let Ok(relative_path) = safe_path.strip_prefix(&root_name) else {
                continue;
            };

            // 第二道：enclosed_name() 的保证是相对**归档根**的，且它不规范化路径
            // ——`..` 会原样留在返回值里。上面剥掉 root_name 等于花掉一级深度预算，
            // 于是 `repo-main/../evil` 这类条目仍能落到 dest 之外（Unix 逃一层；
            // Windows 上 root_name 可含反斜杠而被当作多段，逃逸深度随之放大）。
            // 因此 join 之前必须对**实际使用的相对路径**再验一次。
            if relative_path
                .components()
                .any(|c| matches!(c, Component::ParentDir))
            {
                log::warn!("跳过越界的压缩包条目: {}", file.name());
                continue;
            }

            if relative_path.as_os_str().is_empty() {
                continue;
            }

            let outpath = dest.join(relative_path);

            if file.is_symlink() {
                let Some(target) = Self::read_symlink_target(&mut file, total_bytes)? else {
                    log::warn!("跳过目标不合法的 symlink 条目: {}", file.name());
                    continue;
                };
                if let Some(parent) = outpath.parent() {
                    Self::create_dir_all_within_budget(parent, total_bytes)?;
                }
                // Pending paths can span several archives until nested mounts are ready.
                Self::charge_archive_budget(
                    total_bytes,
                    (outpath.as_os_str().len() + std::mem::size_of::<(PathBuf, String)>()) as u64,
                )?;
                symlinks.push((outpath, target));
            } else if file.is_dir() {
                Self::create_dir_all_within_budget(&outpath, total_bytes)?;
            } else {
                if let Some(parent) = outpath.parent() {
                    Self::create_dir_all_within_budget(parent, total_bytes)?;
                }
                // 按实际写入的字节累计，而不是信任归档头里声明的 size——
                // 压缩炸弹的声明值可以是假的。
                Self::write_file_within_budget(&mut file, &outpath, total_bytes)?;
            }
        }

        Ok(symlinks)
    }

    /// 与 `copy_dir_recursive` 同语义，但把写出的字节计入归档总预算。
    /// 仅用于解压期间物化 symlink——常规的目录复制（安装、备份、迁移）不该受
    /// 归档预算约束，所以两个函数刻意不合并。
    pub(super) fn copy_dir_within_budget(
        src: &Path,
        dest: &Path,
        total_bytes: &mut u64,
    ) -> Result<()> {
        Self::create_dir_all_within_budget(dest, total_bytes)?;

        for entry in fs::read_dir(src)? {
            let entry = entry?;
            let path = entry.path();
            let dest_path = dest.join(entry.file_name());

            if path.is_dir() {
                Self::copy_dir_within_budget(&path, &dest_path, total_bytes)?;
            } else {
                Self::copy_file_within_budget(&path, &dest_path, total_bytes)?;
            }
        }

        Ok(())
    }

    /// 复制单个文件并计入归档总预算，复用 `write_file_within_budget` 以保证
    /// 上限、最小计费与报错文案只有一处定义。
    pub(super) fn copy_file_within_budget(
        src: &Path,
        dest: &Path,
        total_bytes: &mut u64,
    ) -> Result<()> {
        let mut reader = fs::File::open(src)?;
        Self::write_file_within_budget(&mut reader, dest, total_bytes)
    }

    /// 递归复制目录
    pub(super) fn copy_dir_recursive(src: &Path, dest: &Path) -> Result<()> {
        fs::create_dir_all(dest)?;

        for entry in fs::read_dir(src)? {
            let entry = entry?;
            let path = entry.path();
            let dest_path = dest.join(entry.file_name());

            if path.is_dir() {
                Self::copy_dir_recursive(&path, &dest_path)?;
            } else {
                fs::copy(&path, &dest_path)?;
            }
        }

        Ok(())
    }
}
