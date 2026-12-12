//! 卸载备份：创建、列出、删除、恢复。

use super::*;

impl SkillService {
    pub fn list_backups() -> Result<Vec<SkillBackupEntry>> {
        let backup_dir = Self::get_backup_dir()?;
        let mut entries = Vec::new();

        for entry in fs::read_dir(&backup_dir)? {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    log::warn!("读取 Skill 备份目录项失败: {err}");
                    continue;
                }
            };
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }

            match Self::read_backup_metadata(&path) {
                Ok(metadata) => entries.push(SkillBackupEntry {
                    backup_id: entry.file_name().to_string_lossy().to_string(),
                    backup_path: path.to_string_lossy().to_string(),
                    created_at: metadata.backup_created_at,
                    skill: metadata.skill,
                }),
                Err(err) => {
                    log::warn!("解析 Skill 备份失败 {}: {err:#}", path.display());
                }
            }
        }

        entries.sort_by_key(|entry| std::cmp::Reverse(entry.created_at));
        Ok(entries)
    }

    pub fn delete_backup(backup_id: &str) -> Result<()> {
        let backup_path = Self::backup_path_for_id(backup_id)?;
        let metadata = fs::symlink_metadata(&backup_path)
            .with_context(|| format!("failed to access {}", backup_path.display()))?;

        if !metadata.is_dir() {
            return Err(anyhow!(
                "Skill backup is not a directory: {}",
                backup_path.display()
            ));
        }

        fs::remove_dir_all(&backup_path)
            .with_context(|| format!("failed to delete {}", backup_path.display()))?;

        log::info!("Skill 备份已删除: {}", backup_path.display());
        Ok(())
    }

    pub fn restore_from_backup(
        db: &Arc<Database>,
        backup_id: &str,
        current_app: &AppType,
    ) -> Result<InstalledSkill> {
        let _state_guard = skill_state_write_guard();
        let backup_path = Self::backup_path_for_id(backup_id)?;
        let metadata = Self::read_backup_metadata(&backup_path)?;
        let backup_skill_dir = backup_path.join("skill");
        if !backup_skill_dir.join("SKILL.md").exists() {
            return Err(anyhow!(
                "Skill backup is invalid or missing SKILL.md: {}",
                backup_path.display()
            ));
        }

        let existing_skills = db.get_all_installed_skills()?;
        if existing_skills.contains_key(&metadata.skill.id)
            || existing_skills.values().any(|skill| {
                skill
                    .directory
                    .eq_ignore_ascii_case(&metadata.skill.directory)
            })
        {
            return Err(anyhow!(
                "Skill already exists, please uninstall the current one first: {}",
                metadata.skill.directory
            ));
        }

        // meta.json 是文件内容（可能来自手工放置或不可信备份），directory 此前
        // 未经任何校验就直接 join——可穿越出 SSOT 目录写任意位置。必须先校验。
        let directory = Self::require_valid_directory(&metadata.skill.directory)?;

        let ssot_dir = Self::get_ssot_dir()?;
        let restore_path = ssot_dir.join(&directory);
        if restore_path.exists() || Self::is_symlink(&restore_path) {
            return Err(anyhow!(
                "Restore target already exists: {}",
                restore_path.display()
            ));
        }

        let mut restored_skill = metadata.skill;
        restored_skill.directory = directory;
        restored_skill.installed_at = Utc::now().timestamp();
        restored_skill.apps = SkillApps::only(current_app);
        restored_skill.updated_at = 0;

        Self::copy_dir_recursive(&backup_skill_dir, &restore_path)?;

        // 重新计算内容哈希
        restored_skill.content_hash = Self::compute_dir_hash(&restore_path).ok();

        if let Err(err) = db.save_skill(&restored_skill) {
            let _ = fs::remove_dir_all(&restore_path);
            return Err(err.into());
        }

        if !restored_skill.apps.is_empty() {
            if let Err(err) = Self::sync_to_app_dir(&restored_skill.directory, current_app) {
                let _ = db.delete_skill(&restored_skill.id);
                let _ = fs::remove_dir_all(&restore_path);
                return Err(err);
            }
        }

        log::info!(
            "Skill {} 已从备份恢复到 {}",
            restored_skill.name,
            restore_path.display()
        );

        Ok(restored_skill)
    }

    pub(super) fn resolve_uninstall_backup_source_excluding(
        skill: &InstalledSkill,
        excluded_paths: &[PathBuf],
    ) -> Result<Option<PathBuf>> {
        // 返回值会被整目录复制进 ~/.cc-switch/skill-backups/ 并由 get_skill_backups
        // 在界面上列出——脏 directory 在这里等于任意文件读取 + 外泄通道。
        let directory = Self::require_valid_directory(&skill.directory)?;

        let ssot_path = Self::get_ssot_dir()?.join(&directory);
        if ssot_path.is_dir()
            && !excluded_paths
                .iter()
                .any(|path| Self::paths_overlap(&ssot_path, path))
        {
            return Ok(Some(ssot_path));
        }

        for app in AppType::all() {
            if matches!(
                app,
                AppType::Mcode
                    | AppType::Agy
                    | AppType::Kimi
                    | AppType::Dsh
                    | AppType::Copilot
                    | AppType::WorkBuddy
                    | AppType::Codebuddy
            ) && !skill.apps.is_enabled_for(&app)
            {
                continue;
            }
            let app_dir = match Self::get_app_skills_dir(&app) {
                Ok(dir) => dir,
                Err(_) => continue,
            };
            let candidate = app_dir.join(&directory);
            if candidate.is_dir()
                && !excluded_paths
                    .iter()
                    .any(|path| Self::paths_overlap(&candidate, path))
            {
                return Ok(Some(candidate));
            }
        }

        Ok(None)
    }

    pub(super) fn sanitize_backup_segment(segment: &str) -> String {
        let sanitized = segment
            .chars()
            .map(|c| match c {
                'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.' => c,
                _ => '-',
            })
            .collect::<String>()
            .trim_matches('-')
            .to_string();

        if sanitized.is_empty() {
            "skill".to_string()
        } else {
            sanitized
        }
    }

    pub(super) fn cleanup_old_skill_backups(dir: &Path) -> Result<()> {
        let mut entries = fs::read_dir(dir)?
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| {
                let metadata = entry.metadata().ok()?;
                if !metadata.is_dir() {
                    return None;
                }
                Some((entry.path(), metadata.modified().ok()))
            })
            .collect::<Vec<_>>();

        if entries.len() <= SKILL_BACKUP_RETAIN_COUNT {
            return Ok(());
        }

        entries.sort_by_key(|(_, modified)| *modified);
        let remove_count = entries.len().saturating_sub(SKILL_BACKUP_RETAIN_COUNT);

        for (path, _) in entries.into_iter().take(remove_count) {
            fs::remove_dir_all(&path)?;
        }

        Ok(())
    }

    pub(super) fn backup_path_for_id(backup_id: &str) -> Result<PathBuf> {
        if backup_id.contains("..")
            || backup_id.contains('/')
            || backup_id.contains('\\')
            || backup_id.trim().is_empty()
        {
            return Err(anyhow!("Invalid backup id: {backup_id}"));
        }

        Ok(Self::get_backup_dir()?.join(backup_id))
    }

    pub(super) fn read_backup_metadata(backup_path: &Path) -> Result<SkillBackupMetadata> {
        let metadata_path = backup_path.join("meta.json");
        let content = fs::read_to_string(&metadata_path)
            .with_context(|| format!("failed to read {}", metadata_path.display()))?;
        serde_json::from_str(&content)
            .with_context(|| format!("failed to parse {}", metadata_path.display()))
    }

    pub(super) fn create_uninstall_backup(skill: &InstalledSkill) -> Result<Option<PathBuf>> {
        Self::create_uninstall_backup_excluding(skill, &[])
    }

    pub(super) fn create_uninstall_backup_excluding(
        skill: &InstalledSkill,
        excluded_paths: &[PathBuf],
    ) -> Result<Option<PathBuf>> {
        let Some(source_path) =
            Self::resolve_uninstall_backup_source_excluding(skill, excluded_paths)?
        else {
            log::warn!(
                "Skill {} 卸载前未找到可备份的目录，将跳过备份",
                skill.directory
            );
            return Ok(None);
        };

        let backup_root = Self::get_backup_dir()?;
        let timestamp = Utc::now().format("%Y%m%d_%H%M%S");
        let slug = Self::sanitize_backup_segment(&skill.directory);
        let mut backup_path = backup_root.join(format!("{timestamp}_{slug}"));
        let mut counter = 1;
        while backup_path.exists() {
            backup_path = backup_root.join(format!("{timestamp}_{slug}_{counter}"));
            counter += 1;
        }

        let write_backup = || -> Result<()> {
            let skill_backup_dir = backup_path.join("skill");
            Self::copy_dir_recursive(&source_path, &skill_backup_dir)?;

            let metadata = SkillBackupMetadata {
                skill: skill.clone(),
                backup_created_at: Utc::now().timestamp(),
                source_path: source_path.to_string_lossy().to_string(),
            };
            let metadata_path = backup_path.join("meta.json");
            let metadata_json = serde_json::to_string_pretty(&metadata)
                .context("failed to serialize skill backup metadata")?;
            fs::write(&metadata_path, metadata_json)
                .with_context(|| format!("failed to write {}", metadata_path.display()))?;
            Ok(())
        };

        if let Err(err) = write_backup() {
            let _ = fs::remove_dir_all(&backup_path);
            return Err(err);
        }

        if let Err(err) = Self::cleanup_old_skill_backups(&backup_root) {
            log::warn!("清理旧 Skill 备份失败: {err:#}");
        }

        log::info!(
            "Skill {} 已在卸载前备份到 {}",
            skill.name,
            backup_path.display()
        );

        Ok(Some(backup_path))
    }

    /// 解析 ZIP 中的符号链接：将目标内容复制到 symlink 位置
    ///
    /// GitHub ZIP 归档保留了 symlink 元数据，解压时可通过 `is_symlink()` 检测。
    /// 此方法将 symlink 解析为实际文件/目录内容（而非创建真实 symlink），
    /// 以确保跨平台兼容且 skill 内容自包含。
    pub(super) fn resolve_symlinks_in_dir(
        base_dir: &Path,
        symlinks: &[(PathBuf, String)],
        total_bytes: &mut u64,
    ) -> Result<()> {
        Self::resolve_archive_links(base_dir, symlinks, total_bytes, &mut |_, _| {})
    }

    pub(super) fn resolve_archive_links(
        base_dir: &Path,
        symlinks: &[(PathBuf, String)],
        total_bytes: &mut u64,
        on_directory_copy: &mut dyn FnMut(&Path, &Path),
    ) -> Result<()> {
        if symlinks.is_empty() {
            return Ok(());
        }
        let root = base_dir.canonicalize()?;
        let mut links = PendingArchiveLinks {
            root: &root,
            targets: std::collections::BTreeMap::new(),
            total_bytes,
            on_directory_copy,
        };
        for (path, target) in symlinks {
            let Some((parent, name)) = path.parent().zip(path.file_name()) else {
                continue;
            };
            Self::create_dir_all_within_budget(parent, links.total_bytes)?;
            let dest = parent.canonicalize()?.join(name);
            if dest.starts_with(&root) {
                links.targets.insert(dest, target);
            }
        }
        links.materialize()
    }
}

// Each pending destination is removed once. The ordered map also lets directory
// aliases find pending descendants without rescanning unrelated archive entries.
struct PendingArchiveLinks<'a> {
    root: &'a Path,
    targets: std::collections::BTreeMap<PathBuf, &'a str>,
    total_bytes: &'a mut u64,
    on_directory_copy: &'a mut dyn FnMut(&Path, &Path),
}

enum ArchiveLinkSource {
    Resolved(PathBuf),
    Pending(PathBuf),
}

impl<'a> PendingArchiveLinks<'a> {
    fn materialize(&mut self) -> Result<()> {
        let mut active = std::collections::BTreeMap::new();
        let mut stack = Vec::new();
        while let Some(link) = self.targets.pop_first() {
            active.insert(link.0.clone(), link.1);
            stack.push(link);
            while let Some((dest, target)) = stack.last() {
                let source = dest
                    .parent()
                    .expect("archive link has a parent")
                    .join(target);
                if let Some(dependency) = self.copy_or_find_dependency(&source, dest, &active)? {
                    active.insert(dependency.0.clone(), dependency.1);
                    stack.push(dependency);
                } else {
                    active.remove(dest);
                    stack.pop();
                }
            }
        }
        Ok(())
    }

    // Resolve each directory alias before resuming the path below it. Two distinct
    // files may refer through the same alias. Only a recursive target is a cycle.
    fn resolve_source(
        &self,
        source: &Path,
        active: &std::collections::BTreeMap<PathBuf, &'a str>,
    ) -> Option<ArchiveLinkSource> {
        let mut source = source.to_owned();
        let mut resolving = HashSet::new();
        let mut directories = HashMap::<PathBuf, PathBuf>::new();
        let mut suffixes = Vec::<(PathBuf, PathBuf)>::new();
        loop {
            match source.canonicalize() {
                Ok(path) => {
                    if !path.starts_with(self.root) {
                        return None;
                    }
                    let Some((alias, suffix)) = suffixes.pop() else {
                        return Some(ArchiveLinkSource::Resolved(path));
                    };
                    if !path.is_dir() || alias.starts_with(&path) {
                        return None;
                    }
                    source = path.join(suffix);
                    resolving.remove(&alias);
                    directories.insert(alias, path);
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    let (prefix, missing) = source.ancestors().find_map(|prefix| {
                        Some((
                            prefix,
                            prefix
                                .parent()?
                                .canonicalize()
                                .ok()?
                                .join(prefix.file_name()?),
                        ))
                    })?;
                    if prefix == source && suffixes.is_empty() {
                        return Some(ArchiveLinkSource::Pending(missing));
                    }
                    let suffix = source.strip_prefix(prefix).ok()?.to_owned();
                    if let Some(dir) = directories.get(&missing) {
                        source = dir.join(suffix);
                        continue;
                    }
                    let target = active
                        .get(&missing)
                        .or_else(|| self.targets.get(&missing))?;
                    if !resolving.insert(missing.clone()) {
                        return None;
                    }
                    source = missing.parent()?.join(target);
                    suffixes.push((missing, suffix));
                }
                Err(_) => return None,
            }
        }
    }

    // Return a dependency to finish first, or finish this link by copying or skipping it.
    fn copy_or_find_dependency(
        &mut self,
        source: &Path,
        dest: &Path,
        active: &std::collections::BTreeMap<PathBuf, &'a str>,
    ) -> Result<Option<(PathBuf, &'a str)>> {
        let resolved = match self.resolve_source(source, active) {
            Some(ArchiveLinkSource::Resolved(path)) => path,
            Some(ArchiveLinkSource::Pending(path)) => return Ok(self.targets.remove_entry(&path)),
            None => return Ok(None),
        };
        if resolved.is_dir() {
            if active
                .range(resolved.clone()..)
                .next()
                .is_some_and(|(link, _)| link.starts_with(&resolved))
            {
                return Ok(None); // Copying this directory would include a link that depends on it.
            }
            if let Some((child, _)) = self.targets.range(resolved.clone()..).next() {
                if child.starts_with(&resolved) {
                    let child = child.clone();
                    return Ok(self.targets.remove_entry(&child));
                }
            }
            SkillService::copy_dir_within_budget(&resolved, dest, self.total_bytes)?;
            (self.on_directory_copy)(
                dest.strip_prefix(self.root)?,
                resolved.strip_prefix(self.root)?,
            );
        } else if resolved != dest && resolved.is_file() {
            SkillService::copy_file_within_budget(&resolved, dest, self.total_bytes)?;
        }
        Ok(None)
    }
}
