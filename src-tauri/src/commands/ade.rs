use crate::ade::{
    drivers, now_millis, orchestrator, worktree, AdeAvailableApp, AdeBranchInfo, AdeMessage,
    AdeMessageRole, AdeMessageStatus, AdePersona, AdeProcessInfo, AdeState, AdeStreamEvent,
    AdeTeamMember, AdeThread, AdeThreadPatch, AdeThreadSummary, WorkspaceGitInfo,
};
use crate::commands::CopilotAuthState;
use crate::store::AppState;
use std::path::PathBuf;
use tauri::{AppHandle, Emitter, Manager, State};
use uuid::Uuid;

fn default_title_from_text(text: &str) -> String {
    let first_line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let cleaned = first_line.trim();
    if cleaned.is_empty() {
        "New Teamwork".to_string()
    } else {
        cleaned.chars().take(36).collect()
    }
}

#[tauri::command]
pub async fn ade_get_available_agents(
    state: State<'_, AppState>,
) -> Result<Vec<AdeAvailableApp>, String> {
    let app_state = state.inner().clone();
    tokio::task::spawn_blocking(move || drivers::discover_available_agents(&app_state))
        .await
        .map_err(|e| format!("探测可用 CLI 应用失败: {e}"))
}

#[tauri::command]
pub async fn ade_inspect_workspace(path: String) -> Result<WorkspaceGitInfo, String> {
    let dir = PathBuf::from(path);
    tokio::task::spawn_blocking(move || worktree::inspect_workspace(&dir))
        .await
        .map_err(|e| format!("检查工作区 Git 状态失败: {e}"))
}

#[tauri::command]
pub async fn ade_list_threads(ade: State<'_, AdeState>) -> Result<Vec<AdeThreadSummary>, String> {
    let store = ade.store.clone();
    tokio::task::spawn_blocking(move || store.list_summaries())
        .await
        .map_err(|e| format!("读取协作会话列表失败: {e}"))?
}

#[tauri::command]
pub async fn ade_get_thread(ade: State<'_, AdeState>, id: String) -> Result<AdeThread, String> {
    let store = ade.store.clone();
    let thread = tokio::task::spawn_blocking(move || store.get_thread_for_open(&id))
        .await
        .map_err(|e| format!("读取协作会话失败: {e}"))??;
    ade.reconcile_thread(thread).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn ade_create_thread(
    ade: State<'_, AdeState>,
    title: Option<String>,
    workspace_dir: Option<String>,
    worktree_isolation: Option<bool>,
    skip_permissions: Option<bool>,
    members: Vec<AdeTeamMember>,
) -> Result<AdeThread, String> {
    let _ = members;
    let now = now_millis();
    // Brand-new threads have no work records yet, so they always start without team members.
    let thread = AdeThread {
        id: Uuid::new_v4().to_string(),
        title: title
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "Teamwork".to_string()),
        workspace_dir: workspace_dir.filter(|s| !s.trim().is_empty()),
        git_branch: None,
        worktree_isolation: worktree_isolation.unwrap_or(false),
        skip_permissions: skip_permissions.unwrap_or(true),
        members: Vec::new(),
        messages: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    let store = ade.store.clone();
    let saved = thread.clone();
    tokio::task::spawn_blocking(move || store.save_thread(&saved))
        .await
        .map_err(|e| format!("创建协作会话失败: {e}"))??;
    Ok(thread)
}

#[tauri::command]
pub async fn ade_update_thread(
    ade: State<'_, AdeState>,
    id: String,
    patch: AdeThreadPatch,
) -> Result<AdeThread, String> {
    let store = ade.store.clone();
    tokio::task::spawn_blocking(move || {
        store.update_thread(&id, |thread| {
            if let Some(title) = patch.title {
                let trimmed = title.trim();
                if !trimmed.is_empty() {
                    thread.title = trimmed.to_string();
                }
            }
            if let Some(ws) = patch.workspace_dir {
                thread.workspace_dir = ws.filter(|s| !s.trim().is_empty());
            }
            if let Some(branch) = patch.git_branch {
                thread.git_branch = branch.filter(|s| !s.trim().is_empty());
            }
            if let Some(wt) = patch.worktree_isolation {
                thread.worktree_isolation = wt;
            }
            if let Some(skip) = patch.skip_permissions {
                thread.skip_permissions = skip;
            }
            if let Some(mut members) = patch.members {
                orchestrator::ensure_single_lead(&mut members);
                thread.members = members;
            }
            if patch.clear_messages == Some(true) {
                thread.messages.clear();
                thread.members.clear();
            }
            if let Some(sys_text) = patch.append_system_message {
                let text = sys_text.trim();
                if !text.is_empty() {
                    thread.messages.push(AdeMessage {
                        id: Uuid::new_v4().to_string(),
                        round_id: Uuid::new_v4().to_string(),
                        role: AdeMessageRole::System,
                        content: text.to_string(),
                        thinking: None,
                        created_at: now_millis(),
                        member_id: None,
                        member_name: None,
                        app_id: None,
                        provider_id: None,
                        provider_name: None,
                        provider_icon: None,
                        is_lead: false,
                        phase: None,
                        assigned_task: None,
                        status: AdeMessageStatus::Completed,
                        activity: None,
                        logs: Vec::new(),
                        worktree: None,
                        workspace_dir: None,
                        is_temp: false,
                        process_id: None,
                        pid: None,
                        error: None,
                    });
                }
            }
        })
    })
    .await
    .map_err(|e| format!("更新协作会话失败: {e}"))?
}

#[tauri::command]
pub async fn ade_delete_thread(ade: State<'_, AdeState>, id: String) -> Result<bool, String> {
    let _ = ade.cancel_run(&id).await;
    let store = ade.store.clone();
    tokio::task::spawn_blocking(move || store.delete_thread(&id))
        .await
        .map_err(|e| format!("删除协作会话失败: {e}"))??;
    Ok(true)
}

#[tauri::command]
pub async fn ade_send_message(
    app: AppHandle,
    app_state: State<'_, AppState>,
    ade: State<'_, AdeState>,
    thread_id: String,
    content: String,
    ad_hoc_members: Option<Vec<AdeTeamMember>>,
) -> Result<AdeMessage, String> {
    let trimmed = content.trim().to_string();
    if trimmed.is_empty() {
        return Err("消息内容不能为空".to_string());
    }

    let thread = ade.store.get_thread(&thread_id)?;

    let mut resolved_ad_hoc: Vec<AdeTeamMember> = ad_hoc_members
        .unwrap_or_default()
        .into_iter()
        .map(|mut m| {
            m.is_temp = true;
            m
        })
        .collect();

    if trimmed.contains('@') {
        let state_clone = app_state.inner().clone();
        let available =
            tokio::task::spawn_blocking(move || drivers::discover_available_agents(&state_clone))
                .await
                .map_err(|e| format!("探测可用 CLI 应用失败: {e}"))?;
        let mut existing_and_adhoc = thread.members.clone();
        for temp in &resolved_ad_hoc {
            if !existing_and_adhoc.iter().any(|m| {
                m.id == temp.id || (m.app_id == temp.app_id && m.provider_id == temp.provider_id)
            }) {
                existing_and_adhoc.push(temp.clone());
            }
        }
        let inline_temps =
            orchestrator::resolve_inline_temp_mentions(&trimmed, &existing_and_adhoc, &available);
        for temp in inline_temps {
            let duplicate = existing_and_adhoc.iter().any(|m| {
                m.id == temp.id || (m.app_id == temp.app_id && m.provider_id == temp.provider_id)
            });
            if !duplicate {
                existing_and_adhoc.push(temp.clone());
                resolved_ad_hoc.push(temp);
            }
        }
    }

    if thread.members.is_empty() && resolved_ad_hoc.is_empty() {
        return Err("请先使用 @ 临时调用或添加至少一个已安装的 CLI 成员".to_string());
    }

    let cancel_rx = ade.begin_run(&thread_id).await?;
    let round_id = Uuid::new_v4().to_string();
    let history_before = thread.messages.clone();

    let user_msg = AdeMessage {
        id: Uuid::new_v4().to_string(),
        round_id: round_id.clone(),
        role: AdeMessageRole::User,
        content: trimmed.clone(),
        thinking: None,
        created_at: now_millis(),
        member_id: None,
        member_name: None,
        app_id: None,
        provider_id: None,
        provider_name: None,
        provider_icon: None,
        is_lead: false,
        phase: None,
        assigned_task: None,
        status: AdeMessageStatus::Completed,
        activity: None,
        logs: Vec::new(),
        worktree: None,
        workspace_dir: None,
        is_temp: false,
        process_id: None,
        pid: None,
        error: None,
    };

    let auto_title = if thread.messages.is_empty() {
        Some(default_title_from_text(&trimmed))
    } else {
        None
    };

    let store = ade.store.clone();
    let tid = thread_id.clone();
    let msg_to_save = user_msg.clone();
    let updated_thread = tokio::task::spawn_blocking(move || {
        store.update_thread(&tid, |t| {
            if let Some(title) = auto_title {
                t.title = title;
            }
            t.messages.push(msg_to_save);
        })
    })
    .await
    .map_err(|e| format!("保存消息失败: {e}"))??;

    let _ = app.emit(
        orchestrator::ADE_STREAM_EVENT,
        AdeStreamEvent {
            thread_id: thread_id.clone(),
            round_id: round_id.clone(),
            kind: "message_created".into(),
            message: Some(user_msg.clone()),
            message_id: Some(user_msg.id.clone()),
            process_id: None,
            pid: None,
            delta: None,
            content: None,
            thinking: None,
            activity: None,
            status: Some(AdeMessageStatus::Completed),
            worktree: None,
            error: None,
        },
    );

    let copilot_auth = app
        .try_state::<CopilotAuthState>()
        .map(|s| s.inner().clone());
    let app_state_cloned = app_state.inner().clone();
    let ade_cloned = ade.inner().clone();
    let app_handle = app.clone();

    tokio::spawn(async move {
        orchestrator::run_round(
            app_handle,
            app_state_cloned,
            ade_cloned,
            copilot_auth,
            updated_thread,
            round_id,
            trimmed,
            history_before,
            resolved_ad_hoc,
            cancel_rx,
        )
        .await;
    });

    Ok(user_msg)
}

#[tauri::command]
pub async fn ade_cancel_run(
    app: AppHandle,
    ade: State<'_, AdeState>,
    thread_id: String,
) -> Result<bool, String> {
    let cancelled_live = ade.cancel_run(&thread_id).await;
    let live_ids = ade.live_process_ids(Some(&thread_id)).await;
    let store = ade.store.clone();
    let tid = thread_id.clone();
    let (_, recovered) = tokio::task::spawn_blocking(move || {
        store.cancel_orphaned_streaming_messages(&tid, &live_ids, cancelled_live)
    })
    .await
    .map_err(|e| format!("停止异常中断的会话失败: {e}"))??;

    for (round_id, msg_id, proc_id) in &recovered {
        let _ = app.emit(
            orchestrator::ADE_STREAM_EVENT,
            AdeStreamEvent {
                thread_id: thread_id.clone(),
                round_id: round_id.clone(),
                kind: "status".into(),
                message: None,
                message_id: Some(msg_id.clone()),
                process_id: proc_id.clone(),
                pid: None,
                delta: None,
                content: None,
                thinking: None,
                activity: None,
                status: Some(AdeMessageStatus::Cancelled),
                worktree: None,
                error: None,
            },
        );
    }

    if !cancelled_live && !recovered.is_empty() {
        ade.finish_run(&thread_id).await;
        let last_round = recovered
            .last()
            .map(|(r, _, _)| r.clone())
            .unwrap_or_default();
        let _ = app.emit(
            orchestrator::ADE_STREAM_EVENT,
            AdeStreamEvent {
                thread_id,
                round_id: last_round,
                kind: "round_done".into(),
                message: None,
                message_id: None,
                process_id: None,
                pid: None,
                delta: None,
                content: None,
                thinking: None,
                activity: None,
                status: None,
                worktree: None,
                error: None,
            },
        );
    }

    Ok(cancelled_live || !recovered.is_empty())
}

#[tauri::command]
pub async fn ade_list_processes(
    ade: State<'_, AdeState>,
    thread_id: Option<String>,
) -> Result<Vec<AdeProcessInfo>, String> {
    Ok(ade.list_processes(thread_id.as_deref()).await)
}

#[tauri::command]
pub async fn ade_cancel_process(
    app: AppHandle,
    ade: State<'_, AdeState>,
    process_id: String,
) -> Result<bool, String> {
    let cancelled_live = ade.cancel_process(&process_id).await;
    if cancelled_live {
        return Ok(true);
    }
    let store = ade.store.clone();
    let pid = process_id.clone();
    let recovered =
        tokio::task::spawn_blocking(move || store.cancel_orphaned_process_across_threads(&pid))
            .await
            .map_err(|e| format!("停止异常中断的进程失败: {e}"))??;
    for (tid, round_id, msg_id) in &recovered {
        let _ = app.emit(
            orchestrator::ADE_STREAM_EVENT,
            AdeStreamEvent {
                thread_id: tid.clone(),
                round_id: round_id.clone(),
                kind: "status".into(),
                message: None,
                message_id: Some(msg_id.clone()),
                process_id: Some(process_id.clone()),
                pid: None,
                delta: None,
                content: None,
                thinking: None,
                activity: None,
                status: Some(AdeMessageStatus::Cancelled),
                worktree: None,
                error: None,
            },
        );
    }
    Ok(!recovered.is_empty())
}

#[tauri::command]
pub async fn ade_merge_worktree(
    ade: State<'_, AdeState>,
    thread_id: String,
    message_id: String,
) -> Result<String, String> {
    let thread = ade.store.get_thread(&thread_id)?;
    let msg = thread
        .messages
        .iter()
        .find(|m| m.id == message_id)
        .ok_or_else(|| "未找到对应的消息记录".to_string())?;
    let ws = msg
        .workspace_dir
        .as_deref()
        .or(thread.workspace_dir.as_deref())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "当前会话或成员未绑定工作区目录".to_string())?;
    let wt = msg
        .worktree
        .clone()
        .ok_or_else(|| "该消息没有关联的 Git Worktree".to_string())?;
    let member_name = msg
        .member_name
        .clone()
        .unwrap_or_else(|| "agent".to_string());
    let ws_path = PathBuf::from(ws);
    let base_ref = if msg.workspace_dir.is_none() {
        thread.git_branch.clone()
    } else {
        None
    };

    let store = ade.store.clone();
    tokio::task::spawn_blocking(move || {
        let info = worktree::inspect_workspace(&ws_path);
        let root = info
            .repo_root
            .ok_or_else(|| "当前工作区不是有效的 Git 仓库".to_string())?;
        let root_path = PathBuf::from(root);
        let wt_path = PathBuf::from(&wt.path);
        let summary =
            worktree::merge_member_worktree(&root_path, &wt_path, &wt.branch, &member_name)?;
        let refreshed = worktree::collect_worktree_stats(
            Some(&root_path),
            base_ref.as_deref(),
            &wt_path,
            &wt.branch,
        );
        let _ = store.update_message(&thread_id, &message_id, |m| {
            m.worktree = refreshed;
        });
        Ok(summary)
    })
    .await
    .map_err(|e| format!("合并 Worktree 失败: {e}"))?
}

#[tauri::command]
pub async fn ade_cleanup_worktrees(
    ade: State<'_, AdeState>,
    thread_id: String,
) -> Result<bool, String> {
    let thread = ade.store.get_thread(&thread_id)?;
    let mut candidate_dirs: Vec<PathBuf> = Vec::new();
    if let Some(ws) = thread
        .workspace_dir
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        candidate_dirs.push(PathBuf::from(ws));
    }
    for m in &thread.members {
        if let Some(ws) = m.workspace_dir.as_deref().filter(|s| !s.trim().is_empty()) {
            candidate_dirs.push(PathBuf::from(ws));
        }
    }
    for m in &thread.messages {
        if let Some(ws) = m.workspace_dir.as_deref().filter(|s| !s.trim().is_empty()) {
            candidate_dirs.push(PathBuf::from(ws));
        }
    }

    let store = ade.store.clone();
    tokio::task::spawn_blocking(move || {
        let mut seen_roots = std::collections::HashSet::<PathBuf>::new();
        for dir in candidate_dirs {
            let info = worktree::inspect_workspace(&dir);
            if let Some(root) = info.repo_root {
                let root_path = PathBuf::from(root);
                if seen_roots.insert(root_path.clone()) {
                    worktree::cleanup_thread_worktrees(&root_path, &thread_id)?;
                }
            }
        }
        let _ = store.update_thread(&thread_id, |t| {
            for m in &mut t.messages {
                m.worktree = None;
            }
        });
        Ok::<bool, String>(true)
    })
    .await
    .map_err(|e| format!("清理 Worktree 失败: {e}"))?
}

#[tauri::command]
pub async fn ade_list_personas(ade: State<'_, AdeState>) -> Result<Vec<AdePersona>, String> {
    let store = ade.store.clone();
    tokio::task::spawn_blocking(move || store.list_personas())
        .await
        .map_err(|e| format!("读取人格预设失败: {e}"))?
}

#[tauri::command]
pub async fn ade_save_persona(
    ade: State<'_, AdeState>,
    id: Option<String>,
    name: String,
    content: String,
) -> Result<AdePersona, String> {
    let store = ade.store.clone();
    tokio::task::spawn_blocking(move || store.save_persona(id, name, content))
        .await
        .map_err(|e| format!("保存人格预设失败: {e}"))?
}

#[tauri::command]
pub async fn ade_delete_persona(ade: State<'_, AdeState>, id: String) -> Result<bool, String> {
    let store = ade.store.clone();
    tokio::task::spawn_blocking(move || store.delete_persona(&id))
        .await
        .map_err(|e| format!("删除人格预设失败: {e}"))?
}

#[tauri::command]
pub async fn ade_list_branches(path: String) -> Result<Vec<AdeBranchInfo>, String> {
    let dir = PathBuf::from(path);
    tokio::task::spawn_blocking(move || worktree::list_branches(&dir))
        .await
        .map_err(|e| format!("读取 Git 分支失败: {e}"))?
}

#[tauri::command]
pub async fn ade_switch_branch(
    path: String,
    branch: String,
    create: Option<bool>,
    switch_working_tree: Option<bool>,
) -> Result<WorkspaceGitInfo, String> {
    let dir = PathBuf::from(path);
    let do_create = create.unwrap_or(false);
    let do_checkout = switch_working_tree.unwrap_or(true);
    tokio::task::spawn_blocking(move || {
        worktree::switch_or_create_branch(&dir, &branch, do_create, do_checkout)
    })
    .await
    .map_err(|e| format!("切换 Git 分支失败: {e}"))?
}
