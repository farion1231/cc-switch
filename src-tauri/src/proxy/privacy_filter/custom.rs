//! 用户自定义规则检测：字面关键词（Aho-Corasick / RegexSet）与正则表达式

use super::{is_already_replaced, Kind, Placeholders, Replacement, Span, SpanOrigin};
use crate::proxy::types::{PrivacyCustomRule, PrivacyRuleMatchType};
use aho_corasick::{AhoCorasick, MatchKind};
use regex::{Regex, RegexBuilder, RegexSet};

struct LiteralRule {
    order: usize,
    pattern: String,
    replacement: Option<String>,
}

struct PatternRule {
    order: usize,
    match_type: PrivacyRuleMatchType,
    re: Regex,
    replacement: Option<String>,
}

pub(super) struct CustomDetector {
    /// 区分大小写的字面关键词规则，走单一 Aho-Corasick 自动机
    literal_rules: Vec<LiteralRule>,
    literal_automaton: Option<AhoCorasick>,
    /// 忽略大小写的字面关键词规则 + 正则规则，先用 RegexSet 一遍预筛
    pattern_rules: Vec<PatternRule>,
    pattern_set: Option<RegexSet>,
    /// 所有启用的自定义规则的非空自定义占位符（供上下文口令 / 高熵规则豁免）
    custom_replacements: Vec<String>,
}

impl Default for CustomDetector {
    fn default() -> Self {
        Self::empty()
    }
}

impl CustomDetector {
    pub(super) fn empty() -> Self {
        Self {
            literal_rules: Vec::new(),
            literal_automaton: None,
            pattern_rules: Vec::new(),
            pattern_set: None,
            custom_replacements: Vec::new(),
        }
    }

    pub(super) fn from_rules(rules: &[PrivacyCustomRule]) -> Self {
        let mut literal_rules = Vec::new();
        let mut pattern_rules = Vec::new();
        let mut set_patterns = Vec::new();
        let mut custom_replacements = Vec::new();

        for (order, rule) in rules.iter().enumerate() {
            if !rule.enabled || rule.pattern.trim().is_empty() {
                continue;
            }
            let replacement = non_empty_replacement(&rule.replacement);
            if let Some(ref rep) = replacement {
                if !custom_replacements.contains(rep) {
                    custom_replacements.push(rep.clone());
                }
            }

            match rule.match_type {
                PrivacyRuleMatchType::Keyword if !rule.case_insensitive => {
                    literal_rules.push(LiteralRule {
                        order,
                        pattern: rule.pattern.clone(),
                        replacement,
                    });
                }
                PrivacyRuleMatchType::Keyword => {
                    let escaped = regex::escape(&rule.pattern);
                    let Ok(re) = RegexBuilder::new(&escaped).case_insensitive(true).build() else {
                        log::warn!(
                            "[PrivacyFilter] Skipped invalid custom keyword rule {}",
                            rule.id
                        );
                        continue;
                    };
                    set_patterns.push(format!("(?i:{escaped})"));
                    pattern_rules.push(PatternRule {
                        order,
                        match_type: PrivacyRuleMatchType::Keyword,
                        re,
                        replacement,
                    });
                }
                PrivacyRuleMatchType::Regex => {
                    // 正则模式忽略 case_insensitive，统一使用标准内联 (?i) 标志
                    let Ok(re) = Regex::new(&rule.pattern) else {
                        log::warn!(
                            "[PrivacyFilter] Skipped invalid custom regex rule {}",
                            rule.id
                        );
                        continue;
                    };
                    if re.is_match("") {
                        log::warn!(
                            "[PrivacyFilter] Skipped custom regex rule {} matching empty text",
                            rule.id
                        );
                        continue;
                    }
                    set_patterns.push(rule.pattern.clone());
                    pattern_rules.push(PatternRule {
                        order,
                        match_type: PrivacyRuleMatchType::Regex,
                        re,
                        replacement,
                    });
                }
            }
        }

        let literal_automaton = if literal_rules.is_empty() {
            None
        } else {
            let patterns: Vec<&str> = literal_rules.iter().map(|r| r.pattern.as_str()).collect();
            match AhoCorasick::builder()
                .match_kind(MatchKind::Standard)
                .ascii_case_insensitive(false)
                .build(&patterns)
            {
                Ok(ac) => Some(ac),
                Err(e) => {
                    log::warn!(
                        "[PrivacyFilter] Custom keyword automaton build failed, falling back: {e}"
                    );
                    None
                }
            }
        };

        let pattern_set = if set_patterns.is_empty() {
            None
        } else {
            match RegexSet::new(&set_patterns) {
                Ok(set) => Some(set),
                Err(e) => {
                    log::warn!("[PrivacyFilter] Custom RegexSet build failed, falling back: {e}");
                    None
                }
            }
        };

        Self {
            literal_rules,
            literal_automaton,
            pattern_rules,
            pattern_set,
            custom_replacements,
        }
    }

    pub(super) fn custom_replacements(&self) -> &[String] {
        &self.custom_replacements
    }

    pub(super) fn detect<'a>(
        &'a self,
        text: &str,
        placeholders: &'a Placeholders,
    ) -> Vec<Span<'a>> {
        if self.literal_rules.is_empty() && self.pattern_rules.is_empty() {
            return Vec::new();
        }
        let mut spans = Vec::new();

        let push = |spans: &mut Vec<Span<'a>>,
                    start: usize,
                    end: usize,
                    replacement: Option<&'a str>,
                    order: usize| {
            if start >= end {
                return;
            }
            let rep = match replacement {
                Some(custom) => Replacement::Custom(custom),
                None => Replacement::Kind(Kind::Custom),
            };
            let label = rep.resolve(placeholders);
            if is_already_replaced(text, start, end, label) {
                return;
            }
            spans.push(Span {
                start,
                end,
                replacement: rep,
                origin: SpanOrigin::Custom(order),
            });
        };

        // 区分大小写的字面关键词
        if let Some(ac) = &self.literal_automaton {
            for m in ac.find_overlapping_iter(text) {
                let rule = &self.literal_rules[m.pattern().as_usize()];
                push(
                    &mut spans,
                    m.start(),
                    m.end(),
                    rule.replacement.as_deref(),
                    rule.order,
                );
            }
        } else {
            for rule in &self.literal_rules {
                for (start, matched) in text.match_indices(rule.pattern.as_str()) {
                    push(
                        &mut spans,
                        start,
                        start + matched.len(),
                        rule.replacement.as_deref(),
                        rule.order,
                    );
                }
            }
        }

        // 忽略大小写关键词与正则规则
        if !self.pattern_rules.is_empty() {
            if let Some(set) = &self.pattern_set {
                for idx in set.matches(text) {
                    self.collect_pattern_rule(&self.pattern_rules[idx], text, &mut spans, &push);
                }
            } else {
                for rule in &self.pattern_rules {
                    self.collect_pattern_rule(rule, text, &mut spans, &push);
                }
            }
        }

        spans
    }

    fn collect_pattern_rule<'a, F>(
        &self,
        rule: &'a PatternRule,
        text: &str,
        spans: &mut Vec<Span<'a>>,
        push: &F,
    ) where
        F: Fn(&mut Vec<Span<'a>>, usize, usize, Option<&'a str>, usize),
    {
        match rule.match_type {
            PrivacyRuleMatchType::Keyword => {
                for m in rule.re.find_iter(text) {
                    push(
                        spans,
                        m.start(),
                        m.end(),
                        rule.replacement.as_deref(),
                        rule.order,
                    );
                }
            }
            PrivacyRuleMatchType::Regex => {
                for caps in rule.re.captures_iter(text) {
                    let whole = caps.get(0).unwrap();
                    let m = caps
                        .iter()
                        .skip(1)
                        .flatten()
                        .find(|m| !m.is_empty())
                        .unwrap_or(whole);
                    push(
                        spans,
                        m.start(),
                        m.end(),
                        rule.replacement.as_deref(),
                        rule.order,
                    );
                }
            }
        }
    }
}

pub(super) fn non_empty_replacement(raw: &str) -> Option<String> {
    if raw.trim().is_empty() {
        None
    } else {
        Some(raw.to_string())
    }
}
