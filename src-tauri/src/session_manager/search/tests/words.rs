//! 三级多词匹配（多词 spec「设计 1–5」，D119–D124、D127）。

use super::scopes::{counts, filter, hit, meta, put_child, put_main, snippet_keys};
use super::*;
use rusqlite::hooks::{AuthContext, Authorization};

const ALL: [SearchScope; 3] = SearchScope::ALL;

fn words_filter(rank: SearchRank, scopes: &[SearchScope]) -> SearchFilter {
    SearchFilter {
        match_words: true,
        ..filter(rank, scopes)
    }
}

/// 三级都算，默认范围为全部，按最近活跃排序
fn search_words(index: &SessionIndex, query: &str) -> SearchHits {
    search_by(index, query, &words_filter(SearchRank::Recent, &ALL), 200)
}

/// 每个命中的路径与级别，按顺序
fn levels_of(result: &SearchHits) -> Vec<(&str, MatchLevel)> {
    result
        .hits
        .iter()
        .map(|hit| (hit.source_path.as_str(), hit.level))
        .collect()
}

fn level_counts(phrase: usize, message: usize, session: usize) -> LevelCounts {
    LevelCounts {
        phrase,
        message,
        session,
    }
}

fn strings(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| word.to_string()).collect()
}

/// 高亮范围对应的文字
fn highlighted(text: &str, highlights: &[ContentHighlight]) -> Vec<String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    highlights
        .iter()
        .map(|range| String::from_utf16(&units[range.start..range.end]).unwrap())
        .collect()
}

/// 「设计 0」的四个会话；活跃时间与级别的顺序相反
fn four_sessions() -> SessionIndex {
    let mut index = SessionIndex::open_in_memory().unwrap();
    put_main(&mut index, "/a", &[(0, "先做 索引 重建 再说")], &[]);
    put_main(&mut index, "/b", &[(0, "重建一次索引")], &[]);
    put_main(
        &mut index,
        "/c",
        &[(0, "索引坏了"), (1, "无关"), (2, "那就重建")],
        &[],
    );
    put_main(&mut index, "/d", &[(0, "只提过索引")], &[]);
    for (active, path) in ["/a", "/b", "/c", "/d"].into_iter().enumerate() {
        meta(&index, &path[1..], path, Some("/w"), active as i64);
    }
    index
}

#[test]
fn words_match_in_three_levels() {
    let index = four_sessions();
    let expected = [
        ("/a", MatchLevel::Phrase),
        ("/b", MatchLevel::Message),
        ("/c", MatchLevel::Session),
    ];
    for rank in [SearchRank::Recent, SearchRank::Bm25] {
        let result = search_by(&index, " 索引 重建 ", &words_filter(rank, &ALL), 10);
        assert_eq!(levels_of(&result), expected, "{rank:?}");
        assert_eq!(result.words, Some(strings(&["索引", "重建"])));
        assert_eq!(result.levels, level_counts(1, 1, 1));
        assert_eq!(result.total_sessions, 3);
        assert_eq!(result.total_matches, 2);
        assert_eq!(result.text_sessions, 2);
        assert_eq!(
            result
                .hits
                .iter()
                .map(|hit| hit.match_count)
                .collect::<Vec<_>>(),
            [1, 1, 0]
        );
        assert_eq!(result.hits[2].scope_matches, counts(0, 0, 0));
        assert_eq!(result.hits[2].session.as_ref().unwrap().session_id, "c");
    }
    // 词的顺序、大小写与重复不影响后两级；整串只认原来的写法
    let result = search_words(&index, "重建　索引 重建");
    assert_eq!(
        levels_of(&result),
        [
            ("/b", MatchLevel::Message),
            ("/a", MatchLevel::Message),
            ("/c", MatchLevel::Session)
        ]
    );

    // 只按整串匹配：默认条件、没有空格、超过 16 个词
    let phrase_only = search_by(&index, "索引 重建", &filter(SearchRank::Recent, &ALL), 10);
    assert_eq!(levels_of(&phrase_only), [("/a", MatchLevel::Phrase)]);
    assert_eq!(phrase_only.words, None);
    assert_eq!(phrase_only.levels, level_counts(1, 0, 0));
    let one_word = search_words(&index, "索引");
    assert_eq!((one_word.words, one_word.total_sessions), (None, 4));
    let many = (0..17).map(|i| format!("w{i}")).collect::<Vec<_>>();
    assert_eq!(search_words(&index, &many.join(" ")).words, None);
    assert!(search_words(&index, &many[1..].join(" ")).words.is_some());

    // 去重后只剩一个词：只有整串与消息两级
    let result = search_words(&index, "索引 索引");
    assert_eq!(result.words, Some(strings(&["索引"])));
    assert_eq!(result.levels, level_counts(0, 4, 0));
}

/// 多词匹配带出的字段不进入 GUI 的 JSON，GUI 的入口也不做多词匹配
#[test]
fn word_match_fields_stay_out_of_the_gui_json() {
    let index = four_sessions();
    assert!(!SearchFilter::default().match_words);
    let gui = index.search_with_totals("索引 重建", None, 10).unwrap();
    assert_eq!(levels_of(&gui), [("/a", MatchLevel::Phrase)]);

    let found = search_words(&index, "索引 重建");
    let result = ContentSearchResult {
        hits: found.hits,
        status: IndexStatus::default(),
        total_sessions: found.total_sessions,
        total_matches: found.total_matches,
        truncated: found.truncated,
    };
    let json = serde_json::to_value(&result).unwrap();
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
fn phrase_hits_are_an_unchanged_prefix() {
    let mut index = SessionIndex::open_in_memory().unwrap();
    let long = format!("Alpha beta {}", "filler text ".repeat(60));
    put_main(
        &mut index,
        "/p1",
        // 同一会话里另有只含两个词的消息：不计入整串级的命中
        &[(0, &long), (1, "alpha then beta"), (2, "alpha beta")],
        &[(1, "[Bash] echo alpha beta")],
    );
    put_main(&mut index, "/p2", &[(0, "alpha beta")], &[]);
    put_main(&mut index, "/p3", &[], &[(0, "[Bash] alpha beta")]);
    put_child(&mut index, "/p4", "agent-x", 1, &[(3, "ALPHA BETA")]);
    put_main(&mut index, "/m1", &[(0, "beta alpha")], &[]);
    put_main(
        &mut index,
        "/m2",
        &[(0, &long.replace("beta", "or beta"))],
        &[],
    );
    put_main(&mut index, "/m3", &[], &[(0, "[Bash] beta alpha")]);
    put_child(&mut index, "/m4", "agent-y", 1, &[(0, "beta alpha")]);
    put_main(&mut index, "/s1", &[(0, "alpha"), (1, "beta")], &[]);
    // 后两级都比整串级活跃；/m4 没有元数据
    for (i, path) in ["/p1", "/p2", "/p3", "/p4", "/m1", "/m2", "/m3", "/s1"]
        .into_iter()
        .enumerate()
    {
        meta(&index, &path[1..], path, None, i as i64);
    }

    for rank in [SearchRank::Recent, SearchRank::Bm25] {
        for scopes in [&ALL[..], &[SearchScope::Text]] {
            let old = search_by(&index, "alpha beta", &filter(rank, scopes), 100);
            assert!(old.total_sessions >= 2);
            let new = search_by(&index, "alpha beta", &words_filter(rank, scopes), 100);
            assert_eq!(new.hits[..old.hits.len()], old.hits[..], "{rank:?}");
            assert!(new.hits[old.hits.len()..]
                .iter()
                .all(|hit| hit.level != MatchLevel::Phrase));
            assert_eq!(new.levels.phrase, old.total_sessions);
            assert_eq!(new.rank, old.rank);
        }
    }

    let message_level = |rank| {
        let result = search_by(&index, "alpha beta", &words_filter(rank, &ALL), 100);
        assert_eq!(result.levels, level_counts(4, 4, 1));
        let paths: Vec<String> = result.hits[4..]
            .iter()
            .map(|hit| hit.source_path.clone())
            .collect();
        paths
    };
    // recent：正文有命中的在前，档内按活跃时间；bm25：按范围分三档，短的那条更相关
    assert_eq!(
        message_level(SearchRank::Recent),
        ["/m2", "/m1", "/m3", "/m4", "/s1"]
    );
    assert_eq!(
        message_level(SearchRank::Bm25),
        ["/m1", "/m2", "/m3", "/m4", "/s1"]
    );

    // 词都查短词表时没有分数：bm25 的档内按活跃时间
    let mut index = SessionIndex::open_in_memory().unwrap();
    for (path, active) in [("/x", 1), ("/y", 3), ("/z", 2)] {
        put_main(&mut index, path, &[(0, "租约与心跳")], &[]);
        meta(&index, &path[1..], path, None, active);
    }
    let result = search_by(
        &index,
        "心跳 租约",
        &words_filter(SearchRank::Bm25, &ALL),
        10,
    );
    assert_eq!(hit_paths(&result), ["/y", "/z", "/x"]);
    assert_eq!(result.rank, SearchRank::Bm25);
}

#[test]
fn session_level_spans_scopes_and_subagents() {
    let mut index = SessionIndex::open_in_memory().unwrap();
    // 正文与工具行；同一条消息的两行也不算同一条
    put_main(
        &mut index,
        "/tool",
        &[(1, "check the heartbeat")],
        &[(1, "[Bash] cat lease.rs")],
    );
    put_main(&mut index, "/agent", &[(0, "check the heartbeat")], &[]);
    put_child(&mut index, "/agent", "agent-a", 1, &[(4, "the lease")]);
    // 两个词分在两份子代理转录里，主来源不在索引里
    put_child(&mut index, "/children", "agent-b", 1, &[(0, "heartbeat")]);
    put_child(&mut index, "/children", "agent-c", 1, &[(0, "lease")]);
    // 另一个应用里同路径的会话不能凑成一个
    index
        .replace_source("codex", "/children", fp(1), &rows(&["heartbeat"]))
        .unwrap();
    for (active, path) in ["/children", "/agent", "/tool"].into_iter().enumerate() {
        meta(&index, &path[1..], path, None, active as i64);
    }

    for rank in [SearchRank::Recent, SearchRank::Bm25] {
        let result = search_by(&index, "lease heartbeat", &words_filter(rank, &ALL), 10);
        assert_eq!(
            levels_of(&result),
            [
                ("/tool", MatchLevel::Session),
                ("/agent", MatchLevel::Session),
                ("/children", MatchLevel::Session),
            ]
        );
        for hit in &result.hits {
            assert_eq!(hit.provider_id, "claude");
            assert_eq!((hit.match_count, hit.scope_matches), (0, counts(0, 0, 0)));
        }
        assert_eq!((result.total_matches, result.text_sessions), (0, 0));
        assert_eq!(
            snippet_keys(hit(&result, "/tool")),
            [(SearchScope::Tool, None, 1), (SearchScope::Text, None, 1)]
        );
        assert_eq!(
            snippet_keys(hit(&result, "/agent")),
            [
                (SearchScope::Agent, Some("agent-a"), 4),
                (SearchScope::Text, None, 0)
            ]
        );
        assert_eq!(
            snippet_keys(hit(&result, "/children")),
            [
                (SearchScope::Agent, Some("agent-c"), 0),
                (SearchScope::Agent, Some("agent-b"), 0)
            ]
        );
        let text = search_by(
            &index,
            "lease heartbeat",
            &words_filter(rank, &[SearchScope::Text]),
            10,
        );
        assert!(text.hits.is_empty());
        assert_eq!(text.levels, level_counts(0, 0, 0));
    }
}

#[test]
fn short_ascii_words_are_checked_against_tool_text() {
    let mut index = SessionIndex::open_in_memory().unwrap();
    put_main(&mut index, "/db", &[], &[(0, "[Bash] 迁移 app.DB")]);
    put_main(&mut index, "/no-db", &[], &[(0, "[Bash] 迁移 app.sql")]);
    put_main(&mut index, "/rg", &[], &[(0, "[Bash] RG -n heartbeat src")]);
    put_main(&mut index, "/no-rg", &[], &[(0, "[Bash] ag heartbeat")]);
    // `%` 与 `_` 是普通字符
    put_main(&mut index, "/pct", &[], &[(0, "[Bash] date +%Y heartbeat")]);
    let tool = words_filter(SearchRank::Recent, &[SearchScope::Tool]);
    for (query, expected) in [
        ("db 迁移", &["/db"][..]),
        ("迁移 DB", &["/db"]),
        ("rg heartbeat", &["/rg"]),
        ("heartbeat % y", &["/pct"]),
        ("a_ heartbeat", &[]),
        ("db heartbeat 迁移", &[]),
    ] {
        for filter in [&tool, &words_filter(SearchRank::Bm25, &ALL)] {
            let result = search_by(&index, query, filter, 10);
            assert_eq!(hit_paths(&result), expected, "{query}");
            for hit in &result.hits {
                assert_eq!(hit.level, MatchLevel::Message);
                assert_eq!(hit.scope_matches, counts(0, 1, 0));
                assert_eq!(snippet_keys(hit), [(SearchScope::Tool, None, 0)]);
            }
        }
    }

    // 会话级里短 ASCII 词只看正文与子代理
    put_main(&mut index, "/s1", &[(0, "用 rg 找")], &[(1, "heartbeat")]);
    put_main(&mut index, "/s2", &[(0, "heartbeat")], &[(1, "rg")]);
    let result = search_words(&index, "rg heartbeat");
    assert_eq!(
        levels_of(&result),
        [("/rg", MatchLevel::Message), ("/s1", MatchLevel::Session)]
    );

    // 全是短 ASCII 词：工具行只有整串命中，不报错
    put_main(&mut index, "/git", &[], &[(0, "[Bash] rm -rf db rg")]);
    put_main(&mut index, "/swap", &[], &[(0, "[Bash] rg db")]);
    put_main(&mut index, "/text", &[(0, "rg then db")], &[]);
    let result = search_by(&index, "db rg", &tool, 10);
    assert_eq!(levels_of(&result), [("/git", MatchLevel::Phrase)]);
    assert_eq!(result.words, Some(strings(&["db", "rg"])));
    assert_eq!(result.levels, level_counts(1, 0, 0));
    let result = search_words(&index, "db rg");
    assert_eq!(
        levels_of(&result),
        [("/git", MatchLevel::Phrase), ("/text", MatchLevel::Message)]
    );
}

#[test]
fn word_filters_apply_before_truncation() {
    let mut index = SessionIndex::open_in_memory().unwrap();
    // 每级 4 个会话，编号 0..12；活跃时间等于编号，奇数的项目是 /w/x
    for i in 0..12 {
        let texts: &[(usize, &str)] = match i / 4 {
            0 => &[(0, "alpha beta")],
            1 => &[(0, "beta alpha"), (1, "beta or alpha")],
            _ => &[(0, "alpha"), (1, "beta")],
        };
        let path = format!("/{i}");
        put_main(&mut index, &path, texts, &[]);
        let project = if i % 2 == 1 { "/w/x" } else { "/v" };
        meta(&index, &format!("s{i}"), &path, Some(project), i);
        index
            .replace_source("codex", &path, fp(1), &rows(&["alpha", "beta"]))
            .unwrap();
    }
    let check = |edit: &dyn Fn(&mut SearchFilter), levels: LevelCounts, first: &str| {
        for rank in [SearchRank::Recent, SearchRank::Bm25] {
            let mut filter = words_filter(rank, &ALL);
            filter.providers = Some(vec!["claude".into()]);
            edit(&mut filter);
            let full = search_by(&index, "alpha beta", &filter, 100);
            assert_eq!(full.levels, levels);
            assert_eq!(full.hits.len(), levels.total());
            assert!(!full.truncated);
            for limit in 1..levels.total() {
                let cut = search_by(&index, "alpha beta", &filter, limit);
                assert_eq!(cut.hits[..], full.hits[..limit]);
                assert!(cut.truncated);
                assert_eq!(cut.levels, levels);
                assert_eq!(cut.total_sessions, levels.total());
                assert_eq!(cut.total_matches, levels.phrase + 2 * levels.message);
                assert_eq!(cut.text_sessions, levels.phrase + levels.message);
            }
            if rank == SearchRank::Recent {
                assert_eq!(full.hits[0].source_path, first);
            }
        }
    };
    check(&|_| {}, level_counts(4, 4, 4), "/3");
    check(&|f| f.providers = None, level_counts(4, 4, 16), "/3");
    check(
        &|f| f.project_dir = Some("/w".into()),
        level_counts(2, 2, 2),
        "/3",
    );
    check(&|f| f.since = Some(2), level_counts(2, 4, 4), "/3");
    check(&|f| f.until = Some(9), level_counts(4, 4, 2), "/3");
    check(
        &|f| f.sessions = vec!["s1".into(), "/5".into(), "s9".into(), "s10".into()],
        level_counts(1, 1, 2),
        "/1",
    );
    check(
        &|f| f.exclude_sessions = vec!["s3".into(), "/4".into(), "s8".into()],
        level_counts(3, 3, 3),
        "/2",
    );
    // 排除了整串命中的会话，不会以别的级别回来
    check(
        &|f| {
            f.sessions = vec!["s0".into(), "s4".into()];
            f.exclude_sessions = vec!["s0".into()];
        },
        level_counts(0, 1, 0),
        "/4",
    );
}

#[test]
fn session_level_snippets_cover_words_in_order() {
    let mut index = SessionIndex::open_in_memory().unwrap();
    put_main(
        &mut index,
        "/s",
        &[
            (0, "gamma old"),
            (1, "alpha and delta"),
            (2, "gamma new"),
            (3, "nothing"),
        ],
        // 正文里有的词不取工具行，即使更近
        &[(5, "gamma tool"), (6, "beta tool"), (7, "beta newest")],
    );
    let run = |query: &str, n: usize| {
        let filter = SearchFilter {
            snippets_per_session: n,
            ..words_filter(SearchRank::Bm25, &ALL)
        };
        let result = search_by(&index, query, &filter, 10);
        assert_eq!(levels_of(&result), [("/s", MatchLevel::Session)]);
        result.hits.into_iter().next().unwrap()
    };
    let gamma = (SearchScope::Text, None, 2);
    let beta = (SearchScope::Tool, None, 7);
    let alpha = (SearchScope::Text, None, 1);
    // delta 已被 alpha 那条覆盖，不重复取
    let hit = run("gamma beta alpha delta", 10);
    assert_eq!(snippet_keys(&hit), [gamma, beta, alpha]);
    assert_eq!(hit.snippets[2].text, "alpha and delta");
    assert_eq!(
        highlighted(&hit.snippets[2].text, &hit.snippets[2].highlights),
        ["alpha", "delta"]
    );
    assert_eq!(
        snippet_keys(&run("delta gamma alpha beta", 10)),
        [alpha, gamma, beta]
    );
    // 条数上限
    assert_eq!(
        snippet_keys(&run("gamma beta alpha delta", 2)),
        [gamma, beta]
    );
    assert!(run("gamma beta alpha delta", 0).snippets.is_empty());
}

#[test]
fn word_snippets_cover_every_word() {
    let context_of = |snippet: &str, highlights: &[ContentHighlight]| {
        let matched: usize = highlighted(snippet, highlights)
            .iter()
            .map(|word| word.chars().count())
            .sum();
        snippet.chars().filter(|c| *c != '…').count() - matched
    };
    let cut = |text: &str, words: &[&str], context: usize| {
        let (snippet, highlights, _) = make_words_snippet(text, &strings(words), context);
        assert!(
            context_of(&snippet, &highlights) <= context,
            "{context}: {snippet}"
        );
        let marked = highlighted(&snippet, &highlights);
        (snippet, marked)
    };
    let pad = "x".repeat(300);

    // 靠近：一个窗口，词之间的字也算上下文，剩下的按 1:3 分在前后
    let near = format!("{pad}重建一次索引{pad}");
    let (snippet, marked) = cut(&near, &["索引", "重建"], 42);
    let (before, after) = ("x".repeat(10), "x".repeat(30));
    assert_eq!(snippet, format!("…{before}重建一次索引{after}…"));
    assert_eq!(marked, ["重建", "索引"]);

    // 恰好等于上限仍是一个窗口，多一个字就拆开
    let gap = |n: usize| format!("{pad}alpha{}beta{pad}", "-".repeat(n));
    let (snippet, _) = cut(&gap(31), &["beta", "alpha"], 40);
    assert!(snippet.contains(&format!("alpha{}beta", "-".repeat(31))));
    let (snippet, marked) = cut(&gap(32), &["beta", "alpha"], 40);
    assert_eq!(
        snippet,
        format!("…xxxxxalpha{}…-----beta{}…", "-".repeat(15), "x".repeat(15))
    );
    assert_eq!(marked, ["alpha", "beta"]);

    // 相距很远：按原文顺序各取一段；重叠的合并成一段；取的是最短一段里的那几处
    let far = format!("beta {pad} gamma {pad} alpha beta {pad}");
    let (snippet, marked) = cut(&far, &["alpha", "beta", "gamma"], 60);
    assert_eq!(marked, ["gamma", "alpha", "beta"]);
    assert_eq!(snippet.matches('…').count(), 3, "{snippet}");
    assert!(snippet.contains("alpha beta"));

    // 高亮标出每个词的全部出现处，重叠的合并；整段比上限短时原样给出
    let (snippet, marked) = cut("research 搜索 re-search SEARCH", &["search", "resea"], 120);
    assert_eq!(snippet, "research 搜索 re-search SEARCH");
    assert_eq!(marked, ["research", "search", "SEARCH"]);

    // 中文、表情、小写展开（İ → i + U+0307）与压缩空白
    let odd = format!("😀İstanbul\n\t 心跳{pad}😀租约 ΟΔΟΣ");
    let (snippet, marked) = cut(&odd, &["租约", "i\u{307}st", "心跳", "οδος"], 40);
    assert_eq!(marked, ["İst", "心跳", "租约", "ΟΔΟΣ"]);
    assert!(snippet.starts_with("😀İstanbul 心跳"), "{snippet}");
    assert!(snippet.ends_with("租约 ΟΔΟΣ"), "{snippet}");

    // 只有部分词时照样围着有的词取，并报告缺了哪个
    let (snippet, highlights, present) = make_words_snippet(&near, &strings(&["没有", "索引"]), 40);
    assert_eq!(highlighted(&snippet, &highlights), ["索引"]);
    assert_eq!(present, [false, true]);

    // 随机文本：每个词都在摘录里并被高亮，上下文不超限
    let mut seed = 7u64;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as usize % n
    };
    for _ in 0..500 {
        let len = 20 + next(400);
        let mut chars: Vec<char> = (0..len).map(|_| ['.', '-', '，', '😀'][next(4)]).collect();
        let words = ["ab", "bc", "心跳", "z"];
        for word in words {
            for _ in 0..1 + next(2) {
                let at = next(chars.len() + 1);
                chars.splice(at..at, word.chars());
            }
        }
        let text: String = chars.into_iter().collect();
        if words.iter().any(|word| !text.contains(word)) {
            continue;
        }
        let context = 40 + next(80);
        let (snippet, marked) = cut(&text, &words, context);
        for word in words {
            assert!(snippet.contains(word), "{word} not in {snippet}");
            assert!(
                marked.iter().any(|m| m.contains(word)),
                "{word}: {marked:?}"
            );
        }
    }
}

/// 三级的归属、命中数与逐行判断的结果一致
#[test]
fn word_levels_match_a_brute_force_search() {
    let vocabulary = ["db", "rg", "迁移", "心跳", "lease", "Index", "x", "重", "%"];
    let mut seed = 11u64;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as usize % n
    };
    let mut index = SessionIndex::open_in_memory().unwrap();
    // 每个会话的行：范围与折叠后的文字
    let mut sessions: Vec<Vec<(SearchScope, String)>> = Vec::new();
    for i in 0..120 {
        let path = format!("/{i}");
        let mut rows = Vec::new();
        for scope in ALL {
            for _ in 0..next(3) {
                let words: Vec<&str> = (0..1 + next(4))
                    .map(|_| vocabulary[next(vocabulary.len())])
                    .collect();
                rows.push((scope, words.join([" ", "-"][next(2)])));
            }
        }
        let of = |scope: SearchScope| -> Vec<(usize, &str)> {
            rows.iter()
                .filter(|(row_scope, _)| *row_scope == scope)
                .enumerate()
                .map(|(at, (_, text))| (at, text.as_str()))
                .collect()
        };
        put_main(
            &mut index,
            &path,
            &of(SearchScope::Text),
            &of(SearchScope::Tool),
        );
        put_child(&mut index, &path, "agent-a", 1, &of(SearchScope::Agent));
        sessions.push(
            rows.into_iter()
                .map(|(scope, text)| (scope, text.to_lowercase()))
                .collect(),
        );
    }

    let mut reached = LevelCounts::default();
    for _ in 0..200 {
        let query: Vec<&str> = (0..2 + next(2))
            .map(|_| vocabulary[next(vocabulary.len())])
            .collect();
        let query = query.join(" ");
        let words = query_words(&query).unwrap();
        let scopes: Vec<SearchScope> = ALL.into_iter().filter(|_| next(4) > 0).collect();
        let unindexed = |word: &String| word.is_ascii() && word.len() < 3;
        let mut expected: Vec<(String, MatchLevel, usize)> = Vec::new();
        for (i, rows) in sessions.iter().enumerate() {
            let rows: Vec<_> = rows
                .iter()
                .filter(|(scope, _)| scopes.contains(scope))
                .collect();
            let phrase = rows
                .iter()
                .filter(|(_, text)| text.contains(&query.to_lowercase()))
                .count();
            let message = rows
                .iter()
                .filter(|(scope, text)| {
                    words.iter().all(|word| text.contains(word))
                        && (*scope != SearchScope::Tool || !words.iter().all(unindexed))
                })
                .count();
            let session = words.len() > 1
                && words.iter().all(|word| {
                    rows.iter().any(|(scope, text)| {
                        text.contains(word) && (*scope != SearchScope::Tool || !unindexed(word))
                    })
                });
            let path = format!("/{i}");
            if phrase > 0 {
                expected.push((path, MatchLevel::Phrase, phrase));
            } else if message > 0 {
                expected.push((path, MatchLevel::Message, message));
            } else if session {
                expected.push((path, MatchLevel::Session, 0));
            }
        }
        let result = search_by(
            &index,
            &query,
            &words_filter(SearchRank::Bm25, &scopes),
            200,
        );
        let mut found: Vec<_> = result
            .hits
            .iter()
            .map(|hit| (hit.source_path.clone(), hit.level, hit.match_count))
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        expected.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(found, expected, "{query:?} in {scopes:?}");
        // 级别不会倒退，每个命中都有摘录
        assert!(result
            .hits
            .windows(2)
            .all(|pair| pair[0].level as usize <= pair[1].level as usize));
        assert!(result.hits.iter().all(|hit| !hit.snippets.is_empty()));
        reached.phrase += result.levels.phrase;
        reached.message += result.levels.message;
        reached.session += result.levels.session;
    }
    assert!(reached.phrase > 0 && reached.message > 0 && reached.session > 0);
}

/// 短词条件不能让 SQLite 按 rowid 逐行探测 trigram 表（计划里是 `INDEX 0:=M…`）：真实规模下
/// 9 ms 会变成 2950 ms（`reports/measurement.md`）
#[test]
fn short_word_conditions_do_not_probe_the_trigram_table_by_rowid() {
    let index = SessionIndex::open_in_memory().unwrap();
    let plan = |sql: &str, values: &[rusqlite::types::Value]| -> Vec<String> {
        index
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap()
            .query_map(params_from_iter(values), |row| row.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    let probes = |plan: &[String]| plan.iter().any(|step| step.contains("INDEX 0:="));
    let words = strings(&["no", "such", "file", "or", "目录"]);
    let query = RowQuery::Words(&words);
    let (sql, values) = aggregate_sql(
        &index.conn,
        &ALL,
        MatchLevel::Message,
        &[query],
        &SearchFilter::default(),
        SearchRank::Bm25,
    )
    .unwrap()
    .unwrap();
    assert!(!probes(&plan(&sql, &values)), "{:?}", plan(&sql, &values));
    // 对照：去掉 `+` 就会这样查，证明检测有效
    let without = sql.replace("+m.rowid IN", "m.rowid IN");
    assert_ne!(without, sql);
    assert!(probes(&plan(&without, &values)));
}

#[test]
fn word_search_can_be_cancelled() {
    let mut index = four_sessions();
    put_main(&mut index, "/e", &[], &[(0, "[Bash] db 重建索引")]);
    put_child(&mut index, "/f", "agent-f", 1, &[(0, "索引")]);
    put_main(&mut index, "/f", &[(0, "重建 db")], &[]);
    let filter = words_filter(SearchRank::Recent, &ALL);
    let query = "db 索引 重建";
    let expected = search_by(&index, query, &filter, 10);
    assert_eq!(expected.levels, level_counts(0, 1, 1));

    // 第 `at` 次授权回调（SQLite 编译语句时触发）取消，覆盖每一级的聚合、摘录行与原文读取
    let run = |at: usize, with_handler: bool| {
        let task = Arc::new(SearchTask::default());
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (cancel, counter) = (Arc::clone(&task), Arc::clone(&calls));
        index.conn.authorizer(Some(move |_: AuthContext<'_>| {
            if counter.fetch_add(1, Ordering::Relaxed) + 1 == at {
                cancel.cancel();
            }
            Authorization::Allow
        }));
        let search = || index.search_cancellable(query, &filter, 10, &task);
        let result = if with_handler {
            task.run(&index.conn, search)
        } else {
            search().map(Some)
        };
        index
            .conn
            .authorizer(None::<fn(AuthContext<'_>) -> Authorization>);
        (result, calls.load(Ordering::Relaxed))
    };
    let (result, total) = run(0, true);
    assert_eq!(result.unwrap().as_ref(), Some(&expected));
    assert!(total > 100);
    for at in 1..=total {
        // 与正式路径相同：返回「已取消」，不是空结果
        assert_eq!(run(at, true).0.unwrap(), None, "at {at} of {total}");
        // 不靠 SQLite 的进度回调，Rust 侧的检查也能停下；最后一次是结束只读事务，结果已经齐了
        if at < total {
            assert_eq!(
                run(at, false).0.unwrap_err().sqlite_error_code(),
                Some(rusqlite::ErrorCode::OperationInterrupted),
                "at {at} of {total}"
            );
        }
    }
    // 之后连接可用
    assert_eq!(search_by(&index, query, &filter, 10), expected);
}
