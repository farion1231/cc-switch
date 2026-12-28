//! 按范围搜索与按父会话归并（spec「设计 3」的归并规则、「设计 5」，D78、D85、D87、D88）。

use super::*;

const ALL: [SearchScope; 3] = SearchScope::ALL;

pub(super) fn scope_rows(rows: &[(usize, &str)]) -> Vec<MessageRow> {
    rows.iter()
        .map(|&(index, text)| MessageRow {
            index,
            role: "assistant",
            text: text.to_string(),
        })
        .collect()
}

/// 写一个主来源：正文行进 `message_*`，工具行进 `tool_*`
pub(super) fn put_main(
    index: &mut SessionIndex,
    path: &str,
    text: &[(usize, &str)],
    tool: &[(usize, &str)],
) {
    index
        .write_source(
            "claude",
            path,
            fp(1),
            &SourceRows::Main {
                text: scope_rows(text),
                tool: scope_rows(tool),
            },
        )
        .unwrap();
}

/// 写一个子来源：正文行进 `agent_*`；`modified_ns` 是子代理转录的修改时间
pub(super) fn put_child(
    index: &mut SessionIndex,
    parent: &str,
    agent: &str,
    modified_ns: i64,
    text: &[(usize, &str)],
) {
    index
        .write_source(
            "claude",
            &format!(
                "{}/subagents/{agent}.jsonl",
                parent.trim_end_matches(".jsonl")
            ),
            StoredFingerprint {
                modified_ns: Some(modified_ns),
                len: 1,
            },
            &SourceRows::Child {
                parent_path: parent.to_string(),
                agent: agent.to_string(),
                text: scope_rows(text),
            },
        )
        .unwrap();
}

pub(super) fn meta(
    index: &SessionIndex,
    session_id: &str,
    path: &str,
    project: Option<&str>,
    active: i64,
) {
    put_meta(
        &index.conn,
        "claude",
        session_id,
        path,
        project,
        None,
        Some(active),
    );
}

pub(super) fn filter(rank: SearchRank, scopes: &[SearchScope]) -> SearchFilter {
    SearchFilter {
        rank,
        scopes: scopes.to_vec(),
        ..SearchFilter::default()
    }
}

pub(super) fn hit<'a>(result: &'a SearchHits, path: &str) -> &'a ContentHit {
    result
        .hits
        .iter()
        .find(|hit| hit.source_path == path)
        .unwrap_or_else(|| panic!("no hit for {path}: {:?}", hit_paths(result)))
}

/// 摘录的（范围、agent、消息序号），按摘录顺序
pub(super) fn snippet_keys(hit: &ContentHit) -> Vec<(SearchScope, Option<&str>, usize)> {
    hit.snippets
        .iter()
        .map(|s| (s.scope, s.agent.as_deref(), s.message_index))
        .collect()
}

pub(super) fn counts(text: usize, tool: usize, agent: usize) -> ScopeMatches {
    ScopeMatches { text, tool, agent }
}

#[test]
fn default_filter_searches_text_only() {
    // 两个库的主来源与正文行相同，写入顺序相同（来源 id 相同）；full 另有工具行与子来源，
    // 而且同一个词在三个范围里都有命中
    let text: [(&str, &[(usize, &str)]); 3] = [
        (
            "/a.jsonl",
            &[(0, "needle alpha"), (1, "other"), (2, "needle beta")],
        ),
        (
            "/b.jsonl",
            &[(0, "a needle with a longer body than the others")],
        ),
        ("/c.jsonl", &[(1, "nothing here")]),
    ];
    let mut plain = SessionIndex::open_in_memory().unwrap();
    let mut full = SessionIndex::open_in_memory().unwrap();
    for (path, rows) in text {
        put_main(&mut plain, path, rows, &[]);
    }
    put_main(
        &mut full,
        "/a.jsonl",
        text[0].1,
        &[(1, "[Bash] grep needle")],
    );
    put_main(&mut full, "/b.jsonl", text[1].1, &[]);
    put_main(
        &mut full,
        "/c.jsonl",
        text[2].1,
        &[(0, "[Read] /needle.rs")],
    );
    put_child(
        &mut full,
        "/a.jsonl",
        "agent-a",
        1,
        &[(0, "needle in agent")],
    );
    put_child(
        &mut full,
        "/c.jsonl",
        "agent-c",
        1,
        &[(0, "needle in agent")],
    );
    // 只有工具行的主来源与只有子来源的会话：默认条件下都不出现
    put_main(&mut full, "/d.jsonl", &[], &[(0, "[Bash] needle")]);
    put_child(&mut full, "/e.jsonl", "agent-e", 1, &[(0, "needle")]);
    for index in [&plain, &full] {
        meta(index, "a", "/a.jsonl", Some("/w"), 100);
        meta(index, "b", "/b.jsonl", Some("/w"), 200);
        meta(index, "c", "/c.jsonl", None, 300);
    }

    assert_eq!(SearchFilter::default().scopes, [SearchScope::Text]);
    for query in ["needle", "NEEDLE", "ne", "n", "zzz"] {
        let edits: [fn(&mut SearchFilter); 5] = [
            |_| {},
            |f: &mut SearchFilter| f.rank = SearchRank::Recent,
            |f: &mut SearchFilter| f.project_dir = Some("/w".into()),
            |f: &mut SearchFilter| f.snippets_per_session = 1,
            |f: &mut SearchFilter| f.exclude_sessions = vec!["a".into()],
        ];
        for edit in edits {
            let mut filter = SearchFilter::default();
            edit(&mut filter);
            for limit in [1, 10] {
                let expected = search_by(&plain, query, &filter, limit);
                assert_eq!(
                    search_by(&full, query, &filter, limit),
                    expected,
                    "query {query}, limit {limit}, {filter:?}"
                );
                for hit in &expected.hits {
                    assert_eq!(hit.scope_matches, counts(hit.match_count, 0, 0));
                    assert!(hit
                        .snippets
                        .iter()
                        .all(|s| s.scope == SearchScope::Text && s.agent.is_none()));
                }
                assert_eq!(expected.text_sessions, expected.total_sessions);
            }
        }
    }
    // GUI 的入口取的就是默认值，且不做多词匹配
    assert!(!SearchFilter::default().match_words);
    assert_eq!(
        full.search_with_totals("needle", None, 10).unwrap(),
        plain.search_with_totals("needle", None, 10).unwrap()
    );
    assert!(full
        .search_with_totals("needle beta alpha", None, 10)
        .unwrap()
        .hits
        .is_empty());

    // 新增的范围/多词字段不序列化给 GUI：顶层、命中与摘录的 JSON 键不变
    let found = search_by(&full, "needle", &filter(SearchRank::Recent, &ALL), 10);
    assert_eq!(
        hit(&found, "/e.jsonl").snippets[0].scope,
        SearchScope::Agent
    );
    let payload = ContentSearchResult {
        hits: found.hits,
        status: IndexStatus::default(),
        total_sessions: found.total_sessions,
        total_matches: found.total_matches,
        truncated: found.truncated,
    };
    let json = serde_json::to_value(&payload).unwrap();
    let keys = |value: &serde_json::Value| -> Vec<String> {
        let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        keys
    };
    assert_eq!(
        keys(&json),
        [
            "hits",
            "status",
            "totalMatches",
            "totalSessions",
            "truncated"
        ]
    );
    for hit in json["hits"].as_array().unwrap() {
        assert_eq!(
            keys(hit),
            ["matchCount", "providerId", "snippets", "sourcePath"]
        );
        assert_eq!(
            keys(&hit["snippets"][0]),
            ["highlights", "messageIndex", "role", "text"]
        );
    }
}

#[test]
fn search_merges_scopes_into_one_hit_per_session() {
    let mut index = SessionIndex::open_in_memory().unwrap();
    put_main(
        &mut index,
        "/s.jsonl",
        &[(0, "needle心跳 a"), (1, "needle心跳 b"), (2, "plain")],
        &[(1, "[Bash] grep needle心跳"), (2, "[Read] /x.rs")],
    );
    put_child(
        &mut index,
        "/s.jsonl",
        "agent-x",
        1,
        &[(0, "needle心跳 x"), (1, "needle心跳 y")],
    );
    put_child(&mut index, "/s.jsonl", "agent-y", 1, &[(0, "needle心跳 z")]);
    put_main(&mut index, "/t.jsonl", &[(0, "needle心跳 t")], &[]);
    meta(&index, "s", "/s.jsonl", None, 200);
    meta(&index, "t", "/t.jsonl", None, 100);

    for query in ["needle", "心跳", "心"] {
        for rank in [SearchRank::Recent, SearchRank::Bm25] {
            let result = search_by(&index, query, &filter(rank, &ALL), 10);
            if query.chars().count() < 3 {
                assert_eq!(result.rank, SearchRank::Recent, "query {query}");
            }
            let mut paths = hit_paths(&result);
            paths.sort_unstable();
            assert_eq!(paths, ["/s.jsonl", "/t.jsonl"], "query {query}");
            let s = hit(&result, "/s.jsonl");
            assert_eq!(s.match_count, 6);
            assert_eq!(s.scope_matches, counts(2, 1, 3));
            assert!(s.snippets.iter().all(|sn| !sn.highlights.is_empty()));
            assert_eq!(s.session.as_ref().unwrap().session_id, "s");
            assert_eq!(result.total_sessions, 2);
            assert_eq!(result.total_matches, 7);
            assert_eq!(result.text_sessions, 2);

            // 只选两个范围时只计这两个；范围的顺序与重复无关
            for scopes in [
                vec![SearchScope::Text, SearchScope::Agent],
                vec![SearchScope::Agent, SearchScope::Text, SearchScope::Agent],
            ] {
                let result = search_by(&index, query, &filter(rank, &scopes), 10);
                let s = hit(&result, "/s.jsonl");
                assert_eq!(s.match_count, 5, "{scopes:?}");
                assert_eq!(s.scope_matches, counts(2, 0, 3));
                assert!(s.snippets.iter().all(|s| s.scope != SearchScope::Tool));
                assert_eq!(result.total_matches, 6);
            }
            let tool = search_by(&index, query, &filter(rank, &[SearchScope::Tool]), 10);
            assert_eq!(hit_paths(&tool), ["/s.jsonl"]);
            assert_eq!(tool.hits[0].scope_matches, counts(0, 1, 0));
            assert_eq!(snippet_keys(&tool.hits[0]), [(SearchScope::Tool, None, 1)]);
            assert_eq!(tool.text_sessions, 0);
            let agent = search_by(&index, query, &filter(rank, &[SearchScope::Agent]), 10);
            assert_eq!(hit_paths(&agent), ["/s.jsonl"]);
            assert_eq!(agent.hits[0].match_count, 3);
            assert!(agent.hits[0]
                .snippets
                .iter()
                .all(|s| s.scope == SearchScope::Agent));
            // 没有范围时匹配不到任何会话
            let none = search_by(&index, query, &filter(rank, &[]), 10);
            assert!(none.hits.is_empty());
            assert_eq!(none.total_sessions, 0);
        }
    }

    // 工具行的 role 原样带出
    index
        .write_source(
            "claude",
            "/r.jsonl",
            fp(1),
            &SourceRows::Main {
                text: Vec::new(),
                tool: vec![MessageRow {
                    index: 4,
                    role: "tool",
                    text: "[error] needle failed".into(),
                }],
            },
        )
        .unwrap();
    let result = search_by(
        &index,
        "needle failed",
        &filter(SearchRank::Recent, &ALL),
        10,
    );
    let snippet = &hit(&result, "/r.jsonl").snippets[0];
    assert_eq!(
        (snippet.scope, snippet.role.as_str(), snippet.message_index),
        (SearchScope::Tool, "tool", 4)
    );
}

#[test]
fn child_source_hits_are_grouped_under_the_parent() {
    let mut index = SessionIndex::open_in_memory().unwrap();
    // p1：只有子来源命中
    put_main(&mut index, "/p1.jsonl", &[(0, "unrelated")], &[]);
    put_child(
        &mut index,
        "/p1.jsonl",
        "agent-a",
        1,
        &[(0, "nothing"), (1, "needle one"), (2, "needle two")],
    );
    meta(&index, "s1", "/p1.jsonl", Some("/w"), 1_000);
    // p2：主来源与子来源都命中
    put_main(&mut index, "/p2.jsonl", &[(3, "needle main")], &[]);
    put_child(&mut index, "/p2.jsonl", "agent-b", 1, &[(5, "needle b")]);
    meta(&index, "s2", "/p2.jsonl", Some("/x"), 2_000);
    // p3：父会话既不在索引里也没有元数据，两个子来源仍归并为一条（较新的 c2 先收录）
    put_child(
        &mut index,
        "/p3.jsonl",
        "workflows/wf/agent-c2",
        2,
        &[(7, "needle c2")],
    );
    put_child(&mut index, "/p3.jsonl", "agent-c1", 1, &[(0, "needle c1")]);

    for query in ["needle", "ne"] {
        let run = |edit: &dyn Fn(&mut SearchFilter), limit: usize| {
            let mut filter = filter(SearchRank::Recent, &ALL);
            edit(&mut filter);
            search_by(&index, query, &filter, limit)
        };
        let all = run(&|_| {}, 10);
        assert_eq!(
            hit_paths(&all),
            ["/p2.jsonl", "/p1.jsonl", "/p3.jsonl"],
            "query {query}"
        );
        assert_eq!(all.total_sessions, 3);
        assert_eq!(all.total_matches, 6);
        assert_eq!(all.text_sessions, 1);

        // 子来源的命中并进父会话；摘录带 agent 与它在那份转录里的序号
        let p1 = hit(&all, "/p1.jsonl");
        assert_eq!(p1.provider_id, "claude");
        assert_eq!(p1.match_count, 2);
        assert_eq!(p1.scope_matches, counts(0, 0, 2));
        assert_eq!(p1.session.as_ref().unwrap().session_id, "s1");
        assert_eq!(
            p1.session.as_ref().unwrap().source_path.as_deref(),
            Some("/p1.jsonl")
        );
        assert_eq!(
            snippet_keys(p1),
            [
                (SearchScope::Agent, Some("agent-a"), 2),
                (SearchScope::Agent, Some("agent-a"), 1),
            ]
        );
        assert!(p1.snippets[0].text.contains("needle two"));
        let p2 = hit(&all, "/p2.jsonl");
        assert_eq!(p2.scope_matches, counts(1, 0, 1));
        assert_eq!(
            snippet_keys(p2),
            [
                (SearchScope::Text, None, 3),
                (SearchScope::Agent, Some("agent-b"), 5),
            ]
        );
        let p3 = hit(&all, "/p3.jsonl");
        assert!(p3.session.is_none());
        assert_eq!(p3.match_count, 2);
        // 较新的子代理转录在前
        assert_eq!(
            snippet_keys(p3),
            [
                (SearchScope::Agent, Some("workflows/wf/agent-c2"), 7),
                (SearchScope::Agent, Some("agent-c1"), 0),
            ]
        );

        // 过滤按父会话判断，子代理转录路径本身不作为会话匹配，且过滤先于截断
        let check = |edit: &dyn Fn(&mut SearchFilter), expected: &[&str]| {
            let result = run(edit, 10);
            assert_eq!(hit_paths(&result), expected, "query {query}");
            assert_eq!(result.total_sessions, expected.len(), "query {query}");
        };
        check(&|f| f.project_dir = Some("/w".into()), &["/p1.jsonl"]);
        check(
            &|f| f.sessions = vec!["s1".into(), "/p3.jsonl".into()],
            &["/p1.jsonl", "/p3.jsonl"],
        );
        check(
            &|f| f.sessions = vec!["/p1/subagents/agent-a.jsonl".into()],
            &[],
        );
        check(
            &|f| f.exclude_sessions = vec!["/p2/subagents/agent-b.jsonl".into()],
            &["/p2.jsonl", "/p1.jsonl", "/p3.jsonl"],
        );
        let result = run(&|f| f.exclude_sessions = vec!["s2".into()], 1);
        assert_eq!(hit_paths(&result), ["/p1.jsonl"]);
        assert_eq!(result.total_sessions, 2);
        assert!(result.truncated);
    }
}

#[test]
fn text_matches_rank_first_and_fill_snippets_first() {
    let mut index = SessionIndex::open_in_memory().unwrap();
    let long = format!("needle {}", "filler words without the term ".repeat(40));
    // a：只有工具命中，行很短（单看 bm25 最相关）
    put_main(
        &mut index,
        "/a.jsonl",
        &[(0, "unrelated")],
        &[(0, "needle")],
    );
    // b：只有正文命中，行很长
    put_main(&mut index, "/b.jsonl", &[(0, &long)], &[]);
    // c：只有子代理命中
    put_main(&mut index, "/c.jsonl", &[], &[]);
    put_child(&mut index, "/c.jsonl", "agent-c", 1, &[(0, "needle")]);
    // d：三个范围各一处
    put_main(
        &mut index,
        "/d.jsonl",
        &[(2, &long)],
        &[(1, "[Bash] needle")],
    );
    put_child(&mut index, "/d.jsonl", "agent-d", 1, &[(0, "needle d")]);
    // e：正文命中够 3 条
    put_main(
        &mut index,
        "/e.jsonl",
        &[
            (0, "needle 0"),
            (1, "needle 1"),
            (2, "needle 2"),
            (3, "needle 3"),
        ],
        &[(4, "[Bash] needle")],
    );
    put_child(&mut index, "/e.jsonl", "agent-e", 1, &[(0, "needle e")]);
    // f：正文一条，工具三条，子代理一条：工具先补满
    put_main(
        &mut index,
        "/f.jsonl",
        &[(0, "needle f")],
        &[
            (1, "[Bash] needle 1"),
            (2, "[Bash] needle 2"),
            (3, "[Bash] needle 3"),
        ],
    );
    put_child(&mut index, "/f.jsonl", "agent-f", 1, &[(0, "needle f")]);
    // g：子代理命中分在两份转录里；较新的那份先收录，收录顺序与修改时间相反
    put_main(&mut index, "/g.jsonl", &[], &[]);
    put_child(&mut index, "/g.jsonl", "agent-new", 200, &[(0, "needle")]);
    put_child(
        &mut index,
        "/g.jsonl",
        "agent-old",
        100,
        &[(0, "needle"), (1, "needle")],
    );
    // 活跃时间与分档的顺序故意不同
    for (i, path) in ["/a", "/c", "/g", "/f", "/b", "/e", "/d"]
        .iter()
        .enumerate()
    {
        meta(
            &index,
            path.trim_start_matches('/'),
            &format!("{path}.jsonl"),
            None,
            1_000 - i as i64 * 100,
        );
    }

    // bm25：有正文命中的在前，其次只有工具命中，最后只有子代理命中
    let bm25 = search_by(&index, "needle", &filter(SearchRank::Bm25, &ALL), 10);
    assert_eq!(bm25.rank, SearchRank::Bm25);
    let paths = hit_paths(&bm25);
    let mut text_tier = paths[..4].to_vec();
    text_tier.sort_unstable();
    assert_eq!(text_tier, ["/b.jsonl", "/d.jsonl", "/e.jsonl", "/f.jsonl"]);
    assert_eq!(paths[4], "/a.jsonl");
    let mut agent_tier = paths[5..].to_vec();
    agent_tier.sort_unstable();
    assert_eq!(agent_tier, ["/c.jsonl", "/g.jsonl"]);
    // 档内仍按该范围的 rank：只搜正文时的相对顺序不变
    let text_only = search_by(
        &index,
        "needle",
        &filter(SearchRank::Bm25, &[SearchScope::Text]),
        10,
    );
    assert_eq!(hit_paths(&text_only), paths[..4]);

    for rank in [SearchRank::Bm25, SearchRank::Recent] {
        let result = search_by(&index, "needle", &filter(rank, &ALL), 10);
        // 会话内摘录先正文、再工具、再子代理
        assert_eq!(
            snippet_keys(hit(&result, "/d.jsonl")),
            [
                (SearchScope::Text, None, 2),
                (SearchScope::Tool, None, 1),
                (SearchScope::Agent, Some("agent-d"), 0),
            ],
            "{rank:?}"
        );
        // 正文命中够数时摘录里只有正文，命中数照计
        let e = hit(&result, "/e.jsonl");
        assert!(e.snippets.iter().all(|s| s.scope == SearchScope::Text));
        assert_eq!(e.snippets.len(), 3);
        assert_eq!(e.match_count, 6);
        assert_eq!(e.scope_matches, counts(4, 1, 1));
        let f = hit(&result, "/f.jsonl");
        let scopes: Vec<SearchScope> = f.snippets.iter().map(|s| s.scope).collect();
        assert_eq!(
            scopes,
            [SearchScope::Text, SearchScope::Tool, SearchScope::Tool]
        );
        assert_eq!(f.scope_matches, counts(1, 3, 1));
        // 摘录条数放宽后，后面的范围也出现
        let wide = search_by(
            &index,
            "needle",
            &SearchFilter {
                snippets_per_session: 20,
                ..filter(rank, &ALL)
            },
            10,
        );
        assert_eq!(hit(&wide, "/e.jsonl").snippets.len(), 6);
        assert_eq!(
            hit(&wide, "/e.jsonl").snippets[5].agent.as_deref(),
            Some("agent-e")
        );
    }

    // recent：正文有命中的在前，其余在后，档内按活跃时间降序（D110）
    let recent_all = search_by(&index, "needle", &filter(SearchRank::Recent, &ALL), 10);
    assert_eq!(
        hit_paths(&recent_all),
        ["/f.jsonl", "/b.jsonl", "/e.jsonl", "/d.jsonl", "/a.jsonl", "/c.jsonl", "/g.jsonl"]
    );
    // 只搜正文、或没搜正文时只有一档：只看活跃时间
    let by_activity = [
        "/a.jsonl", "/c.jsonl", "/g.jsonl", "/f.jsonl", "/b.jsonl", "/e.jsonl", "/d.jsonl",
    ];
    for scopes in [
        vec![SearchScope::Text],
        vec![SearchScope::Tool],
        vec![SearchScope::Agent],
        vec![SearchScope::Tool, SearchScope::Agent],
    ] {
        let result = search_by(&index, "needle", &filter(SearchRank::Recent, &scopes), 10);
        let expected: Vec<&str> = by_activity
            .into_iter()
            .filter(|path| hit_paths(&result).contains(path))
            .collect();
        assert_eq!(hit_paths(&result), expected, "{scopes:?}");
    }
    // recent 下子代理摘录先按子来源从新到旧，再按消息序号倒序
    assert_eq!(
        snippet_keys(hit(&recent_all, "/g.jsonl")),
        [
            (SearchScope::Agent, Some("agent-new"), 0),
            (SearchScope::Agent, Some("agent-old"), 1),
            (SearchScope::Agent, Some("agent-old"), 0),
        ]
    );

    // 截断前统计与 snippets_per_session = 0 互不影响；无活跃时间的正文会话仍排在纯工具会话前
    let cut = search_by(&index, "needle", &filter(SearchRank::Recent, &ALL), 2);
    assert_eq!(
        (cut.total_sessions, cut.text_sessions, cut.truncated),
        (7, 4, true)
    );
    let no_snippets = search_by(
        &index,
        "needle",
        &SearchFilter {
            snippets_per_session: 0,
            ..filter(SearchRank::Recent, &ALL)
        },
        10,
    );
    assert_eq!(
        (no_snippets.total_sessions, no_snippets.text_sessions),
        (7, 4)
    );
    assert!(no_snippets.hits.iter().all(|h| h.snippets.is_empty()));
    assert_eq!(hit(&no_snippets, "/f.jsonl").scope_matches, counts(1, 3, 1));

    put_main(&mut index, "/no-meta.jsonl", &[(0, "needle")], &[]);
    let with_no_meta = search_by(&index, "needle", &filter(SearchRank::Recent, &ALL), 10);
    let paths = hit_paths(&with_no_meta);
    assert_eq!(paths[4], "/no-meta.jsonl");
    assert_eq!(paths[5], "/a.jsonl");
}
