//! 密钥 / 凭证检测：gitleaks 规则（关键词预筛）+ 上下文口令 + 高熵兜底

use super::custom::non_empty_replacement;
use super::{is_already_replaced, Kind, Placeholders, Replacement, Span, SpanOrigin};
use crate::proxy::types::{PrivacyBuiltinCategory, PrivacyBuiltinOverride, PrivacyBuiltinRuleInfo};
use aho_corasick::{AhoCorasick, MatchKind};
use regex::Regex;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::LazyLock;

pub(super) const ID_CONTEXT_SECRET: &str = "secret:context-secret";
pub(super) const ID_HIGH_ENTROPY: &str = "secret:high-entropy";
pub(super) const GITLEAKS_PREFIX: &str = "gitleaks:";

pub(super) const PAT_CONTEXT_SECRET: &str = r#"(?i)(密码|口令|密钥|password|passwd|pwd|secret|token|api[_\s-]?key)\s*['"]?\s*(?:是|为|:|：|=)\s*['"]?([^\s'"，。；;]{4,})"#;
pub(super) const PAT_HIGH_ENTROPY: &str =
    r"(?:[A-Za-z_][A-Za-z0-9_-]*=)?([A-Za-z0-9+/_\-]{20,}={0,3})";

/// 高熵兜底默认阈值（贴近 gitleaks 经验值）
const ENTROPY_MIN: f64 = 4.0;
/// 周围无密钥语义关键词时启用，进一步压低误报
const ENTROPY_MIN_STRICT: f64 = 4.8;
/// 上下文判定往前回溯的字节数
pub(super) const CONTEXT_LOOKBACK: usize = 30;

/// 上下文型口令：藏在句子里的密码/token，如「我的密码是 hunter2」「api_key: xxx」
static RE_CONTEXT_SECRET: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(PAT_CONTEXT_SECRET).unwrap());

/// 高熵兜底：赋值表达式只捕获 value，避免将字段名一起替换。
static RE_ENTROPY_TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(PAT_HIGH_ENTROPY).unwrap());

pub(super) fn builtin_heuristic_catalog_entries() -> Vec<PrivacyBuiltinRuleInfo> {
    vec![
        PrivacyBuiltinRuleInfo {
            id: ID_CONTEXT_SECRET.to_string(),
            category: PrivacyBuiltinCategory::Secret,
            name: "Context Secret".to_string(),
            description: "Values following password/token/api_key assignments".to_string(),
            default_pattern: PAT_CONTEXT_SECRET.to_string(),
            keywords: Vec::new(),
            placeholder_kind: "secret".to_string(),
        },
        PrivacyBuiltinRuleInfo {
            id: ID_HIGH_ENTROPY.to_string(),
            category: PrivacyBuiltinCategory::Secret,
            name: "High-Entropy Token".to_string(),
            description: "Long high-entropy strings likely to be secrets".to_string(),
            default_pattern: PAT_HIGH_ENTROPY.to_string(),
            keywords: Vec::new(),
            placeholder_kind: "secret".to_string(),
        },
    ]
}

pub(super) fn default_heuristic_pattern_for(id: &str) -> Option<&'static str> {
    match id {
        ID_CONTEXT_SECRET => Some(PAT_CONTEXT_SECRET),
        ID_HIGH_ENTROPY => Some(PAT_HIGH_ENTROPY),
        _ => None,
    }
}

/// 密钥语义关键词。命中则保留 ENTROPY_MIN，否则收紧到 ENTROPY_MIN_STRICT。
static RE_SECRET_CONTEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:password|passwd|pwd|secret|token|api[_\s-]?key|access[_\s-]?key|bearer|authorization|credential|jwt|密码|口令|密钥|凭证|令牌|鉴权)",
    )
    .unwrap()
});

/// HTTP Authorization 头标准形态：Authorization: <scheme> <value>
static RE_AUTH_HEADER_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bauthorization\s*:\s*(?:basic|bearer|digest|ntlm|hmac|token)\s+$").unwrap()
});

/// 以 host.tld: 开头的命中（generic-api-key 把域名+冒号+路径一起吃掉的情形）
static RE_HOST_PORT_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9.-]*\.[A-Za-z0-9-]+:").unwrap());

/// 模板变量：{{ X }} / ${X} / %{X} / <X> / $X / %X%
static RE_TEMPLATE_VAR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:\{\{[^{}]+\}\}|\$\{[^{}]+\}|%\{[^{}]+\}|<[^<>]+>|\$[A-Za-z_][A-Za-z0-9_]*|%[A-Za-z_][A-Za-z0-9_]*%)$",
    )
    .unwrap()
});
static RE_UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")
        .unwrap()
});

/// 路径/URL/哈希边界字符：候选串左右贴着这些字符 → 路径分段 / sha256: / @host / query 参数
const PATH_BOUNDARY_CHARS: &[u8] = b"/\\:.@?=";
/// 候选串内部含这些字符 → 整段就是路径
const PATH_INTERNAL_CHARS: &[char] = &['/', '\\', ':'];

/// 协议/哈希前缀，候选串左侧短回溯命中即视作路径片段
const URL_PREFIXES: &[&str] = &[
    "http://", "https://", "ftp://", "ssh://", "s3://", "gs://", "oss://", "git@", "sha256:",
    "sha1:", "md5:",
];

/// 强上下文判定时允许出现在「关键词」和「候选串」之间的赋值分隔字符
const ASSIGNMENT_CHARS: &[u8] = b" \t\r\n=:'\"";

/// 业务标识符的常见变量名后缀。`order_id=xxxxx` 这类不应被当密钥。
const BENIGN_ID_SUFFIXES: &[&str] = &["_id", "_uuid", "_uid", "_oid", "_no", "_seq"];

/// 常见占位符词（大小写不敏感的子串匹配）
const COMMON_PLACEHOLDERS: &[&str] = &[
    "REPLACE_ME",
    "REPLACE_THIS",
    "REPLACE_WITH",
    "YOUR_KEY",
    "YOUR_TOKEN",
    "YOUR_SECRET",
    "YOUR_API_KEY",
    "YOUR_PASSWORD",
    "INSERT_HERE",
    "INSERT_KEY",
    "INSERT_TOKEN",
    "PLACEHOLDER",
    "EXAMPLE_KEY",
    "EXAMPLE_TOKEN",
    "TODO",
    "FIXME",
    "XXXX",
];

/// 上下文口令 value 的占位词（去掉两端标点后大小写不敏感的整词匹配）：空值、示例值，
/// 以及 `password: string` 这类类型标注。靠词表而不是熵，否则 hunter2 这样的短密码会被放行。
const CONTEXT_VALUE_PLACEHOLDERS: &[&str] = &[
    // 空值
    "null",
    "nil",
    "none",
    "undefined",
    "nan",
    "empty",
    "blank",
    "true",
    "false",
    // 示例值与字段说明
    "xxx",
    "test",
    "example",
    "sample",
    "dummy",
    "fake",
    "mock",
    "changeme",
    "redacted",
    "masked",
    "hidden",
    "required",
    "optional",
    "default",
    "unknown",
    "value",
    // 值就是字段名
    "password",
    "passwd",
    "pwd",
    "secret",
    "token",
    "key",
    "apikey",
    "api_key",
    "api-key",
    // 类型名
    "str",
    "string",
    "secretstr",
    "text",
    "varchar",
    "char",
    "bool",
    "boolean",
    "int",
    "integer",
    "uint",
    "i32",
    "i64",
    "u32",
    "u64",
    "long",
    "float",
    "double",
    "number",
    "decimal",
    "bigint",
    "byte",
    "bytes",
    "object",
    "array",
    "list",
    "dict",
    "map",
    "any",
    "void",
    "json",
];

/// 打码字符：value 全由这些字符组成时（`****` / `...`）不是真实口令
const MASK_CHARS: &[char] = &['*', '•', '·', '.', '?', '-', '_', ','];

struct SecretRule {
    re: Regex,
    /// 已小写；空表示该规则总是参与
    keywords: Vec<String>,
    entropy: f64,
    secret_group: usize,
    is_generic: bool,
    whole_secret: bool,
    allowlists: Vec<RuleAllowlist>,
    replacement: Option<String>,
}

#[derive(Clone)]
pub(super) struct CompiledGitleaksRule {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) description: String,
    pub(super) default_pattern: String,
    pub(super) display_keywords: Vec<String>,
    re: Regex,
    keywords: Vec<String>,
    entropy: f64,
    secret_group: usize,
    is_generic: bool,
    whole_secret: bool,
    allowlists: Vec<RuleAllowlist>,
}

impl CompiledGitleaksRule {
    pub(super) fn to_info(&self) -> PrivacyBuiltinRuleInfo {
        PrivacyBuiltinRuleInfo {
            id: self.id.clone(),
            category: PrivacyBuiltinCategory::Gitleaks,
            name: self.name.clone(),
            description: self.description.clone(),
            default_pattern: self.default_pattern.clone(),
            keywords: self.display_keywords.clone(),
            placeholder_kind: "secret".to_string(),
        }
    }
}

#[derive(Clone)]
struct RuleAllowlist {
    regexes: Vec<Regex>,
    regex_target: String,
    stopwords: Vec<String>,
    match_all: bool,
}

impl RuleAllowlist {
    fn from_toml(allowlist: TomlAllowlist) -> Option<Self> {
        let match_all = allowlist.condition.eq_ignore_ascii_case("AND");
        // 请求文本没有文件路径；要求路径同时命中的白名单不能放行。
        if match_all && !allowlist.paths.is_empty() {
            return None;
        }
        let regexes = allowlist
            .regexes
            .iter()
            .filter_map(|pattern| match Regex::new(pattern) {
                Ok(re) => Some(re),
                Err(e) => {
                    log::warn!("[PrivacyFilter] Skipped incompatible allowlist regex: {e}");
                    None
                }
            })
            .collect();
        Some(Self {
            regexes,
            regex_target: allowlist.regex_target,
            stopwords: allowlist
                .stopwords
                .iter()
                .map(|s| s.to_lowercase())
                .collect(),
            match_all,
        })
    }

    fn allows(&self, text: &str, whole: regex::Match<'_>, secret: regex::Match<'_>) -> bool {
        let target = match self.regex_target.as_str() {
            "match" => whole.as_str(),
            "line" => {
                let start = text[..secret.start()].rfind('\n').map_or(0, |i| i + 1);
                let end = text[secret.end()..]
                    .find('\n')
                    .map_or(text.len(), |i| secret.end() + i);
                &text[start..end]
            }
            _ => secret.as_str(),
        };
        let regex_match = self.regexes.iter().any(|re| re.is_match(target));
        let stopword_match = if self.stopwords.is_empty() {
            false
        } else {
            let lower = secret.as_str().to_lowercase();
            self.stopwords
                .iter()
                .any(|word| lower.contains(word.as_str()))
        };
        if self.match_all {
            (!self.regexes.is_empty() || !self.stopwords.is_empty())
                && (self.regexes.is_empty() || regex_match)
                && (self.stopwords.is_empty() || stopword_match)
        } else {
            regex_match || stopword_match
        }
    }
}

struct HeuristicRuleConfig {
    enabled: bool,
    custom_regex: Option<Regex>,
    replacement: Option<String>,
}

impl HeuristicRuleConfig {
    fn from_override(id: &str, default_pattern: &str, ov: Option<&PrivacyBuiltinOverride>) -> Self {
        let Some(ov) = ov else {
            return Self {
                enabled: true,
                custom_regex: None,
                replacement: None,
            };
        };
        let mut enabled = ov.enabled.unwrap_or(true);
        let replacement = ov.replacement.as_deref().and_then(non_empty_replacement);
        let custom_regex = match ov.pattern.as_deref() {
            Some(pat) if pat != default_pattern => {
                if pat.trim().is_empty() {
                    enabled = false;
                    None
                } else {
                    match Regex::new(pat) {
                        Ok(re) if !re.is_match("") => Some(re),
                        Ok(_) => {
                            log::warn!(
                                "[PrivacyFilter] Skipped overridden heuristic rule {id} matching empty text"
                            );
                            enabled = false;
                            None
                        }
                        Err(e) => {
                            log::warn!(
                                "[PrivacyFilter] Skipped invalid overridden heuristic rule {id}: {e}"
                            );
                            enabled = false;
                            None
                        }
                    }
                }
            }
            _ => None,
        };
        Self {
            enabled,
            custom_regex,
            replacement,
        }
    }
}

pub(super) struct SecretDetector {
    rules: Vec<SecretRule>,
    /// 正则编译失败被跳过的规则数（语法不兼容，或编译后超出 regex 默认的 10 MB 上限：
    /// generic-api-key、pypi-upload-token、vault-batch-token 属于后者）
    skipped: usize,
    /// 关键词预筛：所有规则的关键词共用一个自动机，一遍扫描得出哪些规则需要跑正则
    gate: KeywordGate,
    context_secret: HeuristicRuleConfig,
    high_entropy: HeuristicRuleConfig,
    /// 所有启用的自定义占位符（含自定义规则和内置规则覆写），防止第二遍被上下文/高熵规则二次覆写
    exempt_placeholders: Vec<String>,
    /// 供上下文/高熵规则快速判断是否含自定义占位符
    custom_replacements: Vec<String>,
}

/// 关键词预筛，语义与「`text.to_lowercase()` 后逐条 `contains(keyword)`」完全一致。
///
/// ASCII 关键词直接扫描原文；只有会小写展开到 ASCII 的 K / İ 或非 ASCII 关键词
/// 才需要 Unicode 小写副本。中文对话不因此分配整块副本。
struct KeywordGate {
    /// 由全部规则的关键词（小写、去重）构建的自动机；构建失败时为 None，退回逐条 contains
    automaton: Option<AhoCorasick>,
    ascii_keywords: bool,
    /// 自动机里第 i 个关键词 → 带这个关键词的规则下标
    keyword_rules: Vec<Vec<usize>>,
    /// 没有关键词（或含空关键词）的规则，始终参与
    always_active: Vec<usize>,
}

impl KeywordGate {
    fn build(rules: &[SecretRule]) -> Self {
        let mut keywords: Vec<String> = Vec::new();
        let mut keyword_rules: Vec<Vec<usize>> = Vec::new();
        let mut index: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        let mut always_active = Vec::new();
        for (rule_idx, rule) in rules.iter().enumerate() {
            // 旧实现：keywords 为空 → 总是参与；`low.contains("")` 恒为真 → 同样总是参与
            if rule.keywords.is_empty() || rule.keywords.iter().any(String::is_empty) {
                always_active.push(rule_idx);
                continue;
            }
            for keyword in &rule.keywords {
                let id = *index.entry(keyword.as_str()).or_insert_with(|| {
                    keywords.push(keyword.clone());
                    keyword_rules.push(Vec::new());
                    keywords.len() - 1
                });
                if keyword_rules[id].last() != Some(&rule_idx) {
                    keyword_rules[id].push(rule_idx);
                }
            }
        }
        let automaton = if keywords.is_empty() {
            None
        } else {
            match AhoCorasick::builder()
                .match_kind(MatchKind::Standard)
                .ascii_case_insensitive(true)
                .build(&keywords)
            {
                Ok(ac) => Some(ac),
                Err(e) => {
                    log::warn!("[PrivacyFilter] Keyword automaton build failed, falling back: {e}");
                    None
                }
            }
        };
        Self {
            ascii_keywords: keywords.iter().all(|keyword| keyword.is_ascii()),
            automaton,
            keyword_rules,
            always_active,
        }
    }

    /// 返回每条规则是否需要跑正则
    fn active_rules(&self, rules: &[SecretRule], text: &str) -> Vec<bool> {
        /// 标记规则为活跃，返回是否所有规则都已活跃
        fn mark(active: &mut [bool], remaining: &mut usize, i: usize) -> bool {
            if !active[i] {
                active[i] = true;
                *remaining -= 1;
            }
            *remaining == 0
        }

        let mut active = vec![false; rules.len()];
        let mut remaining = rules.len();
        for &i in &self.always_active {
            mark(&mut active, &mut remaining, i);
        }
        if remaining == 0 {
            return active;
        }
        let Some(ac) = &self.automaton else {
            // 自动机不可用：原样执行旧逻辑
            let low = text.to_lowercase();
            for (i, rule) in rules.iter().enumerate() {
                if rule.keywords.iter().any(|k| low.contains(k.as_str())) {
                    mark(&mut active, &mut remaining, i);
                }
            }
            return active;
        };
        let lowered;
        let haystack = if self.ascii_keywords && !text.contains(['K', 'İ']) {
            text
        } else {
            lowered = text.to_lowercase();
            lowered.as_str()
        };
        // Standard 语义下 overlapping 迭代报告每一处出现，互相包含的关键词也不会漏
        'scan: for m in ac.find_overlapping_iter(haystack) {
            for &i in &self.keyword_rules[m.pattern().as_usize()] {
                if mark(&mut active, &mut remaining, i) {
                    break 'scan;
                }
            }
        }
        active
    }
}

/// gitleaks.toml 的文本检测配置；不使用文件路径等扫描器专用字段。
#[derive(Deserialize)]
struct TomlConfig {
    #[serde(default)]
    rules: Vec<TomlRule>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TomlRule {
    #[serde(default)]
    id: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    regex: String,
    #[serde(default)]
    keywords: Vec<String>,
    #[serde(default)]
    entropy: f64,
    #[serde(default)]
    secret_group: usize,
    #[serde(default)]
    allowlists: Vec<TomlAllowlist>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct TomlAllowlist {
    regexes: Vec<String>,
    regex_target: String,
    stopwords: Vec<String>,
    condition: String,
    paths: Vec<String>,
}

pub(super) fn compile_gitleaks_catalog(toml_text: &str) -> (Vec<CompiledGitleaksRule>, usize) {
    let mut rules = Vec::new();
    let mut skipped = 0;
    match toml::from_str::<TomlConfig>(toml_text) {
        Ok(cfg) => {
            for r in cfg.rules {
                if r.regex.is_empty() {
                    continue;
                }
                let Ok(re) = Regex::new(&r.regex) else {
                    skipped += 1;
                    continue;
                };
                let keywords = r.keywords.iter().map(|k| k.to_lowercase()).collect();
                rules.push(CompiledGitleaksRule {
                    id: format!("{GITLEAKS_PREFIX}{}", r.id),
                    name: r.id.clone(),
                    description: r.description,
                    default_pattern: r.regex,
                    display_keywords: r.keywords,
                    re,
                    keywords,
                    entropy: r.entropy,
                    secret_group: r.secret_group,
                    is_generic: r.id == "generic-api-key",
                    // 这两条规则的捕获组只是格式分段，整段才是凭证。
                    whole_secret: matches!(r.id.as_str(), "microsoft-teams-webhook" | "jwt-base64"),
                    allowlists: r
                        .allowlists
                        .into_iter()
                        .filter_map(RuleAllowlist::from_toml)
                        .collect(),
                });
            }
        }
        Err(e) => log::warn!("[PrivacyFilter] Failed to parse gitleaks rules: {e}"),
    }
    (rules, skipped)
}

impl SecretDetector {
    #[cfg(test)]
    pub(super) fn from_gitleaks_toml(toml_text: &str) -> Self {
        let (catalog, skipped) = compile_gitleaks_catalog(toml_text);
        Self::from_catalog_and_overrides(&catalog, skipped, &BTreeMap::new(), &[])
    }

    pub(super) fn from_catalog_and_overrides(
        catalog: &[CompiledGitleaksRule],
        skipped: usize,
        overrides: &BTreeMap<String, PrivacyBuiltinOverride>,
        extra_exempt_placeholders: &[String],
    ) -> Self {
        let context_secret = HeuristicRuleConfig::from_override(
            ID_CONTEXT_SECRET,
            PAT_CONTEXT_SECRET,
            overrides.get(ID_CONTEXT_SECRET),
        );
        let high_entropy = HeuristicRuleConfig::from_override(
            ID_HIGH_ENTROPY,
            PAT_HIGH_ENTROPY,
            overrides.get(ID_HIGH_ENTROPY),
        );

        let mut sd = Self {
            rules: Vec::with_capacity(catalog.len()),
            skipped,
            gate: KeywordGate::build(&[]),
            context_secret,
            high_entropy,
            exempt_placeholders: extra_exempt_placeholders.to_vec(),
            custom_replacements: Vec::new(),
        };

        if catalog.is_empty() {
            sd.load_builtin();
        } else {
            for entry in catalog {
                let ov = overrides.get(&entry.id);
                if ov.is_some_and(|o| o.enabled == Some(false)) {
                    continue;
                }
                let replacement = ov
                    .and_then(|o| o.replacement.as_deref())
                    .and_then(non_empty_replacement);
                if let Some(ref rep) = replacement {
                    sd.push_custom_replacement(rep);
                }

                let overridden_pattern = ov
                    .and_then(|o| o.pattern.as_deref())
                    .filter(|pat| !pat.trim().is_empty() && *pat != entry.default_pattern);

                if let Some(custom_pat) = overridden_pattern {
                    match Regex::new(custom_pat) {
                        Ok(re) if !re.is_match("") => {
                            // 自定义正则后清空原关键词预筛（成为 always_active），防止旧关键词拦截新正则
                            sd.rules.push(SecretRule {
                                re,
                                keywords: Vec::new(),
                                entropy: 0.0,
                                secret_group: 0,
                                is_generic: false,
                                whole_secret: false,
                                allowlists: Vec::new(),
                                replacement,
                            });
                        }
                        Ok(_) => {
                            log::warn!(
                                "[PrivacyFilter] Skipped overridden gitleaks rule {} matching empty text",
                                entry.id
                            );
                        }
                        Err(e) => {
                            log::warn!(
                                "[PrivacyFilter] Skipped invalid overridden gitleaks rule {}: {e}",
                                entry.id
                            );
                        }
                    }
                } else {
                    sd.rules.push(SecretRule {
                        re: entry.re.clone(),
                        keywords: entry.keywords.clone(),
                        entropy: entry.entropy,
                        secret_group: entry.secret_group,
                        is_generic: entry.is_generic,
                        whole_secret: entry.whole_secret,
                        allowlists: entry.allowlists.clone(),
                        replacement,
                    });
                }
            }
        }

        if sd.context_secret.enabled {
            if let Some(rep) = sd.context_secret.replacement.clone() {
                sd.push_custom_replacement(&rep);
            }
        }
        if sd.high_entropy.enabled {
            if let Some(rep) = sd.high_entropy.replacement.clone() {
                sd.push_custom_replacement(&rep);
            }
        }
        for rep in &sd.custom_replacements {
            if !sd.exempt_placeholders.contains(rep) {
                sd.exempt_placeholders.push(rep.clone());
            }
        }

        sd.gate = KeywordGate::build(&sd.rules);
        sd
    }

    fn push_custom_replacement(&mut self, rep: &str) {
        if !self
            .custom_replacements
            .iter()
            .any(|existing| existing == rep)
        {
            self.custom_replacements.push(rep.to_string());
        }
    }

    pub(super) fn stats(&self) -> (usize, usize) {
        (self.rules.len(), self.skipped)
    }

    /// gitleaks 规则缺失时的兜底规则
    fn load_builtin(&mut self) {
        let builtin: &[(&str, &[&str])] = &[
            (r"sk-(?:proj-)?[A-Za-z0-9_-]{20,}", &["sk-"]),
            (r"AKIA[0-9A-Z]{16}", &["akia"]),
            (
                r"gh[pousr]_[A-Za-z0-9]{36,}",
                &["ghp_", "gho_", "ghu_", "ghs_", "ghr_"],
            ),
            (r"AIza[0-9A-Za-z_-]{35}", &["aiza"]),
            (r"xox[baprs]-[0-9A-Za-z-]{10,}", &["xox"]),
            (
                r"eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}",
                &["eyj"],
            ),
            (r"-----BEGIN[A-Z ]*PRIVATE KEY-----", &["private key"]),
        ];
        for (pat, kws) in builtin {
            self.rules.push(SecretRule {
                re: Regex::new(pat).unwrap(),
                keywords: kws.iter().map(|k| k.to_string()).collect(),
                entropy: 0.0,
                secret_group: 0,
                is_generic: false,
                whole_secret: false,
                allowlists: Vec::new(),
                replacement: None,
            });
        }
    }

    pub(super) fn detect(&self, text: &str) -> Vec<Span<'_>> {
        self.detect_with_active(text, &self.gate.active_rules(&self.rules, text))
    }

    /// 旧版预筛：整体小写后逐条 contains。只用于对拍测试，证明自动机预筛与它等价。
    #[cfg(test)]
    pub(super) fn active_rules_naive(&self, text: &str) -> Vec<bool> {
        let low = text.to_lowercase();
        self.rules
            .iter()
            .map(|r| r.keywords.is_empty() || r.keywords.iter().any(|k| low.contains(k.as_str())))
            .collect()
    }

    /// 旧版预筛下的 Route 1–3 原始命中（测试用：和 [`Self::detect`] 逐个区间对拍）
    #[cfg(test)]
    pub(super) fn detect_naive(&self, text: &str) -> Vec<Span<'_>> {
        self.detect_with_active(text, &self.active_rules_naive(text))
    }

    /// 去掉自动机，强制走构建失败时的回退路径（测试用）
    #[cfg(test)]
    pub(super) fn without_automaton(mut self) -> Self {
        self.gate.automaton = None;
        self
    }

    #[cfg(test)]
    pub(super) fn active_rules(&self, text: &str) -> Vec<bool> {
        self.gate.active_rules(&self.rules, text)
    }

    /// 全部规则的小写关键词（测试用：拿来构造对拍语料）
    #[cfg(test)]
    pub(super) fn all_keywords(&self) -> Vec<String> {
        let mut all: Vec<String> = self.rules.iter().flat_map(|r| r.keywords.clone()).collect();
        all.sort();
        all.dedup();
        all
    }

    fn is_exempt_custom_placeholder(&self, value: &str) -> bool {
        Placeholders::all_custom_defaults().contains(&value)
            || self.exempt_placeholders.iter().any(|p| p == value)
    }

    fn detect_with_active<'a>(&'a self, text: &str, active: &[bool]) -> Vec<Span<'a>> {
        let mut spans = Vec::new();
        let push =
            |spans: &mut Vec<Span<'a>>, start: usize, end: usize, custom_rep: Option<&'a str>| {
                if start >= end {
                    return;
                }
                let replacement = match custom_rep {
                    Some(rep) => Replacement::Custom(rep),
                    None => Replacement::Kind(Kind::Secret),
                };
                if let Some(rep) = custom_rep {
                    if is_already_replaced(text, start, end, rep) {
                        return;
                    }
                }
                spans.push(Span {
                    start,
                    end,
                    replacement,
                    origin: SpanOrigin::Builtin,
                });
            };

        // Route 1: gitleaks 规则，关键词预筛 —— 只对命中关键词的规则跑正则
        for (r, _) in self.rules.iter().zip(active).filter(|(_, &on)| on) {
            let rep = r.replacement.as_deref();
            for caps in r.re.captures_iter(text) {
                let whole = caps.get(0).unwrap();
                let m = if r.whole_secret {
                    whole
                } else if r.secret_group > 0 {
                    let Some(secret) = caps.get(r.secret_group) else {
                        continue;
                    };
                    secret
                } else {
                    caps.iter()
                        .skip(1)
                        .flatten()
                        .find(|m| !m.is_empty())
                        .unwrap_or(whole)
                };
                let (s, e) = (m.start(), m.end());
                if s >= e {
                    continue;
                }
                let cand = m.as_str();
                if r.allowlists.iter().any(|a| a.allows(text, whole, m)) {
                    continue;
                }
                if r.entropy > 0.0 && !entropy_at_least(cand, r.entropy) {
                    continue; // 复刻 gitleaks 的熵阈值
                }
                // 专用规则已识别凭证格式，不能再把 webhook URL、hex 或 UUID 密钥当误报。
                if (r.is_generic
                    && (looks_like_url_match(whole.as_str())
                        || is_hex_hash(cand)
                        || is_uuid(cand)
                        || is_business_id_assignment(whole.as_str())
                        || cand.contains(',')))
                    || is_template_var(cand)
                    || is_likely_placeholder(cand)
                {
                    continue;
                }
                push(&mut spans, s, e, rep);
            }
        }

        // Route 2: 上下文口令，只脱 value（默认第 2 个分组）
        if self.context_secret.enabled {
            let rep = self.context_secret.replacement.as_deref();
            if let Some(re) = &self.context_secret.custom_regex {
                for caps in re.captures_iter(text) {
                    let whole = caps.get(0).unwrap();
                    let m = if caps.len() > 2 {
                        caps.get(2)
                            .filter(|m| !m.is_empty())
                            .or_else(|| caps.iter().skip(1).flatten().find(|m| !m.is_empty()))
                            .unwrap_or(whole)
                    } else {
                        caps.iter()
                            .skip(1)
                            .flatten()
                            .find(|m| !m.is_empty())
                            .unwrap_or(whole)
                    };
                    let value = m.as_str();
                    if is_template_var(value)
                        || is_context_placeholder(value)
                        || self.is_exempt_custom_placeholder(value)
                    {
                        continue;
                    }
                    push(&mut spans, m.start(), m.end(), rep);
                }
            } else {
                for caps in RE_CONTEXT_SECRET.captures_iter(text) {
                    let Some(m) = caps.get(2) else { continue };
                    let value = m.as_str();
                    if is_template_var(value)
                        || is_context_placeholder(value)
                        || self.is_exempt_custom_placeholder(value)
                    {
                        continue;
                    }
                    push(&mut spans, m.start(), m.end(), rep);
                }
            }
        }

        // Route 3: 高熵兜底
        if self.high_entropy.enabled {
            let rep = self.high_entropy.replacement.as_deref();
            if let Some(re) = &self.high_entropy.custom_regex {
                for caps in re.captures_iter(text) {
                    let whole = caps.get(0).unwrap();
                    let m = caps.get(1).filter(|m| !m.is_empty()).unwrap_or(whole);
                    let cand = m.as_str();
                    if is_template_var(cand)
                        || is_hex_hash(cand)
                        || is_uuid(cand)
                        || is_business_id_assignment(whole.as_str())
                        || self.is_exempt_custom_placeholder(cand)
                    {
                        continue;
                    }
                    push(&mut spans, m.start(), m.end(), rep);
                }
            } else {
                for caps in RE_ENTROPY_TOKEN.captures_iter(text) {
                    let whole = caps.get(0).unwrap();
                    let m = caps.get(1).unwrap();
                    let (s, e) = (m.start(), m.end());
                    let cand = m.as_str();
                    let context = secret_context(text, s, e);
                    // 强上下文（Bearer / token= 等）凌驾于路径检查，避免 Bearer abc/xyz== 被误放
                    // 边界从 name= 之前检查，避免将赋值号当成路径；替换范围仍只包含 value。
                    if context != ContextStrength::Strong
                        && is_on_path_or_url_boundary(text, whole.start(), e)
                    {
                        continue;
                    }
                    if is_template_var(cand)
                        || is_hex_hash(cand)
                        || is_uuid(cand)
                        || is_business_id_assignment(whole.as_str())
                        || self.is_exempt_custom_placeholder(cand)
                    {
                        continue;
                    }
                    let threshold = if context != ContextStrength::None {
                        ENTROPY_MIN
                    } else {
                        ENTROPY_MIN_STRICT
                    };
                    if entropy_at_least(cand, threshold) {
                        push(&mut spans, s, e, rep);
                    }
                }
            }
        }
        spans
    }
}

/// 回溯起点：往前退 `n` 字节后再前移到字符边界，保证切片合法
pub(super) fn lookback_start(text: &str, start: usize, n: usize) -> usize {
    let mut lo = start.saturating_sub(n);
    while !text.is_char_boundary(lo) {
        lo += 1;
    }
    lo
}

/// 命中含 URL，或以 host.tld: 开头
fn looks_like_url_match(s: &str) -> bool {
    s.contains("://") || RE_HOST_PORT_PREFIX.is_match(s)
}

fn is_likely_placeholder(s: &str) -> bool {
    let upper = s.to_uppercase();
    COMMON_PLACEHOLDERS.iter().any(|p| upper.contains(p))
}

/// 上下文口令的 value 是否只是占位。先去掉两端标点，让 `string,` / `&str` / `string[]` 也能对上词表。
fn is_context_placeholder(value: &str) -> bool {
    let word = value.trim_matches(|c: char| !c.is_alphanumeric());
    if word.is_empty() {
        return value.chars().all(|c| MASK_CHARS.contains(&c));
    }
    CONTEXT_VALUE_PLACEHOLDERS
        .iter()
        .any(|p| word.eq_ignore_ascii_case(p))
        || is_likely_placeholder(value)
}

/// [start, end) 是否处于路径 / URL / 哈希等「非密钥」上下文
fn is_on_path_or_url_boundary(text: &str, start: usize, end: usize) -> bool {
    let b = text.as_bytes();
    if text[start..end].contains(PATH_INTERNAL_CHARS) {
        return true;
    }
    if start > 0 && PATH_BOUNDARY_CHARS.contains(&b[start - 1]) {
        return true;
    }
    if end < b.len() && PATH_BOUNDARY_CHARS.contains(&b[end]) {
        return true;
    }
    let look = &text[lookback_start(text, start, 8)..start];
    URL_PREFIXES.iter().any(|p| look.contains(p))
}

#[derive(Debug, PartialEq, Eq)]
enum ContextStrength {
    None,
    Weak,
    Strong,
}

/// One context scan supplies both the entropy threshold and path exemption.
fn secret_context(text: &str, start: usize, end: usize) -> ContextStrength {
    let lo = lookback_start(text, start, CONTEXT_LOOKBACK);
    if RE_AUTH_HEADER_PREFIX.is_match(&text[lo..start]) {
        return ContextStrength::Strong;
    }
    let region = &text[lo..end];
    let Some(last) = RE_SECRET_CONTEXT.find_iter(region).last() else {
        return ContextStrength::None;
    };
    let cand_start = start - lo;
    if last.end() > cand_start
        || region.as_bytes()[last.end()..cand_start]
            .iter()
            .all(|c| ASSIGNMENT_CHARS.contains(c))
    {
        ContextStrength::Strong
    } else {
        ContextStrength::Weak
    }
}

fn is_template_var(s: &str) -> bool {
    RE_TEMPLATE_VAR.is_match(s)
}

/// md5(32) / sha1(40) / sha256(64) 长度的纯 hex 串
fn is_hex_hash(s: &str) -> bool {
    matches!(s.len(), 32 | 40 | 64) && s.bytes().all(|c| c.is_ascii_hexdigit())
}

fn is_uuid(s: &str) -> bool {
    RE_UUID.is_match(s)
}

/// `=` 左边的变量名以业务 ID 后缀结尾（_id / _uuid / _no ...）。
/// 变量名同时含凭证语义词时仍按密钥处理（如 AWS_ACCESS_KEY_ID）。
fn is_business_id_assignment(s: &str) -> bool {
    let Some(eq) = s.find('=') else {
        return false;
    };
    if eq == 0 {
        return false;
    }
    let name = s[..eq].to_lowercase();
    if ["key", "secret", "token", "auth", "password", "credential"]
        .iter()
        .any(|k| name.contains(k))
    {
        return false;
    }
    BENIGN_ID_SUFFIXES.iter().any(|suf| name.ends_with(suf))
}

/// Maximum byte entropy for each alphabet size, shared by all thresholds.
static MAX_ENTROPY: LazyLock<[f64; 257]> =
    LazyLock::new(|| std::array::from_fn(|n| if n == 0 { 0.0 } else { (n as f64).log2() }));

fn entropy_at_least(s: &str, threshold: f64) -> bool {
    if s.is_empty() {
        return 0.0 >= threshold;
    }
    let mut freq = [0u32; 256];
    let mut distinct = 0;
    for &c in s.as_bytes() {
        let count = &mut freq[c as usize];
        distinct += usize::from(*count == 0);
        *count += 1;
    }
    // H(X) <= log2(alphabet size): most code identifiers stop before any
    // per-frequency floating point work. Keep the original sum at the boundary.
    // Leave a rounding margin: an exactly uniform reference sum may round
    // a few ulps above log2(distinct).
    if MAX_ENTROPY[distinct] + 1e-12 < threshold {
        return false;
    }
    let n = s.len() as f64;
    let entropy: f64 = freq
        .iter()
        .filter(|&&c| c > 0)
        .map(|&c| {
            let p = f64::from(c) / n;
            -p * p.log2()
        })
        .sum();
    entropy >= threshold
}

#[cfg(test)]
mod optimization_tests {
    use super::*;

    #[test]
    fn ascii_lowercase_expansions_use_the_unicode_fallback() {
        for c in (128..=0x10ffff).filter_map(char::from_u32) {
            if c.to_lowercase().any(|lower| lower.is_ascii()) {
                assert!(matches!(c, 'K' | 'İ'), "new ASCII expansion: {c}");
            }
        }
    }

    #[test]
    fn entropy_thresholds_match_reference_including_boundaries() {
        for size in 1..=94 {
            for repetitions in [1, 2, 7] {
                let s: String = (0..size)
                    .map(|i| char::from(b'!' + i))
                    .collect::<String>()
                    .repeat(repetitions);
                let mut counts = [0usize; 256];
                for b in s.bytes() {
                    counts[b as usize] += 1;
                }
                let reference: f64 = counts
                    .into_iter()
                    .filter(|&n| n > 0)
                    .map(|n| {
                        let p = n as f64 / s.len() as f64;
                        -p * p.log2()
                    })
                    .sum();
                for threshold in [0.0, 3.0, 4.0, 4.8, 5.0, reference] {
                    assert_eq!(
                        entropy_at_least(&s, threshold),
                        reference >= threshold,
                        "size={size}, threshold={threshold}"
                    );
                }
            }
        }
    }

    #[test]
    fn context_strength_retains_weak_and_strong_cases() {
        for (prefix, expected) in [
            ("ordinary ", ContextStrength::None),
            ("token mentioned nearby ", ContextStrength::Weak),
            ("token = ", ContextStrength::Strong),
            ("Authorization: Basic ", ContextStrength::Strong),
            ("密钥 = ", ContextStrength::Strong),
        ] {
            let text = format!("{prefix}abc/DEF0123456789xyz+");
            assert_eq!(secret_context(&text, prefix.len(), text.len()), expected);
        }
    }
}
