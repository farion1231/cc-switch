//! 每次运行创建独立的 QuickJS 上下文。没有模块加载器、文件系统、网络或 SQL 接口。
//! Rust 只接受查询和本次查询已返回的命中，负责检查参数和累计开销。

use std::cell::RefCell;
use std::io::Read;
use std::rc::Rc;
use std::time::{Duration, Instant};

use rquickjs::{context::intrinsic, Context, Function};
use serde::{Deserialize, Serialize};

use super::super::children::TranscriptPaths;
use super::args::Options;
use super::excerpt::Excerpt;
use super::output::{CliError, SCHEMA_VERSION};
use super::search;
use crate::usage_script::{create_script_runtime, SCRIPT_TIMEOUT_SECS};

const MAX_SOURCE: usize = 32 * 1024;
const MAX_RESULT: usize = 64 * 1024;
const MAX_TRANSFER: usize = 2 * 1024 * 1024;
const MAX_CALLS: usize = 16;

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct QueryOut {
    schema_version: u8,
    result: serde_json::Value,
    calls: usize,
    stale: bool,
    incomplete: bool,
    truncated: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Request {
    Search(String, Box<Options>),
    Read(usize, usize, Option<usize>),
}

#[derive(Default)]
struct Host {
    out: QueryOut,
    refs: Vec<Excerpt>,
    paths: TranscriptPaths,
    transferred: usize,
    failure: Option<CliError>,
}

impl Host {
    fn read(&mut self, request: &str, now: i64) -> Result<String, CliError> {
        if self.out.calls >= MAX_CALLS || request.len() > 8192 {
            return Err(CliError::usage("at most 16 reads and 8 KiB per request"));
        }
        self.out.calls += 1;
        let request = serde_json::from_str(request).map_err(|_| {
            CliError::usage("invalid search options or read arguments (see --help)")
        })?;
        let mut bytes = vec![0; MAX_TRANSFER - self.transferred];
        let mut buf = bytes.as_mut_slice();
        match request {
            Request::Search(text, opts) => {
                let page = search::search(text, *opts, now, &mut self.refs)?;
                self.out.stale |= page.stale;
                self.out.incomplete |= page.incomplete;
                self.out.truncated |= page.truncated;
                serde_json::to_writer(&mut buf, &page)
            }
            Request::Read(id, radius, offset) => {
                let item = self
                    .refs
                    .get(id)
                    .ok_or_else(|| CliError::usage("unknown excerpt"))?;
                let page = item.read(radius, offset, &self.paths)?;
                self.out.truncated |= page.truncated;
                serde_json::to_writer(&mut buf, &page)
            }
        }
        .map_err(|_| CliError::usage("reads exceed 2 MiB, narrow the filters"))?;
        let written = MAX_TRANSFER - self.transferred - buf.len();
        bytes.truncate(written);
        self.transferred += written;
        String::from_utf8(bytes).map_err(|_| CliError::internal("invalid JSON from session reader"))
    }
}

pub(super) fn run(input: impl Read) -> Result<QueryOut, CliError> {
    let mut source = String::new();
    input
        .take((MAX_SOURCE + 1) as u64)
        .read_to_string(&mut source)
        .map_err(|_| CliError::usage("expected UTF-8 JavaScript on stdin"))?;
    if source.trim().is_empty() || source.len() > MAX_SOURCE {
        return Err(CliError::usage(
            "pipe a JavaScript function body of at most 32 KiB into cc-switch-sessions",
        ));
    }
    let deadline = Instant::now() + Duration::from_secs(SCRIPT_TIMEOUT_SECS);
    let runtime =
        create_script_runtime().map_err(|_| CliError::internal("cannot start QuickJS"))?;
    use intrinsic::{BigInt, Date, Eval, Json, MapSet, Promise, RegExp, RegExpCompiler};
    let context = Context::custom::<(
        Date,
        Eval,
        RegExpCompiler,
        RegExp,
        Json,
        MapSet,
        Promise,
        BigInt,
    )>(&runtime)
    .map_err(|_| CliError::internal("cannot create a query context"))?;
    let host = Rc::new(RefCell::new(Host::default()));
    let result = context.with(|ctx| -> rquickjs::Result<Option<String>> {
        let state = host.clone();
        let now = super::super::meta::now_ms();
        let request = Function::new(ctx.clone(), move |request: String| {
            let mut state = state.borrow_mut();
            if state.failure.is_some() || Instant::now() >= deadline {
                return None;
            }
            // 记录第一次错误，脚本不能用 catch 隐藏失败并返回貌似完整的结果。
            match state.read(&request, now) {
                Ok(json) => Some(json),
                Err(error) => {
                    state.failure = Some(error);
                    None
                }
            }
        })?;
        let invoke: Function = ctx.eval(include_str!("query.js"))?;
        let value: rquickjs::Value = invoke.call((request, source))?;
        if value.is_promise() {
            return Ok(None);
        }
        ctx.json_stringify(value)?
            .map(|s| s.to_string())
            .transpose()
    });
    let mut host = host.borrow_mut();
    if let Some(failure) = host.failure.take() {
        return Err(failure);
    }
    if Instant::now() >= deadline {
        return Err(CliError::usage("query exceeded the 5 second deadline"));
    }
    let json = result
        .map_err(|_| CliError::usage("check JavaScript syntax, types and limits. Access a match with page.hits[i].snippets[j]"))?
        .ok_or_else(|| CliError::usage("query must return a synchronous JSON value"))?;
    if json.len() > MAX_RESULT {
        return Err(CliError::usage(
            "query result exceeds 64 KiB; return fewer fields",
        ));
    }
    host.out.schema_version = SCHEMA_VERSION;
    host.out.result = serde_json::from_str(&json)
        .map_err(|_| CliError::usage("query must return a bounded JSON value"))?;
    Ok(std::mem::take(&mut host.out))
}
