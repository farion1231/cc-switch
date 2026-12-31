//! 把 SSOT 里的技能同步（链接或复制）到各应用目录，及从应用目录移除。

use super::*;

#[derive(Clone, Copy)]
pub(super) enum SwapMode<'a> {
    /// 校验既有目标与预期一致（或预期不存在）后再交换，捕获暂存期间的外部编辑。
    Verified(Option<&'a PiSkillDeployment>),
    /// 不校验归属：暂存移走原条目再移入新条目，交换失败时恢复原条目。
    ReplaceUnverified,
}

impl SkillService {
    // ========== 文件同步方法 ==========

    /// 创建符号链接（跨平台）
    ///
    /// - Unix: 使用 std::os::unix::fs::symlink
    /// - Windows: 先用 std::os::windows::fs::symlink_dir；没开开发者模式、也不是管理员时
    ///   它报缺权限，这时退回目录联接（junction），普通用户也能建。std 把 junction 也当
    ///   符号链接（`is_symlink` 为真、`read_link` 读得出目标、`remove_dir` 只删链接），
    ///   所以检测、校验和删除不用另写分支。
    ///
    /// 命令层用 `to_string()` 把错误交给前端，只显示最外层 context，所以系统错误
    /// （如 Windows 的 `os error 5`）必须写进消息本身，否则用户只看到「失败」。
    pub(super) fn create_symlink(src: &Path, dest: &Path) -> Result<()> {
        #[cfg(unix)]
        let result = std::os::unix::fs::symlink(src, dest);
        #[cfg(windows)]
        let result = match std::os::windows::fs::symlink_dir(src, dest) {
            Ok(()) => Ok(()),
            // 1314 = ERROR_PRIVILEGE_NOT_HELD：缺建符号链接的权限。其他错误（目标已存在、
            // WSL 共享拒绝等）junction 一样建不成，原样报出。
            Err(error) if error.raw_os_error() != Some(1314) => Err(error),
            Err(error) => match Self::create_junction(src, dest) {
                Ok(()) => {
                    log::info!(
                        "目录符号链接创建失败（{error}），已改用目录联接: {} -> {}",
                        src.display(),
                        dest.display()
                    );
                    Ok(())
                }
                Err(junction_error) => {
                    log::warn!("目录联接也创建失败: {junction_error}");
                    Err(error)
                }
            },
        };
        result.map_err(|error| {
            anyhow!(
                "创建符号链接失败: {} -> {}: {error}",
                src.display(),
                dest.display()
            )
        })
    }

    /// 用 `mklink /J` 建目录联接。junction 只认绝对路径，目标先转成绝对路径。
    ///
    /// 路径里有来自技能仓库的目录名，而 `cmd` 会解释 `&`、`|` 等元字符，`Command::arg`
    /// 的转义防不住它，所以两个路径都自己加双引号、经 `raw_arg` 原样交给 cmd：引号里的
    /// 元字符按字面处理；`/V:OFF` 关掉 `!` 延迟展开，`/D` 不跑注册表里的 AutoRun。引号里
    /// 仍会展开的 `%` 直接拒绝（Windows 路径本来就不能含 `"`）。
    #[cfg(windows)]
    pub(super) fn create_junction(src: &Path, dest: &Path) -> std::io::Result<()> {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        fn quoted(path: &Path) -> std::io::Result<String> {
            match path.to_str() {
                Some(text) if !text.contains(['"', '%']) => Ok(format!("\"{text}\"")),
                _ => Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("路径不能交给 mklink: {}", path.display()),
                )),
            }
        }

        let link = std::path::absolute(dest)?;
        let target = std::path::absolute(src)?;
        let output = std::process::Command::new("cmd")
            .raw_arg(format!(
                "/D /V:OFF /C mklink /J {} {}",
                quoted(&link)?,
                quoted(&target)?
            ))
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .output()?;
        if output.status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(format!(
                "mklink /J 失败（{}）: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )))
        }
    }

    /// 检查路径是否为符号链接
    pub(super) fn is_symlink(path: &Path) -> bool {
        path.symlink_metadata()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
    }

    pub(super) fn skill_exists_in_app(directory: &str, app: &AppType) -> bool {
        let Ok(directory) = Self::require_valid_directory(directory) else {
            return false;
        };
        let Ok(app_dir) = Self::get_app_skills_dir(app) else {
            return false;
        };
        app_dir.join(directory).is_dir()
    }

    /// 这些应用的 skills 目录可能包含用户脱离 CC Switch 独立安装的同名 Skill，
    /// 安装预检、同步、删除前需校验目标归属（与 main 既有校验范围一致）。
    pub(super) fn requires_destination_ownership_check(app: &AppType) -> bool {
        matches!(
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
        )
    }

    pub(super) fn preflight_install_destination(
        source: &Path,
        directory: &str,
        app: &AppType,
    ) -> Result<()> {
        let ssot_dir = Self::get_ssot_dir()?;
        let app_dir = Self::get_distinct_app_skills_dir(&ssot_dir, app)?;
        if !Self::requires_destination_ownership_check(app) {
            return Ok(());
        }
        let destination = app_dir.join(directory);
        if destination.exists() || Self::is_symlink(&destination) {
            Self::ensure_pi_skill_destination_matches(source, &destination, directory, app)?;
        }
        Ok(())
    }

    pub(super) fn persist_and_sync_new_skill(
        db: &Arc<Database>,
        skill: &InstalledSkill,
        app: &AppType,
    ) -> Result<()> {
        let source = Self::get_ssot_dir()?.join(&skill.directory);
        Self::preflight_install_destination(&source, &skill.directory, app)?;
        db.save_skill(skill)?;
        if let Err(error) = Self::sync_to_app_dir(&skill.directory, app) {
            if let Err(rollback_error) = db.delete_skill(&skill.id) {
                log::error!(
                    "Failed to roll back Skill {} after sync error: {rollback_error}",
                    skill.id
                );
            }
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn ensure_pi_skill_destination_matches(
        source: &Path,
        destination: &Path,
        directory: &str,
        app: &AppType,
    ) -> Result<()> {
        Self::inspect_pi_skill_destination(source, destination, directory, app).map(|_| ())
    }

    pub(super) fn link_points_to_managed_copy(resolved: &Path, source: &Path) -> bool {
        matches!(
            (resolved.canonicalize(), source.canonicalize()),
            (Ok(resolved), Ok(source)) if resolved == source
        ) || (!source.exists() && resolved == source)
    }

    pub(super) fn inspect_pi_skill_destination(
        source: &Path,
        destination: &Path,
        directory: &str,
        app: &AppType,
    ) -> Result<Option<PiSkillDeployment>> {
        if !destination.exists() && !Self::is_symlink(destination) {
            return Ok(None);
        }

        if Self::is_symlink(destination) {
            let target = fs::read_link(destination)?;
            let resolved = if target.is_absolute() {
                target
            } else {
                destination
                    .parent()
                    .map(|parent| parent.join(&target))
                    .unwrap_or(target)
            };
            if Self::link_points_to_managed_copy(&resolved, source) {
                return Ok(Some(PiSkillDeployment::Symlink {
                    expected_target: resolved,
                }));
            }
        } else if destination.is_dir() {
            if let Ok(destination_hash) = Self::compute_pi_deployment_hash(destination) {
                let matches_recorded = Self::recorded_copy_hash(destination).as_deref()
                    == Some(destination_hash.as_str());
                let matches_source = !matches_recorded
                    && Self::copy_source_hash(source)
                        .is_ok_and(|source_hash| destination_hash == source_hash);
                if matches_source || matches_recorded {
                    return Ok(Some(PiSkillDeployment::Copy {
                        expected_hash: destination_hash,
                    }));
                }
            }
        }

        Err(anyhow!(
            "{} 中已存在同名但内容不同的 Skill，拒绝覆盖或删除: {directory}",
            app.display_name()
        ))
    }

    /// 应用目录里的这一项是不是 CC Switch 放的：指向主副本目录的链接，或者内容和主副本一样。
    /// 没勾选的应用里可能有用户自己的同名 Skill，清理前先问这一句。
    pub(super) fn is_own_deployment(
        ssot_dir: &Path,
        destination: &Path,
        directory: &str,
        app: &AppType,
    ) -> bool {
        Self::is_symlink_to_ssot(destination, ssot_dir)
            || matches!(
                Self::inspect_pi_skill_destination(
                    &ssot_dir.join(directory),
                    destination,
                    directory,
                    app,
                ),
                Ok(Some(_))
            )
    }

    pub(super) fn remove_verified_pi_destination(
        source: &Path,
        destination: &Path,
        directory: &str,
        app: &AppType,
    ) -> Result<()> {
        match Self::inspect_pi_skill_destination(source, destination, directory, app)? {
            Some(_) => {
                Self::remove_path(destination)?;
                Self::clear_copy_hash(destination);
                Ok(())
            }
            None => {
                Self::clear_copy_hash(destination);
                Ok(())
            }
        }
    }

    pub(super) fn refresh_pi_skill_destination(
        source: &Path,
        destination: &Path,
        directory: &str,
        deployment: &PiSkillDeployment,
        app: &AppType,
    ) -> Result<()> {
        let method = match deployment {
            PiSkillDeployment::Symlink { .. } if !Self::app_requires_copy_sync(app) => {
                SyncMethod::Symlink
            }
            _ => SyncMethod::Copy,
        };
        Self::deploy_skill(
            source,
            destination,
            directory,
            SwapMode::Verified(Some(deployment)),
            method,
            None,
        )?;
        Ok(())
    }

    /// 获取当前同步方式配置
    pub(super) fn get_sync_method() -> SyncMethod {
        crate::settings::get_skill_sync_method()
    }

    /// 旧版 Antigravity（AGY）读不了链接进 skills 目录的技能，所以默认以复制方式落盘：
    /// - Windows：扫描时跳过 NTFS ReparsePoint（符号链接和目录联接），技能直接不加载
    ///   （#10422，agy 1.6.2 修复）；
    /// - agy 1.5.29 ~ 1.6.0：读文件前先解析链接，`~/.gemini/config/skills` 里指向别处的链接
    ///   会命中 “hardcoded system protection boundary rule”，技能列得出来但 SKILL.md 读不了。
    ///
    /// 用户明确选了「只用软链接」就照办（#10949）。不按版本判断：桌面版和 CLI 共用这个目录，
    /// 版本号却是两套。
    pub(super) fn app_requires_copy_sync(app: &AppType) -> bool {
        matches!(app, AppType::Agy) && Self::get_sync_method() != SyncMethod::Symlink
    }

    /// 计算应用与目标路径实际应采用的同步方式。
    pub(super) fn effective_sync_method(app: &AppType, dest: &Path) -> SyncMethod {
        let sync_method = Self::get_sync_method();
        if Self::app_requires_copy_sync(app) {
            if sync_method != SyncMethod::Copy {
                log::debug!(
                    "{:?} 旧版读不了链接进来的 Skill，改用真实目录复制: {}",
                    app,
                    dest.display()
                );
            }
            return SyncMethod::Copy;
        }
        // WSL targets reject directory symlinks outright (ERROR_ACCESS_DENIED),
        // so Auto skips the doomed symlink attempt and goes straight to copy.
        if matches!(sync_method, SyncMethod::Auto) && crate::config::is_wsl_path(dest) {
            SyncMethod::Copy
        } else {
            sync_method
        }
    }

    /// 同步 Skill 到应用目录（使用 symlink 或 copy）
    ///
    /// 根据配置和平台选择最佳同步方式：
    /// - Auto: 优先尝试 symlink，失败时回退到 copy
    /// - Symlink: 仅使用 symlink
    /// - Copy: 仅使用文件复制
    pub fn sync_to_app_dir(directory: &str, app: &AppType) -> Result<()> {
        if matches!(app, AppType::ClaudeDesktop) {
            return Ok(());
        }

        // directory 可能来自被污染的 DB 行（如同步导入的远端快照），join 前必须校验。
        let directory = Self::require_valid_directory(directory)?;

        let ssot_dir = Self::get_ssot_dir()?;
        let source = ssot_dir.join(&directory);

        Self::validate_sync_source_dir(&source, &directory)?;

        let app_dir = Self::get_distinct_app_skills_dir(&ssot_dir, app)?;
        fs::create_dir_all(&app_dir)?;

        let dest = app_dir.join(&directory);

        let deployment = if Self::requires_destination_ownership_check(app) {
            Self::inspect_pi_skill_destination(&source, &dest, &directory, app)?
        } else {
            None
        };
        let swap = if Self::requires_destination_ownership_check(app) {
            SwapMode::Verified(deployment.as_ref())
        } else {
            SwapMode::ReplaceUnverified
        };
        Self::deploy_skill(
            &source,
            &dest,
            &directory,
            swap,
            Self::effective_sync_method(app, &dest),
            None,
        )?;
        Ok(())
    }

    /// 删除路径（支持 symlink 和真实目录）
    pub(super) fn remove_path(path: &Path) -> Result<()> {
        if Self::is_symlink(path) {
            // 符号链接：仅删除链接本身，不影响源文件
            #[cfg(unix)]
            fs::remove_file(path)?;
            #[cfg(windows)]
            fs::remove_dir(path)?; // Windows 的目录 symlink 需要用 remove_dir
        } else if path.is_dir() {
            // 真实目录：递归删除
            fs::remove_dir_all(path)?;
        } else if path.exists() {
            // 普通文件
            fs::remove_file(path)?;
        }
        Ok(())
    }

    pub(super) fn validate_sync_source_dir(source: &Path, directory: &str) -> Result<()> {
        if !source.is_dir() {
            return Err(anyhow!("Skill 不存在于 SSOT: {directory}"));
        }

        let manifest = source.join("SKILL.md");
        if !manifest.is_file() {
            return Err(anyhow!(
                "Skill 源目录缺少 SKILL.md，拒绝同步以避免覆盖目标目录: {}",
                source.display()
            ));
        }

        Ok(())
    }

    /// 先备好新内容。确认恢复旧版冲突时，把原目录留在应用的 skills 目录之外。
    pub(super) fn deploy_skill(
        source: &Path,
        dest: &Path,
        directory: &str,
        swap_mode: SwapMode<'_>,
        method: SyncMethod,
        recovery: Option<&SkillCopyRecovery>,
    ) -> Result<Option<PathBuf>> {
        Self::validate_sync_source_dir(source, directory)?;
        let parent = dest.parent().context("Skill destination has no parent")?;
        fs::create_dir_all(parent)?;
        let name = Self::sanitize_backup_segment(directory);
        let staging = if recovery.is_some() {
            tempfile::Builder::new()
                .prefix(&format!(".cc-switch-{name}-backup-"))
                .tempdir_in(parent.parent().context("No parent for Skill backup")?)?
        } else {
            tempfile::Builder::new()
                .prefix(&format!(".{name}.tmp-"))
                .tempdir_in(parent)?
        };
        let new = staging.path().join("new");
        let keep_existing_copy = match swap_mode {
            SwapMode::Verified(expected) => {
                matches!(expected, Some(PiSkillDeployment::Copy { .. }))
            }
            SwapMode::ReplaceUnverified => dest.exists() && !Self::is_symlink(dest),
        };
        let copy = match method {
            SyncMethod::Copy => true,
            SyncMethod::Auto if keep_existing_copy => true,
            _ => match Self::create_symlink(source, &new) {
                Ok(()) => false,
                Err(err) if method == SyncMethod::Auto => {
                    log::warn!("Skill {directory} 创建链接失败，回退到复制: {err:#}");
                    true
                }
                Err(err) => return Err(err),
            },
        };
        let copied_hash = if copy {
            Self::copy_dir_recursive(source, &new)?;
            Self::validate_sync_source_dir(&new, directory)?;
            Some(Self::compute_pi_deployment_hash(&new)?)
        } else {
            None
        };
        if let Some(snapshot) = recovery {
            let actual = match &copied_hash {
                Some(hash) => hash.clone(),
                None => Self::copy_source_hash(source)?,
            };
            if actual != snapshot.source_hash {
                return Err(anyhow!("Skill 主副本已发生变化，请重新同步后再确认"));
            }
        }
        let backup = Self::swap_skill_deployment(staging, dest, swap_mode, recovery.is_some())?;
        if let Some(hash) = copied_hash {
            Self::record_copy_hash(dest, &hash);
        } else {
            Self::clear_copy_hash(dest);
        }
        Ok(backup)
    }

    /// 以原位置解析相对链接。移到暂存目录后再校验，才能捕获复制期间的外部编辑。
    pub(super) fn verify_previous_deployment(
        dest: &Path,
        previous: &Path,
        expected: &PiSkillDeployment,
    ) -> Result<()> {
        let valid = match expected {
            PiSkillDeployment::Copy { expected_hash } => {
                previous.symlink_metadata()?.is_dir()
                    && Self::compute_pi_deployment_hash(previous)? == *expected_hash
            }
            PiSkillDeployment::Symlink { expected_target } => {
                let target = fs::read_link(previous)?;
                dest.parent().context("Missing Skill parent")?.join(target) == *expected_target
            }
        };
        if !valid {
            return Err(anyhow!(
                "Skill 已在操作期间发生变化，拒绝覆盖: {}",
                dest.display()
            ));
        }
        Ok(())
    }

    pub(super) fn swap_skill_deployment(
        staging: tempfile::TempDir,
        dest: &Path,
        swap_mode: SwapMode<'_>,
        keep_previous: bool,
    ) -> Result<Option<PathBuf>> {
        let previous = staging.path().join("old");
        match swap_mode {
            SwapMode::Verified(expected) => {
                if expected.is_some() {
                    fs::rename(dest, &previous)?;
                }
                let result = (|| -> Result<()> {
                    if let Some(deployment) = expected {
                        Self::verify_previous_deployment(dest, &previous, deployment)?;
                    }
                    if dest.try_exists()? || Self::is_symlink(dest) {
                        return Err(anyhow!(
                            "Skill 目标已被重新创建，拒绝覆盖: {}",
                            dest.display()
                        ));
                    }
                    fs::rename(staging.path().join("new"), dest)?;
                    Ok(())
                })();
                if let Err(err) = result {
                    if expected.is_some()
                        && (dest.exists()
                            || Self::is_symlink(dest)
                            || fs::rename(&previous, dest).is_err())
                    {
                        let saved = staging.keep().join("old");
                        return Err(anyhow!(
                            "{err}; 无法恢复原目录，已保留在 {}",
                            saved.display()
                        ));
                    }
                    return Err(err);
                }
            }
            SwapMode::ReplaceUnverified => {
                let existed = dest.try_exists()? || Self::is_symlink(dest);
                if existed {
                    fs::rename(dest, &previous)?;
                }
                if let Err(err) = fs::rename(staging.path().join("new"), dest) {
                    if existed
                        && (dest.exists()
                            || Self::is_symlink(dest)
                            || fs::rename(&previous, dest).is_err())
                    {
                        let saved = staging.keep().join("old");
                        return Err(anyhow!(
                            "{err}; 无法恢复原目录，已保留在 {}",
                            saved.display()
                        ));
                    }
                    return Err(err.into());
                }
            }
        }
        Ok(keep_previous.then(|| staging.keep().join("old")))
    }

    /// 判断路径是否为指向 SSOT 目录内的符号链接。
    pub(super) fn is_symlink_to_ssot(path: &Path, ssot_dir: &Path) -> bool {
        if !Self::is_symlink(path) {
            return false;
        }

        let Ok(target) = fs::read_link(path) else {
            return false;
        };

        if target.is_absolute() && target.starts_with(ssot_dir) {
            return true;
        }

        let resolved = path
            .parent()
            .map(|parent| parent.join(&target))
            .unwrap_or(target.clone());

        let canonical_ssot = ssot_dir
            .canonicalize()
            .unwrap_or_else(|_| ssot_dir.to_path_buf());
        let canonical_target = resolved.canonicalize().unwrap_or(resolved);

        canonical_target.starts_with(&canonical_ssot)
    }

    /// 从应用目录删除 Skill（支持 symlink 和真实目录）
    pub fn remove_from_app(directory: &str, app: &AppType) -> Result<()> {
        Self::remove_from_app_preserving(directory, app, &[])
    }

    pub(super) fn remove_from_app_preserving(
        directory: &str,
        app: &AppType,
        preserved_paths: &[PathBuf],
    ) -> Result<()> {
        if matches!(app, AppType::ClaudeDesktop) {
            return Ok(());
        }

        // directory 可能来自被污染的 DB 行（如同步导入的远端快照），
        // 这里执行的是删除操作，join 前必须校验，防止任意目录删除。
        let directory = Self::require_valid_directory(directory)?;

        let ssot_dir = Self::get_ssot_dir()?;
        let app_dir = Self::get_distinct_app_skills_dir(&ssot_dir, app)?;
        let skill_path = app_dir.join(&directory);

        if preserved_paths
            .iter()
            .any(|path| Self::paths_overlap(&skill_path, path))
        {
            log::debug!("Skill {directory} 的 {app:?} 路径与保留的原生副本相同，跳过删除");
            return Ok(());
        }

        if skill_path.exists() || Self::is_symlink(&skill_path) {
            if Self::requires_destination_ownership_check(app) {
                let source = ssot_dir.join(&directory);
                Self::ensure_pi_skill_destination_matches(&source, &skill_path, &directory, app)?;
            }
            Self::remove_path(&skill_path)?;
            Self::clear_copy_hash(&skill_path);
            log::debug!("Skill {directory} 已从 {app:?} 删除");
        } else {
            Self::clear_copy_hash(&skill_path);
        }

        Ok(())
    }

    /// 首次升级时主副本可能早已更新。没有部署记录时不可推断归属，
    /// 只为已启用的本地 Skill 的真实目录提供逐项备份恢复。
    fn local_copy_conflict(
        ssot_dir: &Path,
        app_dir: &Path,
        app: &AppType,
        skill: &InstalledSkill,
    ) -> Option<SkillCopyRecovery> {
        if !Self::is_sync_managed_app(app)
            || !Self::requires_destination_ownership_check(app)
            || !skill.apps.is_enabled_for(app)
            || skill.repo_owner.is_some()
        {
            return None;
        }
        let directory = Self::require_valid_directory(&skill.directory).ok()?;
        let source = ssot_dir.join(&directory);
        let dest = app_dir.join(&directory);
        if !dest.symlink_metadata().ok()?.is_dir()
            || Self::recorded_copy_hash(&dest).is_some()
            || Self::paths_overlap(&source, &dest)
        {
            return None;
        }
        Self::validate_sync_source_dir(&source, &directory).ok()?;
        Self::validate_sync_source_dir(&dest, &directory).ok()?;
        let source_hash = Self::copy_source_hash(&source).ok()?;
        let destination_hash = Self::compute_pi_deployment_hash(&dest).ok()?;
        (source_hash != destination_hash).then(|| SkillCopyRecovery {
            skill_id: skill.id.clone(),
            installed_at: skill.installed_at,
            destination: Self::copy_state_key(&dest),
            source_hash,
            destination_hash,
        })
    }

    pub(crate) fn recover_local_skill_copy(
        db: &Arc<Database>,
        app: &AppType,
        recovery: &SkillCopyRecovery,
    ) -> Result<PathBuf> {
        Feature::Skills.require_for(app)?;
        let _guard = skill_state_write_guard();
        let skill = db
            .get_installed_skill(&recovery.skill_id)?
            .context("Skill no longer installed")?;
        let ssot = Self::get_ssot_dir()?;
        let app_dir = Self::get_distinct_app_skills_dir(&ssot, app)?;
        if Self::local_copy_conflict(&ssot, &app_dir, app, &skill).as_ref() != Some(recovery) {
            return Err(anyhow!("Skill 已发生变化，请重新同步后再确认"));
        }
        let directory = Self::require_valid_directory(&skill.directory)?;
        let dest = app_dir.join(&directory);
        Self::deploy_skill(
            &ssot.join(&directory),
            &dest,
            &directory,
            SwapMode::Verified(Some(&PiSkillDeployment::Copy {
                expected_hash: recovery.destination_hash.clone(),
            })),
            Self::effective_sync_method(app, &dest),
            Some(recovery),
        )?
        .context("Missing Skill backup")
    }

    /// 同步所有已启用的 Skills 到指定应用。应用停用着（[`crate::scope`]）就什么都不做。
    pub fn sync_to_app(db: &Arc<Database>, app: &AppType) -> Result<()> {
        if !Feature::Skills.enabled_for(app) {
            return Ok(());
        }
        let _state_guard = skill_state_read_guard();
        Self::sync_to_app_unlocked(db, app).map(|_| ())
    }

    /// Skills 不由 `sync_to_app` 投影的应用：Claude Desktop、OpenClaw 不支持 Skills，
    /// Pi 没有数据库列、按目录是否存在现算。这些应用的 skills 目录不归 CC Switch 管，
    /// 同步时一个字节都不能碰——OpenClaw 自己的 `~/.openclaw/skills` 里和受管
    /// Skill 同名的真实目录，否则会被当成「已关掉的投影」删掉。
    pub(super) fn is_sync_managed_app(app: &AppType) -> bool {
        !matches!(
            app,
            AppType::ClaudeDesktop | AppType::OpenClaw | AppType::Pi | AppType::Omp
        )
    }

    /// 「立即重新同步」：按数据库里的开关和当前同步方式，把 Skill 重新投影到各应用目录，
    /// 逐应用报告结果（Claude Desktop、OpenClaw、Pi、Omp 不由这里同步，不在结果里）。
    pub fn resync_all_apps(db: &Arc<Database>) -> Vec<SkillAppSyncOutcome> {
        if !Feature::Skills.enabled() {
            return Vec::new();
        }
        let _state_guard = skill_state_write_guard();
        if let Err(err) = Self::refresh_local_skill_metadata_unlocked(db) {
            log::warn!("重新同步前刷新本地 Skill 元数据失败: {err:#}");
        }
        Feature::Skills
            .apps()
            .filter(Self::is_sync_managed_app)
            .map(|app| {
                let (error, failed_skills) = match Self::sync_to_app_unlocked(db, &app) {
                    Ok(failed) => (None, failed),
                    Err(err) => {
                        log::warn!("重新同步 Skill 到 {app:?} 失败: {err:#}");
                        (Some(format!("{err:#}")), Vec::new())
                    }
                };
                SkillAppSyncOutcome {
                    app: app.as_str().to_string(),
                    ok: error.is_none() && failed_skills.is_empty(),
                    error,
                    failed_skills,
                }
            })
            .collect()
    }

    /// Caller must hold either the Skills state read or write guard.
    /// 返回同步失败、被跳过的 Skill（整个应用失败时返回 Err）。
    pub(super) fn sync_to_app_unlocked(
        db: &Arc<Database>,
        app: &AppType,
    ) -> Result<Vec<SkillSyncFailure>> {
        let mut failed = Vec::new();
        if !Self::is_sync_managed_app(app) {
            return Ok(failed);
        }

        let skills = db.get_all_installed_skills()?;
        let ssot_dir = Self::get_ssot_dir()?;
        let app_dir = Self::get_distinct_app_skills_dir(&ssot_dir, app)?;

        let indexed_skills: HashMap<String, &InstalledSkill> = skills
            .values()
            .map(|skill| (skill.directory.to_lowercase(), skill))
            .collect();

        // Unselected MCode, Agy, Kimi, Copilot, WorkBuddy and CodeBuddy directories may have been installed outside CC Switch.
        // Explicit disable/uninstall handles removal of managed deployments.
        if app_dir.exists()
            && !matches!(
                app,
                AppType::Mcode
                    | AppType::Agy
                    | AppType::Kimi
                    | AppType::Dsh
                    | AppType::Copilot
                    | AppType::WorkBuddy
                    | AppType::Codebuddy
                    | AppType::StepCode
            )
        {
            for entry in fs::read_dir(&app_dir)? {
                let entry = entry?;
                let path = entry.path();
                let dir_name = entry.file_name().to_string_lossy().to_string();

                if dir_name.starts_with('.') {
                    continue;
                }

                if let Some(skill) = indexed_skills.get(&dir_name.to_lowercase()) {
                    if !skill.apps.is_enabled_for(app) {
                        if Self::is_own_deployment(&ssot_dir, &path, &skill.directory, app) {
                            Self::remove_path(&path)?;
                            Self::clear_copy_hash(&path);
                        } else {
                            log::debug!(
                                "{app:?} 里的同名 Skill {dir_name} 不是 CC Switch 放的，保留"
                            );
                        }
                    }
                    continue;
                }

                if Self::is_symlink_to_ssot(&path, &ssot_dir) {
                    Self::remove_path(&path)?;
                    Self::clear_copy_hash(&path);
                }
            }
        }

        for skill in skills.values() {
            if skill.apps.is_enabled_for(app) {
                // 逐条容错而非 `?` 传播：本函数在切换供应商时被调用，一条脏
                // directory（存量点开头目录、或同步导入灌进来的行）不得让整个
                // 应用的 skill 同步全部失效。
                if let Err(err) = Self::sync_to_app_dir(&skill.directory, app) {
                    log::warn!(
                        "同步 skill {} 到 {app:?} 失败，跳过该条: {err}",
                        skill.directory
                    );
                    failed.push(SkillSyncFailure {
                        directory: skill.directory.clone(),
                        error: format!("{err:#}"),
                        recovery: Self::local_copy_conflict(&ssot_dir, &app_dir, app, skill),
                    });
                }
            }
        }

        Ok(failed)
    }

    /// 启动自愈：把 AGY skills 目录里旧版本建的符号链接 / 目录联接换成真实目录副本，
    /// 原因见 `app_requires_copy_sync`；用户选了「只用软链接」时链接就是想要的结果，不动。
    /// 指向外部目录的链接（用户自己建的）会在 `ensure_pi_skill_destination_matches` 中被安全跳过。
    pub fn repair_agy_skill_links(db: &Arc<Database>) -> Result<usize> {
        if !Feature::Skills.enabled_for(&AppType::Agy) {
            return Ok(0);
        }
        let _state_guard = skill_state_write_guard();
        if !Self::app_requires_copy_sync(&AppType::Agy) {
            return Ok(0);
        }
        let skills = db.get_all_installed_skills()?;
        let agy_dirs: Vec<String> = skills
            .into_values()
            .filter(|skill| skill.apps.agy)
            .map(|skill| skill.directory)
            .collect();
        if agy_dirs.is_empty() {
            return Ok(0);
        }

        let ssot_dir = Self::get_ssot_dir()?;
        let app_dir = Self::get_distinct_app_skills_dir(&ssot_dir, &AppType::Agy)?;
        if !app_dir.exists() {
            return Ok(0);
        }

        let copy_state = Self::load_copy_state_snapshot();
        let mut baseline = Vec::new();
        let mut repaired = 0usize;
        for raw_dir in agy_dirs {
            let directory = match Self::require_valid_directory(&raw_dir) {
                Ok(dir) => dir,
                Err(err) => {
                    log::warn!("跳过非法 AGY Skill 目录名 {raw_dir}: {err}");
                    continue;
                }
            };
            let dest = app_dir.join(&directory);
            if !Self::is_symlink(&dest) {
                if dest.is_dir() {
                    let source = ssot_dir.join(&directory);
                    if let Ok(source_hash) = Self::copy_source_hash(&source) {
                        let key = Self::copy_state_key(&dest);
                        if copy_state.get(&key).map(String::as_str) != Some(source_hash.as_str())
                            && Self::compute_pi_deployment_hash(&dest)
                                .is_ok_and(|dest_hash| dest_hash == source_hash)
                        {
                            baseline.push((dest, source_hash));
                        }
                    }
                }
                continue;
            }
            match Self::sync_to_app_dir(&directory, &AppType::Agy) {
                Ok(()) => {
                    repaired += 1;
                    log::info!("已将 AGY Skill 链接修复为真实目录副本: {}", dest.display());
                }
                Err(err) => {
                    log::warn!(
                        "修复 AGY Skill 链接失败，已跳过 {}: {err:#}",
                        dest.display()
                    );
                }
            }
        }
        Self::record_copy_hashes(&baseline);
        Ok(repaired)
    }
}
