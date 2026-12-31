//! Skill 更新时按旧目录的 `.gitignore` 保留被忽略的本地文件。

use super::*;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use ignore::Match;

impl SkillService {
    /// 把旧 Skill 目录中被 `.gitignore` 忽略的文件补到新版副本。
    ///
    /// 规则按 Git 语义取自 `old_root` 目录树内的 `.gitignore`：支持嵌套目录
    /// （深层规则优先）和 `!` 反选；被整目录忽略时其下所有普通文件都视为忽略。
    /// 只复制普通文件，不跟随也不复制符号链接，跳过 `.git` 元数据；
    /// `new_root` 已存在的路径一律保留新版内容。
    ///
    /// # Arguments
    /// * `old_root` - 旧 Skill 目录；不存在或不是目录时视为没有可保留文件。
    /// * `new_root` - 新版本上游内容目录，会被写入补回的文件。
    ///
    /// # Returns
    /// 实际复制的相对路径列表（`/` 分隔，已排序）。
    ///
    /// # Errors
    /// 读取旧目录条目、创建新版父目录或复制文件失败时返回错误。
    pub(super) fn preserve_gitignored_files(
        old_root: &Path,
        new_root: &Path,
    ) -> Result<Vec<String>> {
        if !old_root.is_dir() {
            return Ok(Vec::new());
        }

        let mut matchers = Vec::new();
        let mut ignored = Vec::new();
        Self::collect_gitignored_files(old_root, &mut matchers, &mut ignored)?;
        ignored.sort();

        let mut preserved = Vec::new();
        for path in ignored {
            let Ok(relative) = path.strip_prefix(old_root) else {
                continue;
            };
            if Self::copy_gitignored_file(relative, old_root, new_root)? {
                preserved.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
        Ok(preserved)
    }

    /// 递归目录，收集被当前生效规则忽略的普通文件。
    ///
    /// 被忽略的目录不再读取其内部 `.gitignore`，其下所有普通文件都按忽略处理
    /// （与 Git 一致）。
    ///
    /// # Arguments
    /// * `dir` - 当前遍历目录。
    /// * `matchers` - 从根到当前目录的匹配器栈；本函数会临时压入 `dir` 的规则。
    /// * `ignored` - 输出参数，追加收集到的绝对路径。
    ///
    /// # Errors
    /// 读取目录条目或文件类型失败时返回错误。
    fn collect_gitignored_files(
        dir: &Path,
        matchers: &mut Vec<Gitignore>,
        ignored: &mut Vec<PathBuf>,
    ) -> Result<()> {
        let pushed = match Self::load_gitignore(dir) {
            Some(matcher) => {
                matchers.push(matcher);
                true
            }
            None => false,
        };

        let result = (|| -> Result<()> {
            let mut subdirs = Vec::new();
            let entries = fs::read_dir(dir)
                .with_context(|| format!("读取 Skill 目录失败: {}", dir.display()))?;
            for entry in entries {
                let entry = entry?;
                let file_type = entry.file_type()?;
                if file_type.is_symlink() {
                    continue;
                }
                if entry.file_name() == ".git" {
                    continue;
                }
                let path = entry.path();
                if file_type.is_dir() {
                    if Self::is_gitignored(matchers, &path, true) {
                        Self::collect_gitignored_tree(&path, ignored)?;
                    } else {
                        subdirs.push(path);
                    }
                } else if file_type.is_file() && Self::is_gitignored(matchers, &path, false) {
                    ignored.push(path);
                }
            }
            subdirs.sort();
            for subdir in subdirs {
                Self::collect_gitignored_files(&subdir, matchers, ignored)?;
            }
            Ok(())
        })();

        if pushed {
            matchers.pop();
        }
        result
    }

    /// 被整目录忽略的目录：其下所有普通文件都视为被忽略。
    ///
    /// # Arguments
    /// * `dir` - 被忽略的目录。
    /// * `ignored` - 输出参数，追加收集到的绝对路径。
    ///
    /// # Errors
    /// 读取目录条目或文件类型失败时返回错误。
    fn collect_gitignored_tree(dir: &Path, ignored: &mut Vec<PathBuf>) -> Result<()> {
        for entry in
            fs::read_dir(dir).with_context(|| format!("读取 Skill 目录失败: {}", dir.display()))?
        {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if file_type.is_symlink() || entry.file_name() == ".git" {
                continue;
            }
            let path = entry.path();
            if file_type.is_dir() {
                Self::collect_gitignored_tree(&path, ignored)?;
            } else if file_type.is_file() {
                ignored.push(path);
            }
        }
        Ok(())
    }

    /// 从最深层 `.gitignore` 向根判断路径是否被忽略。
    ///
    /// 单个 `.gitignore` 内的优先级（含 `!` 反选）由 `Gitignore::matched` 处理；
    /// 这里负责目录层级：深层文件的匹配结果优先于浅层文件。
    ///
    /// # Arguments
    /// * `matchers` - 从根到当前目录的匹配器栈。
    /// * `path` - 待判断的绝对路径。
    /// * `is_dir` - `path` 是否为目录，用于匹配以 `/` 结尾的规则。
    ///
    /// # Returns
    /// 被忽略返回 `true`；未命中或被更深层规则反选返回 `false`。
    fn is_gitignored(matchers: &[Gitignore], path: &Path, is_dir: bool) -> bool {
        for matcher in matchers.iter().rev() {
            match matcher.matched(path, is_dir) {
                Match::Ignore(_) => return true,
                Match::Whitelist(_) => return false,
                Match::None => {}
            }
        }
        false
    }

    /// 读取并编译目录下的 `.gitignore`。
    ///
    /// `.gitignore` 不存在或不是普通文件时返回 `None`；无法读取或包含无法解析
    /// 的行时记录警告，并保留其余有效规则；匹配器构建失败时返回 `None`。
    ///
    /// # Arguments
    /// * `dir` - 要读取 `.gitignore` 的目录。
    ///
    /// # Returns
    /// 可用的匹配器；目录没有可用规则时返回 `None`。
    fn load_gitignore(dir: &Path) -> Option<Gitignore> {
        let path = dir.join(".gitignore");
        // 不跟随符号链接：技能目录里的链接指向目录外时不读取外部规则。
        let is_regular_file = fs::symlink_metadata(&path)
            .map(|metadata| metadata.file_type().is_file())
            .unwrap_or(false);
        if !is_regular_file {
            return None;
        }

        let mut builder = GitignoreBuilder::new(dir);
        if let Some(error) = builder.add(&path) {
            log::warn!(
                "解析 Skill 的 .gitignore 失败（{}）: {error}",
                path.display()
            );
        }
        match builder.build() {
            Ok(matcher) => Some(matcher),
            Err(error) => {
                log::warn!(
                    "构建 Skill 的 .gitignore 规则失败（{}）: {error}",
                    path.display()
                );
                None
            }
        }
    }

    /// 复制单个被忽略文件到新版目录；目标是上游已有路径或父路径冲突时跳过。
    ///
    /// # Arguments
    /// * `relative` - 相对旧目录根的文件路径。
    /// * `old_root` - 旧 Skill 目录。
    /// * `new_root` - 新版本上游内容目录。
    ///
    /// # Returns
    /// 实际复制返回 `true`；目标是上游已有路径、父路径不是普通目录或父路径被
    /// 符号链接占用时跳过并返回 `false`。
    ///
    /// # Errors
    /// 创建父目录、查询或复制文件发生 I/O 错误时返回错误。
    fn copy_gitignored_file(relative: &Path, old_root: &Path, new_root: &Path) -> Result<bool> {
        let Some(parent) = relative.parent() else {
            return Ok(false);
        };
        let mut current = new_root.to_path_buf();
        for component in parent.components() {
            let Component::Normal(part) = component else {
                return Ok(false);
            };
            current.push(part);
            match fs::symlink_metadata(&current) {
                Ok(metadata) if metadata.file_type().is_dir() => {}
                Ok(_) => {
                    log::warn!(
                        "更新 Skill 时跳过本地忽略文件 {}：新版同位置不是普通目录",
                        relative.display()
                    );
                    return Ok(false);
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    fs::create_dir(&current).with_context(|| {
                        format!("创建保留忽略文件的目录失败: {}", current.display())
                    })?;
                }
                Err(error) => return Err(error.into()),
            }
        }

        let destination = new_root.join(relative);
        match fs::symlink_metadata(&destination) {
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }

        fs::copy(old_root.join(relative), &destination).with_context(|| {
            format!(
                "保留 Skill 本地忽略文件失败: {} -> {}",
                relative.display(),
                destination.display()
            )
        })?;
        Ok(true)
    }
}
