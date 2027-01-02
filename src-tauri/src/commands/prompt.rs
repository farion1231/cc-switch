use crate::error::AppError;
use indexmap::IndexMap;
use std::path::PathBuf;
use std::str::FromStr;

use tauri::{AppHandle, State};

use crate::app_config::AppType;
use crate::prompt::Prompt;
use crate::services::pi_prompt_files::{
    PiPromptFileKind, PiPromptFileService, PiPromptFileSnapshot, PiPromptTemplate,
    PiPromptTemplateService,
};
use crate::services::prompt::PromptService;
use crate::services::shared_prompt::{SharedPrompt, SharedPromptIssue, SharedPromptService};
use crate::store::AppState;

#[tauri::command]
pub fn get_prompt_file_protection(app: String) -> Result<bool, String> {
    let app = AppType::from_str(&app).map_err(|error| error.to_string())?;
    crate::prompt_files::get_prompt_file_protection(&app).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn set_prompt_file_protection(app: String, protected: bool) -> Result<(), String> {
    let app = AppType::from_str(&app).map_err(|error| error.to_string())?;
    crate::prompt_files::set_prompt_file_protection(&app, protected)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn get_prompts(
    app: String,
    state: State<'_, AppState>,
) -> Result<IndexMap<String, Prompt>, AppError> {
    let app_type = AppType::from_str(&app)?;
    PromptService::get_prompts(&state, app_type)
}

#[tauri::command]
pub async fn upsert_prompt(
    app: String,
    id: String,
    prompt: Prompt,
    state: State<'_, AppState>,
) -> Result<(), AppError> {
    let app_type = AppType::from_str(&app)?;
    PromptService::upsert_prompt(&state, app_type, &id, prompt)
}

#[tauri::command]
pub async fn delete_prompt(
    app: String,
    id: String,
    state: State<'_, AppState>,
) -> Result<(), AppError> {
    let app_type = AppType::from_str(&app)?;
    PromptService::delete_prompt(&state, app_type, &id)
}

#[tauri::command]
pub async fn enable_prompt(
    app: String,
    id: String,
    state: State<'_, AppState>,
) -> Result<(), AppError> {
    let app_type = AppType::from_str(&app)?;
    PromptService::enable_prompt(&state, app_type, &id)
}

#[tauri::command]
pub async fn import_prompt_from_file(
    app: String,
    state: State<'_, AppState>,
) -> Result<String, AppError> {
    let app_type = AppType::from_str(&app)?;
    PromptService::import_from_file(&state, app_type)
}

#[tauri::command]
pub async fn get_current_prompt_file_content(
    app: String,
    state: State<'_, AppState>,
) -> Result<Option<String>, AppError> {
    let app_type = AppType::from_str(&app)?;
    PromptService::get_current_file_content(&state, app_type)
}

#[tauri::command]
pub async fn get_shared_prompts(state: State<'_, AppState>) -> Result<Vec<SharedPrompt>, AppError> {
    SharedPromptService::list(&state)
}

#[tauri::command]
pub async fn upsert_shared_prompt(
    prompt: SharedPrompt,
    state: State<'_, AppState>,
) -> Result<(), AppError> {
    SharedPromptService::upsert(&state, prompt)
}

#[tauri::command]
pub async fn delete_shared_prompt(id: String, state: State<'_, AppState>) -> Result<(), AppError> {
    SharedPromptService::delete(&state, &id)
}

#[tauri::command]
pub async fn get_shared_prompt_issues(
    state: State<'_, AppState>,
) -> Result<Vec<SharedPromptIssue>, AppError> {
    SharedPromptService::find_issues(&state)
}

#[tauri::command]
pub async fn keep_shared_prompt_edit(
    app: String,
    id: String,
    state: State<'_, AppState>,
) -> Result<(), AppError> {
    SharedPromptService::keep_edit(&state, &AppType::from_str(&app)?, &id)
}

#[tauri::command]
pub async fn discard_shared_prompt_edit(
    app: String,
    id: String,
    state: State<'_, AppState>,
) -> Result<(), AppError> {
    SharedPromptService::discard_edit(&state, &AppType::from_str(&app)?, &id)
}

/// 提示词目标文件的位置：`path` 是完整路径（复制用），`displayPath` 把主目录写成 `~`（显示用）。
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptFileLocation {
    pub path: String,
    pub display_path: String,
    pub size: Option<u64>,
}

#[tauri::command]
pub async fn get_prompt_file_location(app: String) -> Result<PromptFileLocation, String> {
    let app_type = AppType::from_str(&app)?;
    let path = crate::prompt_files::prompt_file_path(&app_type)?;
    Ok(PromptFileLocation {
        path: path.to_string_lossy().to_string(),
        display_path: crate::prompt_files::display_path(&path),
        size: std::fs::metadata(&path).ok().map(|file| file.len()),
    })
}

/// 在系统文件管理器里打开应用提示词文件所在的目录（不存在就先建）。
#[tauri::command]
pub async fn open_prompt_folder(handle: AppHandle, app: String) -> Result<bool, String> {
    let app_type = AppType::from_str(&app)?;
    let prompt_dir = prepare_prompt_folder(&app_type)?;

    crate::host_open::open_path(&handle, &prompt_dir)
        .map_err(|e| format!("打开文件夹失败: {e}"))?;

    Ok(true)
}

fn prepare_prompt_folder(app_type: &AppType) -> Result<PathBuf, String> {
    let prompt_dir = crate::prompt_files::prompt_dir(app_type)?;

    if !prompt_dir.is_dir() {
        std::fs::create_dir_all(&prompt_dir).map_err(|e| format!("创建目录失败: {e}"))?;
    }

    Ok(prompt_dir)
}

#[tauri::command]
pub async fn get_pi_prompt_file(kind: PiPromptFileKind) -> Result<PiPromptFileSnapshot, String> {
    PiPromptFileService::read(kind).map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn replace_pi_prompt_file(
    kind: PiPromptFileKind,
    #[allow(non_snake_case)] expectedRevision: String,
    content: String,
) -> Result<PiPromptFileSnapshot, String> {
    PiPromptFileService::replace(kind, &expectedRevision, &content)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn delete_pi_prompt_file(
    kind: PiPromptFileKind,
    #[allow(non_snake_case)] expectedRevision: String,
) -> Result<bool, String> {
    PiPromptFileService::delete(kind, &expectedRevision).map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn list_pi_prompt_templates() -> Result<Vec<PiPromptTemplate>, String> {
    PiPromptTemplateService::list().map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn upsert_pi_prompt_template(
    slug: String,
    #[allow(non_snake_case)] originalSlug: Option<String>,
    #[allow(non_snake_case)] expectedRevision: String,
    content: String,
) -> Result<PiPromptTemplate, String> {
    PiPromptTemplateService::upsert(&slug, originalSlug.as_deref(), &expectedRevision, &content)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn delete_pi_prompt_template(
    slug: String,
    #[allow(non_snake_case)] expectedRevision: String,
) -> Result<bool, String> {
    PiPromptTemplateService::delete(&slug, &expectedRevision).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::prepare_prompt_folder;
    use crate::app_config::AppType;
    use crate::test_support::{EnvVars, TestHome};
    use serial_test::serial;

    #[test]
    #[serial]
    fn prepare_prompt_folder_uses_agy_customizations_dir_instead_of_cli_or_desktop_dir() {
        // CLI 已初始化时，effective_config_dir 指向 ~/.gemini/antigravity-cli，
        // 但提示词文件在 ~/.gemini/config/AGENTS.md。
        {
            let home = TestHome::new();
            let cli_dir = home.path().join(".gemini").join("antigravity-cli");
            std::fs::create_dir_all(&cli_dir).unwrap();
            std::fs::write(cli_dir.join("settings.json"), "{}").unwrap();
            assert_eq!(crate::agy_config::effective_config_dir(), cli_dir);

            let expected = home.path().join(".gemini").join("config");
            assert!(!expected.exists());
            let dir = prepare_prompt_folder(&AppType::Agy).expect("agy prompt folder");
            assert_eq!(dir, expected);
            assert!(dir.is_dir());
            assert_eq!(
                dir,
                crate::prompt_files::prompt_file_path(&AppType::Agy)
                    .unwrap()
                    .parent()
                    .unwrap()
            );
        }

        // 仅桌面端已初始化且 ~/.gemini/config 尚不存在时，effective_config_dir 指向
        // ~/.gemini/antigravity，但打开提示词文件夹仍应创建并打开 ~/.gemini/config。
        {
            let home = TestHome::new();
            let desktop_dir = home.path().join(".gemini").join("antigravity");
            std::fs::create_dir_all(&desktop_dir).unwrap();
            assert_eq!(crate::agy_config::effective_config_dir(), desktop_dir);

            let expected = home.path().join(".gemini").join("config");
            assert!(!expected.exists());
            let dir = prepare_prompt_folder(&AppType::Agy).expect("agy desktop prompt folder");
            assert_eq!(dir, expected);
            assert!(dir.is_dir());
        }

        // 设置里配置了 agyConfigDir 覆盖（即便指向 antigravity-cli 子目录）时，
        // 仍应归一化到覆盖根目录下的 config 子目录。
        {
            let home = TestHome::new();
            let custom_root = home.path().join("custom-gemini");
            let custom_cli_dir = custom_root.join("antigravity-cli");
            std::fs::create_dir_all(&custom_cli_dir).unwrap();
            std::fs::write(custom_cli_dir.join("settings.json"), "{}").unwrap();

            let mut settings = crate::settings::get_settings();
            settings.agy_config_dir = Some(custom_cli_dir.to_string_lossy().into_owned());
            crate::settings::update_settings(settings).unwrap();

            assert_eq!(crate::agy_config::effective_config_dir(), custom_cli_dir);
            let expected = custom_root.join("config");
            assert!(!expected.exists());
            let dir = prepare_prompt_folder(&AppType::Agy).expect("agy override prompt folder");
            assert_eq!(dir, expected);
            assert!(dir.is_dir());
            assert_eq!(
                dir,
                crate::prompt_files::prompt_file_path(&AppType::Agy)
                    .unwrap()
                    .parent()
                    .unwrap()
            );
        }
    }

    #[test]
    #[serial]
    fn prepare_prompt_folder_uses_workbuddy_signed_in_user_dir() {
        let home = TestHome::new();
        let _env = EnvVars::new()
            .remove("WORKBUDDY_CONFIG_DIR")
            .remove("WORKBUDDY_AI_CONFIG_DIR")
            .set("LOCALAPPDATA", home.path().join("AppData").join("Local"))
            .set("XDG_DATA_HOME", home.path().join(".local").join("share"));

        let prev_settings = crate::settings::get_settings();
        let mut pinned = prev_settings.clone();
        pinned.workbuddy_edition = Some(crate::settings::WorkBuddyEdition::Cn);
        crate::settings::update_settings(pinned).unwrap();

        // WorkBuddy 5.12 及以前的旧位置（新位置在数据目录下，会随 WORKBUDDY_CONFIG_DIR 变）
        let auth_dir = crate::services::workbuddy_account::WorkBuddyPaths::system()
            .cn
            .legacy_auth_dir;
        std::fs::create_dir_all(&auth_dir).unwrap();
        std::fs::write(
            auth_dir.join("workbuddy-desktop.info"),
            r#"{"account":{"uid":"u-42","enterpriseId":"ent-7"}}"#,
        )
        .unwrap();

        let data_dir = crate::workbuddy_config::data_dir();
        let expected = data_dir.join("user-u-42-ent-7");
        assert_ne!(data_dir, expected);
        assert!(!expected.exists());

        let dir = prepare_prompt_folder(&AppType::WorkBuddy).expect("workbuddy prompt folder");
        assert_eq!(dir, expected);
        assert!(dir.is_dir());
        assert_eq!(
            dir,
            crate::prompt_files::prompt_file_path(&AppType::WorkBuddy)
                .unwrap()
                .parent()
                .unwrap()
        );

        // 个人账号（无 enterpriseId）落到 user-<uid>-personal，且遵循 WORKBUDDY_CONFIG_DIR 与设置覆盖
        std::fs::write(
            auth_dir.join("workbuddy-desktop.info"),
            r#"{"account":{"uid":"u-42"}}"#,
        )
        .unwrap();
        let custom_root = home.path().join("custom-workbuddy");
        {
            let _custom_env = EnvVars::new().set("WORKBUDDY_CONFIG_DIR", &custom_root);
            let expected_personal = custom_root.join("user-u-42-personal");
            assert!(!expected_personal.exists());
            let dir =
                prepare_prompt_folder(&AppType::WorkBuddy).expect("workbuddy env override folder");
            assert_eq!(dir, expected_personal);
            assert!(dir.is_dir());

            // 设置里的 workbuddyConfigDir 优先级高于 WORKBUDDY_CONFIG_DIR，同时仍进入当前账号子目录
            let settings_root = home.path().join("settings-workbuddy");
            let mut settings = crate::settings::get_settings();
            settings.workbuddy_config_dir = Some(settings_root.to_string_lossy().into_owned());
            crate::settings::update_settings(settings).unwrap();

            let expected_settings_personal = settings_root.join("user-u-42-personal");
            assert!(!expected_settings_personal.exists());
            let dir = prepare_prompt_folder(&AppType::WorkBuddy)
                .expect("workbuddy settings override folder");
            assert_eq!(dir, expected_settings_personal);
            assert!(dir.is_dir());

            let mut cleared = crate::settings::get_settings();
            cleared.workbuddy_config_dir = None;
            crate::settings::update_settings(cleared).unwrap();
        }

        // 登出后回落到数据目录本身
        std::fs::write(auth_dir.join("workbuddy-desktop.info.logged-out"), "{}").unwrap();
        let fallback_dir =
            prepare_prompt_folder(&AppType::WorkBuddy).expect("workbuddy logged-out folder");
        assert_eq!(fallback_dir, data_dir);
        assert!(fallback_dir.is_dir());

        crate::settings::update_settings(prev_settings).unwrap();
    }

    #[test]
    #[serial]
    fn prepare_prompt_folder_honors_settings_override_and_preserves_existing_files() {
        let home = TestHome::new();
        let override_dir = home.path().join("custom-claude-dir");
        let app_config_dir = home.path().join(".cc-switch");
        std::fs::create_dir_all(&app_config_dir).unwrap();
        std::fs::write(
            app_config_dir.join("settings.json"),
            serde_json::json!({
                "claudeConfigDir": override_dir.to_string_lossy()
            })
            .to_string(),
        )
        .unwrap();
        crate::settings::reload_settings().unwrap();

        assert!(!override_dir.exists());
        let created = prepare_prompt_folder(&AppType::Claude).expect("claude override folder");
        assert_eq!(created, override_dir);
        assert!(created.is_dir());

        // 目录和文件已存在时重复调用保持幂等，不破坏已有内容
        let prompt_file = created.join("CLAUDE.md");
        std::fs::write(&prompt_file, "# keep me").unwrap();
        let reopened = prepare_prompt_folder(&AppType::Claude).expect("reopen existing folder");
        assert_eq!(reopened, override_dir);
        assert_eq!(std::fs::read_to_string(&prompt_file).unwrap(), "# keep me");
    }

    #[test]
    #[serial]
    fn prepare_prompt_folder_rejects_unsupported_app_and_file_collision() {
        let home = TestHome::new();

        let err = prepare_prompt_folder(&AppType::ClaudeDesktop).unwrap_err();
        assert!(!err.is_empty());

        let gemini_dir = home.path().join(".gemini");
        std::fs::create_dir_all(&gemini_dir).unwrap();
        std::fs::write(gemini_dir.join("config"), "not a directory").unwrap();

        let collision = prepare_prompt_folder(&AppType::Agy).unwrap_err();
        assert!(
            collision.contains("创建目录失败"),
            "unexpected error: {collision}"
        );
    }

    #[cfg(unix)]
    #[test]
    #[serial]
    fn prepare_prompt_folder_handles_directory_and_broken_symlinks() {
        use std::os::unix::fs::symlink;

        let home = TestHome::new();
        let gemini_dir = home.path().join(".gemini");
        let target_dir = home.path().join("shared-agy-config");
        std::fs::create_dir_all(&gemini_dir).unwrap();
        std::fs::create_dir_all(&target_dir).unwrap();

        let link_path = gemini_dir.join("config");
        symlink(&target_dir, &link_path).unwrap();
        let dir = prepare_prompt_folder(&AppType::Agy).expect("valid symlink prompt folder");
        assert_eq!(dir, link_path);
        assert!(dir.is_dir());

        // 断链不能被当作有效目录，应明确报错而不是把失效路径交给文件管理器
        std::fs::remove_dir(&target_dir).unwrap();
        let broken = prepare_prompt_folder(&AppType::Agy).unwrap_err();
        assert!(
            broken.contains("创建目录失败"),
            "unexpected error for broken symlink: {broken}"
        );
    }
}
