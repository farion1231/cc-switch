//! 提示词数据访问对象
//!
//! 提供提示词（Prompt）的 CRUD 操作。

use crate::app_config::AppType;
use crate::database::{lock_conn, Database};
use crate::error::AppError;
use crate::prompt::Prompt;
use indexmap::IndexMap;
use rusqlite::{params, OptionalExtension};

fn row_to_prompt(row: &rusqlite::Row<'_>) -> rusqlite::Result<Prompt> {
    Ok(Prompt {
        id: row.get(0)?,
        name: row.get(1)?,
        content: row.get(2)?,
        description: row.get(3)?,
        enabled: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

impl Database {
    pub(crate) fn prompt_from_connection(
        conn: &rusqlite::Connection,
        app_type: &str,
        id: &str,
    ) -> Result<Option<Prompt>, AppError> {
        Ok(conn.query_row(
            "SELECT id,name,content,description,enabled,created_at,updated_at FROM prompts WHERE id=?1 AND app_type=?2",
            params![id, app_type],
            row_to_prompt,
        ).optional()?)
    }

    /// 获取指定应用类型的所有提示词
    pub fn get_prompts(&self, app_type: &AppType) -> Result<IndexMap<String, Prompt>, AppError> {
        let conn = lock_conn!(self.conn);
        let mut stmt = conn
            .prepare(
                "SELECT id, name, content, description, enabled, created_at, updated_at
             FROM prompts WHERE app_type = ?1
             ORDER BY created_at ASC, id ASC",
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        let prompt_iter = stmt
            .query_map(params![app_type], |row| {
                let prompt = row_to_prompt(row)?;
                Ok((prompt.id.clone(), prompt))
            })
            .map_err(|e| AppError::Database(e.to_string()))?;

        let mut prompts = IndexMap::new();
        for prompt_res in prompt_iter {
            let (id, prompt) = prompt_res.map_err(|e| AppError::Database(e.to_string()))?;
            prompts.insert(id, prompt);
        }
        Ok(prompts)
    }

    /// 保存提示词
    pub fn save_prompt(&self, app_type: &AppType, prompt: &Prompt) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        Self::save_prompt_on_connection(&conn, app_type, prompt)
    }

    /// Bootstrap has no stable generated id, so any deletion for this app blocks it.
    /// Explicit imports continue to use `save_prompt`.
    pub(crate) fn save_prompt_from_first_launch(
        &self,
        app_type: &AppType,
        prompt: &Prompt,
    ) -> Result<bool, AppError> {
        let mut conn = lock_conn!(self.conn);
        let transaction = conn.transaction()?;
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM prompts WHERE app_type=?1)",
            params![app_type],
            |row| row.get(0),
        )?;
        if exists
            || crate::services::webdav_merge::automatic_native_import_is_deleted(
                &transaction,
                "prompts",
                Some(app_type.as_str()),
                None,
            )?
        {
            return Ok(false);
        }
        Self::save_prompt_on_connection(&transaction, app_type, prompt)?;
        transaction.commit()?;
        Ok(true)
    }

    fn save_prompt_on_connection(
        conn: &rusqlite::Connection,
        app_type: &AppType,
        prompt: &Prompt,
    ) -> Result<(), AppError> {
        conn.execute(
            "INSERT OR REPLACE INTO prompts (
                id, app_type, name, content, description, enabled, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                prompt.id,
                app_type,
                prompt.name,
                prompt.content,
                prompt.description,
                prompt.enabled,
                prompt.created_at,
                prompt.updated_at,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }

    // Backfill and activation must commit together with MiniMax Code's live file.
    pub(crate) fn save_mcode_prompts(
        &self,
        prompts: &IndexMap<String, Prompt>,
    ) -> Result<(), AppError> {
        let mut conn = lock_conn!(self.conn);
        let transaction = conn
            .transaction()
            .map_err(|e| AppError::Database(e.to_string()))?;
        for prompt in prompts.values() {
            transaction
                .execute(
                    "INSERT OR REPLACE INTO prompts (
                    id, app_type, name, content, description, enabled, created_at, updated_at
                ) VALUES (?1, 'mcode', ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        prompt.id,
                        prompt.name,
                        prompt.content,
                        prompt.description,
                        prompt.enabled,
                        prompt.created_at,
                        prompt.updated_at
                    ],
                )
                .map_err(|e| AppError::Database(e.to_string()))?;
        }
        transaction
            .commit()
            .map_err(|e| AppError::Database(e.to_string()))
    }

    /// 删除提示词
    pub fn delete_prompt(&self, app_type: &AppType, id: &str) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        conn.execute(
            "DELETE FROM prompts WHERE id = ?1 AND app_type = ?2",
            params![id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(())
    }
}
