//! 参数解析（手写，不引入 clap，决策 D21）。
//!
//! 全局参数（`--config-dir`、`--json`、`--jsonl`、`--full`、`-h/--help`、`--version`）可以出现在
//! 任何位置；第一个不是参数的词是子命令，子命令的参数跟在它后面。参数值写成 `--limit 5` 或
//! `--limit=5`；`--` 之后的词一律当作位置参数（查询以 `-` 开头时用）。

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Local, NaiveDate, TimeZone};

use super::super::search::{SearchRank, SearchScope};
use super::output::{CliError, Format};

/// `list --limit` 的默认值
pub(crate) const LIST_DEFAULT_LIMIT: usize = 50;
/// `search --limit` 的默认值
pub(crate) const SEARCH_DEFAULT_LIMIT: usize = 20;
/// `search --limit` 的上限
pub(crate) const SEARCH_MAX_LIMIT: usize = 200;
/// `show -n` 的默认值：配 `--around` 时前后各取几条
pub(crate) const SHOW_AROUND_DEFAULT_N: usize = 3;
/// `show -n` 的默认值：配 `--from` / `--tail` 时一页几条
pub(crate) const SHOW_PAGE_DEFAULT_N: usize = 10;
/// `show --max-chars` 的默认值
pub(crate) const SHOW_DEFAULT_MAX_CHARS: usize = 2000;
/// `search --sync-timeout` 的默认值
pub(crate) const DEFAULT_SYNC_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) const HELP: &str = "\
cc-switch-sessions: search and list the local session history of AI coding agents.
Output is JSON (or JSONL). Run `cc-switch-sessions docs` for the full contract.

Usage: cc-switch-sessions [global options] <command> [options]

Commands:
  list                 List sessions from the saved session list
  sync                 Rescan sessions and update the index
  search <query>       Search session content (substring match; quote several words)
  show                 Read messages of one session (does not use the content index)
  docs [reference]     Print the agent guide (SKILL.md), or the full reference

Global options:
  --config-dir <dir>   CC Switch config directory (default: same as the app)
  --json               Print one JSON document (default)
  --jsonl              Print one JSON object per line, the summary last
  --full               Print every field (default: a compact set; see `docs`)
  -h, --help           Print this help
  --version            Print the version

list options:
  --provider <id>      Only this provider (repeatable)
  --project <dir>      Project directory or one below it (relative to the current directory)
  --since <time>       Active at or after: RFC 3339, YYYY-MM-DD, or 30m / 24h / 7d ago
  --until <time>       Active at or before (same formats; a bare YYYY-MM-DD includes that whole day)
  --limit <n>          At most n sessions (default 50)
  --offset <k>         Skip the first k sessions; pass nextOffset to read the next page
  --refresh            Rescan before listing

search options:
  --provider, --project, --since, --until   As for list
  --limit <n>          At most n sessions (default 20, at most 200)
  --rank <recent|bm25> Session order (default recent)
  --in <scopes>        Where to search: text (the conversation), tool (tool calls and
                       failed results), agent (subagent transcripts) or all (default all);
                       comma-separated or repeated; queries of 1 or 2 ASCII
                       characters skip tool
  --phrase             Match only the whole query text (default: the words of a query with
                       spaces must all occur, in one message or across the session)
  --exclude-session <id>   Skip the session with this id or source path (repeatable)
  --session <id>       Search only the session with this id or source path (repeatable)
  --snippets <n>       Excerpts per session, 0 to 20 (default 3; 0 leaves out `snippets`)
  --snippet-chars <n>  Context around a match, 40 to 2000 characters (default 120)
  --no-sync            Do not update the index before searching
  --sync-timeout <s>   Time limit for updating the index first (default 10)

show options (name the session with --provider and --source, or with --session):
  --provider <id>      Provider of the session (with --session: narrows the lookup)
  --source <path>      sourcePath from a list or search result
  --session <id>       Session id, looked up in the saved session list
  --agent <agent>      Read this subagent transcript of the session (`agent` of an excerpt)
  --tools              Also return tool rows (tool calls, failed results, subagent reports)
  --around <index>     Centre on this messageIndex, returned even when it holds only tool calls
                       (the next visible message if it holds neither text nor tool calls)
  --from <index>       Read forward from the first visible message at or after this messageIndex
  --tail               Read the last n visible messages
                       (--around, --from and --tail are mutually exclusive; default is --from 0)
  -n <n>               With --around: messages on each side, 0 allowed (default 3);
                       with --from or --tail: how many messages, at least 1 (default 10)
  --max-chars <n>      Cut each message to n characters, 0 for no limit (default 2000)
  --match <text>       In a cut message, move the window to the first match of this text, or
                       to where its words are closest together
";

/// 解析结果
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Parsed {
    Help,
    Version,
    /// `docs`：打印内嵌的契约文档，不是 JSON，不碰配置目录
    Docs(DocsTopic),
    Run(Box<Invocation>),
}

/// `docs` 打印哪份文档
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DocsTopic {
    /// `SKILL.md`
    Skill,
    /// `reference.md`
    Reference,
}

/// 一次要执行的调用
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Invocation {
    /// `--config-dir`，相对路径已按当前目录解析
    pub config_dir: Option<PathBuf>,
    pub format: Format,
    /// `--full`：输出全部字段；否则 `list` / `search` / `show` 输出精简字段集
    pub full: bool,
    pub command: Command,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Command {
    List(ListArgs),
    Sync,
    Search(SearchArgs),
    Show(ShowArgs),
}

/// `list` 与 `search` 共有的过滤条件
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Filters {
    /// `None` 为全部来源
    pub providers: Option<Vec<String>>,
    /// 已解析成绝对路径的项目目录
    pub project: Option<String>,
    /// 毫秒
    pub since: Option<i64>,
    /// 毫秒
    pub until: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListArgs {
    pub filters: Filters,
    pub limit: usize,
    /// 跳过排序后的前几条
    pub offset: usize,
    pub refresh: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SearchArgs {
    pub query: String,
    pub filters: Filters,
    pub limit: usize,
    pub rank: SearchRank,
    pub exclude_sessions: Vec<String>,
    /// 只搜这些会话（`--session`，可重复）；空为不限
    pub sessions: Vec<String>,
    /// `--snippets`；没给时用搜索核心的默认值
    pub snippets: Option<usize>,
    /// `--snippet-chars`；没给时用搜索核心的默认值
    pub snippet_chars: Option<usize>,
    /// `--in`：搜哪些范围，去重后按 [`SearchScope::ALL`] 的顺序；没给时是全部（D86）
    pub scopes: Vec<SearchScope>,
    /// `--phrase`：只搜整串；没给时含空格的查询也按各个词匹配（多词 spec D118）
    pub phrase: bool,
    pub no_sync: bool,
    pub sync_timeout: Duration,
}

/// `show` 要读的会话
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ShowTarget {
    /// `--provider` 加 `--source`
    Source {
        provider_id: String,
        source_path: String,
    },
    /// `--session`，可加 `--provider` 消歧
    Session {
        session_id: String,
        provider_id: Option<String>,
    },
}

/// `show` 取哪些消息（序号都是 `messageIndex`）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShowSelect {
    /// 以这条消息为中心，前后各取 n 条
    Around(usize),
    /// 从序号不小于它的第一条可见消息起，顺序取 n 条
    From(usize),
    /// 最后 n 条可见消息
    Tail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShowArgs {
    pub target: ShowTarget,
    pub select: ShowSelect,
    /// 已按选取方式取了默认值
    pub n: usize,
    /// 0 为不截断
    pub max_chars: usize,
    /// 被截断的消息把窗口移到它的匹配附近：整串的第一处，或几个词靠得最近的一段
    pub match_text: Option<String>,
    /// `--agent`：读这个会话的某份子代理转录（不透明标识，取自搜索摘录的 `agent`）
    pub agent: Option<String>,
    /// `--tools`：工具行也当作可见消息返回
    pub tools: bool,
}

/// 解析时用到的外部状态
pub(crate) struct ParseContext<'a> {
    /// 当前目录；取不到时相对路径报 `usage`
    pub cwd: Option<&'a Path>,
    /// 现在（毫秒），相对时间从它往前算
    pub now_ms: i64,
}

/// 认识的参数：名字、是否带值
const OPTIONS: &[(&str, bool)] = &[
    ("--config-dir", true),
    ("--json", false),
    ("--jsonl", false),
    ("--full", false),
    ("--provider", true),
    ("--project", true),
    ("--since", true),
    ("--until", true),
    ("--limit", true),
    ("--refresh", false),
    ("--rank", true),
    ("--in", true),
    ("--phrase", false),
    ("--exclude-session", true),
    ("--snippets", true),
    ("--snippet-chars", true),
    ("--no-sync", false),
    ("--sync-timeout", true),
    ("--source", true),
    ("--session", true),
    ("--around", true),
    ("--from", true),
    ("--tail", false),
    ("-n", true),
    ("--offset", true),
    ("--max-chars", true),
    ("--match", true),
    ("--agent", true),
    ("--tools", false),
];

/// 各子命令接受的参数（全局参数之外）
const LIST_OPTIONS: &[&str] = &[
    "--provider",
    "--project",
    "--since",
    "--until",
    "--limit",
    "--offset",
    "--refresh",
];
const SEARCH_OPTIONS: &[&str] = &[
    "--provider",
    "--project",
    "--since",
    "--until",
    "--limit",
    "--rank",
    "--in",
    "--phrase",
    "--exclude-session",
    "--session",
    "--snippets",
    "--snippet-chars",
    "--no-sync",
    "--sync-timeout",
];
const SHOW_OPTIONS: &[&str] = &[
    "--provider",
    "--source",
    "--session",
    "--around",
    "--from",
    "--tail",
    "-n",
    "--max-chars",
    "--match",
    "--agent",
    "--tools",
];
/// 可以重复给的参数
const REPEATABLE: &[&str] = &["--provider", "--exclude-session", "--session", "--in"];

/// 切分好的命令行：子命令、位置参数、按出现顺序的参数
struct Tokens {
    subcommand: Option<String>,
    positionals: Vec<String>,
    options: Vec<(&'static str, Option<String>)>,
}

impl Tokens {
    fn values(&self, name: &str) -> Vec<String> {
        self.options
            .iter()
            .filter(|(option, _)| *option == name)
            .filter_map(|(_, value)| value.clone())
            .collect()
    }

    fn single(&self, name: &str) -> Option<String> {
        self.values(name).pop()
    }

    fn flag(&self, name: &str) -> bool {
        self.options.iter().any(|(option, _)| *option == name)
    }
}

pub(crate) fn parse(args: Vec<String>, context: &ParseContext<'_>) -> Result<Parsed, CliError> {
    // 帮助与版本优先：带着它们的命令行即使别处有错也照样输出帮助，
    // 但跳过已知带值选项的值（例如 `--match --help` 里的 `--help` 是匹配文本，不是帮助参数）
    let mut scan = args.iter().peekable();
    while let Some(arg) = scan.next() {
        if arg == "--" {
            break;
        }
        match arg.as_str() {
            "-h" | "--help" => return Ok(Parsed::Help),
            "--version" => return Ok(Parsed::Version),
            _ => {}
        }
        if arg.starts_with('-') && !arg.contains('=') {
            let takes_value = OPTIONS
                .iter()
                .find(|(known, _)| *known == arg)
                .is_some_and(|(_, takes)| *takes);
            if takes_value {
                let _ = scan.next();
            }
        }
    }
    let tokens = tokenize(args)?;
    let format = match (tokens.flag("--json"), tokens.flag("--jsonl")) {
        (true, true) => {
            return Err(CliError::usage(
                "--json and --jsonl cannot be used together",
            ))
        }
        (_, true) => Format::Jsonl,
        _ => Format::Json,
    };
    let config_dir = tokens
        .single("--config-dir")
        .map(|dir| resolve_dir("--config-dir", &dir, context.cwd))
        .transpose()?;
    let Some(subcommand) = tokens.subcommand.clone() else {
        return Err(CliError::usage(
            "missing command; expected one of: list, sync, search, show, docs",
        ));
    };
    let allowed: &[&str] = match subcommand.as_str() {
        "list" => LIST_OPTIONS,
        "sync" => &[],
        "search" => SEARCH_OPTIONS,
        "show" => SHOW_OPTIONS,
        "docs" => &[],
        other => {
            return Err(CliError::usage(format!(
                "unknown command `{other}`; expected one of: list, sync, search, show, docs"
            )))
        }
    };
    for (option, _) in &tokens.options {
        let global = matches!(*option, "--config-dir" | "--json" | "--jsonl" | "--full");
        if !global && !allowed.contains(option) {
            return Err(CliError::usage(format!(
                "{option} is not an option of `{subcommand}`"
            )));
        }
    }
    if subcommand == "docs" {
        let topic = match tokens.positionals.as_slice() {
            [] => DocsTopic::Skill,
            [topic] if topic == "reference" => DocsTopic::Reference,
            [topic] => {
                return Err(CliError::usage(format!(
                    "unknown docs topic `{topic}`; expected `reference` or nothing"
                )))
            }
            [_, extra, ..] => {
                return Err(CliError::usage(format!(
                    "unexpected argument `{extra}` for `docs`"
                )))
            }
        };
        return Ok(Parsed::Docs(topic));
    }
    let command = match subcommand.as_str() {
        "list" => {
            expect_positionals(&tokens, &subcommand, 0)?;
            Command::List(ListArgs {
                filters: filters(&tokens, context)?,
                limit: limit(&tokens, LIST_DEFAULT_LIMIT)?,
                offset: number_option(&tokens, "--offset")?.unwrap_or(0),
                refresh: tokens.flag("--refresh"),
            })
        }
        "sync" => {
            expect_positionals(&tokens, &subcommand, 0)?;
            Command::Sync
        }
        "show" => {
            expect_positionals(&tokens, &subcommand, 0)?;
            Command::Show(show_args(&tokens)?)
        }
        _ => {
            expect_positionals(&tokens, &subcommand, 1)?;
            let query = tokens.positionals[0].clone();
            if query.trim().is_empty() {
                return Err(CliError::usage("the search query is empty"));
            }
            let rank = match tokens.single("--rank").as_deref() {
                None | Some("recent") => SearchRank::Recent,
                Some("bm25") => SearchRank::Bm25,
                Some(other) => {
                    return Err(CliError::usage(format!(
                        "invalid --rank `{other}`; expected recent or bm25"
                    )))
                }
            };
            let sync_timeout = match tokens.single("--sync-timeout") {
                None => DEFAULT_SYNC_TIMEOUT,
                Some(raw) => parse_seconds(&raw).ok_or_else(|| {
                    CliError::usage(format!(
                        "invalid --sync-timeout `{raw}`; expected a number of seconds"
                    ))
                })?,
            };
            Command::Search(SearchArgs {
                query,
                filters: filters(&tokens, context)?,
                limit: limit(&tokens, SEARCH_DEFAULT_LIMIT)?.min(SEARCH_MAX_LIMIT),
                rank,
                exclude_sessions: tokens.values("--exclude-session"),
                sessions: tokens.values("--session"),
                snippets: number_option(&tokens, "--snippets")?,
                snippet_chars: number_option(&tokens, "--snippet-chars")?,
                scopes: scopes(&tokens)?,
                phrase: tokens.flag("--phrase"),
                no_sync: tokens.flag("--no-sync"),
                sync_timeout,
            })
        }
    };
    Ok(Parsed::Run(Box::new(Invocation {
        config_dir,
        format,
        full: tokens.flag("--full"),
        command,
    })))
}

fn show_args(tokens: &Tokens) -> Result<ShowArgs, CliError> {
    let providers = tokens.values("--provider");
    if providers.len() > 1 {
        return Err(CliError::usage("--provider is given more than once"));
    }
    let provider_id = providers.into_iter().next();
    let source = tokens.single("--source");
    if tokens.values("--session").len() > 1 {
        return Err(CliError::usage("--session is given more than once"));
    }
    let session = tokens.single("--session");
    let target = match (provider_id, source, session) {
        (provider_id, None, Some(session_id)) => {
            if session_id.trim().is_empty() {
                return Err(CliError::usage("--session needs a session id"));
            }
            ShowTarget::Session {
                session_id,
                provider_id,
            }
        }
        (Some(provider_id), Some(source_path), None) => {
            if source_path.trim().is_empty() {
                return Err(CliError::usage("--source needs a source path"));
            }
            ShowTarget::Source {
                provider_id,
                source_path,
            }
        }
        (None, Some(_), None) => {
            return Err(CliError::usage("--source needs --provider"));
        }
        (_, Some(_), Some(_)) => {
            return Err(CliError::usage(
                "--session cannot be used together with --source",
            ));
        }
        (_, None, None) => {
            return Err(CliError::usage(
                "`show` needs --provider and --source, or --session",
            ));
        }
    };
    let around = number_option(tokens, "--around")?;
    let from = number_option(tokens, "--from")?;
    let tail = tokens.flag("--tail");
    if [around.is_some(), from.is_some(), tail]
        .iter()
        .filter(|given| **given)
        .count()
        > 1
    {
        return Err(CliError::usage(
            "--around, --from and --tail cannot be used together",
        ));
    }
    let select = match (around, from) {
        (Some(around), _) => ShowSelect::Around(around),
        (None, Some(from)) => ShowSelect::From(from),
        (None, None) if tail => ShowSelect::Tail,
        (None, None) => ShowSelect::From(0),
    };
    let around_mode = matches!(select, ShowSelect::Around(_));
    let n = match number_option(tokens, "-n")? {
        Some(n) => n,
        None if around_mode => SHOW_AROUND_DEFAULT_N,
        None => SHOW_PAGE_DEFAULT_N,
    };
    if !around_mode && n == 0 {
        return Err(CliError::usage(
            "-n must be at least 1 with --from or --tail",
        ));
    }
    let match_text = tokens.single("--match");
    if match_text
        .as_deref()
        .is_some_and(|text| text.trim().is_empty())
    {
        return Err(CliError::usage("--match needs a non-empty text"));
    }
    let agent = tokens.single("--agent");
    if agent
        .as_deref()
        .is_some_and(|agent| agent.trim().is_empty())
    {
        return Err(CliError::usage(
            "--agent needs the `agent` of a search excerpt",
        ));
    }
    Ok(ShowArgs {
        target,
        select,
        n,
        max_chars: number_option(tokens, "--max-chars")?.unwrap_or(SHOW_DEFAULT_MAX_CHARS),
        match_text,
        agent,
        tools: tokens.flag("--tools"),
    })
}

/// `--in`：每个值可用逗号连接多个范围，参数也可重复给出；`all` 等于三者全选。没给时是全部
/// 范围。结果去重后按 [`SearchScope::ALL`] 的顺序排列（spec「设计 6」，D86）
fn scopes(tokens: &Tokens) -> Result<Vec<SearchScope>, CliError> {
    let values = tokens.values("--in");
    if values.is_empty() {
        return Ok(SearchScope::ALL.to_vec());
    }
    let mut chosen = Vec::new();
    for raw in &values {
        for name in raw.split(',') {
            match name.trim() {
                "text" => chosen.push(SearchScope::Text),
                "tool" => chosen.push(SearchScope::Tool),
                "agent" => chosen.push(SearchScope::Agent),
                "all" => chosen.extend(SearchScope::ALL),
                other => {
                    return Err(CliError::usage(format!(
                        "invalid --in `{other}`; expected text, tool, agent or all, \
                         comma-separated"
                    )))
                }
            }
        }
    }
    Ok(SearchScope::ALL
        .into_iter()
        .filter(|scope| chosen.contains(scope))
        .collect())
}

/// 非负整数参数；没给为 `None`
fn number_option(tokens: &Tokens, name: &str) -> Result<Option<usize>, CliError> {
    tokens
        .single(name)
        .map(|raw| {
            raw.parse::<usize>()
                .ok()
                .filter(|_| raw.bytes().all(|b| b.is_ascii_digit()))
                .ok_or_else(|| {
                    CliError::usage(format!(
                        "invalid {name} `{raw}`; expected a non-negative integer"
                    ))
                })
        })
        .transpose()
}

fn tokenize(args: Vec<String>) -> Result<Tokens, CliError> {
    let mut tokens = Tokens {
        subcommand: None,
        positionals: Vec::new(),
        options: Vec::new(),
    };
    let mut args = args.into_iter();
    let mut rest_positional = false;
    while let Some(arg) = args.next() {
        let is_option = !rest_positional && arg.starts_with('-') && arg != "-";
        if !is_option {
            if tokens.subcommand.is_none() {
                tokens.subcommand = Some(arg);
            } else {
                tokens.positionals.push(arg);
            }
            continue;
        }
        if arg == "--" {
            rest_positional = true;
            continue;
        }
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) => (name.to_string(), Some(value.to_string())),
            None => (arg.clone(), None),
        };
        let Some(&(name, takes_value)) = OPTIONS.iter().find(|(known, _)| *known == name) else {
            return Err(CliError::usage(format!("unknown option {name}")));
        };
        let value = if takes_value {
            match inline {
                Some(value) => Some(value),
                None => {
                    let next = args
                        .next()
                        .ok_or_else(|| CliError::usage(format!("{name} needs a value")))?;
                    // 除 `--match` 外，紧跟已知选项名大概率是漏写了参数值（如 `--provider --refresh`），
                    // 不应把下一个选项静默吞成值；确实要传以 `-` 开头的值可用 `--opt=val`
                    if name != "--match" && is_known_option_token(&next) {
                        return Err(CliError::usage(format!("{name} needs a value")));
                    }
                    Some(next)
                }
            }
        } else {
            if inline.is_some() {
                return Err(CliError::usage(format!("{name} does not take a value")));
            }
            None
        };
        if !REPEATABLE.contains(&name) && tokens.options.iter().any(|(seen, _)| *seen == name) {
            return Err(CliError::usage(format!("{name} is given more than once")));
        }
        tokens.options.push((name, value));
    }
    Ok(tokens)
}

fn is_known_option_token(arg: &str) -> bool {
    if matches!(arg, "-h" | "--help" | "--version" | "--") {
        return true;
    }
    let name = arg.split_once('=').map_or(arg, |(name, _)| name);
    OPTIONS.iter().any(|(known, _)| *known == name)
}

fn expect_positionals(tokens: &Tokens, subcommand: &str, count: usize) -> Result<(), CliError> {
    match tokens.positionals.len() {
        n if n == count => Ok(()),
        0 => Err(CliError::usage(format!(
            "missing <query> for `{subcommand}`"
        ))),
        _ => Err(CliError::usage(format!(
            "unexpected argument `{}` for `{subcommand}`",
            tokens.positionals[count]
        ))),
    }
}

fn filters(tokens: &Tokens, context: &ParseContext<'_>) -> Result<Filters, CliError> {
    let providers = tokens.values("--provider");
    let since = time_option(tokens, "--since", context.now_ms)?;
    let until = time_option(tokens, "--until", context.now_ms)?;
    if let (Some(since), Some(until)) = (since, until) {
        if since > until {
            return Err(CliError::usage("--since cannot be later than --until"));
        }
    }
    Ok(Filters {
        providers: (!providers.is_empty()).then_some(providers),
        project: tokens
            .single("--project")
            .map(|dir| {
                resolve_dir("--project", &dir, context.cwd)
                    .map(|path| path.to_string_lossy().into_owned())
            })
            .transpose()?,
        since,
        until,
    })
}

fn limit(tokens: &Tokens, default: usize) -> Result<usize, CliError> {
    match tokens.single("--limit") {
        None => Ok(default),
        Some(raw) => raw
            .parse::<usize>()
            .ok()
            .filter(|_| raw.bytes().all(|b| b.is_ascii_digit()))
            .ok_or_else(|| {
                CliError::usage(format!(
                    "invalid --limit `{raw}`; expected a non-negative integer"
                ))
            }),
    }
}

fn time_option(tokens: &Tokens, name: &str, now_ms: i64) -> Result<Option<i64>, CliError> {
    let bound = if name == "--until" {
        TimeBound::End
    } else {
        TimeBound::Start
    };
    tokens
        .single(name)
        .map(|raw| {
            parse_time(&raw, now_ms, bound).ok_or_else(|| {
                CliError::usage(format!(
                    "invalid {name} `{raw}`; expected RFC 3339 (2026-03-06T21:50:00Z), \
                     YYYY-MM-DD, or a relative time such as 30m, 24h, 7d"
                ))
            })
        })
        .transpose()
}

/// 时间参数的三种写法，结果是毫秒时间戳：
///
/// - RFC 3339，带时区：`2026-03-06T21:50:00Z`、`2026-03-06T21:50:00+08:00`
/// - `YYYY-MM-DD`：本地时区当天 0 点（`bound` 为 [`TimeBound::Start`]，`--since`），或当天结束，
///   即次日 0 点前一毫秒（[`TimeBound::End`]，`--until`，含当天）
/// - 相对值 `<n>m` / `<n>h` / `<n>d`：`now_ms` 往前这么久
pub(crate) fn parse_time(raw: &str, now_ms: i64, bound: TimeBound) -> Option<i64> {
    let raw = raw.trim();
    if let Ok(time) = DateTime::parse_from_rfc3339(raw) {
        return Some(time.timestamp_millis());
    }
    if let Ok(date) = NaiveDate::parse_from_str(raw, "%Y-%m-%d") {
        return match bound {
            TimeBound::Start => local_midnight_ms(date),
            // 按本地时区的次日 0 点算，不用固定 24 小时（夏令时切换日不是 24 小时）
            TimeBound::End => local_midnight_ms(date.succ_opt()?).map(|next| next - 1),
        };
    }
    let unit_ms: i64 = match raw.chars().last()?.to_ascii_lowercase() {
        's' => 1_000,
        'm' => 60_000,
        'h' => 3_600_000,
        'd' => 86_400_000,
        'w' => 7 * 86_400_000,
        _ => return None,
    };
    let digits = &raw[..raw.len() - 1];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let amount: i64 = digits.parse().ok()?;
    now_ms.checked_sub(amount.checked_mul(unit_ms)?)
}

/// 时间参数是区间的起点（`--since`）还是终点（`--until`），只影响只写日期的写法
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimeBound {
    Start,
    End,
}

/// 本地时区某天 0 点的毫秒时间戳；0 点不存在（夏令时在 0 点跳过）时取当天第一个存在的整点
fn local_midnight_ms(date: NaiveDate) -> Option<i64> {
    (0..4).find_map(|hour| {
        let time = date.and_hms_opt(hour, 0, 0)?;
        Local
            .from_local_datetime(&time)
            .earliest()
            .map(|time| time.timestamp_millis())
    })
}

/// 非负的秒数，可带小数
fn parse_seconds(raw: &str) -> Option<Duration> {
    let seconds: f64 = raw.trim().parse().ok()?;
    if !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    Duration::try_from_secs_f64(seconds).ok()
}

/// 目录参数：相对路径按当前目录解析，再按字面整理（去掉 `.`、按 `..` 回退、去掉结尾分隔符）；
/// 不跟随符号链接，不要求目录存在。
fn resolve_dir(name: &str, raw: &str, cwd: Option<&Path>) -> Result<PathBuf, CliError> {
    if raw.trim().is_empty() {
        return Err(CliError::usage(format!("{name} needs a directory")));
    }
    let path = Path::new(raw);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.ok_or_else(|| {
            CliError::usage(format!(
                "{name} `{raw}` is relative but the current directory is unavailable"
            ))
        })?
        .join(path)
    };
    Ok(normalize_lexically(&absolute))
}

fn normalize_lexically(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                // 根之上没有可退的
                let at_root = matches!(
                    normalized.components().next_back(),
                    None | Some(Component::RootDir | Component::Prefix(_))
                );
                if !at_root {
                    normalized.pop();
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}
