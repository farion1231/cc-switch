//! On-demand cumulative usage from Hermes, independent of CC Switch's logs.

use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::{
    collections::HashSet,
    fs, io,
    path::{Component, Path, PathBuf},
};

#[path = "hermes_usage_daily.rs"]
pub(crate) mod daily;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HermesUsageProfile {
    pub name: Option<String>,
    pub rows: Option<Vec<HermesUsageRow>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HermesUsageRow {
    pub model: String,
    pub billing_provider: String,
    pub task: String,
    pub api_calls: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub reasoning_tokens: i64,
    pub total_tokens: i64,
    pub actual_cost_usd: Option<f64>,
    pub estimated_cost_usd: Option<f64>,
    pub subscription_included: bool,
}

fn apply_parent_components(home: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(home)?;
    #[cfg(unix)]
    {
        // On Unix a `..` immediately after a symlink climbs from its target.
        // Do not resolve links elsewhere: their spelled path defines the profile family.
        let mut path = PathBuf::new();
        for component in absolute.components() {
            if component == Component::ParentDir {
                if path.is_symlink() {
                    path = path.canonicalize()?;
                }
                path.pop();
            } else {
                path.push(component.as_os_str());
            }
        }
        Ok(path)
    }
    #[cfg(not(unix))]
    Ok(absolute) // Windows already collapses `..` lexically in `absolute`.
}

fn is_missing_path(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

fn named_profile_root(layout: &Path) -> io::Result<Option<&Path>> {
    let Some(parent) = layout.parent() else {
        return Ok(None);
    };
    let Some((name, root)) = parent.file_name().zip(parent.parent()) else {
        return Ok(None);
    };
    if name == "profiles" {
        return Ok(Some(root));
    }
    #[cfg(windows)]
    if name.eq_ignore_ascii_case("profiles") {
        // Check that this spelling resolves to the same container, but use the
        // configured ancestor, not the target's parent, as the family root.
        let same_directory = parent.canonicalize().and_then(|actual| {
            root.join("profiles")
                .canonicalize()
                .map(|expected| actual == expected)
        });
        return match same_directory {
            Ok(same) => Ok(same.then_some(root)),
            Err(error) if is_missing_path(&error) => Ok(None),
            Err(error) => Err(error),
        };
    }
    Ok(None)
}

struct ProfileDatabase {
    name: Option<String>,
    database: Option<PathBuf>,
    log_home: Option<PathBuf>,
}

fn paired_log_home(home: &Path, name: Option<&str>, database: &Path) -> Option<PathBuf> {
    let canonical = home.canonicalize().ok()?;
    // A state.db file link may resolve independently of its profile directory.
    let file = database.file_name()?;
    if database.parent()? != canonical
        || !(file == "state.db" || cfg!(windows) && file.eq_ignore_ascii_case("state.db"))
    {
        return None;
    }
    if let Some(name) = name {
        // The configured root may be an alias, but a child must stay in its
        // own slot within that family before its logs can be used.
        let family = home.parent()?.parent()?.canonicalize().ok()?;
        if canonical.file_name()? != name
            || named_profile_root(&canonical).ok()? != Some(family.as_path())
        {
            return None;
        }
    }
    Some(canonical)
}

fn profile_databases(home: &Path) -> io::Result<Vec<ProfileDatabase>> {
    // A configured profiles/<id> directory selects its family. A plain root alias
    // stays a root even if its physical target happens to be a named profile.
    let normalized;
    let layout = if home.components().any(|part| part == Component::ParentDir) {
        normalized = apply_parent_components(home)?;
        normalized.as_path()
    } else {
        home
    };
    let root = named_profile_root(layout)?.unwrap_or(home);
    let mut candidates = vec![(None, root.join("state.db"))];
    let profiles_dir = root.join("profiles");
    let deleted = profiles_dir.join(".deleted");
    match fs::read_dir(&profiles_dir) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry?;
                let kind = entry.file_type()?;
                if kind.is_dir() || kind.is_symlink() {
                    if let Ok(name) = entry.file_name().into_string() {
                        // Hermes lists only canonical named profile IDs without a tombstone.
                        if name != "default"
                            && name.len() <= 64
                            && name
                                .as_bytes()
                                .first()
                                .is_some_and(u8::is_ascii_alphanumeric)
                            && name.bytes().all(|c| {
                                c.is_ascii_lowercase()
                                    || c.is_ascii_digit()
                                    || matches!(c, b'_' | b'-')
                            })
                            && !deleted.join(&name).try_exists()?
                        {
                            candidates.push((Some(name), entry.path().join("state.db")));
                        }
                    }
                }
            }
        }
        Err(error) if is_missing_path(&error) => {}
        Err(error) => return Err(error),
    }
    let mut profiles = Vec::new();
    for (name, path) in candidates {
        let database = match path.canonicalize() {
            Ok(path) => match fs::metadata(&path) {
                // The usage panel needs an actual state.db; no other identity marker is read.
                Ok(meta) if meta.is_file() => Some(path),
                Ok(_) => continue,
                Err(_) => None,
            },
            Err(error) if is_missing_path(&error) => continue,
            Err(_) => None,
        };
        let log_home = database
            .as_deref()
            .and_then(|db| paired_log_home(path.parent()?, name.as_deref(), db));
        profiles.push(ProfileDatabase {
            name,
            database,
            log_home,
        });
    }
    // Prefer the discovered owner over any alias of the same canonical DB,
    // even if the alias sorts first. Without an owner, retain one total but no logs.
    profiles.sort_unstable_by(|a, b| {
        (a.log_home.is_none(), &a.name).cmp(&(b.log_home.is_none(), &b.name))
    });
    let mut seen = HashSet::new();
    profiles.retain(|profile| {
        profile
            .database
            .as_ref()
            .is_none_or(|path| seen.insert(path.clone()))
    });
    profiles.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    Ok(profiles)
}

pub(crate) fn read_profiles(home: &Path) -> io::Result<Vec<HermesUsageProfile>> {
    Ok(profile_databases(home)?
        .into_iter()
        .map(|profile| HermesUsageProfile {
            name: profile.name,
            rows: profile.database.and_then(|path| read_database(&path).ok()),
        })
        .collect())
}

#[cfg(test)]
use daily::read_daily;

fn read_database(path: &Path) -> rusqlite::Result<Vec<HermesUsageRow>> {
    // A normal read-only connection sees committed WAL frames; immutable mode would not.
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    // Hermes normalizes input to fresh tokens. Reasoning is a breakdown, not an extra bucket.
    // Both cost fields accumulate independently. The last status can identify a known
    // zero, but must not hide an amount accumulated under an earlier status.
    let mut stmt = db.prepare(
        "WITH usage AS (
             SELECT model, billing_provider, task, api_call_count, input_tokens,
                    output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens,
                    actual_cost_usd, estimated_cost_usd, cost_status,
                    (billing_mode = 'subscription_included' OR cost_status IS 'included') AS included
               FROM session_model_usage
         )
         SELECT model, billing_provider, task,
                SUM(api_call_count), SUM(input_tokens), SUM(output_tokens),
                SUM(cache_read_tokens), SUM(cache_write_tokens), SUM(reasoning_tokens),
                SUM(input_tokens) + SUM(output_tokens) + SUM(cache_read_tokens) + SUM(cache_write_tokens),
                SUM(CASE WHEN NOT included AND (actual_cost_usd != 0 OR cost_status = 'actual')
                         THEN actual_cost_usd END),
                SUM(CASE WHEN NOT included AND (estimated_cost_usd != 0 OR cost_status = 'estimated')
                         THEN estimated_cost_usd END),
                included
           FROM usage
          GROUP BY model, billing_provider, task, included
          ORDER BY SUM(api_call_count) DESC, model, billing_provider, task, included",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(HermesUsageRow {
            model: row.get(0)?,
            billing_provider: row.get(1)?,
            task: row.get(2)?,
            api_calls: row.get(3)?,
            input_tokens: row.get(4)?,
            output_tokens: row.get(5)?,
            cache_read_tokens: row.get(6)?,
            cache_write_tokens: row.get(7)?,
            reasoning_tokens: row.get(8)?,
            total_tokens: row.get(9)?,
            actual_cost_usd: row.get(10)?,
            estimated_cost_usd: row.get(11)?,
            subscription_included: row.get(12)?,
        })
    })?;
    rows.collect()
}

#[cfg(test)]
#[path = "hermes_usage_tests.rs"]
mod tests;
