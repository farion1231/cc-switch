//! Skills 数据访问对象
//!
//! 提供 Skills 和 Skill Repos 的 CRUD 操作。
//!
//! v3.10.0+ 统一管理架构：
//! - Skills 使用统一的 id 主键，支持四应用启用标志
//! - 实际文件存储在 ~/.cc-switch/skills/，同步到各应用目录

use super::{flag_column_list, placeholders, skill_flag_columns};
use crate::app_config::{InstalledSkill, SkillApps};
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::services::skill::SkillRepo;
use indexmap::IndexMap;
use rusqlite::{params, params_from_iter, ToSql};
use std::sync::OnceLock;

/// 开关列之前的固定列；[`row_to_installed_skill`] 按这个顺序取下标。
const SKILL_BASE_COLUMNS: &str =
    "id, name, description, directory, repo_owner, repo_name, repo_branch, \
     readme_url, installed_at, content_hash, updated_at, repo_host";
const SKILL_BASE_COLUMN_COUNT: usize = 12;

/// `SELECT <固定列>, <开关列…> FROM skills`，开关列由 [`skill_flag_columns`] 生成。
fn installed_skill_select() -> &'static str {
    static SQL: OnceLock<String> = OnceLock::new();
    SQL.get_or_init(|| {
        format!(
            "SELECT {SKILL_BASE_COLUMNS}, {} FROM skills",
            flag_column_list(skill_flag_columns())
        )
    })
}

fn row_to_installed_skill(row: &rusqlite::Row<'_>) -> rusqlite::Result<InstalledSkill> {
    // 开关列紧跟在固定列后面，顺序与 SELECT 一样都来自 `skill_flag_columns`，按下标读即可（按列名查约慢 8 倍）。
    // Pi 一族不在库里，保持 false，由 SkillService 按原生目录补上
    let mut apps = SkillApps::default();
    for (i, (app, _)) in skill_flag_columns().iter().enumerate() {
        apps.set_enabled_for(app, row.get::<_, bool>(SKILL_BASE_COLUMN_COUNT + i)?);
    }

    Ok(InstalledSkill {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get(2)?,
        directory: row.get(3)?,
        repo_owner: row.get(4)?,
        repo_name: row.get(5)?,
        repo_branch: row.get(6)?,
        readme_url: row.get(7)?,
        installed_at: row.get(8)?,
        content_hash: row.get(9)?,
        updated_at: row.get::<_, i64>(10).unwrap_or(0),
        repo_host: row.get(11)?,
        apps,
    })
}

impl Database {
    // ========== InstalledSkill CRUD ==========

    /// 获取所有已安装的 Skills
    pub fn get_all_installed_skills(&self) -> Result<IndexMap<String, InstalledSkill>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(&format!("{} ORDER BY name ASC", installed_skill_select()))
            .map_err(|e| AppError::Database(e.to_string()))?;

        let skill_iter = stmt
            .query_map([], row_to_installed_skill)
            .map_err(|e| AppError::Database(e.to_string()))?;

        let mut skills = IndexMap::new();
        for skill_res in skill_iter {
            let skill = skill_res.map_err(|e| AppError::Database(e.to_string()))?;
            skills.insert(skill.id.clone(), skill);
        }
        Ok(skills)
    }

    /// 获取单个已安装的 Skill
    pub fn get_installed_skill(&self, id: &str) -> Result<Option<InstalledSkill>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(&format!("{} WHERE id = ?1", installed_skill_select()))
            .map_err(|e| AppError::Database(e.to_string()))?;

        let result = stmt.query_row([id], row_to_installed_skill);

        match result {
            Ok(skill) => Ok(Some(skill)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// 保存 Skill（添加或更新）
    pub fn save_skill(&self, skill: &InstalledSkill) -> Result<(), AppError> {
        static SQL: OnceLock<String> = OnceLock::new();
        let sql = SQL.get_or_init(|| {
            let columns = skill_flag_columns();
            format!(
                "INSERT OR REPLACE INTO skills ({SKILL_BASE_COLUMNS}, {}) VALUES ({})",
                flag_column_list(columns),
                placeholders(SKILL_BASE_COLUMN_COUNT + columns.len())
            )
        });

        let flags: Vec<bool> = skill_flag_columns()
            .iter()
            .map(|(app, _)| skill.apps.is_enabled_for(app))
            .collect();
        let mut values: Vec<&dyn ToSql> = vec![
            &skill.id,
            &skill.name,
            &skill.description,
            &skill.directory,
            &skill.repo_owner,
            &skill.repo_name,
            &skill.repo_branch,
            &skill.readme_url,
            &skill.installed_at,
            &skill.content_hash,
            &skill.updated_at,
            &skill.repo_host,
        ];
        values.extend(flags.iter().map(|flag| flag as &dyn ToSql));

        let conn = lock_conn!(self.conn);
        conn.execute(sql, params_from_iter(values))
            .map_err(|e| AppError::Database(e.to_string()))?;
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
        let conn = lock_conn!(self.conn);
        let affected = conn
            .execute("DELETE FROM skills WHERE id = ?1", params![id])
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(affected > 0)
    }

    /// 清空所有 Skills（用于迁移）
    pub fn clear_skills(&self) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute("DELETE FROM skills", [])
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    /// 更新 Skill 的应用启用状态
    pub fn update_skill_apps(&self, id: &str, apps: &SkillApps) -> Result<bool, AppError> {
        static SQL: OnceLock<String> = OnceLock::new();
        let sql = SQL.get_or_init(|| {
            let assignments = skill_flag_columns()
                .iter()
                .enumerate()
                .map(|(i, (_, column))| format!("{column} = ?{}", i + 2))
                .collect::<Vec<_>>()
                .join(", ");
            format!("UPDATE skills SET {assignments} WHERE id = ?1")
        });

        let flags: Vec<bool> = skill_flag_columns()
            .iter()
            .map(|(app, _)| apps.is_enabled_for(app))
            .collect();
        let mut values: Vec<&dyn ToSql> = vec![&id];
        values.extend(flags.iter().map(|flag| flag as &dyn ToSql));

        let conn = lock_conn!(self.conn);
        let affected = conn
            .execute(sql, params_from_iter(values))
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

    /// 开关列按下标读，下标从固定列个数算起：常量和列清单必须对得上
    #[test]
    fn base_column_count_matches_column_list() {
        assert_eq!(
            super::SKILL_BASE_COLUMNS.split(',').count(),
            super::SKILL_BASE_COLUMN_COUNT
        );
    }
}
