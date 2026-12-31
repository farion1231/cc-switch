//! 更新检测：目录哈希、检查与执行更新、本地元数据刷新。

use super::update_fetch::{CheckedRepo, FetchedRepo, RemoteHashes};
use super::*;
use futures::StreamExt;

struct CopyBaselineCandidate {
    destination: PathBuf,
    expected_recorded: Option<String>,
    hash: String,
}

struct CopyRefreshCandidate {
    skill_id: String,
    installed_at: i64,
    directory: String,
    app: AppType,
    destination: PathBuf,
    expected_dest_hash: String,
}

impl SkillService {
    // ========== 更新检测 ==========

    /// 计算目录内容的 SHA-256 哈希
    ///
    /// 递归遍历目录下所有非隐藏文件，按相对路径字典序排列，
    /// 将 "相对路径\0内容\0" 逐文件 feed 给同一个 hasher。
    /// Python 字节码（`__pycache__/`、`*.pyc`）不计入，见 `collect_files_for_hash`。
    pub fn compute_dir_hash(dir: &Path) -> Result<String> {
        Self::compute_dir_hash_with(dir, true)
    }

    /// 旧版算法：字节码也计入。库里在 #7772 修复前保存的 content_hash 是用它
    /// 算的；只给 check_updates 识别并迁移这类旧缓存用。
    pub(super) fn compute_legacy_dir_hash(dir: &Path) -> Result<String> {
        Self::compute_dir_hash_with(dir, false)
    }

    pub(super) fn compute_dir_hash_with(dir: &Path, skip_bytecode: bool) -> Result<String> {
        use sha2::{Digest, Sha256};

        let mut files: Vec<PathBuf> = Vec::new();
        Self::collect_files_for_hash(dir, dir, skip_bytecode, &mut files)?;
        files.sort();

        let mut hasher = Sha256::new();
        for file_path in &files {
            let relative = file_path.strip_prefix(dir).unwrap_or(file_path);
            let rel_str = relative.to_string_lossy().replace('\\', "/");
            hasher.update(rel_str.as_bytes());
            hasher.update(b"\0");
            let content = fs::read(file_path)
                .with_context(|| format!("读取文件失败: {}", file_path.display()))?;
            hasher.update(&content);
            hasher.update(b"\0");
        }

        Ok(format!("{:x}", hasher.finalize()))
    }

    /// 递归收集目录下所有非隐藏文件。
    ///
    /// `__pycache__/` 目录与 `*.pyc` 文件是 Python 运行/导入时生成的字节码缓存，
    /// 不属于 Skill 自身内容；只跑一遍 Skill（不修改任何源文件）就会让目录哈希
    /// 发生变化，结果是 Skill 会被报为「有更新」，用户点更新又会触发整目录替
    /// 换（见 #7772）。忽略这两类条目后，运行 Skill 不再影响哈希。
    #[allow(clippy::only_used_in_recursion)]
    pub(super) fn collect_files_for_hash(
        base: &Path,
        current: &Path,
        skip_bytecode: bool,
        files: &mut Vec<PathBuf>,
    ) -> Result<()> {
        let entries = fs::read_dir(current)
            .with_context(|| format!("读取目录失败: {}", current.display()))?;
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                if skip_bytecode && name == "__pycache__" {
                    continue;
                }
                Self::collect_files_for_hash(base, &path, skip_bytecode, files)?;
            } else {
                if skip_bytecode && name.ends_with(".pyc") {
                    continue;
                }
                files.push(path);
            }
        }
        Ok(())
    }

    /// Pi copy 部署的破坏性操作需要比较完整目录树，不能沿用更新检测哈希：
    /// 隐藏文件、空目录或文件类型变化都意味着用户已修改原生目录。
    /// 但运行 Python 类 Skill 生成的普通字节码缓存（`*.pyc` 普通文件与仅含 `*.pyc`
    /// 普通文件的 `__pycache__` 真实目录）不属于用户改动，需容忍（同 #7772），同时保留对
    /// `__pycache__` 内非 `.pyc` 文件、子目录及同名符号链接/目录联接的保护。
    pub(super) fn compute_pi_deployment_hash(dir: &Path) -> Result<String> {
        Self::tree_hash(dir, false)
    }

    /// Copy 会展开源目录内的链接。仅在源端按复制后的文件类型、内容计算哈希，
    /// 目标端仍逐个检查链接本身，不能把用户替换的链接当成普通文件。
    pub(super) fn copy_source_hash(dir: &Path) -> Result<String> {
        Self::tree_hash(dir, true)
    }

    fn tree_hash(dir: &Path, follow_links: bool) -> Result<String> {
        use sha2::{Digest, Sha256};

        let mut entries = Vec::new();
        Self::collect_tree_entries(dir, follow_links, &mut entries)?;
        entries.sort();

        let mut hasher = Sha256::new();
        for path in entries {
            let relative = path.strip_prefix(dir).unwrap_or(&path);
            hasher.update(relative.to_string_lossy().replace('\\', "/").as_bytes());
            hasher.update(b"\0");

            let metadata = if follow_links {
                fs::metadata(&path)?
            } else {
                fs::symlink_metadata(&path)?
            };
            let file_type = metadata.file_type();
            if file_type.is_symlink() {
                hasher.update(b"link\0");
                hasher.update(fs::read_link(&path)?.to_string_lossy().as_bytes());
            } else if file_type.is_dir() {
                hasher.update(b"dir\0");
            } else if file_type.is_file() {
                hasher.update(b"file\0");
                hasher.update(fs::read(&path)?);
            } else {
                hasher.update(b"other\0");
            }
            hasher.update(b"\0");
        }

        Ok(format!("{:x}", hasher.finalize()))
    }

    fn copy_entry_type(entry: &fs::DirEntry, follow_links: bool) -> Result<fs::FileType> {
        let kind = entry.file_type()?;
        if follow_links && kind.is_symlink() {
            Ok(fs::metadata(entry.path())?.file_type())
        } else {
            Ok(kind)
        }
    }

    fn is_pure_pycache_dir(dir: &Path, follow_links: bool) -> Result<bool> {
        for entry in
            fs::read_dir(dir).with_context(|| format!("读取目录失败: {}", dir.display()))?
        {
            let entry = entry?;
            let file_type = Self::copy_entry_type(&entry, follow_links)?;
            let name = entry.file_name();
            let is_pyc_file =
                file_type.is_file() && name.to_str().is_some_and(|text| text.ends_with(".pyc"));
            if !is_pyc_file {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn collect_tree_entries(
        current: &Path,
        follow_links: bool,
        entries: &mut Vec<PathBuf>,
    ) -> Result<()> {
        for entry in
            fs::read_dir(current).with_context(|| format!("读取目录失败: {}", current.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            let file_type = Self::copy_entry_type(&entry, follow_links)?;
            let name = entry.file_name();
            // 仅忽略普通 Python 字节码缓存文件，目录或符号链接同名条目仍参与校验。
            if file_type.is_file() && name.to_str().is_some_and(|text| text.ends_with(".pyc")) {
                continue;
            }
            // 仅当 `__pycache__` 是真实目录且内部只含普通 `*.pyc` 文件时忽略；
            // 若里面存在用户文件、子目录或符号链接，则保留整个目录参与归属校验。
            if file_type.is_dir()
                && name == "__pycache__"
                && Self::is_pure_pycache_dir(&path, follow_links)?
            {
                continue;
            }
            entries.push(path.clone());
            if file_type.is_dir() {
                Self::collect_tree_entries(&path, follow_links, entries)?;
            }
        }
        Ok(())
    }

    /// 判定 check_updates 应使用的本地哈希。
    ///
    /// 次序关键：必须先确认 SSOT 目录存在，再信任数据库缓存的 content_hash。
    /// 换机恢复数据库备份后 Skill 文件不随库迁移，此时缓存哈希仍在而目录已
    /// 缺失；若先取缓存会把这类 Skill 误报成「无更新」，缺失状态被永久掩盖。
    /// 目录缺失 → 返回 None，与远端哈希必然不等，Skill 进入更新列表，
    /// update_skill 对缺失目录本就容忍（存在才删、随后整体复制），点更新即可重建。
    ///
    /// 返回 `(hash, freshly_computed)`；freshly_computed 表示哈希是现场算出的，
    /// 调用方应回填数据库缓存。
    pub(super) fn local_hash_for_update_check(
        ssot_dir: &Path,
        raw_directory: &str,
        cached_hash: Option<&str>,
    ) -> Option<(String, bool)> {
        // 脏 directory 会让 compute_dir_hash 递归遍历任意目录，且哈希结果经
        // 「有无更新」的界面状态泄露少量信息；无法安全拼路径时也不能报
        // 「可更新」——update_skill 会在同一校验上硬报错，只能沿用缓存。
        let directory = match Self::require_valid_directory(raw_directory) {
            Ok(d) => d,
            Err(err) => {
                log::warn!("Skill directory 非法，跳过本地目录检查: {err}");
                return cached_hash.map(|h| (h.to_string(), false));
            }
        };

        let local_dir = ssot_dir.join(&directory);
        if !local_dir.exists() {
            return None;
        }

        if let Some(h) = cached_hash {
            return Some((h.to_string(), false));
        }

        match Self::compute_dir_hash(&local_dir) {
            Ok(h) => Some((h, true)),
            Err(_) => None,
        }
    }

    /// 库里缓存的哈希是否是该远端目录按旧算法（字节码计入）算出的值。
    ///
    /// 上游仓库自带 `.pyc` / `__pycache__` 时，#7772 修复前安装的 Skill 缓存的
    /// 是旧算法的哈希，与新算法的远端哈希必然不等；不识别就会对未变化的
    /// Skill 误报「有更新」，用户点更新又是一次整目录替换。远端不含字节码时
    /// 新旧算法结果相同，前面的相等比较已经放行，不会走到这里。
    pub(super) fn is_legacy_hash_of(cached_hash: &str, remote_dir: &Path) -> bool {
        Self::compute_legacy_dir_hash(remote_dir).is_ok_and(|legacy| legacy == cached_hash)
    }

    /// 检查所有已安装 Skill 的更新
    ///
    /// 仅检查有 repo_owner 的 Skill（本地 Skill 跳过），
    /// 按仓库分组下载，避免重复下载同一仓库。
    pub async fn check_updates(&self, db: &Arc<Database>) -> Result<Vec<SkillUpdateInfo>> {
        Ok(self.check_updates_report(db, None).await?.updates)
    }

    /// 检查更新，并逐仓库报告没读到的仓库（下载失败 / 超时 / 扫描失败）。
    pub async fn check_updates_report(
        &self,
        db: &Arc<Database>,
        skill_ids: Option<&[String]>,
    ) -> Result<SkillUpdateCheckResult> {
        let skills = db.get_all_installed_skills()?;
        let mut updates = Vec::new();
        let mut failures = Vec::new();

        // 按 (host, owner, name, branch) 分组
        let mut repo_groups: HashMap<RepoCacheKey, Vec<InstalledSkill>> = HashMap::new();

        for skill in skills.into_values() {
            let (owner, name) = match (&skill.repo_owner, &skill.repo_name) {
                (Some(o), Some(n)) => (o.clone(), n.clone()),
                _ => continue,
            };
            let host = skill.repo_host.clone().unwrap_or_else(default_repo_host);
            let branch = skill
                .repo_branch
                .clone()
                .unwrap_or_else(|| "main".to_string());
            repo_groups
                .entry((host, owner, name, branch))
                .or_default()
                .push(skill);
        }

        if let Some(skill_ids) = skill_ids {
            repo_groups.retain(|_, skills| skills.iter().any(|s| skill_ids.contains(&s.id)));
        }

        let ssot_dir = Self::get_ssot_dir()?;
        let mut checked_repos = Self::load_checked_repos();
        let mut fetches = self.fetch_repo_groups(repo_groups, &checked_repos);

        while let Some((key, repo, group_skills, fetched)) = fetches.next().await {
            let (owner, name) = (&repo.owner, &repo.name);
            let snapshot = match fetched {
                Ok(FetchedRepo::Changed(snapshot)) => snapshot,
                Ok(FetchedRepo::Unchanged(remote_hashes)) => {
                    updates.extend(Self::updates_from_known_hashes(
                        &ssot_dir,
                        &group_skills,
                        &remote_hashes,
                    ));
                    continue;
                }
                Err(e) => {
                    log::warn!("检查更新时下载 {}/{} 失败: {e}", owner, name);
                    failures.push(Self::repo_failure(&repo, e.to_string()));
                    continue;
                }
            };
            let temp_dir = snapshot.temp_dir.path();
            let mut remote_hashes: RemoteHashes = group_skills
                .iter()
                .map(|skill| (skill.id.clone(), None))
                .collect();
            let mut all_hashed = true;
            let known_updates = updates.len();

            // 扫描仓库中的所有 Skill 目录
            let mut remote_skills: Vec<DiscoverableSkill> = Vec::new();
            if let Err(e) = self.scan_dir_recursive(temp_dir, temp_dir, &repo, &mut remote_skills) {
                // 扫到一半失败：已扫到的照常比对，但如实报告这个仓库可能不完整
                log::warn!("检查更新时扫描 {}/{} 失败: {e}", owner, name);
                failures.push(Self::repo_failure(&repo, e.to_string()));
                all_hashed = false;
            }

            // Remote I/O is complete. Stabilize the local DB + SSOT while hashes
            // are read and any missing hash metadata is backfilled.
            let _state_guard = skill_state_read_guard();

            for skill in &group_skills {
                let remote_match = Self::find_remote_skill_for_install(
                    &remote_skills,
                    &skill.directory,
                    skill.readme_url.as_deref(),
                );
                let remote_skill_dir = match remote_match {
                    Some(rs) => match Self::resolve_skill_source_dir(temp_dir, &rs.directory) {
                        Some(path) => path,
                        None => continue,
                    },
                    None => continue,
                };

                let remote_hash = match Self::compute_dir_hash(&remote_skill_dir) {
                    Ok(h) => h,
                    Err(e) => {
                        log::warn!("计算远程哈希失败 {}: {e}", skill.id);
                        all_hashed = false;
                        continue;
                    }
                };
                remote_hashes.insert(skill.id.clone(), Some(remote_hash.clone()));

                let local_hash = match Self::local_hash_for_update_check(
                    &ssot_dir,
                    &skill.directory,
                    skill.content_hash.as_deref(),
                ) {
                    Some((h, freshly_computed)) => {
                        if freshly_computed {
                            let _ = db.update_skill_hash(&skill.id, &h, 0);
                            Some(h)
                        } else if h != remote_hash && Self::is_legacy_hash_of(&h, &remote_skill_dir)
                        {
                            // 旧版缓存（字节码计入）与上游一致：迁移成新算法的
                            // 值，不报「有更新」；更新时间保持原值。
                            let _ = db.update_skill_hash(&skill.id, &remote_hash, skill.updated_at);
                            Some(remote_hash.clone())
                        } else {
                            Some(h)
                        }
                    }
                    None => None,
                };

                if local_hash.as_deref() != Some(&remote_hash) {
                    updates.push(SkillUpdateInfo {
                        id: skill.id.clone(),
                        name: skill.name.clone(),
                        current_hash: local_hash,
                        remote_hash,
                    });
                }
            }

            if updates.len() == known_updates {
                self.update_fetch.forget_archive(&key);
            }
            if let (true, Some(commit_sha)) = (all_hashed, snapshot.commit_sha) {
                checked_repos.insert(
                    key,
                    CheckedRepo {
                        commit_sha,
                        remote_hashes,
                    },
                );
                Self::save_checked_repos(&checked_repos);
            }
        }
        if let Some(skill_ids) = skill_ids {
            updates.retain(|update| skill_ids.contains(&update.id));
        }

        // 分组用的是 HashMap，排一下让结果稳定
        failures.sort_by(|a: &SkillRepoFailure, b| (&a.owner, &a.name).cmp(&(&b.owner, &b.name)));
        Ok(SkillUpdateCheckResult { updates, failures })
    }

    pub(super) fn repo_failure(repo: &SkillRepo, error: String) -> SkillRepoFailure {
        SkillRepoFailure {
            owner: repo.owner.clone(),
            name: repo.name.clone(),
            branch: repo.branch.clone(),
            error,
        }
    }

    pub(super) fn download_timeout_error(repo: &SkillRepo) -> String {
        let seconds = DOWNLOAD_TOTAL_TIMEOUT.as_secs().to_string();
        format_skill_error(
            "DOWNLOAD_TIMEOUT",
            &[
                ("owner", &repo.owner),
                ("name", &repo.name),
                ("timeout", &seconds),
            ],
            Some("checkNetwork"),
        )
    }

    /// 下载仓库并套上总时长上限。停滞判定在 `download_and_extract` 里逐块做，
    /// 这里只兜底「一直有零星数据却始终下不完」这种不该无限挂着的情况。
    pub(super) async fn download_repo_bounded(
        &self,
        repo: &SkillRepo,
    ) -> Result<(tempfile::TempDir, String)> {
        timeout(DOWNLOAD_TOTAL_TIMEOUT, self.download_repo(repo))
            .await
            .map_err(|_| anyhow!(Self::download_timeout_error(repo)))?
    }

    /// 持久化更新后的 Skill 元数据，并重新读取数据库中的权威应用启用状态。
    ///
    /// 更新过程包含网络下载，期间用户可能切换启用状态或卸载 Skill。这里必须
    /// 使用只更新现有记录的 DAO，避免旧快照覆盖 `enabled_*`，也避免已卸载记录
    /// 被重新插入。
    pub(super) fn persist_updated_skill_metadata(
        db: &Arc<Database>,
        updated_skill: &InstalledSkill,
    ) -> Result<InstalledSkill> {
        if !db.update_skill_metadata(updated_skill)? {
            return Err(anyhow!("Skill no longer installed: {}", updated_skill.id));
        }

        db.get_installed_skill(&updated_skill.id)?
            .ok_or_else(|| anyhow!("Skill no longer installed: {}", updated_skill.id))
    }

    /// 更新单个 Skill（重新下载并替换本地文件）
    pub async fn update_skill(&self, db: &Arc<Database>, skill_id: &str) -> Result<InstalledSkill> {
        let mut skill = db
            .get_installed_skill(skill_id)?
            .ok_or_else(|| anyhow!("Skill not found: {skill_id}"))?;
        skill.apps.pi = Self::skill_exists_in_app(&skill.directory, &AppType::Pi);
        skill.apps.omp = Self::skill_exists_in_app(&skill.directory, &AppType::Omp);

        // 本函数后续三种危险操作都用 directory 拼路径：备份源（把任意目录复制进
        // 备份区并在界面列出）、remove_dir_all（删任意目录）、copy_dir_recursive
        // （把远端仓库内容写到任意路径）。校验必须在这三者之前。
        Self::require_valid_directory(&skill.directory)?;

        let (owner, name, branch) = match (&skill.repo_owner, &skill.repo_name) {
            (Some(o), Some(n)) => (
                o.clone(),
                n.clone(),
                skill
                    .repo_branch
                    .clone()
                    .unwrap_or_else(|| "main".to_string()),
            ),
            _ => return Err(anyhow!("Cannot update local skill: {skill_id}")),
        };

        let host = skill.repo_host.clone().unwrap_or_else(default_repo_host);
        let repo = SkillRepo {
            host: host.clone(),
            owner: owner.clone(),
            name: name.clone(),
            branch: branch.clone(),
            enabled: true,
        };

        let ssot_dir = Self::get_ssot_dir()?;
        if skill.apps.pi {
            Self::get_distinct_app_skills_dir(&ssot_dir, &AppType::Pi)?;
        }
        if skill.apps.omp {
            Self::get_distinct_app_skills_dir(&ssot_dir, &AppType::Omp)?;
        }

        // 下载仓库
        let (temp_guard, used_branch) = self.fetch_repo_for_update(&repo).await?;
        let temp_dir = temp_guard.path();

        // 在解压的仓库中查找 Skill 源目录
        let mut remote_skills: Vec<DiscoverableSkill> = Vec::new();
        let _ = self.scan_dir_recursive(temp_dir, temp_dir, &repo, &mut remote_skills);

        let remote_match = Self::find_remote_skill_for_install(
            &remote_skills,
            &skill.directory,
            skill.readme_url.as_deref(),
        )
        .ok_or_else(|| {
            anyhow!(format_skill_error(
                "SKILL_DIR_NOT_FOUND",
                &[("path", &skill.directory)],
                Some("checkRepoUrl"),
            ))
        })?;

        let source =
            Self::resolve_skill_source_dir(temp_dir, &remote_match.directory).ok_or_else(|| {
                let missing = temp_dir.join(&remote_match.directory).display().to_string();
                anyhow!(format_skill_error(
                    "SKILL_DIR_NOT_FOUND",
                    &[("path", &missing)],
                    Some("checkRepoUrl"),
                ))
            })?;

        let canonical_temp = temp_dir
            .canonicalize()
            .unwrap_or_else(|_| temp_dir.to_path_buf());
        let resolved_doc_path = source
            .canonicalize()
            .ok()
            .and_then(|source| Self::doc_path_for_source(&canonical_temp, &source));

        // Downloads do not mutate local state, so acquire only now and hold the
        // guard through the SSOT replacement, DB metadata update, and app sync.
        let _state_guard = skill_state_write_guard();

        // 下载和扫描期间用户可能已经卸载了该 Skill。必须在任何备份、删除或
        // 复制之前重新确认记录仍存在；否则即使最终的 metadata UPDATE 能发现
        // 缺行，这里也会先把已卸载的 SSOT 目录重新创建出来。
        let mut current_skill = db
            .get_installed_skill(&skill.id)?
            .ok_or_else(|| anyhow!("Skill no longer installed: {}", skill.id))?;
        if current_skill.directory != skill.directory
            || current_skill.repo_host != skill.repo_host
            || current_skill.repo_owner != skill.repo_owner
            || current_skill.repo_name != skill.repo_name
            || current_skill.repo_branch != skill.repo_branch
            || current_skill.installed_at != skill.installed_at
        {
            return Err(anyhow!("Skill changed during update: {}", skill.id));
        }
        Self::require_valid_directory(&current_skill.directory)?;
        current_skill.apps.pi = Self::skill_exists_in_app(&current_skill.directory, &AppType::Pi);
        current_skill.apps.omp = Self::skill_exists_in_app(&current_skill.directory, &AppType::Omp);
        let skill = current_skill;

        let dest = ssot_dir.join(&skill.directory);
        let mut deployments = Vec::new();
        for app in [
            AppType::Pi,
            AppType::Mcode,
            AppType::Agy,
            AppType::Kimi,
            AppType::Dsh,
            AppType::Omp,
            AppType::Copilot,
            AppType::WorkBuddy,
            AppType::Codebuddy,
            AppType::StepCode,
        ] {
            if skill.apps.is_enabled_for(&app) {
                let destination =
                    Self::get_distinct_app_skills_dir(&ssot_dir, &app)?.join(&skill.directory);
                if let Some(deployment) =
                    Self::inspect_update_destination(&app, &dest, &destination, &skill.directory)?
                {
                    deployments.push((destination, deployment, app));
                }
            }
        }

        // 旧版本的普通应用副本尚未建档，须在替换主副本前用旧内容验证。
        Self::record_existing_copy_baselines(&ssot_dir, &dest, &skill);

        // 备份旧文件
        if let Err(e) = Self::create_uninstall_backup(&skill) {
            log::warn!("更新前备份 Skill {} 失败: {e}", skill.directory);
        }

        if !(skill.apps.mcode
            || skill.apps.agy
            || skill.apps.kimi
            || skill.apps.dsh
            || skill.apps.copilot
            || skill.apps.workbuddy
            || skill.apps.codebuddy
            || skill.apps.stepcode)
        {
            Self::replace_dir_staged(&source, &dest)?;
        }

        // 计算新哈希 + 解析新元数据
        let metadata_source = if skill.apps.mcode
            || skill.apps.agy
            || skill.apps.kimi
            || skill.apps.dsh
            || skill.apps.copilot
            || skill.apps.workbuddy
            || skill.apps.codebuddy
            || skill.apps.stepcode
        {
            &source
        } else {
            &dest
        };
        let new_hash = Self::compute_dir_hash(metadata_source).ok();
        let skill_md = metadata_source.join("SKILL.md");
        let (new_name, new_description) = Self::read_skill_name_desc(&skill_md, &skill.directory);

        // 更新 readme_url
        let doc_path = Self::choose_doc_path(
            resolved_doc_path,
            skill.readme_url.as_deref(),
            &skill.directory,
        );
        let readme_url = Self::build_skill_doc_url(
            self.known_platform(&host),
            &host,
            &owner,
            &name,
            &used_branch,
            &doc_path,
        );

        let updated_metadata = InstalledSkill {
            id: skill.id.clone(),
            name: new_name,
            description: new_description,
            directory: skill.directory.clone(),
            repo_host: skill.repo_host.clone(),
            repo_owner: skill.repo_owner.clone(),
            repo_name: skill.repo_name.clone(),
            repo_branch: Some(used_branch),
            readme_url,
            apps: skill.apps.clone(),
            installed_at: skill.installed_at,
            content_hash: new_hash,
            updated_at: chrono::Utc::now().timestamp(),
        };

        let mut updated_skill = if skill.apps.mcode
            || skill.apps.agy
            || skill.apps.kimi
            || skill.apps.dsh
            || skill.apps.copilot
            || skill.apps.workbuddy
            || skill.apps.codebuddy
            || skill.apps.stepcode
        {
            Self::update_managed_skill_files(
                &source,
                &dest,
                &skill.directory,
                &deployments,
                &[
                    AppType::Mcode,
                    AppType::Agy,
                    AppType::Kimi,
                    AppType::Dsh,
                    AppType::Copilot,
                    AppType::WorkBuddy,
                    AppType::Codebuddy,
                    AppType::StepCode,
                ]
                .iter()
                .filter(|app| skill.apps.is_enabled_for(app))
                .map(|app| {
                    Self::get_app_skills_dir(app)
                        .map(|dir| (dir.join(&skill.directory), app.clone()))
                })
                .collect::<Result<Vec<_>>>()?,
                || {
                    if !db.update_skill_metadata(&updated_metadata)? {
                        return Err(anyhow!("Skill no longer installed: {}", skill.id));
                    }
                    Ok(updated_metadata)
                },
            )?
        } else {
            for (destination, deployment, app) in deployments {
                Self::refresh_pi_skill_destination(
                    &dest,
                    &destination,
                    &updated_metadata.directory,
                    &deployment,
                    &app,
                )?;
            }
            Self::persist_updated_skill_metadata(db, &updated_metadata)?
        };
        updated_skill.apps.pi = Self::skill_exists_in_app(&updated_skill.directory, &AppType::Pi);
        updated_skill.apps.omp = Self::skill_exists_in_app(&updated_skill.directory, &AppType::Omp);

        // 同步到所有已启用的应用目录
        for app in updated_skill.apps.enabled_apps() {
            if matches!(
                app,
                AppType::Pi
                    | AppType::Mcode
                    | AppType::Agy
                    | AppType::Kimi
                    | AppType::Dsh
                    | AppType::Omp
                    | AppType::Copilot
                    | AppType::WorkBuddy
                    | AppType::Codebuddy
                    | AppType::StepCode
            ) {
                continue;
            }
            if let Err(e) = Self::sync_to_app_dir(&updated_skill.directory, &app) {
                log::warn!("同步更新后的 skill 到 {:?} 失败: {e}", app);
            }
        }

        log::info!("Skill {} 更新成功", updated_skill.name);
        Ok(updated_skill)
    }

    /// 更新时检查一个应用目录里的同名条目。Pi / Omp / Step Code 的技能目录可能由外部工具管理，同名
    /// 条目可能是指向别处（如 `~/.agents/skills/`）的软链或用户自己的目录：这类条目不归
    /// CC Switch，跳过不刷新，其余应用照常更新，而不是让整个更新失败（#6675）。其他应用
    /// 仍按原规则拒绝。
    pub(super) fn inspect_update_destination(
        app: &AppType,
        source: &Path,
        destination: &Path,
        directory: &str,
    ) -> Result<Option<PiSkillDeployment>> {
        match Self::inspect_pi_skill_destination(source, destination, directory, app) {
            Err(error) if matches!(app, AppType::Pi | AppType::Omp | AppType::StepCode) => {
                log::warn!(
                    "跳过更新 {:?} 中不受 CC Switch 管理的同名 Skill {}: {error}",
                    app,
                    destination.display()
                );
                Ok(None)
            }
            other => other,
        }
    }

    /// Copy `source` into a sibling staging directory first and only then swap it
    /// in for `dest`, so a copy that fails part-way (I/O error, permissions, path
    /// length) leaves the installed skill untouched instead of deleting it (#9521).
    pub(super) fn replace_dir_staged(source: &Path, dest: &Path) -> Result<()> {
        let parent = dest.parent().context("Skill destination has no parent")?;
        fs::create_dir_all(parent)?;
        let staging = tempfile::Builder::new()
            .prefix(".skill-update-")
            .tempdir_in(parent)?;
        let replacement = staging.path().join("new");
        Self::copy_dir_recursive(source, &replacement)?;

        let previous = staging.path().join("old");
        let existed = dest.exists() || Self::is_symlink(dest);
        if existed {
            fs::rename(dest, &previous)?;
        }
        if let Err(error) = fs::rename(&replacement, dest) {
            if existed {
                if let Err(restore_error) = fs::rename(&previous, dest) {
                    let kept = staging.keep();
                    return Err(anyhow!(
                        "{error}; restoring the previous skill failed: {restore_error}; previous copy kept at {}",
                        kept.join("old").display()
                    ));
                }
            }
            return Err(error.into());
        }
        // The new copy is in place; a leftover staging dir is hidden from skill
        // scans, so failing to delete it only warrants a warning.
        let staging_path = staging.path().to_path_buf();
        if let Err(error) = staging.close() {
            log::warn!(
                "Skill updated, but removing staging dir {} failed: {error}",
                staging_path.display()
            );
        }
        Ok(())
    }

    // Keep the old SSOT and native copies until metadata is committed. In particular,
    // a failed native write must not make the old copy appear to be a user edit.
    #[cfg(test)]
    pub(super) fn update_mcode_skill_files<T>(
        source: &Path,
        ssot: &Path,
        directory: &str,
        deployments: &[(PathBuf, PiSkillDeployment, AppType)],
        commit: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        Self::update_managed_skill_files(
            source,
            ssot,
            directory,
            deployments,
            &[(
                Self::get_app_skills_dir(&AppType::Mcode)?.join(directory),
                AppType::Mcode,
            )],
            commit,
        )
    }

    pub(super) fn update_managed_skill_files<T>(
        source: &Path,
        ssot: &Path,
        directory: &str,
        deployments: &[(PathBuf, PiSkillDeployment, AppType)],
        native_targets: &[(PathBuf, AppType)],
        commit: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        Self::validate_sync_source_dir(source, directory)?;
        let mut targets = vec![(ssot.to_path_buf(), false, false, None)];
        for (destination, deployment, app) in deployments {
            Self::ensure_pi_skill_destination_matches(ssot, destination, directory, app)?;
            let use_symlink = matches!(deployment, PiSkillDeployment::Symlink { .. })
                && !Self::app_requires_copy_sync(app);
            let strict_symlink = use_symlink
                && (Self::effective_sync_method(app, destination) == SyncMethod::Symlink
                    || Self::is_symlink(destination));
            targets.push((
                destination.clone(),
                use_symlink,
                strict_symlink,
                Some(deployment),
            ));
        }
        for (native, app) in native_targets {
            if !native.exists() && !Self::is_symlink(native) {
                let effective = Self::effective_sync_method(app, native);
                targets.push((
                    native.clone(),
                    effective != SyncMethod::Copy,
                    effective == SyncMethod::Symlink,
                    None,
                ));
            }
        }

        let mut staged = Vec::new();
        for (destination, symlink, strict_symlink, expected) in targets {
            let parent = destination
                .parent()
                .context("Skill destination has no parent")?;
            fs::create_dir_all(parent)?;
            let staging = tempfile::Builder::new()
                .prefix(".managed-skill-update-")
                .tempdir_in(parent)?;
            let replacement = staging.path().join("new");
            let mut copied_hash = None;
            if symlink {
                if let Err(error) = Self::create_symlink(ssot, &replacement) {
                    if strict_symlink {
                        return Err(error);
                    }
                    Self::copy_dir_recursive(source, &replacement)?;
                    copied_hash = Some(Self::compute_pi_deployment_hash(&replacement)?);
                }
            } else {
                Self::copy_dir_recursive(source, &replacement)?;
                copied_hash = Some(Self::compute_pi_deployment_hash(&replacement)?);
            }
            staged.push((destination, staging, copied_hash, expected));
        }

        let mut changed = 0;
        let result = (|| {
            for (destination, staging, _, expected) in &staged {
                let previous = staging.path().join("old");
                if destination.try_exists()? || Self::is_symlink(destination) {
                    if destination != ssot && expected.is_none() {
                        return Err(anyhow!(
                            "Skill 目标已被创建，拒绝覆盖: {}",
                            destination.display()
                        ));
                    }
                    fs::rename(destination, &previous)?;
                } else if expected.is_some() {
                    return Err(anyhow!("Skill 目标已被移除: {}", destination.display()));
                }
                changed += 1;
                if let Some(deployment) = expected {
                    Self::verify_previous_deployment(destination, &previous, deployment)?;
                }
                fs::rename(staging.path().join("new"), destination)?;
            }
            commit()
        })();
        if let Err(error) = result {
            let mut rollback_errors = Vec::new();
            for (destination, staging, _, _) in staged[..changed].iter().rev() {
                let restore = || -> Result<()> {
                    Self::remove_path(destination)?;
                    let old = staging.path().join("old");
                    if old.exists() || Self::is_symlink(&old) {
                        fs::rename(old, destination)?;
                    }
                    Ok(())
                };
                if let Err(restore_error) = restore() {
                    rollback_errors.push(format!("{}: {restore_error}", destination.display()));
                }
            }
            if !rollback_errors.is_empty() {
                let backups: Vec<_> = staged
                    .into_iter()
                    .map(|(_, stage, _, _)| stage.keep())
                    .collect();
                return Err(anyhow!(
                    "{error}; MiniMax Code Skill rollback failed: {}; backups: {backups:?}",
                    rollback_errors.join("; ")
                ));
            }
            return Err(error);
        }
        let mut recorded_copies = Vec::new();
        for (destination, _, copied_hash, _) in staged.iter().skip(1) {
            if let Some(hash) = copied_hash {
                recorded_copies.push((destination.clone(), hash.clone()));
            } else {
                Self::clear_copy_hash(destination);
            }
        }
        Self::record_copy_hashes(&recorded_copies);
        result
    }

    /// 为本地 Skill（无仓库来源）刷新过期元数据（name/description/content_hash）。
    ///
    /// 手动编辑 SSOT 目录下的 SKILL.md 后，数据库元数据仍是安装时的快照，
    /// 技能列表会一直显示旧描述（issue #7848）。按 content_hash 失配检测
    /// 本地文件变化并回写重新解析的结果。仓库 Skill 不在此处理：其哈希
    /// 语义由 check_updates / update_skill 管理，重算会干扰远端更新比对。
    ///
    /// 目录哈希可能很慢，因此只在快照技能列表时短暂持有读锁，扫描本身不占
    /// 全局写锁（否则技能开关等同步命令会一直等扫描结束）；写回时再短持写锁，
    /// 重新读取并核对安装代次、目录与旧哈希，避免覆盖扫描期间的并发更新。
    pub fn refresh_local_skill_metadata(db: &Arc<Database>) -> Result<usize> {
        if !Feature::Skills.enabled() {
            return Ok(0);
        }
        let ssot_dir = Self::get_ssot_dir()?;
        let skills = {
            let _state_guard = skill_state_read_guard();
            db.get_all_installed_skills()?
        };
        let metadata_candidates = Self::scan_local_skill_metadata_candidates(&ssot_dir, &skills)?;
        let (copy_baselines, copy_refreshes) =
            Self::collect_local_copy_sync_candidates(&ssot_dir, &skills);
        if metadata_candidates.is_empty() && copy_baselines.is_empty() && copy_refreshes.is_empty()
        {
            return Ok(0);
        }

        let _state_guard = skill_state_write_guard();
        // 等待写锁期间可能发生了 SSOT 迁移；旧目录上的扫描结果不能写回。
        if Self::get_ssot_dir()?.as_path() != ssot_dir {
            return Ok(0);
        }
        let refreshed = Self::apply_local_skill_metadata_candidates(db, metadata_candidates)?;
        Self::apply_copy_baseline_candidates(copy_baselines);
        Self::apply_copy_refresh_candidates(&ssot_dir, db, copy_refreshes)?;
        Ok(refreshed)
    }

    /// 调用方必须持有 [`skill_state_write_guard`]。
    /// 供 `resync_all_apps` 在重新同步前先刷一遍本地 Skill 的过期元数据。
    pub(super) fn refresh_local_skill_metadata_unlocked(db: &Arc<Database>) -> Result<usize> {
        let ssot_dir = Self::get_ssot_dir()?;
        let skills = db.get_all_installed_skills()?;
        let candidates = Self::scan_local_skill_metadata_candidates(&ssot_dir, &skills)?;
        if candidates.is_empty() {
            return Ok(0);
        }
        Self::apply_local_skill_metadata_candidates(db, candidates)
    }

    #[cfg(test)]
    pub(super) fn refresh_local_skill_metadata_in(
        ssot_dir: &Path,
        db: &Arc<Database>,
    ) -> Result<usize> {
        let candidates = Self::collect_local_skill_metadata_candidates(ssot_dir, db)?;
        if candidates.is_empty() {
            return Ok(0);
        }
        let _state_guard = skill_state_write_guard();
        Self::apply_local_skill_metadata_candidates(db, candidates)
    }

    #[cfg(test)]
    pub(super) fn collect_local_skill_metadata_candidates(
        ssot_dir: &Path,
        db: &Arc<Database>,
    ) -> Result<Vec<LocalSkillMetadataCandidate>> {
        let skills = {
            let _state_guard = skill_state_read_guard();
            db.get_all_installed_skills()?
        };
        Self::scan_local_skill_metadata_candidates(ssot_dir, &skills)
    }

    fn scan_local_skill_metadata_candidates(
        ssot_dir: &Path,
        skills: &indexmap::IndexMap<String, InstalledSkill>,
    ) -> Result<Vec<LocalSkillMetadataCandidate>> {
        let mut candidates = Vec::new();

        for skill in skills.values() {
            if skill.repo_owner.is_some() {
                continue;
            }
            let directory = match Self::require_valid_directory(&skill.directory) {
                Ok(d) => d,
                Err(err) => {
                    log::warn!("Skill directory 非法，跳过元数据刷新: {err}");
                    continue;
                }
            };
            let local_dir = ssot_dir.join(&directory);
            let skill_md = local_dir.join("SKILL.md");
            if !skill_md.is_file() {
                continue;
            }
            let new_hash = match Self::compute_dir_hash(&local_dir) {
                Ok(h) => h,
                Err(err) => {
                    log::warn!("计算 Skill {directory} 哈希失败，跳过元数据刷新: {err}");
                    continue;
                }
            };
            if skill.content_hash.as_deref() == Some(new_hash.as_str()) {
                continue;
            }
            let (new_name, new_description) = Self::read_skill_name_desc(&skill_md, &directory);
            candidates.push(LocalSkillMetadataCandidate {
                id: skill.id.clone(),
                directory,
                installed_at: skill.installed_at,
                previous_hash: skill.content_hash.clone(),
                name: new_name,
                description: new_description,
                new_hash,
            });
        }

        Ok(candidates)
    }

    fn collect_local_copy_sync_candidates(
        ssot_dir: &Path,
        skills: &indexmap::IndexMap<String, InstalledSkill>,
    ) -> (Vec<CopyBaselineCandidate>, Vec<CopyRefreshCandidate>) {
        let copy_state = Self::load_copy_state_snapshot();
        let mut baselines = Vec::new();
        let mut refreshes = Vec::new();

        for skill in skills.values() {
            let is_local = skill.repo_owner.is_none();
            let Ok(directory) = Self::require_valid_directory(&skill.directory) else {
                continue;
            };
            let local_dir = ssot_dir.join(&directory);
            if !local_dir.join("SKILL.md").is_file() {
                continue;
            }

            let mut copy_targets = Vec::new();
            for app in Feature::Skills.apps() {
                if matches!(app, AppType::ClaudeDesktop | AppType::OpenClaw) {
                    continue;
                }
                if !matches!(app, AppType::Pi | AppType::Omp) && !skill.apps.is_enabled_for(&app) {
                    continue;
                }
                let Ok(app_dir) = Self::get_distinct_app_skills_dir(ssot_dir, &app) else {
                    continue;
                };
                let dest = app_dir.join(&directory);
                if Self::is_symlink(&dest) || !dest.is_dir() {
                    continue;
                }
                let recorded = copy_state.get(&Self::copy_state_key(&dest));
                if !is_local {
                    // 仓库 Skill 仅在尚无记录时补录存量 Copy 基线，已有记录时零额外哈希开销。
                    if Self::is_sync_managed_app(&app) && recorded.is_none() {
                        copy_targets.push((app, dest, None));
                    }
                    continue;
                }
                // Pi/Omp 的启用标记来自目录存在性，不能据此认领独立安装的同名目录。
                if recorded.is_some() || Self::is_sync_managed_app(&app) {
                    copy_targets.push((app, dest, recorded));
                }
            }

            if copy_targets.is_empty() {
                continue;
            }

            let Ok(ssot_deploy_hash) = Self::copy_source_hash(&local_dir) else {
                continue;
            };

            for (app, dest, recorded) in copy_targets {
                match recorded {
                    Some(recorded_hash) if recorded_hash == &ssot_deploy_hash => {}
                    Some(recorded_hash) => match Self::compute_pi_deployment_hash(&dest) {
                        Ok(dest_hash) if dest_hash == ssot_deploy_hash => {
                            // 副本内容已与主副本一致时顺手修正过期记录，避免后续编辑被误判冲突。
                            baselines.push(CopyBaselineCandidate {
                                destination: dest,
                                expected_recorded: Some(recorded_hash.clone()),
                                hash: dest_hash,
                            });
                        }
                        Ok(dest_hash) if &dest_hash == recorded_hash => {
                            refreshes.push(CopyRefreshCandidate {
                                skill_id: skill.id.clone(),
                                installed_at: skill.installed_at,
                                directory: directory.clone(),
                                app,
                                destination: dest,
                                expected_dest_hash: dest_hash,
                            });
                        }
                        Ok(_) => {
                            log::warn!(
                                "检测到 {} 中的本地 Skill 副本 {} 已被手工修改，跳过自动刷新",
                                app.display_name(),
                                directory
                            );
                        }
                        Err(err) => {
                            log::warn!(
                                "校验 {} 中的 Skill 副本 {} 哈希失败，跳过自动刷新: {err}",
                                app.display_name(),
                                directory
                            );
                        }
                    },
                    None => {
                        if let Ok(dest_hash) = Self::compute_pi_deployment_hash(&dest) {
                            if dest_hash == ssot_deploy_hash {
                                baselines.push(CopyBaselineCandidate {
                                    destination: dest,
                                    expected_recorded: None,
                                    hash: dest_hash,
                                });
                            }
                        }
                    }
                }
            }
        }

        (baselines, refreshes)
    }

    fn apply_copy_baseline_candidates(candidates: Vec<CopyBaselineCandidate>) {
        if candidates.is_empty() {
            return;
        }
        let mut verified = Vec::new();
        for candidate in candidates {
            if Self::is_symlink(&candidate.destination) || !candidate.destination.is_dir() {
                continue;
            }
            if Self::recorded_copy_hash(&candidate.destination).as_deref()
                != candidate.expected_recorded.as_deref()
            {
                continue;
            }
            if Self::compute_pi_deployment_hash(&candidate.destination)
                .is_ok_and(|hash| hash == candidate.hash)
            {
                verified.push((candidate.destination, candidate.hash));
            }
        }
        Self::record_copy_hashes(&verified);
    }

    fn apply_copy_refresh_candidates(
        ssot_dir: &Path,
        db: &Arc<Database>,
        candidates: Vec<CopyRefreshCandidate>,
    ) -> Result<()> {
        for candidate in candidates {
            if !Feature::Skills.enabled_for(&candidate.app) {
                continue;
            }
            let Some(skill) = db.get_installed_skill(&candidate.skill_id)? else {
                continue;
            };
            if skill.installed_at != candidate.installed_at
                || skill.directory != candidate.directory
                || skill.repo_owner.is_some()
            {
                continue;
            }
            if !matches!(candidate.app, AppType::Pi | AppType::Omp)
                && !skill.apps.is_enabled_for(&candidate.app)
            {
                continue;
            }
            let Ok(current_app_dir) = Self::get_distinct_app_skills_dir(ssot_dir, &candidate.app)
            else {
                continue;
            };
            if current_app_dir.join(&candidate.directory) != candidate.destination {
                continue;
            }
            if Self::is_symlink(&candidate.destination) || !candidate.destination.is_dir() {
                continue;
            }
            if Self::recorded_copy_hash(&candidate.destination).as_deref()
                != Some(candidate.expected_dest_hash.as_str())
            {
                continue;
            }
            let source = ssot_dir.join(&candidate.directory);
            if let Err(err) = Self::deploy_skill(
                &source,
                &candidate.destination,
                &candidate.directory,
                SwapMode::Verified(Some(&PiSkillDeployment::Copy {
                    expected_hash: candidate.expected_dest_hash,
                })),
                SyncMethod::Copy,
                None,
            ) {
                log::warn!(
                    "自动刷新本地 Skill {} 的 {:?} 副本失败，已跳过: {err:#}",
                    candidate.directory,
                    candidate.app
                );
            } else {
                log::info!(
                    "已自动刷新本地 Skill {} 的 {:?} 副本",
                    candidate.directory,
                    candidate.app
                );
            }
        }
        Ok(())
    }

    /// 调用方必须持有 [`skill_state_write_guard`]。
    pub(super) fn apply_local_skill_metadata_candidates(
        db: &Arc<Database>,
        candidates: Vec<LocalSkillMetadataCandidate>,
    ) -> Result<usize> {
        let mut refreshed = 0;
        for candidate in candidates {
            let Some(mut skill) = db.get_installed_skill(&candidate.id)? else {
                continue;
            };
            if skill.installed_at != candidate.installed_at
                || skill.directory != candidate.directory
                || skill.repo_owner.is_some()
                || skill.content_hash != candidate.previous_hash
            {
                continue;
            }
            skill.name = candidate.name;
            skill.description = candidate.description;
            skill.content_hash = Some(candidate.new_hash);
            skill.updated_at = chrono::Utc::now().timestamp();
            if db.update_skill_metadata(&skill)? {
                refreshed += 1;
                log::info!("已刷新本地 Skill {} 的过期元数据", candidate.directory);
            }
        }
        Ok(refreshed)
    }
}
