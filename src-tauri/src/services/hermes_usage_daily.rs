//! Log-assisted dates for the selected profile. SQLite remains the usage ledger.

use super::ProfileDatabase;
use chrono::{Local, NaiveDate, NaiveDateTime, TimeZone};
use regex::Regex;
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::{
    collections::{hash_map::Entry, BTreeMap, HashMap},
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::Path,
    sync::LazyLock,
};

const LOG_NAMES: [&str; 4] = ["agent.log", "agent.log.1", "agent.log.2", "agent.log.3"];
const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 4096;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DailyUsage {
    pub days: Vec<DailyTokens>,
    pub sources: Vec<ModelTokens>,
    pub unassigned_tokens: i64,
    pub logs: LogCoverage,
    #[cfg(test)]
    #[serde(skip)]
    pub bytes_read: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DailyTokens {
    pub date: String,
    pub total_tokens: i64,
    pub models: Vec<ModelTokens>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelTokens {
    pub model: String,
    pub billing_provider: String,
    pub total_tokens: i64,
}

#[derive(Serialize)]
pub(crate) struct DailyProfile {
    pub name: Option<String>,
    pub usage: Option<DailyUsage>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum LogCoverage {
    Missing,
    Limited,
    Scanned,
}

// Session, model and billing provider are the only source-key fields the line identifies.
type Key = (String, String, String);
type Tokens = [i64; 4]; // fresh input, output, cache read, cache write
type ModelTotals = BTreeMap<(String, String), i64>;

fn model_rows(totals: ModelTotals) -> Vec<ModelTokens> {
    totals
        .into_iter()
        .map(|((model, billing_provider), total_tokens)| ModelTokens {
            model,
            billing_provider,
            total_tokens,
        })
        .collect()
}

#[derive(Default)]
struct Evidence {
    calls: HashMap<(NaiveDateTime, u64), Tokens>,
    source: Option<Source>,
    saw_source: bool,
    conflicting: bool,
}

struct Source {
    calls: i64,
    tokens: Tokens,
    last_seen: f64,
}

static USAGE_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\A(?<stamp>[0-9]{4}-[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2}:[0-9]{2},[0-9]{3}) ",
        r"INFO \[(?<session>[^\s\]]+)\] agent\.conversation_loop: API call #(?<call>[0-9]+): ",
        r"model=(?<model>\S+) provider=(?<provider>\S+) in=(?<input>[0-9]+) out=(?<output>[0-9]+) ",
        r"total=(?<total>[0-9]+) latency=[0-9]+\.[0-9]s",
        r"(?: cache=(?<read>[0-9]+)/(?<prompt>[0-9]+) \((?<percent>[0-9]+)%\))?(?: write=(?<write>[0-9]+))?",
        r"(?: id=\S+)?(?: upstream=[^\r\n]+)?\z",
    ))
    .expect("valid Hermes usage record pattern")
});

fn parse_line(line: &str) -> Option<(Key, u64, NaiveDateTime, Tokens)> {
    let cap = USAGE_LINE.captures(line)?;
    let stamp = NaiveDateTime::parse_from_str(&cap["stamp"], "%Y-%m-%d %H:%M:%S,%3f").ok()?;
    // Keep the formatter's local wall time for the display date.
    let call = cap["call"].parse::<u64>().ok().filter(|&n| n > 0)?;
    let input: i64 = cap["input"].parse().ok()?;
    let output = cap["output"].parse().ok()?;
    if input.checked_add(output)? != cap["total"].parse::<i64>().ok()? {
        return None;
    }
    let read = if let Some(read) = cap.name("read") {
        if input != cap["prompt"].parse::<i64>().ok()? || cap["percent"].parse::<u8>().ok()? > 100 {
            return None;
        }
        read.as_str().parse().ok()?
    } else {
        0
    };
    let write = match cap.name("write") {
        Some(write) => write.as_str().parse().ok()?,
        None => 0,
    };
    let fresh = input.checked_sub(read)?.checked_sub(write)?;
    if fresh < 0 || input + output == 0 {
        return None;
    }
    Some((
        (
            cap["session"].into(),
            cap["model"].into(),
            cap["provider"].into(),
        ),
        call,
        stamp,
        [fresh, output, read, write],
    ))
}

pub(crate) fn read_daily_profiles(
    home: &Path,
    name: Option<&str>,
    all: bool,
) -> io::Result<Vec<DailyProfile>> {
    Ok(super::profile_databases(home)?
        .into_iter()
        .filter(|profile| all || profile.name.as_deref() == name)
        .map(|profile| DailyProfile {
            usage: read_daily_profile(&profile),
            name: profile.name,
        })
        .collect())
}

#[cfg(test)]
pub(super) fn read_daily(home: &Path, name: Option<&str>) -> Option<DailyUsage> {
    read_daily_profiles(home, name, false).ok()?.pop()?.usage
}

fn read_daily_profile(profile: &ProfileDatabase) -> Option<DailyUsage> {
    let db =
        Connection::open_with_flags(profile.database.as_ref()?, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ok()?;
    let mut stmt = db
        .prepare(
            "SELECT session_id, model, billing_provider, task, api_call_count,
                input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, last_seen
           FROM session_model_usage",
        )
        .ok()?;
    let mut evidence = HashMap::<Key, Evidence>::new();
    let (logs, _bytes_read) =
        profile
            .log_home
            .as_deref()
            .map_or((LogCoverage::Missing, 0), |home| {
                scan_logs(home, |line| {
                    let Some((key, call, stamp, tokens)) = parse_line(line) else {
                        return;
                    };
                    let entry = evidence.entry(key).or_default();
                    match entry.calls.entry((stamp, call)) {
                        Entry::Vacant(slot) => {
                            slot.insert(tokens);
                        }
                        // Identical records may appear in more than one rotation. The timestamp
                        // distinguishes call counters that restart when a session is resumed.
                        Entry::Occupied(slot) => entry.conflicting |= *slot.get() != tokens,
                    }
                })
            });
    let mut source_total = 0_i64;
    let mut sources = ModelTotals::new();
    let mut rows = stmt.query([]).ok()?;
    while let Some(row) = rows.next().ok()? {
        let tokens: Tokens = [
            row.get(5).ok()?,
            row.get(6).ok()?,
            row.get(7).ok()?,
            row.get(8).ok()?,
        ];
        let mut row_total = 0_i64;
        for count in tokens {
            if count < 0 {
                return None;
            }
            row_total = row_total.checked_add(count)?;
        }
        source_total = source_total.checked_add(row_total)?;
        let key: Key = (row.get(0).ok()?, row.get(1).ok()?, row.get(2).ok()?);
        *sources.entry((key.1.clone(), key.2.clone())).or_default() += row_total;
        if let Some(entry) = evidence.get_mut(&key) {
            let task = row.get_ref(3).ok()?.as_str().ok()?;
            // Multiple DB rows for this key may differ by billing route/mode or task.
            // None can be separated by the log, including a main/auxiliary overlap.
            if entry.saw_source || !task.is_empty() {
                entry.conflicting = true;
            } else if let Some(last_seen) = row.get::<_, f64>(9).ok().filter(|n| n.is_finite()) {
                entry.source = Some(Source {
                    calls: row.get(4).ok()?,
                    tokens,
                    last_seen,
                });
            }
            entry.saw_source = true;
        }
    }

    let mut days = BTreeMap::<NaiveDate, ModelTotals>::new();
    let mut assigned = 0_i64;
    for ((_, model, provider), mut entry) in
        evidence.into_iter().filter(|(_, entry)| !entry.conflicting)
    {
        let Some(source) = entry.source else {
            continue;
        };
        // Hermes logs before queuing SQLite usage. last_seen is only an upper
        // bound, not a date to assign or a reason to reject a delayed write.
        entry.calls.retain(|(stamp, _), _| {
            // Even the later instant in a DST fold must be within the bound.
            Local
                .from_local_datetime(stamp)
                .latest()
                .is_some_and(|at| at.timestamp_millis() as f64 / 1000.0 <= source.last_seen)
        });
        let count = entry.calls.len() as i64;
        let Some(observed) = entry
            .calls
            .values()
            .try_fold([0_i64; 4], |mut sum, tokens| {
                for (sum, tokens) in sum.iter_mut().zip(tokens) {
                    *sum = sum.checked_add(*tokens)?;
                }
                Some(sum)
            })
        else {
            continue;
        };
        // Reject the entire group if it doesn't fit. Picking whichever days fit first
        // would turn stale, overlapping or unpersisted logs into invented attribution.
        if count > source.calls
            || (count == source.calls && observed != source.tokens)
            || observed
                .into_iter()
                .zip(source.tokens)
                .any(|(seen, saved)| seen > saved)
        {
            continue;
        }
        for ((stamp, _), tokens) in entry.calls {
            let total: i64 = tokens.into_iter().sum();
            assigned = assigned.checked_add(total)?;
            *days
                .entry(stamp.date())
                .or_default()
                .entry((model.clone(), provider.clone()))
                .or_default() += total;
        }
    }
    Some(DailyUsage {
        days: days
            .into_iter()
            .map(|(date, totals)| DailyTokens {
                date: date.to_string(),
                total_tokens: totals.values().sum(),
                models: model_rows(totals),
            })
            .collect(),
        unassigned_tokens: source_total.checked_sub(assigned)?,
        sources: model_rows(sources),
        logs,
        #[cfg(test)]
        bytes_read: _bytes_read,
    })
}

fn scan_logs(home: &Path, mut visit: impl FnMut(&str)) -> (LogCoverage, u64) {
    let mut opened = false;
    let mut limited = false;
    let mut bytes = 0;
    for name in LOG_NAMES {
        let mut file = match open_log(home, name) {
            Ok(file) => file,
            Err(error) => {
                limited |= !super::is_missing_path(&error);
                continue;
            }
        };
        let Ok(length) = file.metadata().map(|meta| meta.len()) else {
            limited = true;
            continue;
        };
        let offset = length.saturating_sub(MAX_FILE_BYTES);
        if file.seek(SeekFrom::Start(offset)).is_err() {
            limited = true;
            continue;
        }
        opened = true;
        limited |= offset != 0;
        let budget = length - offset;
        let mut reader = BufReader::new(file.take(budget));
        let mut line = Vec::new();
        let mut discard = offset != 0; // Don't interpret the first partial record of a tail.
        loop {
            let chunk = match reader.fill_buf() {
                Ok([]) => break,
                Ok(chunk) => chunk,
                Err(_) => {
                    limited = true;
                    break;
                }
            };
            let newline = chunk.iter().position(|&byte| byte == b'\n');
            let end = newline.unwrap_or(chunk.len());
            if !discard {
                if line.len() + end <= MAX_LINE_BYTES {
                    line.extend_from_slice(&chunk[..end]);
                } else {
                    limited = true;
                    discard = true;
                }
            }
            if newline.is_some() {
                if !discard {
                    let data = line.strip_suffix(b"\r").unwrap_or(&line);
                    if let Ok(text) = std::str::from_utf8(data) {
                        visit(text);
                    }
                }
                discard = false;
                line.clear();
            }
            reader.consume(end + usize::from(newline.is_some()));
        }
        let remaining = reader.get_ref().limit();
        bytes += budget - remaining;
        limited |= remaining != 0 || !line.is_empty();
    }
    let coverage = if !opened {
        LogCoverage::Missing
    } else if limited {
        LogCoverage::Limited
    } else {
        LogCoverage::Scanned
    };
    (coverage, bytes)
}

#[cfg(unix)]
fn open_log(home: &Path, name: &str) -> io::Result<File> {
    use std::{
        ffi::CString,
        fs::OpenOptions,
        os::unix::{
            fs::{MetadataExt, OpenOptionsExt},
            io::{AsRawFd, FromRawFd},
        },
    };
    let home = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(home)?;
    fn open_at(parent: &File, name: &std::ffi::CStr, flags: i32) -> io::Result<File> {
        // Resolve each fixed child relative to its already-open parent and never follow links.
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | flags,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }
    let logs = open_at(&home, c"logs", libc::O_DIRECTORY)?;
    let name = CString::new(name).map_err(|_| io::ErrorKind::InvalidInput)?;
    let file = open_at(&logs, &name, libc::O_NONBLOCK)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

#[cfg(windows)]
fn open_log(home: &Path, name: &str) -> io::Result<File> {
    use std::{
        ffi::OsString,
        fs::OpenOptions,
        os::windows::{
            ffi::OsStringExt,
            fs::{MetadataExt, OpenOptionsExt},
            io::AsRawHandle,
        },
        path::PathBuf,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, GetFinalPathNameByHandleW, BY_HANDLE_FILE_INFORMATION,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    };

    fn resolved_path(file: &File) -> io::Result<PathBuf> {
        let mut resolved = vec![0_u16; 32768];
        let len = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                resolved.as_mut_ptr(),
                resolved.len() as u32,
                0,
            )
        } as usize;
        if len == 0 || len >= resolved.len() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(OsString::from_wide(&resolved[..len]).into())
    }

    // Let Windows resolve the fixed component. Use its handle's normalized
    // spelling, but require the exact profile parent and reject reparse points.
    let directory = OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(home.join("logs"))?;
    let meta = directory.metadata()?;
    let logs = resolved_path(&directory)?;
    if !meta.is_dir()
        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || logs.parent() != Some(home)
        || !logs
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("logs"))
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(logs.join(name))?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let handle = file.as_raw_handle();
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 || info.nNumberOfLinks != 1 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // Verify which parent the opened file actually came from, in case the
    // path was replaced after the directory check. Only the fixed leaf may vary by case.
    let resolved = resolved_path(&file)?;
    if resolved.parent() != Some(logs.as_path())
        || !resolved
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(name))
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}
