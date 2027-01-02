use super::types::{AdeBranchInfo, AdeWorktreeMeta, WorkspaceGitInfo};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const WORKTREE_ROOT_DIR: &str = ".cc-switch-worktrees";

fn resolve_git_executable() -> Option<PathBuf> {
    let exe_name = if cfg!(target_os = "windows") {
        "git.exe"
    } else {
        "git"
    };
    let effective_path = crate::commands::misc::effective_path_string();
    for dir in std::env::split_paths(&effective_path) {
        let candidate = dir.join(exe_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    #[cfg(target_os = "windows")]
    {
        let mut fallbacks = vec![
            PathBuf::from(r"C:\Program Files\Git\cmd\git.exe"),
            PathBuf::from(r"C:\Program Files (x86)\Git\cmd\git.exe"),
            PathBuf::from(r"C:\Program Files\Git\bin\git.exe"),
        ];
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            fallbacks.push(
                PathBuf::from(local_app_data)
                    .join("Programs")
                    .join("Git")
                    .join("cmd")
                    .join("git.exe"),
            );
        }
        for path in fallbacks {
            if path.is_file() {
                return Some(path);
            }
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        for raw in [
            "/opt/homebrew/bin/git",
            "/usr/local/bin/git",
            "/usr/bin/git",
        ] {
            let path = PathBuf::from(raw);
            if path.is_file() {
                return Some(path);
            }
        }
    }

    None
}

/// Normalizes Windows verbatim (`\\?\`) and MSYS2 (`/d/foo`) paths returned by git or OS pickers.
pub fn normalize_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    #[cfg(target_os = "windows")]
    {
        let without_verbatim = trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed);
        let bytes = without_verbatim.as_bytes();
        if bytes.len() >= 3
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2] == b'/'
        {
            let drive = (bytes[1] as char).to_ascii_uppercase();
            let rest = without_verbatim[3..].replace('/', "\\");
            return PathBuf::from(format!("{drive}:\\{rest}"));
        }
        PathBuf::from(without_verbatim)
    }
    #[cfg(not(target_os = "windows"))]
    {
        PathBuf::from(trimmed)
    }
}

fn git_command(cwd: &Path) -> Result<Command, String> {
    let git_bin = resolve_git_executable()
        .ok_or_else(|| "未在本机找到 git 可执行文件，请先安装 Git".to_string())?;
    let mut cmd = Command::new(git_bin);
    cmd.current_dir(cwd)
        .args(["-c", "safe.directory=*"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("PATH", crate::commands::misc::effective_path_string());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::commands::misc::CREATE_NO_WINDOW);
    }
    Ok(cmd)
}

fn run_git_stdout_raw(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let output = git_command(cwd)?
        .args(args)
        .output()
        .map_err(|e| format!("执行 git 失败: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(detail);
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end_matches(['\r', '\n'])
        .to_string())
}

fn run_git_stdout(cwd: &Path, args: &[&str]) -> Result<String, String> {
    run_git_stdout_raw(cwd, args).map(|s| s.trim().to_string())
}

pub fn thread_short_id(thread_id: &str) -> String {
    let short: String = thread_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect();
    if short.is_empty() {
        "thread".to_string()
    } else {
        short.to_lowercase()
    }
}

pub fn member_slug(member_id: &str) -> String {
    let mut slug = String::new();
    for c in member_id.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if (c == '-' || c == '_') && !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
        if slug.len() >= 32 {
            break;
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        "agent".to_string()
    } else {
        slug
    }
}

pub fn inspect_workspace(cwd: &Path) -> WorkspaceGitInfo {
    let norm_cwd = normalize_path(&cwd.to_string_lossy());
    if !norm_cwd.is_dir() {
        return WorkspaceGitInfo {
            is_git_repo: false,
            repo_root: None,
            current_branch: None,
            has_commits: false,
            error: Some("所选目录不存在".to_string()),
        };
    }
    if resolve_git_executable().is_none() {
        return WorkspaceGitInfo {
            is_git_repo: false,
            repo_root: None,
            current_branch: None,
            has_commits: false,
            error: Some("未在本机找到 git 可执行文件，请先安装 Git".to_string()),
        };
    }
    let root = match run_git_stdout(&norm_cwd, &["rev-parse", "--show-toplevel"]) {
        Ok(r) => r,
        Err(detail) => {
            return WorkspaceGitInfo {
                is_git_repo: false,
                repo_root: None,
                current_branch: None,
                has_commits: false,
                error: Some(detail),
            };
        }
    };
    let root_path = {
        let parsed = normalize_path(&root);
        if parsed.is_dir() {
            parsed
        } else {
            norm_cwd.clone()
        }
    };
    let branch = run_git_stdout(&root_path, &["rev-parse", "--abbrev-ref", "HEAD"]).ok();
    let has_commits = run_git_stdout(&root_path, &["rev-parse", "--verify", "HEAD"]).is_ok();
    let error = if has_commits {
        None
    } else {
        Some("该 Git 仓库尚无提交记录，请先提交一次 commit 后再启用 Worktree".to_string())
    };
    WorkspaceGitInfo {
        is_git_repo: true,
        repo_root: Some(root_path.to_string_lossy().into_owned()),
        current_branch: branch,
        has_commits,
        error,
    }
}

/// Ensures `.cc-switch-worktrees/` is ignored via `<git-common-dir>/info/exclude`
/// without ever modifying the repository's tracked `.gitignore`.
pub fn ensure_local_exclude(repo_root: &Path) -> Result<(), String> {
    let rel = run_git_stdout(repo_root, &["rev-parse", "--git-path", "info/exclude"])?;
    let exclude_path = {
        let p = PathBuf::from(&rel);
        if p.is_absolute() {
            p
        } else {
            repo_root.join(p)
        }
    };
    if let Some(parent) = exclude_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建 git info 目录失败: {e}"))?;
    }
    let existing = fs::read_to_string(&exclude_path).unwrap_or_default();
    let entry = format!("{WORKTREE_ROOT_DIR}/");
    if existing.lines().any(|line| {
        let t = line.trim();
        t == entry || t == WORKTREE_ROOT_DIR
    }) {
        return Ok(());
    }
    let mut updated = existing;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(&entry);
    updated.push('\n');
    fs::write(&exclude_path, updated).map_err(|e| format!("写入 git info/exclude 失败: {e}"))
}

pub fn list_branches(cwd: &Path) -> Result<Vec<AdeBranchInfo>, String> {
    let info = inspect_workspace(cwd);
    let root = info
        .repo_root
        .ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let root_path = PathBuf::from(root);
    let raw = run_git_stdout_raw(
        &root_path,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:short)|%(HEAD)",
            "refs/heads",
        ],
    )?;
    let mut branches: Vec<AdeBranchInfo> = raw
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                return None;
            }
            let (name, head_marker) = trimmed.split_once('|').unwrap_or((trimmed, ""));
            let clean_name = name.trim();
            if clean_name.is_empty() {
                return None;
            }
            Some(AdeBranchInfo {
                name: clean_name.to_string(),
                is_current: head_marker.trim() == "*",
            })
        })
        .collect();
    if branches.is_empty() {
        if let Ok(sym) = run_git_stdout(&root_path, &["symbolic-ref", "--short", "HEAD"]) {
            if !sym.is_empty() {
                branches.push(AdeBranchInfo {
                    name: sym,
                    is_current: true,
                });
            }
        }
    } else {
        // Keep current branch pinned at the top while preserving recency order for others.
        branches.sort_by_key(|b| !b.is_current);
    }
    Ok(branches)
}

pub fn switch_or_create_branch(
    cwd: &Path,
    branch: &str,
    create: bool,
    switch_working_tree: bool,
) -> Result<WorkspaceGitInfo, String> {
    let trimmed = branch.trim();
    if trimmed.is_empty() {
        return Err("分支名不能为空".to_string());
    }
    let info = inspect_workspace(cwd);
    let root = info
        .repo_root
        .ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let root_path = PathBuf::from(root);
    run_git_stdout(&root_path, &["check-ref-format", "--branch", trimmed])
        .map_err(|_| format!("无效的分支名: {trimmed}"))?;

    if create {
        if !info.has_commits {
            return Err("该 Git 仓库尚无提交记录，无法创建新分支".to_string());
        }
        if switch_working_tree {
            run_git_stdout(&root_path, &["checkout", "-b", trimmed])
                .map_err(|e| format!("创建并切换分支失败: {e}"))?;
        } else {
            run_git_stdout(&root_path, &["branch", trimmed, "HEAD"])
                .map_err(|e| format!("创建分支失败: {e}"))?;
        }
    } else if switch_working_tree {
        run_git_stdout(&root_path, &["checkout", trimmed])
            .map_err(|e| format!("切换分支失败: {e}"))?;
    } else {
        let full_ref = format!("refs/heads/{trimmed}");
        run_git_stdout(&root_path, &["rev-parse", "--verify", &full_ref])
            .map_err(|_| format!("分支不存在: {trimmed}"))?;
    }

    Ok(inspect_workspace(&root_path))
}

pub fn ensure_member_worktree(
    repo_root: &Path,
    thread_id: &str,
    member_id: &str,
    base_ref: Option<&str>,
) -> Result<(PathBuf, String), String> {
    let start_ref = base_ref
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|r| run_git_stdout(repo_root, &["rev-parse", "--verify", r]).is_ok())
        .unwrap_or("HEAD");
    if run_git_stdout(repo_root, &["rev-parse", "--verify", start_ref]).is_err() {
        return Err("该 Git 仓库尚无提交记录，无法创建 Worktree".to_string());
    }
    ensure_local_exclude(repo_root)?;
    let _ = run_git_stdout(repo_root, &["worktree", "prune"]);

    let t_short = thread_short_id(thread_id);
    let m_slug = member_slug(member_id);
    let branch = format!("ade/{t_short}/{m_slug}");
    let wt_path = repo_root
        .join(WORKTREE_ROOT_DIR)
        .join(&t_short)
        .join(&m_slug);

    if wt_path.join(".git").exists() {
        if run_git_stdout(&wt_path, &["rev-parse", "--is-inside-work-tree"]).is_ok() {
            return Ok((wt_path, branch));
        }
        let _ = fs::remove_dir_all(&wt_path);
        let _ = run_git_stdout(repo_root, &["worktree", "prune"]);
    }

    if let Some(parent) = wt_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建 worktree 父目录失败: {e}"))?;
    }

    // If a stale directory exists without .git, remove it first.
    if wt_path.exists() {
        let _ = fs::remove_dir_all(&wt_path);
    }

    let wt_str = wt_path.to_string_lossy().to_string();
    let status = run_git_stdout(
        repo_root,
        &["worktree", "add", "-B", &branch, &wt_str, start_ref],
    );
    if status.is_err() {
        let retry = run_git_stdout(
            repo_root,
            &[
                "worktree", "add", "--force", "-B", &branch, &wt_str, start_ref,
            ],
        );
        if let Err(err) = retry {
            return Err(format!("创建 Git Worktree 失败: {err}"));
        }
    }

    Ok((wt_path, branch))
}

/// Preserves a member's relative subdirectory when running inside a Git worktree.
pub fn resolve_worktree_cwd(repo_root: &Path, member_workspace: &Path, wt_path: &Path) -> PathBuf {
    let norm_root = fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let norm_ws =
        fs::canonicalize(member_workspace).unwrap_or_else(|_| member_workspace.to_path_buf());
    if let Ok(rel) = norm_ws.strip_prefix(&norm_root) {
        if !rel.as_os_str().is_empty() {
            let sub = wt_path.join(rel);
            if sub.is_dir() {
                return sub;
            }
        }
    }
    wt_path.to_path_buf()
}

pub fn collect_worktree_stats(
    repo_root: Option<&Path>,
    base_ref: Option<&str>,
    worktree_path: &Path,
    branch: &str,
) -> Option<AdeWorktreeMeta> {
    if !worktree_path.exists() {
        return None;
    }
    let porcelain =
        run_git_stdout_raw(worktree_path, &["status", "--porcelain"]).unwrap_or_default();
    let mut changed_files_set = std::collections::HashSet::<String>::new();
    for line in porcelain.lines() {
        if let Some(rest) = line.get(3..) {
            let path_part = rest.trim().to_string();
            if !path_part.is_empty() {
                changed_files_set.insert(path_part);
            }
        }
    }

    let mut insertions = 0usize;
    let mut deletions = 0usize;
    let numstat = run_git_stdout(worktree_path, &["diff", "HEAD", "--numstat"]).unwrap_or_default();
    for line in numstat.lines() {
        let mut parts = line.split('\t');
        if let (Some(ins), Some(del), Some(file)) = (parts.next(), parts.next(), parts.next()) {
            insertions += ins.parse::<usize>().unwrap_or(0);
            deletions += del.parse::<usize>().unwrap_or(0);
            changed_files_set.insert(file.to_string());
        }
    }

    // Also include changes that the agent already committed inside the worktree branch.
    if let Some(root) = repo_root {
        let target_ref = base_ref
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("HEAD");
        let base_head = run_git_stdout(root, &["rev-parse", "--verify", target_ref])
            .or_else(|_| run_git_stdout(root, &["rev-parse", "--verify", "HEAD"]));
        if let Ok(base_head) = base_head {
            let range = format!("{base_head}..HEAD");
            if let Ok(committed_stat) =
                run_git_stdout(worktree_path, &["diff", "--numstat", &range])
            {
                for line in committed_stat.lines() {
                    let mut parts = line.split('\t');
                    if let (Some(ins), Some(del), Some(file)) =
                        (parts.next(), parts.next(), parts.next())
                    {
                        insertions += ins.parse::<usize>().unwrap_or(0);
                        deletions += del.parse::<usize>().unwrap_or(0);
                        changed_files_set.insert(file.to_string());
                    }
                }
            }
        }
    }

    Some(AdeWorktreeMeta {
        branch: branch.to_string(),
        path: worktree_path.to_string_lossy().to_string(),
        changed_files: changed_files_set.len(),
        insertions,
        deletions,
    })
}

pub fn merge_member_worktree(
    repo_root: &Path,
    worktree_path: &Path,
    branch: &str,
    member_name: &str,
) -> Result<String, String> {
    if !worktree_path.exists() {
        return Err("Worktree 目录不存在或已被清理".to_string());
    }

    let main_dirty = run_git_stdout(
        repo_root,
        &["status", "--porcelain", "--untracked-files=no"],
    )?;
    if !main_dirty.is_empty() {
        return Err("主工作区存在未提交的修改，请先 commit 或 stash 后再合并".to_string());
    }

    let wt_dirty = run_git_stdout(worktree_path, &["status", "--porcelain"])?;
    if !wt_dirty.is_empty() {
        run_git_stdout(worktree_path, &["add", "-A"])
            .map_err(|e| format!("暂存 worktree 修改失败: {e}"))?;
        let commit_msg = format!("ade({member_name}): teamwork changes");
        run_git_stdout(
            worktree_path,
            &[
                "-c",
                "user.name=CC Switch ADE",
                "-c",
                "user.email=ade@cc-switch.local",
                "commit",
                "-m",
                &commit_msg,
            ],
        )
        .map_err(|e| format!("提交 worktree 修改失败: {e}"))?;
    }

    match run_git_stdout(repo_root, &["merge", "--no-edit", branch]) {
        Ok(output) => Ok(if output.is_empty() {
            format!("已合并分支 {branch}")
        } else {
            output
        }),
        Err(err) => {
            let _ = run_git_stdout(repo_root, &["merge", "--abort"]);
            Err(format!("合并冲突或失败，已自动中止: {err}"))
        }
    }
}

pub fn cleanup_thread_worktrees(repo_root: &Path, thread_id: &str) -> Result<(), String> {
    let t_short = thread_short_id(thread_id);
    let thread_wt_root = repo_root.join(WORKTREE_ROOT_DIR).join(&t_short);
    if thread_wt_root.exists() {
        if let Ok(entries) = fs::read_dir(&thread_wt_root) {
            for entry in entries.flatten() {
                let wt_dir = entry.path();
                if !wt_dir.is_dir() {
                    continue;
                }
                let slug = entry.file_name().to_string_lossy().to_string();
                let wt_str = wt_dir.to_string_lossy().to_string();
                let _ = run_git_stdout(repo_root, &["worktree", "remove", "--force", &wt_str]);
                if wt_dir.exists() {
                    let _ = fs::remove_dir_all(&wt_dir);
                }
                let branch = format!("ade/{t_short}/{slug}");
                let _ = run_git_stdout(repo_root, &["branch", "-D", &branch]);
            }
        }
        let _ = fs::remove_dir_all(&thread_wt_root);
    }

    // Remove parent `.cc-switch-worktrees` if now empty.
    let root_dir = repo_root.join(WORKTREE_ROOT_DIR);
    if root_dir.exists() {
        if let Ok(mut entries) = fs::read_dir(&root_dir) {
            if entries.next().is_none() {
                let _ = fs::remove_dir(&root_dir);
            }
        }
    }

    let _ = run_git_stdout(repo_root, &["worktree", "prune"]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init_temp_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        run_git_stdout(dir.path(), &["init"]).unwrap();
        run_git_stdout(dir.path(), &["config", "user.name", "Test"]).unwrap();
        run_git_stdout(dir.path(), &["config", "user.email", "test@local"]).unwrap();
        fs::write(dir.path().join("README.md"), "# Demo\n").unwrap();
        run_git_stdout(dir.path(), &["add", "."]).unwrap();
        run_git_stdout(dir.path(), &["commit", "-m", "init"]).unwrap();
        dir
    }

    #[test]
    fn worktree_lifecycle_uses_info_exclude_and_merges_cleanly() {
        let repo = init_temp_repo();
        let info = inspect_workspace(repo.path());
        assert!(info.is_git_repo);
        assert!(info.repo_root.is_some());

        let (wt_path, branch) =
            ensure_member_worktree(repo.path(), "12345678-abcd-ef00", "coder-1", None).unwrap();
        assert!(wt_path.join("README.md").exists());
        assert_eq!(branch, "ade/12345678/coder-1");

        // Never touches tracked .gitignore; uses .git/info/exclude instead.
        assert!(!repo.path().join(".gitignore").exists());
        let exclude = fs::read_to_string(repo.path().join(".git/info/exclude")).unwrap();
        assert!(exclude.contains(".cc-switch-worktrees/"));

        fs::write(wt_path.join("README.md"), "# Demo\nUpdated by agent\n").unwrap();
        fs::write(wt_path.join("hello.txt"), "hi\n").unwrap();

        let stats = collect_worktree_stats(Some(repo.path()), None, &wt_path, &branch).unwrap();
        assert_eq!(stats.changed_files, 2);
        assert!(stats.insertions >= 1);

        merge_member_worktree(repo.path(), &wt_path, &branch, "Coder").unwrap();
        assert!(repo.path().join("hello.txt").exists());
        assert!(fs::read_to_string(repo.path().join("README.md"))
            .unwrap()
            .contains("Updated by agent"));

        cleanup_thread_worktrees(repo.path(), "12345678-abcd-ef00").unwrap();
        assert!(!wt_path.exists());
    }

    #[test]
    fn inspect_workspace_handles_unborn_repo_and_subdir() {
        let dir = tempfile::tempdir().unwrap();
        run_git_stdout(dir.path(), &["init"]).unwrap();
        run_git_stdout(dir.path(), &["config", "user.name", "Test"]).unwrap();
        run_git_stdout(dir.path(), &["config", "user.email", "test@local"]).unwrap();

        let unborn = inspect_workspace(dir.path());
        assert!(unborn.is_git_repo);
        assert!(!unborn.has_commits);
        assert!(unborn.error.is_some());
        assert!(ensure_member_worktree(dir.path(), "t-unborn", "m1", None).is_err());

        fs::write(dir.path().join("README.md"), "# Init\n").unwrap();
        let sub = dir.path().join("packages").join("app");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("index.ts"), "export {};\n").unwrap();
        run_git_stdout(dir.path(), &["add", "."]).unwrap();
        run_git_stdout(dir.path(), &["commit", "-m", "init"]).unwrap();

        let root_info = inspect_workspace(dir.path());
        assert!(root_info.is_git_repo);
        assert!(root_info.has_commits);
        assert!(root_info.error.is_none());

        let sub_info = inspect_workspace(&sub);
        assert!(sub_info.is_git_repo);
        assert!(sub_info.has_commits);
        let (wt_path, _) = ensure_member_worktree(
            Path::new(sub_info.repo_root.as_deref().unwrap()),
            "t-sub",
            "m1",
            None,
        )
        .unwrap();
        let resolved_cwd = resolve_worktree_cwd(
            Path::new(sub_info.repo_root.as_deref().unwrap()),
            &sub,
            &wt_path,
        );
        assert!(resolved_cwd.ends_with(Path::new("packages").join("app")));
    }

    #[test]
    fn ensure_member_worktree_recovers_after_manual_delete() {
        let repo = init_temp_repo();
        let (wt_path, branch) =
            ensure_member_worktree(repo.path(), "t-stale", "coder-1", None).unwrap();
        assert!(wt_path.exists());

        // Simulate user manually deleting the worktree folder without git worktree remove.
        fs::remove_dir_all(&wt_path).unwrap();
        assert!(!wt_path.exists());

        let (wt_path_2, branch_2) =
            ensure_member_worktree(repo.path(), "t-stale", "coder-1", None).unwrap();
        assert_eq!(wt_path_2, wt_path);
        assert_eq!(branch_2, branch);
        assert!(wt_path_2.join("README.md").exists());
    }

    #[test]
    fn collect_worktree_stats_counts_committed_changes() {
        let repo = init_temp_repo();
        let (wt_path, branch) =
            ensure_member_worktree(repo.path(), "t-committed", "coder-1", None).unwrap();

        fs::write(wt_path.join("committed.txt"), "line1\nline2\n").unwrap();
        run_git_stdout(&wt_path, &["add", "-A"]).unwrap();
        run_git_stdout(&wt_path, &["commit", "-m", "agent commit"]).unwrap();

        let stats = collect_worktree_stats(Some(repo.path()), None, &wt_path, &branch).unwrap();
        assert_eq!(stats.changed_files, 1);
        assert!(stats.insertions >= 2);
    }

    #[test]
    fn list_and_switch_branches_and_base_worktree() {
        let repo = init_temp_repo();
        let initial = list_branches(repo.path()).unwrap();
        assert_eq!(initial.len(), 1);
        assert!(initial[0].is_current);

        let switched = switch_or_create_branch(repo.path(), "feat/test", true, true).unwrap();
        assert_eq!(switched.current_branch.as_deref(), Some("feat/test"));

        let branches = list_branches(repo.path()).unwrap();
        assert_eq!(branches.len(), 2);
        assert_eq!(branches[0].name, "feat/test");
        assert!(branches[0].is_current);

        // Worktree base-branch mode creates branch without switching main working tree.
        let stayed = switch_or_create_branch(repo.path(), "feat/wt-base", true, false).unwrap();
        assert_eq!(stayed.current_branch.as_deref(), Some("feat/test"));

        let (wt_path, branch) =
            ensure_member_worktree(repo.path(), "t-base", "m1", Some("feat/wt-base")).unwrap();
        assert!(wt_path.join("README.md").exists());
        assert_eq!(branch, "ade/tbase/m1");
    }
}
