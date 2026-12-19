//! Skills 数据访问对象
//!
//! 提供 Skills 和 Skill Repos 的 CRUD 操作。
//!
//! v3.10.0+ 统一管理架构：
//! - Skills 使用统一的 id 主键，支持四应用启用标志
//! - 实际文件存储在 ~/.cc-switch/skills/，同步到各应用目录

use crate::app_config::{InstalledSkill, SkillApps};
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::services::skill::SkillRepo;
use indexmap::IndexMap;
use rusqlite::params;
use std::collections::BTreeMap;

const INSTALLED_SKILL_SELECT: &str = "SELECT id, name, description, directory, repo_owner, repo_name, repo_branch,
        readme_url, enabled_claude, enabled_codex, enabled_gemini, enabled_grokbuild,
        enabled_opencode, enabled_hermes, installed_at, content_hash, updated_at, enabled_mcode, enabled_agy, enabled_kimi, enabled_dsh, enabled_copilot, enabled_workbuddy, repo_host, enabled_codebuddy, enabled_zcode, enabled_qoder
 FROM skills";

const SKILL_PRESERVE_FILES_SETTING_KEY: &str = "skill_preserve_files";

fn row_to_installed_skill(row: &rusqlite::Row<'_>) -> rusqlite::Result<InstalledSkill> {
    Ok(InstalledSkill {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get(2)?,
        directory: row.get(3)?,
        repo_host: row.get(23)?,
        repo_owner: row.get(4)?,
        repo_name: row.get(5)?,
        repo_branch: row.get(6)?,
        readme_url: row.get(7)?,
        apps: SkillApps {
            claude: row.get(8)?,
            codex: row.get(9)?,
            gemini: row.get(10)?,
            grokbuild: row.get(11)?,
            opencode: row.get(12)?,
            hermes: row.get(13)?,
            pi: false,
            omp: false,
            mcode: row.get(17)?,
            agy: row.get(18)?,
            kimi: row.get(19)?,
            dsh: row.get(20)?,
            copilot: row.get(21)?,
            workbuddy: row.get(22)?,
            codebuddy: row.get(24)?,
            zcode: row.get(25)?,
            qoder: row.get(26)?,
        },
        installed_at: row.get(14)?,
        content_hash: row.get(15)?,
        updated_at: row.get::<_, i64>(16).unwrap_or(0),
        preserve_files: Vec::new(),
    })
}

impl Database {
    // ========== InstalledSkill CRUD ==========

    /// 读取并解析 Skill 更新时保留文件白名单的持久化映射。
    ///
    /// 返回 `skill id -> 相对文件路径列表`。未配置时返回空映射；设置值不是合法
    /// JSON 对象时返回错误，让写入路径可以避免用空映射覆盖用户的其他配置。
    fn load_skill_preserve_files_map(&self) -> Result<BTreeMap<String, Vec<String>>, AppError> {
        let Some(raw) = self.get_setting(SKILL_PRESERVE_FILES_SETTING_KEY)? else {
            return Ok(BTreeMap::new());
        };
        if raw.trim().is_empty() {
            return Ok(BTreeMap::new());
        }
        serde_json::from_str(&raw).map_err(|error| {
            AppError::Database(format!(
                "解析 {SKILL_PRESERVE_FILES_SETTING_KEY} 设置失败: {error}"
            ))
        })
    }

    /// 获取所有已安装的 Skills
    pub fn get_all_installed_skills(&self) -> Result<IndexMap<String, InstalledSkill>, AppError> {
        let preserve_files = match self.load_skill_preserve_files_map() {
            Ok(map) => map,
            Err(error) => {
                log::warn!("读取 Skill 本地保留文件白名单失败，按空白名单处理: {error}");
                BTreeMap::new()
            }
        };
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(&format!("{INSTALLED_SKILL_SELECT} ORDER BY name ASC"))
            .map_err(|e| AppError::Database(e.to_string()))?;

        let skill_iter = stmt
            .query_map([], row_to_installed_skill)
            .map_err(|e| AppError::Database(e.to_string()))?;

        let mut skills: IndexMap<String, InstalledSkill> = IndexMap::new();
        for skill_res in skill_iter {
            let mut skill = skill_res.map_err(|e| AppError::Database(e.to_string()))?;
            skill.preserve_files = preserve_files.get(&skill.id).cloned().unwrap_or_default();
            skills.insert(skill.id.clone(), skill);
        }
        Ok(skills)
    }

    /// 获取单个已安装的 Skill
    pub fn get_installed_skill(&self, id: &str) -> Result<Option<InstalledSkill>, AppError> {
        let preserve_files = match self.load_skill_preserve_files_map() {
            Ok(map) => map,
            Err(error) => {
                log::warn!("读取 Skill 本地保留文件白名单失败，按空白名单处理: {error}");
                BTreeMap::new()
            }
        };
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(&format!("{INSTALLED_SKILL_SELECT} WHERE id = ?1"))
            .map_err(|e| AppError::Database(e.to_string()))?;

        let result = stmt.query_row([id], row_to_installed_skill);

        match result {
            Ok(mut skill) => {
                skill.preserve_files = preserve_files.get(&skill.id).cloned().unwrap_or_default();
                Ok(Some(skill))
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// 保存 Skill（添加或更新）
    pub fn save_skill(&self, skill: &InstalledSkill) -> Result<(), AppError> {
        {
            let conn = lock_conn!(self.conn);
            conn.execute(
                "INSERT OR REPLACE INTO skills
                 (id, name, description, directory, repo_owner, repo_name, repo_branch,
                  readme_url, enabled_claude, enabled_codex, enabled_gemini, enabled_grokbuild, enabled_opencode, enabled_hermes,
                  installed_at, content_hash, updated_at, enabled_mcode, enabled_agy, enabled_kimi, enabled_dsh, enabled_copilot, enabled_workbuddy, repo_host, enabled_codebuddy, enabled_zcode, enabled_qoder)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27)",
                params![
                    skill.id,
                    skill.name,
                    skill.description,
                    skill.directory,
                    skill.repo_owner,
                    skill.repo_name,
                    skill.repo_branch,
                    skill.readme_url,
                    skill.apps.claude,
                    skill.apps.codex,
                    skill.apps.gemini,
                    skill.apps.grokbuild,
                    skill.apps.opencode,
                    skill.apps.hermes,
                    skill.installed_at,
                    skill.content_hash,
                    skill.updated_at,
                    skill.apps.mcode,
                    skill.apps.agy,
                    skill.apps.kimi,
                    skill.apps.dsh,
                    skill.apps.copilot,
                    skill.apps.workbuddy,
                    skill.repo_host,
                    skill.apps.codebuddy,
                    skill.apps.zcode,
                    skill.apps.qoder,
                ],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        }

        let mut map = match self.load_skill_preserve_files_map() {
            Ok(map) => map,
            Err(error) => {
                log::warn!("跳过同步 Skill 本地保留文件白名单，避免覆盖无法解析的设置: {error}");
                return Ok(());
            }
        };
        let changed = match map.get(&skill.id) {
            Some(existing) => {
                if skill.preserve_files.is_empty() {
                    map.remove(&skill.id);
                    true
                } else if existing == &skill.preserve_files {
                    false
                } else {
                    map.insert(skill.id.clone(), skill.preserve_files.clone());
                    true
                }
            }
            None if skill.preserve_files.is_empty() => false,
            None => {
                map.insert(skill.id.clone(), skill.preserve_files.clone());
                true
            }
        };
        if changed {
            self.set_setting(
                SKILL_PRESERVE_FILES_SETTING_KEY,
                &crate::database::to_json_string(&map)?,
            )?;
        }
        Ok(())
    }

    /// 仅更新已安装 Skill 的元数据，不修改各应用的启用状态。
    ///
    /// 与 [`Self::save_skill`] 不同，本方法不会插入缺失记录。更新操作可能在网络
    /// 下载期间与启用状态切换或卸载并发发生，因此调用方必须保留数据库中的
    /// `enabled_*` 字段，并在记录已被删除时停止后续处理。
    pub fn update_skill_metadata(&self, skill: &InstalledSkill) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let affected = conn
            .execute(
                "UPDATE skills
                 SET name = ?1,
                     description = ?2,
                     directory = ?3,
                     repo_owner = ?4,
                     repo_name = ?5,
                     repo_branch = ?6,
                     readme_url = ?7,
                     installed_at = ?8,
                     content_hash = ?9,
                     updated_at = ?10
                 WHERE id = ?11 AND installed_at = ?12",
                params![
                    skill.name,
                    skill.description,
                    skill.directory,
                    skill.repo_owner,
                    skill.repo_name,
                    skill.repo_branch,
                    skill.readme_url,
                    skill.installed_at,
                    skill.content_hash,
                    skill.updated_at,
                    skill.id,
                    skill.installed_at,
                ],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(affected > 0)
    }

    /// 删除 Skill
    pub fn delete_skill(&self, id: &str) -> Result<bool, AppError> {
        let affected = {
            let conn = lock_conn!(self.conn);
            conn.execute("DELETE FROM skills WHERE id = ?1", params![id])
                .map_err(|e| AppError::Database(e.to_string()))?
        };
        if affected > 0 {
            match self.load_skill_preserve_files_map() {
                Ok(mut map) => {
                    if map.remove(id).is_some() {
                        self.set_setting(
                            SKILL_PRESERVE_FILES_SETTING_KEY,
                            &crate::database::to_json_string(&map)?,
                        )?;
                    }
                }
                Err(error) => {
                    log::warn!("删除 Skill 时跳过清理无法解析的本地保留文件白名单: {error}");
                }
            }
        }
        Ok(affected > 0)
    }

    /// 清空所有 Skills（用于迁移）
    pub fn clear_skills(&self) -> Result<(), AppError> {
        {
            let conn = lock_conn!(self.conn);
            conn.execute("DELETE FROM skills", [])
                .map_err(|e| AppError::Database(e.to_string()))?;
        }
        if self.load_skill_preserve_files_map().is_ok() {
            self.set_setting(SKILL_PRESERVE_FILES_SETTING_KEY, "{}")?;
        }
        Ok(())
    }

    /// 更新 Skill 的应用启用状态
    pub fn update_skill_apps(&self, id: &str, apps: &SkillApps) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let affected = conn
            .execute(
                "UPDATE skills SET enabled_claude = ?1, enabled_codex = ?2, enabled_gemini = ?3, enabled_grokbuild = ?4, enabled_opencode = ?5, enabled_hermes = ?6, enabled_mcode = ?8, enabled_agy = ?9, enabled_kimi = ?10, enabled_dsh = ?11, enabled_copilot = ?12, enabled_workbuddy = ?13, enabled_codebuddy = ?14, enabled_zcode = ?15, enabled_qoder = ?16 WHERE id = ?7",
                params![apps.claude, apps.codex, apps.gemini, apps.grokbuild, apps.opencode, apps.hermes, id, apps.mcode, apps.agy, apps.kimi, apps.dsh, apps.copilot, apps.workbuddy, apps.codebuddy, apps.zcode, apps.qoder],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(affected > 0)
    }

    /// 更新 Skill 的内容哈希和更新时间
    pub fn update_skill_hash(
        &self,
        id: &str,
        content_hash: &str,
        updated_at: i64,
    ) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let affected = conn
            .execute(
                "UPDATE skills SET content_hash = ?1, updated_at = ?2 WHERE id = ?3",
                params![content_hash, updated_at, id],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(affected > 0)
    }

    /// 只更新更新时保留的本地文件清单。
    ///
    /// 成功更新返回 `true`；Skill 不存在返回 `false`。设置值无法解析或写入失败时返回错误。
    pub fn update_skill_preserve_files(
        &self,
        id: &str,
        preserve_files: &[String],
    ) -> Result<bool, AppError> {
        if self.get_installed_skill(id)?.is_none() {
            return Ok(false);
        }
        let mut map = self.load_skill_preserve_files_map()?;
        if preserve_files.is_empty() {
            map.remove(id);
        } else {
            map.insert(id.to_string(), preserve_files.to_vec());
        }
        self.set_setting(
            SKILL_PRESERVE_FILES_SETTING_KEY,
            &crate::database::to_json_string(&map)?,
        )?;
        Ok(true)
    }

    // ========== SkillRepo CRUD（保持原有） ==========

    /// 获取所有 Skill 仓库
    pub fn get_skill_repos(&self) -> Result<Vec<SkillRepo>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT owner, name, branch, enabled, host FROM skill_repos ORDER BY owner ASC, name ASC",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        let repo_iter = stmt
            .query_map([], |row| {
                Ok(SkillRepo {
                    host: row.get(4)?,
                    owner: row.get(0)?,
                    name: row.get(1)?,
                    branch: row.get(2)?,
                    enabled: row.get(3)?,
                })
            })
            .map_err(|e| AppError::Database(e.to_string()))?;

        let mut repos = Vec::new();
        for repo_res in repo_iter {
            repos.push(repo_res.map_err(|e| AppError::Database(e.to_string()))?);
        }
        Ok(repos)
    }

    /// 保存 Skill 仓库
    pub fn save_skill_repo(&self, repo: &SkillRepo) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "INSERT OR REPLACE INTO skill_repos (owner, name, branch, enabled, host) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![repo.owner, repo.name, repo.branch, repo.enabled, repo.host],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// 当仓库配置分支仍为发现启动时的哨兵值（空串或 HEAD）且同主机/仍启用时，回写解析出的真实分支。
    pub fn update_skill_repo_branch(
        &self,
        host: &str,
        owner: &str,
        name: &str,
        expected_branch: &str,
        resolved_branch: &str,
    ) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let affected = conn
            .execute(
                "UPDATE skill_repos SET branch = ?1 WHERE host = ?2 AND owner = ?3 AND name = ?4 AND branch = ?5 AND enabled = 1",
                params![resolved_branch, host, owner, name, expected_branch],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(affected > 0)
    }

    /// 删除 Skill 仓库
    pub fn delete_skill_repo(&self, owner: &str, name: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "DELETE FROM skill_repos WHERE owner = ?1 AND name = ?2",
            params![owner, name],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// 初始化默认的 Skill 仓库（启动时调用，每个数据库仅执行一次）
    pub fn init_default_skill_repos(&self) -> Result<usize, AppError> {
        const INITIALIZED_KEY: &str = "default_skill_repos_initialized";

        if self.get_bool_flag(INITIALIZED_KEY)? {
            return Ok(0);
        }

        // 兼容升级前已经存在的用户选择，并记录初始化状态，避免以后删空后恢复默认值。
        if !self.get_skill_repos()?.is_empty() {
            self.set_setting(INITIALIZED_KEY, "true")?;
            return Ok(0);
        }

        let default_store = crate::services::skill::SkillStore::default();
        let mut count = 0;

        for repo in &default_store.repos {
            self.save_skill_repo(repo)?;
            count += 1;
            log::info!("初始化默认 Skill 仓库: {}/{}", repo.owner, repo.name);
        }

        self.set_setting(INITIALIZED_KEY, "true")?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_config::AppType;

    fn skill(id: &str, name: &str, apps: SkillApps) -> InstalledSkill {
        InstalledSkill {
            id: id.to_string(),
            name: name.to_string(),
            description: Some(format!("{name} description")),
            directory: format!("{name}-directory"),
            repo_host: None,
            repo_owner: Some("owner".to_string()),
            repo_name: Some("repo".to_string()),
            repo_branch: Some("main".to_string()),
            readme_url: Some(format!("https://example.com/{name}")),
            apps,
            installed_at: 1,
            content_hash: Some(format!("{name}-hash")),
            updated_at: 2,
            preserve_files: Vec::new(),
        }
    }

    #[test]
    fn repo_and_skill_hosts_round_trip() {
        let db = Database::memory().expect("memory db");

        db.save_skill_repo(&SkillRepo {
            host: "gitlab.example.com:8443".to_string(),
            owner: "group/subgroup".to_string(),
            name: "skills".to_string(),
            branch: "main".to_string(),
            enabled: true,
        })
        .expect("save gitlab repo");
        let repos = db.get_skill_repos().expect("get repos");
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].host, "gitlab.example.com:8443");
        assert_eq!(repos[0].owner, "group/subgroup");

        let mut gitlab_skill = skill("group/subgroup/skills:demo", "demo", SkillApps::default());
        gitlab_skill.repo_host = Some("gitlab.example.com:8443".to_string());
        db.save_skill(&gitlab_skill).expect("save gitlab skill");
        db.save_skill(&skill("owner/repo:plain", "plain", SkillApps::default()))
            .expect("save github skill");

        let stored = db.get_all_installed_skills().expect("get skills");
        assert_eq!(
            stored[&gitlab_skill.id].repo_host.as_deref(),
            Some("gitlab.example.com:8443")
        );
        assert_eq!(stored["owner/repo:plain"].repo_host, None);
        assert_eq!(
            db.get_installed_skill(&gitlab_skill.id)
                .expect("get skill")
                .expect("skill exists")
                .repo_host
                .as_deref(),
            Some("gitlab.example.com:8443")
        );
    }

    #[test]
    fn update_skill_metadata_preserves_enabled_apps() {
        let db = Database::memory().expect("memory db");
        let installed_apps = SkillApps::only(&AppType::Codex);
        let original = skill("owner/repo:skill", "original", installed_apps.clone());
        db.save_skill(&original).expect("seed skill");

        let mut candidate = skill(&original.id, "updated", SkillApps::only(&AppType::Claude));
        candidate.repo_branch = Some("next".to_string());
        candidate.updated_at = 42;

        assert!(db
            .update_skill_metadata(&candidate)
            .expect("update metadata"));

        let stored = db
            .get_installed_skill(&original.id)
            .expect("query skill")
            .expect("skill remains installed");
        assert_eq!(stored.name, candidate.name);
        assert_eq!(stored.description, candidate.description);
        assert_eq!(stored.directory, candidate.directory);
        assert_eq!(stored.repo_branch, candidate.repo_branch);
        assert_eq!(stored.readme_url, candidate.readme_url);
        assert_eq!(stored.content_hash, candidate.content_hash);
        assert_eq!(stored.updated_at, candidate.updated_at);
        assert_eq!(stored.apps, installed_apps);
    }

    #[test]
    fn update_skill_metadata_does_not_insert_missing_skill() {
        let db = Database::memory().expect("memory db");
        let candidate = skill(
            "owner/repo:missing",
            "missing",
            SkillApps::only(&AppType::Claude),
        );

        assert!(!db
            .update_skill_metadata(&candidate)
            .expect("missing update is not an error"));
        assert!(db
            .get_installed_skill(&candidate.id)
            .expect("query skill")
            .is_none());
    }

    #[test]
    fn update_skill_metadata_does_not_touch_reinstalled_generation() {
        let db = Database::memory().expect("memory db");
        let stale_update = skill(
            "owner/repo:skill",
            "stale-update",
            SkillApps::only(&AppType::Claude),
        );

        let mut reinstalled = skill(
            &stale_update.id,
            "reinstalled",
            SkillApps::only(&AppType::Gemini),
        );
        reinstalled.installed_at = stale_update.installed_at + 1;
        db.save_skill(&reinstalled).expect("seed reinstalled skill");

        assert!(!db
            .update_skill_metadata(&stale_update)
            .expect("stale generation update is not an error"));

        let stored = db
            .get_installed_skill(&reinstalled.id)
            .expect("query skill")
            .expect("reinstalled generation remains");
        assert_eq!(stored.name, reinstalled.name);
        assert_eq!(stored.installed_at, reinstalled.installed_at);
        assert_eq!(stored.apps, reinstalled.apps);
    }

    #[test]
    fn preserve_files_round_trip_and_update_without_touching_other_columns() {
        let db = Database::memory().expect("memory db");
        let installed = skill(
            "owner/repo:skill",
            "demo",
            SkillApps::only(&AppType::Claude),
        );
        db.save_skill(&installed).expect("save skill");
        let files = vec![".env".to_string(), "config/runtime.conf".to_string()];
        assert!(db
            .update_skill_preserve_files(&installed.id, &files)
            .expect("update preserve files"));
        assert_eq!(
            db.get_installed_skill(&installed.id)
                .expect("query skill")
                .expect("skill exists")
                .preserve_files,
            files
        );

        assert!(db
            .update_skill_preserve_files(&installed.id, &[".env.local".to_string()])
            .expect("update preserve files"));
        let stored = db
            .get_installed_skill(&installed.id)
            .expect("query skill")
            .expect("skill exists");
        assert_eq!(stored.preserve_files, vec![".env.local"]);
        assert_eq!(stored.name, installed.name);
        assert_eq!(stored.apps, installed.apps);
        assert!(!db
            .update_skill_preserve_files("missing", &[".env".to_string()])
            .expect("missing update is not an error"));
    }

    #[test]
    fn malformed_preserve_files_setting_is_not_overwritten() {
        let db = Database::memory().expect("memory db");
        let installed = skill("owner/repo:skill", "demo", SkillApps::default());
        db.save_skill(&installed).expect("seed skill");
        db.set_setting(SKILL_PRESERVE_FILES_SETTING_KEY, "not-json")
            .expect("corrupt setting");

        let mut updated = installed.clone();
        updated.preserve_files = vec![".env".to_string()];
        db.save_skill(&updated)
            .expect("save row without touching setting");
        assert_eq!(
            db.get_setting(SKILL_PRESERVE_FILES_SETTING_KEY)
                .unwrap()
                .as_deref(),
            Some("not-json")
        );
        assert!(db
            .update_skill_preserve_files(&installed.id, &[".env".to_string()])
            .is_err());
        assert_eq!(
            db.get_installed_skill(&installed.id)
                .unwrap()
                .unwrap()
                .preserve_files,
            Vec::<String>::new()
        );
    }
}
