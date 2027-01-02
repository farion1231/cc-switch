//! 隐私过滤器：请求进入上游 LLM 前脱敏 PII 与密钥
//!
//! 移植自 [packyme/privacy-filter](https://github.com/packyme/privacy-filter)（MIT License,
//! Copyright (c) 2026 PackyMe）。纯正则、无模型、O(n)。
//!
//! 三层检测：
//! - 自定义规则（`custom`）：用户配置的字面关键词（Aho-Corasick / RegexSet）与正则表达式
//! - 结构化 PII（`pii`）：邮箱、手机号、身份证、银行卡（Luhn + 卡组织前缀或卡号上下文）、
//!   IPv4（不含回环 / 未指定 / 广播地址）
//! - 密钥 / 凭证（`secrets`）：gitleaks 规则集（关键词预筛）+ 上下文口令 + 香农熵兜底
//!
//! 各层产出区间 → 合并去重叠（自定义规则优先于内置规则）→ 单遍重建文本。占位符不可逆。
//!
//! 代理侧只改写用户输入、系统提示和搜索词，不碰 thinking 块、签名、工具定义、
//! 工具调用参数和图片等二进制内容，避免破坏协议语义。工具定义的说明文字是客户端自带的
//! 固定文字，里面的示例地址（如 `noreply@anthropic.com`）会被模型照抄，不能换成占位符。
//!
//! 转发器里每次尝试过滤多遍（见 `forwarder::RequestForwarder::apply_privacy_filter`）：
//! 先在客户端格式的请求体上过滤，此时还分得清用户文本和工具结果；Copilot 清洗 / 合并工具结果后、
//! 供应商的本地 body 覆写合并前各补一遍；最后在定稿的上游请求体上过滤，兜住代理自己补进去的内容。
//! 替换结果与原文相同的命中（第一遍留下的同类占位符）不改写、不计数；原文里写着的内置 PII
//! 占位符字样不享受豁免，照常检测和替换。
//!
//! 模型回复和工具结果默认也不碰：模型只拿到占位符时，Edit / apply_patch 对不上原文，
//! 整文件重写还会把占位符写回用户的真实文件。工具结果可由 `tool_results` 子开关单独打开。

mod custom;
mod pii;
mod secrets;

use crate::proxy::types::{
    PrivacyBuiltinOverride, PrivacyBuiltinRuleInfo, PrivacyCustomRule, PrivacyFilterConfig,
    PrivacyFilterPreviewResult, PrivacyRuleErrorCode, PrivacyRuleMatchType,
    PrivacyRuleValidationError,
};
use custom::CustomDetector;
use pii::PiiDetector;
use regex::{Regex, RegexBuilder};
use secrets::{CompiledGitleaksRule, SecretDetector};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, LazyLock, RwLock};

/// 内置 gitleaks 默认规则集（上游 gitleaks/gitleaks `config/gitleaks.toml`）
const GITLEAKS_TOML: &str = include_str!("gitleaks.toml");

/// 命中的实体类型，替换时按语言取占位符
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Email,
    Phone,
    IdCard,
    BankCard,
    Ip,
    Secret,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Replacement<'a> {
    Kind(Kind),
    Custom(&'a str),
}

impl<'a> Replacement<'a> {
    pub(super) fn resolve(self, placeholders: &'a Placeholders) -> &'a str {
        match self {
            Self::Kind(kind) => placeholders.label(kind),
            Self::Custom(text) => text,
        }
    }
}

/// 输出方式属于本次请求，不参与规则编译或缓存。空格模式不会写出占位符，
/// 因此不能把原文中与占位符相同的内容当作上一遍的脱敏结果。
#[derive(Clone, Copy)]
enum RedactionMode<'a> {
    Labels(&'a Placeholders),
    Spaces,
}

impl<'a> RedactionMode<'a> {
    fn for_config(config: &PrivacyFilterConfig, labels: &'a Placeholders) -> Self {
        if config.replace_with_spaces {
            Self::Spaces
        } else {
            Self::Labels(labels)
        }
    }

    fn protects_label(self, text: &str, start: usize, end: usize, rep: Replacement<'_>) -> bool {
        matches!(self, Self::Labels(ph) if is_already_replaced(text, start, end, rep.resolve(ph)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SpanOrigin {
    Custom(usize),
    Builtin,
}

/// 一次脱敏命中的区间。`start` / `end` 为 UTF-8 字节偏移。
#[derive(Debug, Clone, Copy)]
pub(super) struct Span<'a> {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) replacement: Replacement<'a>,
    pub(super) origin: SpanOrigin,
}

/// 一套占位符，跟随界面语言
#[derive(Debug)]
pub struct Placeholders {
    email: &'static str,
    phone: &'static str,
    id_card: &'static str,
    bank_card: &'static str,
    ip: &'static str,
    secret: &'static str,
    custom: &'static str,
}

const PLACEHOLDERS_ZH: Placeholders = Placeholders {
    email: "[邮箱]",
    phone: "[电话]",
    id_card: "[身份证]",
    bank_card: "[银行卡]",
    ip: "[IP]",
    secret: "[密钥]",
    custom: "[已脱敏]",
};

const PLACEHOLDERS_ZH_TW: Placeholders = Placeholders {
    email: "[電子郵件]",
    phone: "[電話]",
    id_card: "[身分證]",
    bank_card: "[銀行卡]",
    ip: "[IP]",
    secret: "[金鑰]",
    custom: "[已脫敏]",
};

const PLACEHOLDERS_EN: Placeholders = Placeholders {
    email: "[EMAIL]",
    phone: "[PHONE]",
    id_card: "[ID_CARD]",
    bank_card: "[BANK_CARD]",
    ip: "[IP]",
    secret: "[SECRET]",
    custom: "[REDACTED]",
};

const PLACEHOLDERS_JA: Placeholders = Placeholders {
    email: "[メール]",
    phone: "[電話番号]",
    id_card: "[身分証]",
    bank_card: "[銀行カード]",
    ip: "[IP]",
    secret: "[シークレット]",
    custom: "[マスク済]",
};

const PLACEHOLDERS_TR: Placeholders = Placeholders {
    email: "[E-POSTA]",
    phone: "[TELEFON]",
    id_card: "[KİMLİK_NO]",
    bank_card: "[BANKA_KARTI]",
    ip: "[IP]",
    secret: "[GİZLİ_ANAHTAR]",
    custom: "[GİZLENDİ]",
};

const ALL_CUSTOM_DEFAULTS: &[&str] = &[
    "[已脱敏]",
    "[已脫敏]",
    "[REDACTED]",
    "[マスク済]",
    "[GİZLENDİ]",
];

impl Placeholders {
    /// 按界面语言码（en / zh / zh-TW / ja / tr）取占位符，未知语言用英文
    pub fn for_language(language: &str) -> &'static Self {
        match language {
            "zh" => &PLACEHOLDERS_ZH,
            "zh-TW" => &PLACEHOLDERS_ZH_TW,
            "ja" => &PLACEHOLDERS_JA,
            "tr" => &PLACEHOLDERS_TR,
            _ => &PLACEHOLDERS_EN,
        }
    }

    pub(super) fn all_custom_defaults() -> &'static [&'static str] {
        ALL_CUSTOM_DEFAULTS
    }

    fn builtin_labels(&self) -> [&'static str; 6] {
        [
            self.email,
            self.phone,
            self.id_card,
            self.bank_card,
            self.ip,
            self.secret,
        ]
    }

    fn label(&self, kind: Kind) -> &'static str {
        match kind {
            Kind::Email => self.email,
            Kind::Phone => self.phone,
            Kind::IdCard => self.id_card,
            Kind::BankCard => self.bank_card,
            Kind::Ip => self.ip,
            Kind::Secret => self.secret,
            Kind::Custom => self.custom,
        }
    }
}

/// 防止多遍过滤时「替换结果包含规则自身命中」（如 `"pass"` -> `"[PASS]"` 或 `"foo"` -> `"foobar"`）
/// 导致占位符被无限展开。
pub(super) fn is_already_replaced(text: &str, start: usize, end: usize, label: &str) -> bool {
    let span_len = end.saturating_sub(start);
    if label.len() < span_len {
        return false;
    }
    if label.len() == span_len {
        return text.get(start..end) == Some(label);
    }
    let extra = label.len() - span_len;
    let min_start = start.saturating_sub(extra);
    let max_start = start.min(text.len().saturating_sub(label.len()));
    if min_start > max_start {
        return false;
    }
    for cand_start in min_start..=max_start {
        let cand_end = cand_start + label.len();
        if text.get(cand_start..cand_end) == Some(label) {
            return true;
        }
    }
    false
}

/// 一次脱敏的结果（测试用；代理路径走 `redact_cow`，没有命中时不复制原文）
#[cfg(test)]
#[derive(Debug, Clone)]
pub struct RedactResult {
    pub redacted: String,
    pub count: usize,
}

/// 轻量内置规则元信息（仅解析 TOML，不编译任何正则）
struct BuiltinMetadata {
    infos: Vec<PrivacyBuiltinRuleInfo>,
    ids: BTreeSet<String>,
}

static BUILTIN_METADATA: LazyLock<BuiltinMetadata> = LazyLock::new(|| {
    let mut infos = pii::builtin_catalog_entries();
    infos.extend(secrets::builtin_heuristic_catalog_entries());
    infos.extend(secrets::parse_gitleaks_infos(GITLEAKS_TOML));
    let ids = infos.iter().map(|info| info.id.clone()).collect();
    BuiltinMetadata { infos, ids }
});

/// 内置规则编译目录（进程内只解析一次 gitleaks.toml 并编译默认正则，仅在实际执行过滤时触发）
struct BuiltinCatalog {
    gitleaks: Vec<CompiledGitleaksRule>,
    gitleaks_skipped: usize,
}

static BUILTIN_CATALOG: LazyLock<BuiltinCatalog> = LazyLock::new(|| {
    let (gitleaks, gitleaks_skipped) = secrets::compile_gitleaks_catalog(GITLEAKS_TOML);
    BuiltinCatalog {
        gitleaks,
        gitleaks_skipped,
    }
});

/// 仅对带括号包裹的自定义占位符（如 `[NAME]`、`【姓名】`、`<NAME>`、`{NAME}`）启用跨规则多遍豁免，
/// 避免把普通词（如 `admin`）设成占位符后，原文里的 `password: admin` 也被当成已脱敏原样发出。
fn is_bracketed_placeholder(rep: &str) -> bool {
    let mut chars = rep.chars();
    let (Some(first), Some(last)) = (chars.next(), chars.next_back()) else {
        return false;
    };
    if !matches!(
        (first, last),
        ('[', ']') | ('【', '】') | ('<', '>') | ('{', '}')
    ) {
        return false;
    }
    let inner = &rep[first.len_utf8()..rep.len() - last.len_utf8()];
    !inner.trim().is_empty()
}

fn collect_protected_placeholders(config: &PrivacyFilterConfig) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |raw: &str| {
        if let Some(rep) = custom::non_empty_replacement(raw) {
            if is_bracketed_placeholder(&rep) && !out.contains(&rep) {
                out.push(rep);
            }
        }
    };
    for rule in &config.custom_rules {
        if rule.enabled && !rule.pattern.trim().is_empty() {
            push(&rule.replacement);
        }
    }
    for (id, ov) in &config.builtin_overrides {
        if ov.enabled != Some(false) && BUILTIN_METADATA.ids.contains(id) {
            if let Some(ref rep) = ov.replacement {
                push(rep);
            }
        }
    }
    out
}

/// 编译好的过滤器。创建后只读，可并发安全地复用。
pub struct Filter {
    custom: CustomDetector,
    pii: PiiDetector,
    secrets: SecretDetector,
    /// 当前启用规则用到的带括号自定义占位符，避免多遍过滤时被另一条规则再次命中内部文本
    protected_custom_placeholders: Vec<String>,
}

impl Filter {
    /// 用 gitleaks TOML 规则文本创建过滤器；规则为空或解析失败时退回内置兜底规则。
    #[cfg(test)]
    fn from_gitleaks_toml(toml_text: &str) -> Self {
        Self {
            custom: CustomDetector::empty(),
            pii: PiiDetector::default(),
            secrets: SecretDetector::from_gitleaks_toml(toml_text),
            protected_custom_placeholders: Vec::new(),
        }
    }

    /// 基于全局内置规则目录和用户配置构建过滤器（未修改的内置规则只 clone 已编译的 Regex）
    fn from_config(config: &PrivacyFilterConfig) -> Self {
        let catalog = &*BUILTIN_CATALOG;
        let custom = CustomDetector::from_rules(&config.custom_rules);
        let pii = PiiDetector::from_overrides(&config.builtin_overrides);
        let protected_custom_placeholders = collect_protected_placeholders(config);
        let secrets = SecretDetector::from_catalog_and_overrides(
            &catalog.gitleaks,
            catalog.gitleaks_skipped,
            &config.builtin_overrides,
            &protected_custom_placeholders,
        );
        Self {
            custom,
            pii,
            secrets,
            protected_custom_placeholders,
        }
    }

    fn is_cross_placeholder_span(
        &self,
        text: &str,
        span: &Span<'_>,
        placeholders: &Placeholders,
    ) -> bool {
        if Placeholders::all_custom_defaults()
            .iter()
            .any(|ph| is_already_replaced(text, span.start, span.end, ph))
        {
            return true;
        }
        if self
            .protected_custom_placeholders
            .iter()
            .any(|ph| is_already_replaced(text, span.start, span.end, ph))
        {
            return true;
        }
        // 内置 PII 占位符只保护严格内部子串（防止 `EMAIL` 命中 `[EMAIL]` 内部），
        // 不豁免整词，确保 `password = [EMAIL]` 仍会换成 `[SECRET]`。
        let span_len = span.end.saturating_sub(span.start);
        placeholders
            .builtin_labels()
            .iter()
            .any(|ph| span_len < ph.len() && is_already_replaced(text, span.start, span.end, ph))
    }

    /// 合并后的命中区间（按起点升序、互不重叠）
    fn detect(&self, text: &str, mode: RedactionMode<'_>) -> Vec<Span<'_>> {
        let mut spans = self.custom.detect(text, mode);
        spans.extend(self.pii.detect(text, mode));
        spans.extend(self.secrets.detect(text, mode));
        let RedactionMode::Labels(placeholders) = mode else {
            return merge_spans(spans);
        };
        if !self.protected_custom_placeholders.is_empty()
            || spans
                .iter()
                .any(|s| matches!(s.origin, SpanOrigin::Custom(_)))
        {
            spans.retain(|s| !self.is_cross_placeholder_span(text, s, placeholders));
        }
        merge_spans(spans)
    }

    /// 检测并脱敏文本，命中处替换为 `placeholders` 里对应的占位符
    #[cfg(test)]
    pub fn redact(&self, text: &str, placeholders: &Placeholders) -> RedactResult {
        let (redacted, count) = self.redact_cow(text, RedactionMode::Labels(placeholders));
        RedactResult {
            redacted: redacted.into_owned(),
            count,
        }
    }

    /// 检测并脱敏文本，没有命中时不复制原文
    fn redact_cow<'t>(
        &self,
        text: &'t str,
        mode: RedactionMode<'_>,
    ) -> (std::borrow::Cow<'t, str>, usize) {
        let merged = self.detect(text, mode);

        // merged 已按起点升序且互不重叠，单遍重建。替换结果和原文一样的命中（例如第二遍过滤时
        // 「密码是 [密钥]」里的 [密钥] 又被上下文规则按密钥命中）不改写、不计数。只比较这一处
        // 替换结果，不按「像占位符」豁免：`password = [EMAIL]` 照样换成 [SECRET]。
        let mut out: Option<String> = None;
        let mut prev = 0;
        let mut count = 0;
        for s in &merged {
            let matched = &text[s.start..s.end];
            let unchanged = match mode {
                RedactionMode::Labels(ph) => {
                    mode.protects_label(text, s.start, s.end, s.replacement)
                        || self.is_cross_placeholder_span(text, s, ph)
                }
                RedactionMode::Spaces => matched.bytes().all(|b| matches!(b, b' ' | b'\r' | b'\n')),
            };
            if unchanged {
                continue;
            }
            let out = out.get_or_insert_with(|| String::with_capacity(text.len()));
            out.push_str(&text[prev..s.start]);
            match mode {
                RedactionMode::Labels(ph) => out.push_str(s.replacement.resolve(ph)),
                RedactionMode::Spaces => out.extend(matched.chars().map(|c| match c {
                    '\r' | '\n' => c,
                    _ => ' ',
                })),
            }
            prev = s.end;
            count += 1;
        }
        match out {
            None => (std::borrow::Cow::Borrowed(text), 0),
            Some(mut out) => {
                out.push_str(&text[prev..]);
                (std::borrow::Cow::Owned(out), count)
            }
        }
    }
}

/// 丢弃无效区间并合并相交区间，确保每个命中的字节都被替换。
/// 重叠时自定义规则优先于内置规则（即使自定义规则起点靠后）；同为自定义规则时最长匹配优先、
/// 其次按规则顺序；同为内置规则时保持与旧版完全一致的排序。
fn merge_spans(spans: Vec<Span<'_>>) -> Vec<Span<'_>> {
    let mut valid: Vec<Span<'_>> = spans.into_iter().filter(|s| s.start < s.end).collect();
    valid.sort_by(|a, b| {
        a.start
            .cmp(&b.start)
            .then_with(|| match (a.origin, b.origin) {
                (SpanOrigin::Custom(_), SpanOrigin::Builtin) => Ordering::Less,
                (SpanOrigin::Builtin, SpanOrigin::Custom(_)) => Ordering::Greater,
                (SpanOrigin::Custom(ia), SpanOrigin::Custom(ib)) => {
                    b.end.cmp(&a.end).then_with(|| ia.cmp(&ib))
                }
                (SpanOrigin::Builtin, SpanOrigin::Builtin) => b.end.cmp(&a.end),
            })
    });
    let mut merged: Vec<Span<'_>> = Vec::with_capacity(valid.len());
    for s in valid {
        if let Some(last) = merged.last_mut() {
            if s.start < last.end {
                last.end = last.end.max(s.end);
                if matches!(last.origin, SpanOrigin::Builtin)
                    && matches!(s.origin, SpanOrigin::Custom(_))
                {
                    last.replacement = s.replacement;
                    last.origin = s.origin;
                }
                continue;
            }
        }
        merged.push(s);
    }
    merged
}

static FILTER: LazyLock<Filter> = LazyLock::new(|| {
    let catalog = &*BUILTIN_CATALOG;
    let filter = Filter {
        custom: CustomDetector::empty(),
        pii: PiiDetector::default(),
        secrets: SecretDetector::from_catalog_and_overrides(
            &catalog.gitleaks,
            catalog.gitleaks_skipped,
            &BTreeMap::new(),
            &[],
        ),
        protected_custom_placeholders: Vec::new(),
    };
    let (rules, skipped) = filter.secrets.stats();
    log::info!("[PrivacyFilter] Loaded {rules} gitleaks rules ({skipped} skipped)");
    filter
});

type RuleCacheKey = (
    Vec<PrivacyCustomRule>,
    BTreeMap<String, PrivacyBuiltinOverride>,
);

static CUSTOM_FILTER_CACHE: RwLock<Option<(RuleCacheKey, Arc<Filter>)>> = RwLock::new(None);

/// 全局默认过滤器（首次访问时编译规则）
pub fn global() -> &'static Filter {
    &FILTER
}

fn filter_for_config(config: &PrivacyFilterConfig) -> Option<Arc<Filter>> {
    if !config.has_rule_customizations() {
        return None;
    }
    if let Ok(cache) = CUSTOM_FILTER_CACHE.read() {
        if let Some(((ref cached_custom, ref cached_overrides), ref filter)) = *cache {
            if cached_custom == &config.custom_rules
                && cached_overrides == &config.builtin_overrides
            {
                return Some(Arc::clone(filter));
            }
        }
    }
    let compiled = Arc::new(Filter::from_config(config));
    if let Ok(mut cache) = CUSTOM_FILTER_CACHE.write() {
        *cache = Some((
            (
                config.custom_rules.clone(),
                config.builtin_overrides.clone(),
            ),
            Arc::clone(&compiled),
        ));
    }
    Some(compiled)
}

/// 预热：提前编译默认规则与当前自定义配置，避免开关打开后的第一个请求承担编译耗时
pub fn warm_up_with_config(config: PrivacyFilterConfig) {
    LazyLock::force(&FILTER);
    if config.has_rule_customizations() {
        let _ = filter_for_config(&config);
    }
}

/// 返回全部内置规则的元信息（PII → 通用密钥启发式 → Gitleaks；仅解析 TOML，不编译正则）
pub fn builtin_rules() -> Vec<PrivacyBuiltinRuleInfo> {
    BUILTIN_METADATA.infos.clone()
}

/// 归一化配置：剥离与默认值相同的内置规则覆盖项（不触碰规则目录）
pub fn normalize_config(config: &mut PrivacyFilterConfig) {
    if config.builtin_overrides.is_empty() {
        return;
    }
    for ov in config.builtin_overrides.values_mut() {
        if ov.enabled == Some(true) {
            ov.enabled = None;
        }
        if ov.replacement.as_ref().is_some_and(|r| r.trim().is_empty()) {
            ov.replacement = None;
        }
    }
    config.builtin_overrides.retain(|_, ov| !ov.is_empty());
}

fn validate_regex(
    pattern: &str,
    case_insensitive: bool,
) -> Result<Regex, (PrivacyRuleErrorCode, String)> {
    let re = RegexBuilder::new(pattern)
        .case_insensitive(case_insensitive)
        .build()
        .map_err(|e| (PrivacyRuleErrorCode::InvalidRegex, e.to_string()))?;
    if re.is_match("") {
        return Err((
            PrivacyRuleErrorCode::RegexMatchesEmpty,
            "Regex must not match empty text".to_string(),
        ));
    }
    Ok(re)
}

/// 校验自定义规则与内置规则覆盖项，返回所有错误（不编译内置规则正则）
pub fn validate_config(config: &PrivacyFilterConfig) -> Vec<PrivacyRuleValidationError> {
    let mut errors = Vec::new();

    for rule in &config.custom_rules {
        if rule.pattern.trim().is_empty() {
            errors.push(PrivacyRuleValidationError {
                rule_id: rule.id.clone(),
                is_builtin: false,
                code: PrivacyRuleErrorCode::EmptyPattern,
                message: "Pattern cannot be empty".to_string(),
            });
            continue;
        }
        if rule.match_type == PrivacyRuleMatchType::Regex {
            if let Err((code, message)) = validate_regex(&rule.pattern, false) {
                errors.push(PrivacyRuleValidationError {
                    rule_id: rule.id.clone(),
                    is_builtin: false,
                    code,
                    message,
                });
            }
        }
    }

    if !config.builtin_overrides.is_empty() {
        let valid_ids = &BUILTIN_METADATA.ids;
        for id in config.builtin_overrides.keys() {
            if !valid_ids.contains(id) {
                errors.push(PrivacyRuleValidationError {
                    rule_id: id.clone(),
                    is_builtin: true,
                    code: PrivacyRuleErrorCode::UnknownBuiltinRule,
                    message: "Unknown built-in rule ID".to_string(),
                });
            }
        }
    }

    errors
}

/// 使用真实过滤引擎预览样本脱敏结果并返回全部规则校验错误
pub fn preview(
    config: &PrivacyFilterConfig,
    sample_text: &str,
    placeholders: &Placeholders,
) -> PrivacyFilterPreviewResult {
    let mut normalized = config.clone();
    normalize_config(&mut normalized);
    let errors = validate_config(&normalized);

    if sample_text.is_empty() {
        return PrivacyFilterPreviewResult {
            redacted: String::new(),
            count: 0,
            errors,
        };
    }

    let filter = filter_for_config(&normalized);
    let active_filter = filter.as_deref().unwrap_or_else(|| global());
    let mode = RedactionMode::for_config(&normalized, placeholders);
    let (redacted, count) = active_filter.redact_cow(sample_text, mode);
    PrivacyFilterPreviewResult {
        redacted: redacted.into_owned(),
        count,
        errors,
    }
}

// ---------------------------------------------------------------------------
// 请求体改写
// ---------------------------------------------------------------------------

struct Redactor<'a> {
    filter: &'a Filter,
    mode: RedactionMode<'a>,
    /// 是否同时脱敏工具结果
    tool_results: bool,
}

/// 使用默认规则脱敏请求体里的文本内容，返回命中数。
#[cfg(test)]
pub fn redact_request_body(
    body: &mut Value,
    placeholders: &Placeholders,
    tool_results: bool,
) -> usize {
    let r = Redactor {
        filter: global(),
        mode: RedactionMode::Labels(placeholders),
        tool_results,
    };
    redact_body(&r, body)
}

/// 使用指定配置（含自定义规则与内置规则覆盖）脱敏请求体里的文本内容，返回命中数。
///
/// 覆盖 Anthropic Messages / OpenAI Chat Completions / OpenAI Responses / Gemini
/// （含 countTokens 的 `generateContentRequest` 包装）四种格式，图片生成的 `prompt`，
/// 以及 Alpha Search 的搜索词。只改写用户输入和系统提示的纯文本字段，
/// `config.filter_tool_results` 为 true 时再加上工具结果。
pub fn redact_request_body_with_config(
    body: &mut Value,
    placeholders: &Placeholders,
    config: &PrivacyFilterConfig,
) -> usize {
    let custom_filter = filter_for_config(config);
    let r = Redactor {
        filter: custom_filter.as_deref().unwrap_or_else(|| global()),
        mode: RedactionMode::for_config(config, placeholders),
        tool_results: config.filter_tool_results,
    };
    redact_body(&r, body)
}

fn redact_body(r: &Redactor, body: &mut Value) -> usize {
    let Some(obj) = body.as_object_mut() else {
        return 0;
    };
    let mut count = 0;

    // Gemini countTokens：完整的 GenerateContentRequest 包在这个字段里
    for key in ["generateContentRequest", "generate_content_request"] {
        if let Some(inner) = obj.get_mut(key) {
            count += redact_body(r, inner);
        }
    }

    // Anthropic: system（字符串或 text 块数组）
    if let Some(system) = obj.get_mut("system") {
        count += redact_content(r, system);
    }
    // Anthropic / OpenAI Chat: messages[].content
    if let Some(Value::Array(messages)) = obj.get_mut("messages") {
        for msg in messages {
            count += redact_message(r, msg);
        }
    }
    // OpenAI Responses: instructions + input
    if let Some(instructions) = obj.get_mut("instructions") {
        count += redact_string(r, instructions);
    }
    if let Some(input) = obj.get_mut("input") {
        count += redact_responses_input(r, input);
    }
    // Gemini: contents[].parts + systemInstruction.parts
    if let Some(Value::Array(contents)) = obj.get_mut("contents") {
        for content in contents {
            count += redact_gemini_content(r, content);
        }
    }
    for key in ["systemInstruction", "system_instruction"] {
        if let Some(si) = obj.get_mut(key) {
            count += redact_gemini_content(r, si);
        }
    }
    // 图片生成 / 编辑
    if let Some(prompt) = obj.get_mut("prompt") {
        count += redact_string(r, prompt);
    }
    // Codex Alpha Search：`commands.<命令>[].q`
    if let Some(Value::Object(commands)) = obj.get_mut("commands") {
        for command in commands.values_mut() {
            if let Value::Array(calls) = command {
                for call in calls {
                    if let Some(q) = call.get_mut("q") {
                        count += redact_string(r, q);
                    }
                }
            }
        }
    }
    count
}

fn redact_string(r: &Redactor, v: &mut Value) -> usize {
    let Value::String(s) = v else {
        return 0;
    };
    let (redacted, count) = r.filter.redact_cow(s, r.mode);
    if let std::borrow::Cow::Owned(redacted) = redacted {
        *s = redacted;
    }
    count
}

/// 消息是否出自模型（assistant / Gemini 的 model）。未知角色按用户文本处理，宁可多脱敏。
fn is_model_message(message: &Value) -> bool {
    matches!(
        message.get("role").and_then(Value::as_str),
        Some("assistant" | "model")
    )
}

/// Anthropic / OpenAI Chat 的一条消息。OpenAI Chat 的工具结果是 tool / function 角色的消息。
fn redact_message(r: &Redactor, msg: &mut Value) -> usize {
    let is_tool_result = matches!(
        msg.get("role").and_then(Value::as_str),
        Some("tool" | "function")
    );
    if is_model_message(msg) || (is_tool_result && !r.tool_results) {
        return 0;
    }
    msg.get_mut("content").map_or(0, |c| redact_content(r, c))
}

/// 内容字段：字符串，或内容块数组（Anthropic / OpenAI Chat / Responses 共用）。
fn redact_content(r: &Redactor, content: &mut Value) -> usize {
    match content {
        Value::String(_) => redact_string(r, content),
        Value::Array(blocks) => blocks.iter_mut().map(|b| redact_block(r, b)).sum(),
        _ => 0,
    }
}

/// 单个内容块。thinking / redacted_thinking（带签名）、tool_use、image 等一律不碰。
fn redact_block(r: &Redactor, block: &mut Value) -> usize {
    let Some(obj) = block.as_object_mut() else {
        return 0;
    };
    match obj.get("type").and_then(Value::as_str) {
        Some("text" | "input_text" | "output_text") => {
            obj.get_mut("text").map_or(0, |t| redact_string(r, t))
        }
        Some("tool_result") if r.tool_results => {
            obj.get_mut("content").map_or(0, |c| redact_content(r, c))
        }
        _ => 0,
    }
}

/// Responses API 的 input：字符串，或 item 数组。
fn redact_responses_input(r: &Redactor, input: &mut Value) -> usize {
    match input {
        Value::String(_) => redact_string(r, input),
        Value::Array(items) => items
            .iter_mut()
            .map(|item| {
                if is_model_message(item) {
                    return 0;
                }
                let Some(obj) = item.as_object_mut() else {
                    return 0;
                };
                match obj.get("type").and_then(Value::as_str) {
                    // 无 type 的 {role, content} 也是 message
                    None | Some("message") => {
                        obj.get_mut("content").map_or(0, |c| redact_content(r, c))
                    }
                    // CC Switch 自己包装的压缩摘要只是 base64，上游一解就是明文。
                    // 转成 Chat / Anthropic 时它会作为用户文字回放，这里保持同样的处理。
                    Some("compaction" | "compaction_summary" | "context_compaction") => {
                        redact_own_compaction_summary(r, obj)
                    }
                    Some("function_call_output" | "custom_tool_call_output") if r.tool_results => {
                        obj.get_mut("output").map_or(0, |o| redact_content(r, o))
                    }
                    // 工具搜索结果：结果文本跟随子开关，带出来的工具定义不碰
                    Some("tool_search_output") if r.tool_results => {
                        obj.get_mut("output").map_or(0, |o| redact_content(r, o))
                    }
                    _ => 0,
                }
            })
            .sum(),
        _ => 0,
    }
}

/// 解开 CC Switch 的压缩摘要包装，脱敏后重新包装。别家签发的真密文不碰。
fn redact_own_compaction_summary(r: &Redactor, item: &mut serde_json::Map<String, Value>) -> usize {
    use crate::proxy::providers::codex_compaction::{
        decode_compaction_summary, encode_compaction_summary,
    };
    let Some(Value::String(encrypted)) = item.get_mut("encrypted_content") else {
        return 0;
    };
    let Some(summary) = decode_compaction_summary(encrypted) else {
        return 0;
    };
    let (redacted, count) = r.filter.redact_cow(&summary, r.mode);
    if count > 0 {
        *encrypted = encode_compaction_summary(&redacted);
    }
    count
}

/// Gemini Content：`{ parts: [{ text } | { functionResponse }] }`。
/// 带 thought / thoughtSignature 的 part 不碰。
fn redact_gemini_content(r: &Redactor, content: &mut Value) -> usize {
    if is_model_message(content) {
        return 0;
    }
    let Some(Value::Array(parts)) = content.get_mut("parts") else {
        return 0;
    };
    parts
        .iter_mut()
        .map(|part| {
            let Some(obj) = part.as_object_mut() else {
                return 0;
            };
            let is_thought = obj.get("thought").and_then(Value::as_bool) == Some(true)
                || obj.contains_key("thoughtSignature")
                || obj.contains_key("thought_signature");
            if is_thought {
                return 0;
            }
            let text = obj.get_mut("text").map_or(0, |t| redact_string(r, t));
            if !r.tool_results {
                return text;
            }
            let response_key = if obj.contains_key("functionResponse") {
                "functionResponse"
            } else {
                "function_response"
            };
            text + obj
                .get_mut(response_key)
                .and_then(|f| f.get_mut("response"))
                .map_or(0, |v| redact_json_strings(r, v))
        })
        .sum()
}

/// `functionResponse.response` 是任意 JSON：逐个字符串叶子脱敏，键名不动。
/// 媒体在同级的 `functionResponse.parts` 里，不经过这里。
fn redact_json_strings(r: &Redactor, v: &mut Value) -> usize {
    match v {
        Value::String(_) => redact_string(r, v),
        Value::Array(items) => items.iter_mut().map(|i| redact_json_strings(r, i)).sum(),
        Value::Object(fields) => fields.values_mut().map(|f| redact_json_strings(r, f)).sum(),
        _ => 0,
    }
}

#[cfg(test)]
mod tests;
