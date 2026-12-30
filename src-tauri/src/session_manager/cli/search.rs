//! 过滤、计数和排序由现有索引完成。只在这里生成脚本能看到的字段和本次回读凭据。

use serde::Serialize;
use std::rc::Rc;

use super::super::{
    search::{self, IndexError, LevelCounts, MatchLevel, ScopeMatches, SearchRank, SearchScope},
    SessionMeta,
};
use super::args::Options;
use super::excerpt::{Excerpt, Source};
use super::output::CliError;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snippet {
    query_ref: usize,
    message_index: usize,
    role: String,
    text: String,
    #[serde(rename = "in")]
    scope: SearchScope,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent: Option<String>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Identity {
    Known(SessionMeta),
    Missing {
        #[serde(rename = "providerId")]
        provider_id: String,
        #[serde(rename = "sourcePath")]
        source_path: String,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Hit {
    #[serde(flatten)]
    session: Identity,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_records: Option<usize>,
    level: MatchLevel,
    match_count: usize,
    match_in: ScopeMatches,
    snippets: Vec<Snippet>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_snippet_offset: Option<usize>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SearchPage {
    hits: Vec<Hit>,
    total_sessions: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_offset: Option<usize>,
    total_matches: usize,
    text_sessions: usize,
    rank: SearchRank,
    #[serde(rename = "in")]
    scopes: Vec<SearchScope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    words: Option<Vec<String>>,
    levels: LevelCounts,
    synced_at: i64,
    skipped_sources: usize,
    incomplete_providers: Vec<String>,
    pub stale: bool,
    pub incomplete: bool,
    pub truncated: bool,
}

pub(super) fn search(
    query: String,
    opts: Options,
    now: i64,
    refs: &mut Vec<Excerpt>,
) -> Result<SearchPage, CliError> {
    let query = query.trim();
    if query.is_empty() {
        return Err(CliError::usage("search needs non-empty text"));
    }
    let (mut filter, limit) = opts.search(now)?;
    let offset = filter.offset;
    let start = filter.snippet_offset;
    let count = filter.snippets_per_session;
    // 跨消息的多词匹配没有单行计数，多取一条判断还有没有下一页。
    if count > 0 && filter.match_words && query.split_whitespace().nth(1).is_some() {
        filter.snippets_per_session += 1;
    }
    let scopes = filter.searched_scopes(query);
    if scopes.is_empty() {
        return Err(CliError::usage(
            "tool search requires at least three ASCII characters or a non-ASCII character",
        ));
    }
    let needs_extended = scopes.iter().any(|scope| *scope != SearchScope::Text);
    if needs_extended && crate::settings::session_index_scope() == Some(false) {
        return Err(CliError::extended_index_disabled());
    }
    let found = search::search_filtered(query, filter, limit)?;
    // 已开启但后台尚未切换索引时，旧的正文命中不能当成完整结果。
    if needs_extended && !found.extended {
        return Err(IndexError::NotBuilt.into());
    }
    let synced_at = found.synced_at.ok_or(IndexError::NotBuilt)?;
    let query: Rc<str> = Rc::from(query);
    let mut truncated = found.truncated;
    let hits = found
        .hits
        .into_iter()
        .map(|hit| {
            let source = Rc::new(Source {
                provider_id: hit.provider_id.clone(),
                session_id: hit.session.as_ref().map(|s| s.session_id.clone()),
                path: hit.source_path.clone(),
                query: query.clone(),
            });
            let session = match hit.session {
                Some(mut meta) => {
                    if hit.session_records.is_none() {
                        meta.source_path = None;
                    }
                    meta.resume_command = None;
                    Identity::Known(meta)
                }
                None => Identity::Missing {
                    provider_id: hit.provider_id,
                    source_path: hit.source_path,
                },
            };
            let end = start.saturating_add(count);
            let more = count > 0 && (hit.match_count > end || hit.snippets.len() > count);
            truncated |= more;
            let snippets = hit
                .snippets
                .into_iter()
                .take(count)
                .map(|s| {
                    let query_ref = refs.len();
                    refs.push(Excerpt {
                        source: source.clone(),
                        index: s.message_index,
                        anchor: s.anchor,
                        scope: s.scope,
                        agent: s.agent.clone(),
                    });
                    Snippet {
                        query_ref,
                        message_index: s.message_index,
                        role: s.role,
                        text: s.text,
                        scope: s.scope,
                        agent: s.agent,
                    }
                })
                .collect();
            Hit {
                session,
                session_records: hit.session_records,
                level: hit.level,
                match_count: hit.match_count,
                match_in: hit.scope_matches,
                snippets,
                next_snippet_offset: more.then_some(end),
            }
        })
        .collect();
    Ok(SearchPage {
        hits,
        scopes,
        synced_at,
        rank: found.rank,
        words: found.words,
        levels: found.levels,
        total_sessions: found.total_sessions,
        total_matches: found.total_matches,
        text_sessions: found.text_sessions,
        next_offset: found.truncated.then(|| offset + limit),
        stale: now.saturating_sub(synced_at) > 15 * 60 * 1000,
        incomplete: found.skipped_sources > 0 || !found.incomplete_providers.is_empty(),
        skipped_sources: found.skipped_sources,
        incomplete_providers: found.incomplete_providers,
        truncated,
    })
}
