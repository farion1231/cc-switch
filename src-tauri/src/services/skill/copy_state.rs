//! 本机 Copy 模式部署哈希状态（`skill-copy-state.json`）。
//!
//! 仅保存在本机 `<app_config_dir>`，不入库、不随云同步。
//! 用于在 Copy 模式下区分「由 CC Switch 拷出但尚未跟随 SSOT 刷新的旧版副本」与
//! 「用户在应用目录内手工改动过或外部原本存在的同名目录」。

use super::*;
use std::collections::BTreeMap;

const COPY_STATE_FILENAME: &str = "skill-copy-state.json";
const COPY_STATE_VERSION: u32 = 1;

fn copy_state_version() -> u32 {
    COPY_STATE_VERSION
}

fn copy_state_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SkillCopyState {
    #[serde(default = "copy_state_version")]
    version: u32,
    /// 规范化目标目录路径 -> 上次由 CC Switch 复制落盘的完整目录树哈希
    #[serde(default)]
    destinations: BTreeMap<String, String>,
}

impl Default for SkillCopyState {
    fn default() -> Self {
        Self {
            version: COPY_STATE_VERSION,
            destinations: BTreeMap::new(),
        }
    }
}

impl SkillService {
    pub(super) fn copy_state_path() -> PathBuf {
        get_app_config_dir().join(COPY_STATE_FILENAME)
    }

    pub(super) fn copy_state_key(dest: &Path) -> String {
        let normalized = match (dest.parent(), dest.file_name()) {
            (Some(parent), Some(name)) => {
                let norm_parent = dunce::canonicalize(parent)
                    .or_else(|_| std::path::absolute(parent))
                    .unwrap_or_else(|_| parent.to_path_buf());
                norm_parent.join(name)
            }
            _ => dunce::canonicalize(dest)
                .or_else(|_| std::path::absolute(dest))
                .unwrap_or_else(|_| dest.to_path_buf()),
        };

        let key = normalized.to_string_lossy().into_owned();
        #[cfg(windows)]
        {
            key.to_lowercase()
        }
        #[cfg(not(windows))]
        {
            key
        }
    }

    fn read_copy_state_unlocked(path: &Path) -> SkillCopyState {
        let raw = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return SkillCopyState::default();
            }
            Err(err) => {
                log::warn!("读取 Skill Copy 状态失败 ({}): {err}", path.display());
                return SkillCopyState::default();
            }
        };

        match serde_json::from_slice::<SkillCopyState>(&raw) {
            Ok(state) if state.version == COPY_STATE_VERSION => state,
            Ok(state) => {
                log::warn!(
                    "忽略不兼容版本的 Skill Copy 状态 ({}, version={})",
                    path.display(),
                    state.version
                );
                SkillCopyState::default()
            }
            Err(err) => {
                log::warn!("忽略损坏的 Skill Copy 状态 ({}): {err}", path.display());
                SkillCopyState::default()
            }
        }
    }

    fn write_copy_state_unlocked(path: &Path, state: &SkillCopyState) {
        let bytes = match serde_json::to_vec_pretty(state) {
            Ok(bytes) => bytes,
            Err(err) => {
                log::warn!("序列化 Skill Copy 状态失败: {err}");
                return;
            }
        };

        if let Err(err) = crate::config::atomic_write_private(path, &bytes) {
            log::warn!("写入 Skill Copy 状态失败 ({}): {err}", path.display());
        }
    }

    pub(super) fn load_copy_state_snapshot() -> BTreeMap<String, String> {
        let _guard = copy_state_lock().lock_recover();
        let path = Self::copy_state_path();
        Self::read_copy_state_unlocked(&path).destinations
    }

    pub(super) fn recorded_copy_hash(dest: &Path) -> Option<String> {
        let key = Self::copy_state_key(dest);
        let _guard = copy_state_lock().lock_recover();
        let path = Self::copy_state_path();
        Self::read_copy_state_unlocked(&path)
            .destinations
            .get(&key)
            .cloned()
    }

    pub(super) fn record_copy_hash(dest: &Path, hash: &str) {
        let key = Self::copy_state_key(dest);
        let _guard = copy_state_lock().lock_recover();
        let path = Self::copy_state_path();
        let mut state = Self::read_copy_state_unlocked(&path);
        if state.destinations.get(&key).map(String::as_str) == Some(hash) {
            return;
        }
        state.destinations.insert(key, hash.to_string());
        Self::write_copy_state_unlocked(&path, &state);
    }

    pub(super) fn record_copy_hashes(entries: &[(PathBuf, String)]) {
        if entries.is_empty() {
            return;
        }
        let keyed: Vec<(String, &str)> = entries
            .iter()
            .map(|(dest, hash)| (Self::copy_state_key(dest), hash.as_str()))
            .collect();
        let _guard = copy_state_lock().lock_recover();
        let path = Self::copy_state_path();
        let mut state = Self::read_copy_state_unlocked(&path);
        let mut changed = false;
        for (key, hash) in keyed {
            if state.destinations.get(&key).map(String::as_str) != Some(hash) {
                state.destinations.insert(key, hash.to_string());
                changed = true;
            }
        }
        if changed {
            Self::write_copy_state_unlocked(&path, &state);
        }
    }

    pub(super) fn clear_copy_hash(dest: &Path) {
        let key = Self::copy_state_key(dest);
        let _guard = copy_state_lock().lock_recover();
        let path = Self::copy_state_path();
        let mut state = Self::read_copy_state_unlocked(&path);
        if state.destinations.remove(&key).is_some() {
            Self::write_copy_state_unlocked(&path, &state);
        }
    }

    fn collect_existing_copy_baselines_for_skill(
        ssot_dir: &Path,
        ssot_skill_dir: &Path,
        skill: &InstalledSkill,
        copy_state: &BTreeMap<String, String>,
        out: &mut Vec<(PathBuf, String)>,
    ) {
        if !ssot_skill_dir.is_dir() {
            return;
        }
        let mut candidates = Vec::new();
        // 不看启用：主副本被云同步或更新替换前只读核对存量副本并记入本机状态文件，不改动客户端文件
        for app in AppType::all() {
            if !Self::is_sync_managed_app(&app) || !skill.apps.is_enabled_for(&app) {
                continue;
            }
            let Ok(app_dir) = Self::get_distinct_app_skills_dir(ssot_dir, &app) else {
                continue;
            };
            let dest = app_dir.join(&skill.directory);
            if !Self::is_symlink(&dest) && dest.is_dir() {
                candidates.push(dest);
            }
        }
        if candidates.is_empty() {
            return;
        }
        let Ok(ssot_deploy_hash) = Self::copy_source_hash(ssot_skill_dir) else {
            return;
        };
        for dest in candidates {
            let key = Self::copy_state_key(&dest);
            if copy_state.get(&key).map(String::as_str) == Some(ssot_deploy_hash.as_str()) {
                continue;
            }
            if Self::compute_pi_deployment_hash(&dest).is_ok_and(|hash| hash == ssot_deploy_hash) {
                out.push((dest, ssot_deploy_hash.clone()));
            }
        }
    }

    pub(super) fn record_existing_copy_baselines(
        ssot_dir: &Path,
        ssot_skill_dir: &Path,
        skill: &InstalledSkill,
    ) {
        let copy_state = Self::load_copy_state_snapshot();
        let mut verified = Vec::new();
        Self::collect_existing_copy_baselines_for_skill(
            ssot_dir,
            ssot_skill_dir,
            skill,
            &copy_state,
            &mut verified,
        );
        Self::record_copy_hashes(&verified);
    }

    /// 云同步替换 SSOT 前为所有已安装的 Skill（含仓库 Skill）补录 Copy 基线，
    /// 避免主副本先被远端快照覆盖后，旧版应用副本因缺少历史记录而被当成冲突。
    pub(crate) fn record_existing_copy_baselines_for_db(db: &crate::database::Database) {
        let Ok(ssot_dir) = Self::get_ssot_dir() else {
            return;
        };
        let Ok(skills) = db.get_all_installed_skills() else {
            return;
        };
        let copy_state = Self::load_copy_state_snapshot();
        let mut verified = Vec::new();
        for skill in skills.values() {
            let Ok(directory) = Self::require_valid_directory(&skill.directory) else {
                continue;
            };
            let ssot_skill_dir = ssot_dir.join(&directory);
            Self::collect_existing_copy_baselines_for_skill(
                &ssot_dir,
                &ssot_skill_dir,
                skill,
                &copy_state,
                &mut verified,
            );
        }
        Self::record_copy_hashes(&verified);
    }
}
