//! 会话检索 CLI `cc-switch-sessions` 的全部逻辑（spec「设计 6」，决策 D15–D21、D30）。
//!
//! 逻辑都在 lib 里，只在测试或启用 `sessions-cli` feature 时编译；bin 只把进程参数与标准输出
//! 交给 [`run_sessions_cli`]。不启动 Tauri 运行时，不打开 GUI 的主数据库，不写心跳；任何写入都
//! 先经过写入判定（`ownership::decide_write`），判定为只读时不打开写连接。
//!
//! 输出只有 JSON / JSONL，字段与退出码见 [`output`]。

mod args;
mod config_dir;
#[cfg(test)]
mod contract_tests;
mod list;
mod output;
mod search;
mod show;
mod sync;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;

use super::search::IndexError;
use super::SessionScan;
use args::{Command, DocsTopic, ParseContext, Parsed};
use output::{CliError, Output};

/// `docs` 打印的文档，编译进二进制（路径相对本文件，到仓库根是四级）
const SKILL_DOC: &str = include_str!("../../../../docs/agent-skills/cc-switch-sessions/SKILL.md");
const REFERENCE_DOC: &str =
    include_str!("../../../../docs/agent-skills/cc-switch-sessions/reference.md");

/// 同 id 组的读取结果：记录数大于 1 的 `(provider_id, session_id)` 及其记录数
pub(crate) type IdGroupCounts = HashMap<(String, String), usize>;

/// CLI 依赖的外部环境；测试替换扫描、当前目录、系统数据目录与同 id 组的读取。
pub(crate) struct Env<'a> {
    /// 当前目录，解析相对路径用；取不到为 `None`
    pub cwd: Option<PathBuf>,
    /// 系统数据目录（Tauri Store 文件所在的 `<data_dir>/com.ccswitch.desktop/`）
    pub data_dir: Option<PathBuf>,
    /// 一次完整的会话扫描
    pub scan: &'a dyn Fn() -> SessionScan,
    /// 现在（毫秒）
    pub now_ms: &'a dyn Fn() -> i64,
    /// 某个时间点（毫秒）的本地 UTC 偏移（秒，东为正）；输出里的时间按它写成 RFC 3339（D93）。
    /// 生产用系统本地时区、每个时间点各自的偏移；测试固定为 `+08:00`
    pub utc_offset: &'a dyn Fn(i64) -> i32,
    /// 读 `session_meta` 里的同 id 组（整张表计，`meta::read_session_id_groups`）
    pub id_groups: &'a dyn Fn() -> Result<IdGroupCounts, IndexError>,
}

impl Env<'static> {
    fn system() -> Self {
        Self {
            cwd: std::env::current_dir().ok(),
            data_dir: dirs::data_dir(),
            scan: &super::scan_sessions_with_status,
            now_ms: &super::ownership::now_ms,
            utc_offset: &output::system_utc_offset,
            id_groups: &super::meta::read_session_id_groups,
        }
    }
}

/// CLI 的入口：`args` 是命令行参数（不含程序名），成功的输出写到 `stdout`，出错时 `stdout`
/// 写错误文档、`stderr` 写一行说明。返回进程退出码。
pub fn run_sessions_cli<I, S>(args: I, stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    run_with(&Env::system(), args, stdout, stderr)
}

pub(crate) fn run_with<I, S>(
    env: &Env<'_>,
    args: I,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let args = match args
        .into_iter()
        .map(|arg| {
            arg.into()
                .into_string()
                .map_err(|arg| CliError::usage(format!("argument {arg:?} is not valid UTF-8")))
        })
        .collect::<Result<Vec<String>, CliError>>()
    {
        Ok(args) => args,
        Err(error) => return output::write_error(&error, env.utc_offset, stdout, stderr),
    };
    let context = ParseContext {
        cwd: env.cwd.as_deref(),
        now_ms: (env.now_ms)(),
    };
    let invocation = match args::parse(args, &context) {
        Ok(Parsed::Help) => {
            let _ = stdout.write_all(args::HELP.as_bytes());
            return 0;
        }
        Ok(Parsed::Version) => {
            let _ = writeln!(stdout, "cc-switch-sessions {}", env!("CARGO_PKG_VERSION"));
            return 0;
        }
        Ok(Parsed::Docs(topic)) => {
            let text = match topic {
                DocsTopic::Skill => SKILL_DOC,
                DocsTopic::Reference => REFERENCE_DOC,
            };
            let _ = stdout.write_all(text.as_bytes());
            return 0;
        }
        Ok(Parsed::Run(invocation)) => invocation,
        Err(error) => return output::write_error(&error, env.utc_offset, stdout, stderr),
    };
    config_dir::apply(invocation.config_dir.as_deref(), env.data_dir.as_deref());
    let result = match &invocation.command {
        Command::List(list_args) => list::run(list_args, env).map(Output::List),
        Command::Sync => sync::run(env).map(Output::Sync),
        Command::Search(search_args) => search::run(search_args, env).map(Output::Search),
        Command::Show(show_args) => show::run(show_args, env).map(Output::Show),
    };
    // 一次性进程用不着常驻的写连接；也让同一进程里的下一次调用（测试）按新的配置目录重新打开
    super::search::release_idle_connection();
    match result {
        Ok(output) => {
            match output.write(invocation.format, invocation.full, env.utc_offset, stdout) {
                Ok(()) => 0,
                Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => 0,
                Err(error) => output::write_error(
                    &CliError::internal(format!("failed to write the output: {error}")),
                    env.utc_offset,
                    &mut std::io::sink(),
                    stderr,
                ),
            }
        }
        Err(error) => output::write_error(&error, env.utc_offset, stdout, stderr),
    }
}
