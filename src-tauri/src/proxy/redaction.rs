//! 敏感内容替换（redaction）
//!
//! 出站请求体里的身份证号、API Key、私钥、JWT 等敏感片段先换成不透明占位符
//! `ccs-redacted-<16 位十六进制>` 再发给上游，上游原样处理（引用、改写、回显都行），
//! 回包再把占位符换回明文。
//!
//! ## 占位符
//!
//! 占位符 = `ccs-redacted-` + `sha256(进程盐 || 明文)` 前 16 位十六进制。
//! 只用字母、数字和连字符，不带 `{{ }}` / `${ }` / 引号等 shell 与模板语法：
//! 模型把占位符写进命令、文件路径、JSON/YAML 时不会被展开或当成变量。回填按
//! 大小写不敏感匹配（模型偶尔会改大小写），但要求完整前缀 + 16 位十六进制，
//! 普通文本不会被误认成占位符。
//! 同一明文在同一进程内得到同一占位符，所以：
//! - 提示词缓存在多轮之间保持命中（同一段密钥每轮都是同一个 token）；
//! - 上游能把「同一个密钥」的两次出现识别成一个东西；
//! - 进程盐让 token 不可被离线彩虹表反查，映射只存在于本进程内存里。
//!
//! 映射表有容量上限并按插入顺序淘汰：淘汰只影响回填（占位符原样返回），
//! 不会让请求出错。
//!
//! ## 回填与 JSON 转义
//!
//! 回包可能是 SSE 流，占位符会被切在两个 chunk 之间，所以回填走
//! [`TokenRestorer`] 的携带缓冲：尾部可能是半个 token 的字节先压住，凑齐再换。
//! 占位符在 JSON 字符串里出现时（上游引用了它），明文要按 JSON 字符串规则转义
//! 再拼回去，否则多行私钥会把回包 JSON 撑坏。

use futures::StreamExt;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, RwLock};

/// 占位符前缀（同时也是回填时的快速探测串）。
pub const TOKEN_PREFIX: &str = "ccs-redacted-";
/// 占位符里的十六进制位数。
const TOKEN_HEX_LEN: usize = 16;
/// 占位符总长度。
const TOKEN_LEN: usize = TOKEN_PREFIX.len() + TOKEN_HEX_LEN;
/// 完整占位符：前缀 + 16 位十六进制。大小写不敏感，模型改大小写也能回填。
static RE_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)ccs-redacted-[0-9a-f]{16}").expect("valid token regex"));
/// 占位符前缀（用于流式尾部探测）。
static RE_TOKEN_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)ccs-redacted-").expect("valid token prefix regex"));
/// 映射表容量上限。
const MAX_ENTRIES: usize = 4096;

/// 敏感内容替换配置
///
/// 存储在 settings 表中，key = `redaction_config`。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactionConfig {
    /// 总开关（默认关闭：改的是用户自己的提示词，必须显式打开）
    #[serde(default)]
    pub enabled: bool,
    /// 身份证号（18 位，带校验位）
    #[serde(default = "default_true")]
    pub id_card: bool,
    /// 手机号（中国大陆 11 位）
    #[serde(default = "default_true")]
    pub phone: bool,
    /// 银行卡号（16–19 位，Luhn 校验）
    #[serde(default = "default_true")]
    pub bank_card: bool,
    /// 护照号（E/G 开头的中国护照）
    #[serde(default = "default_true")]
    pub passport: bool,
    /// API Key / 访问令牌（`sk-`、`ghp_`、`AKIA`、`AIza` 等前缀形态）
    #[serde(default = "default_true")]
    pub api_key: bool,
    /// 私钥块（PEM 的 `BEGIN ... PRIVATE KEY`）
    #[serde(default = "default_true")]
    pub private_key: bool,
    /// JWT
    #[serde(default = "default_true")]
    pub jwt: bool,
    /// 代码/配置里的 `password = "..."`、`api_key: "..."` 赋值
    #[serde(default = "default_true")]
    pub secret_assignment: bool,
    /// 带凭据的连接串（`postgres://user:pass@host`、`redis://:pass@host` 等）
    #[serde(default = "default_true")]
    pub connection_string: bool,
    /// 用户自定义正则：匹配到的整段替换（每条一条正则）
    #[serde(default)]
    pub custom_patterns: Vec<String>,
}

fn default_true() -> bool {
    true
}

impl Default for RedactionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            id_card: true,
            phone: true,
            bank_card: true,
            passport: true,
            api_key: true,
            private_key: true,
            jwt: true,
            secret_assignment: true,
            connection_string: true,
            custom_patterns: Vec::new(),
        }
    }
}

// ============================================================================
// 检测
// ============================================================================

static RE_ID_CARD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"[1-9][0-9]{5}(?:18|19|20)[0-9]{2}(?:0[1-9]|1[0-2])(?:0[1-9]|[12][0-9]|3[01])[0-9]{3}[0-9Xx]",
    )
    .expect("valid id-card regex")
});

static RE_API_KEY: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        // OpenAI / Anthropic / OpenRouter 一类：sk-、sk-ant-、sk-proj-、sk-or-v1-
        r"sk-[A-Za-z0-9_-]{16,}",
        // GitHub：ghp_/gho_/ghu_/ghs_/ghr_ 与细粒度 pat
        r"gh[pousr]_[A-Za-z0-9]{20,}",
        r"github_pat_[A-Za-z0-9_]{20,}",
        // AWS access key id 与临时凭据
        r"AKIA[0-9A-Z]{16}",
        r"ASIA[0-9A-Z]{16}",
        // Slack
        r"xox[abprs]-[A-Za-z0-9-]{10,}",
        // Google API key / OAuth access token
        r"AIza[0-9A-Za-z_-]{35}",
        r"ya29\.[A-Za-z0-9_-]{20,}",
        // Hugging Face
        r"hf_[A-Za-z0-9]{20,}",
        // GitLab
        r"glpat-[A-Za-z0-9_-]{20,}",
        // Stripe secret / restricted key 与 webhook 签名密钥
        r"(?:sk|rk)_(?:live|test)_[A-Za-z0-9]{16,}",
        r"whsec_[A-Za-z0-9]{16,}",
        // SendGrid
        r"SG\.[A-Za-z0-9_-]{16,}\.[A-Za-z0-9_-]{16,}",
        // npm
        r"npm_[A-Za-z0-9]{30,}",
        // PyPI
        r"pypi-[A-Za-z0-9_-]{30,}",
        // Discord bot token
        r"[MN][A-Za-z0-9]{23,}\.[A-Za-z0-9_-]{6}\.[A-Za-z0-9_-]{27,}",
        // Telegram bot token
        r"[0-9]{8,10}:AA[A-Za-z0-9_-]{30,}",
        // 阿里云 AccessKey / 腾讯云 SecretId
        r"LTAI[A-Za-z0-9]{12,}",
        r"AKID[A-Za-z0-9]{13,}",
        // 文本里内联的 Bearer 凭据
        r"[Bb]earer[ \t]+[A-Za-z0-9._-]{20,}",
    ]
    .iter()
    .map(|pattern| Regex::new(pattern).expect("valid api-key regex"))
    .collect()
});

/// 中国大陆手机号：1[3-9] 开头 11 位，允许 +86 / 86 前缀与空格、连字符分隔。
static RE_PHONE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:\+?86[- ]?)?1[3-9][0-9][- ]?[0-9]{4}[- ]?[0-9]{4}").expect("valid phone regex")
});

/// 银行卡号：16–19 位连续数字，Luhn 校验后再替换。
static RE_BANK_CARD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[1-9][0-9]{15,18}").expect("valid bank-card regex"));

/// 中国护照：E/G 开头 + 8 位数字。
static RE_PASSPORT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[EG][0-9]{8}").expect("valid passport regex"));

/// 带凭据的连接串：`scheme://user:password@host`，只替换密码段。
static RE_CONNECTION_STRING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:postgres(?:ql)?|mysql|mariadb|mongodb(?:\+srv)?|redis|rediss|amqp|amqps|mssql|clickhouse|jdbc:[a-z]+)://[^:\s/@]+:([^@\s/]+)@",
    )
    .expect("valid connection-string regex")
});

static RE_PRIVATE_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----[\s\S]*?-----END (?:[A-Z0-9]+ )*PRIVATE KEY-----",
    )
    .expect("valid private-key regex")
});

static RE_JWT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}")
        .expect("valid jwt regex")
});

static RE_SECRET_ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)\b(?:api[_-]?key|apikey|secret[_-]?key|access[_-]?key|client[_-]?secret|auth[_-]?token|access[_-]?token|refresh[_-]?token|password|passwd|pwd|token)\b\s*[:=]\s*["']?([A-Za-z0-9_\-+/=.]{12,})"#,
    )
    .expect("valid secret-assignment regex")
});

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Span {
    start: usize,
    end: usize,
}

/// 把请求体里所有字符串值中的敏感片段替换成占位符，返回替换次数。
///
/// `model` 字段不扫：模型名按 Config 里的映射走，改它只会把请求发错地方。
pub fn redact_json_strings(body: &mut Value, config: &RedactionConfig) -> usize {
    if !config.enabled {
        return 0;
    }
    redact_value(body, config, true)
}

fn redact_value(value: &mut Value, config: &RedactionConfig, is_root: bool) -> usize {
    match value {
        Value::Object(map) => map
            .iter_mut()
            .map(|(key, child)| {
                if is_root && key == "model" {
                    0
                } else {
                    redact_value(child, config, false)
                }
            })
            .sum(),
        Value::Array(items) => items
            .iter_mut()
            .map(|child| redact_value(child, config, false))
            .sum(),
        Value::String(text) => redact_string(text, config),
        _ => 0,
    }
}

fn redact_string(text: &mut String, config: &RedactionConfig) -> usize {
    // data URL 是二进制载荷的 base64，里面不会真的藏着身份证号，扫它只是白烧 CPU。
    if text.starts_with("data:") {
        return 0;
    }
    // 自定义正则可能匹配任意文本（包括纯中文），有自定义规则时不能走前置筛选。
    let has_custom = config
        .custom_patterns
        .iter()
        .any(|pattern| !pattern.trim().is_empty());
    if !has_custom && (text.len() < 8 || !might_contain_secret(text)) {
        return 0;
    }

    let mut spans = Vec::new();
    if config.id_card {
        collect_id_cards(text, &mut spans);
    }
    if config.phone {
        collect_phones(text, &mut spans);
    }
    if config.bank_card {
        collect_bank_cards(text, &mut spans);
    }
    if config.passport {
        collect_matches(&RE_PASSPORT, text, Boundary::WordLike, &mut spans);
    }
    if config.api_key {
        collect_api_keys(text, &mut spans);
    }
    if config.private_key {
        collect_matches(&RE_PRIVATE_KEY, text, Boundary::Any, &mut spans);
    }
    if config.jwt {
        collect_matches(&RE_JWT, text, Boundary::WordLike, &mut spans);
    }
    if config.secret_assignment {
        collect_secret_assignments(text, &mut spans);
    }
    if config.connection_string {
        collect_connection_passwords(text, &mut spans);
    }
    collect_custom_patterns(text, &config.custom_patterns, &mut spans);

    let merged = merge_spans(spans);
    if merged.is_empty() {
        return 0;
    }

    let mut output = String::with_capacity(text.len() + merged.len() * TOKEN_LEN);
    let mut cursor = 0;
    for span in &merged {
        output.push_str(&text[cursor..span.start]);
        output.push_str(&token_for(&text[span.start..span.end]));
        cursor = span.end;
    }
    output.push_str(&text[cursor..]);
    let replaced = merged.len();
    *text = output;
    replaced
}

/// 便宜的前置筛选，避免在每个普通字符串上跑全部正则。
///
/// 这里只能放宽不能收窄：漏掉一个字符类别就会让整类密钥漏检（`ghp_aaa…`
/// 全是字母、`xoxb-` 全是小写字母）。按「各类规则的首字符」列出来即可。
fn might_contain_secret(text: &str) -> bool {
    text.bytes().any(|byte| {
        byte.is_ascii_digit()
            || matches!(
                byte,
                b'a'..=b'z'
                    | b'A'..=b'Z'
                    | b'-'
                    | b'_'
                    | b'.'
                    | b'='
                    | b':'
                    | b'/'
                    | b'+'
                    | b'"'
                    | b'\''
            )
    }) || text.contains('：')
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Boundary {
    /// 不额外要求边界（PEM 块自带前后缀）。
    Any,
    /// 前后不能是字母数字，也不能是 `-` `_` `.`（`task-xxx` 里的 `sk-` 不算 key）。
    WordLike,
}

fn collect_matches(regex: &Regex, text: &str, boundary: Boundary, spans: &mut Vec<Span>) {
    for matched in regex.find_iter(text) {
        if boundary == Boundary::WordLike
            && !has_word_boundary(text, matched.start(), matched.end())
        {
            continue;
        }
        spans.push(Span {
            start: matched.start(),
            end: matched.end(),
        });
    }
}

fn has_word_boundary(text: &str, start: usize, end: usize) -> bool {
    let before_ok = text[..start]
        .chars()
        .next_back()
        .is_none_or(|c| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.')));
    let after_ok = text[end..]
        .chars()
        .next()
        .is_none_or(|c| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.')));
    before_ok && after_ok
}

fn collect_id_cards(text: &str, spans: &mut Vec<Span>) {
    for matched in RE_ID_CARD.find_iter(text) {
        let (start, end) = (matched.start(), matched.end());
        if !has_word_boundary(text, start, end) {
            continue;
        }
        if !id_card_checksum_ok(matched.as_str()) {
            continue;
        }
        spans.push(Span { start, end });
    }
}

/// GB 11643-1999 的校验位。
fn id_card_checksum_ok(id: &str) -> bool {
    const WEIGHTS: [u32; 17] = [7, 9, 10, 5, 8, 4, 2, 1, 6, 3, 7, 9, 10, 5, 8, 4, 2];
    const CHECK: [u8; 11] = [
        b'1', b'0', b'X', b'9', b'8', b'7', b'6', b'5', b'4', b'3', b'2',
    ];

    let bytes = id.as_bytes();
    if bytes.len() != 18 {
        return false;
    }
    let mut sum = 0u32;
    for (index, weight) in WEIGHTS.iter().enumerate() {
        let digit = bytes[index].wrapping_sub(b'0');
        if digit > 9 {
            return false;
        }
        sum += u32::from(digit) * weight;
    }
    CHECK[(sum % 11) as usize] == bytes[17].to_ascii_uppercase()
}

fn collect_phones(text: &str, spans: &mut Vec<Span>) {
    for matched in RE_PHONE.find_iter(text) {
        // 手机号前后不能还是数字/字母：避免把更长的数字串切一段出来。
        if !has_word_boundary(text, matched.start(), matched.end()) {
            continue;
        }
        spans.push(Span {
            start: matched.start(),
            end: matched.end(),
        });
    }
}

fn collect_bank_cards(text: &str, spans: &mut Vec<Span>) {
    for matched in RE_BANK_CARD.find_iter(text) {
        if !has_word_boundary(text, matched.start(), matched.end()) {
            continue;
        }
        if !luhn_ok(matched.as_str()) {
            continue;
        }
        spans.push(Span {
            start: matched.start(),
            end: matched.end(),
        });
    }
}

/// 银行卡 Luhn 校验；纯 16 位以上的数字串大多过不了，能挡掉订单号/时间戳。
fn luhn_ok(digits: &str) -> bool {
    let mut sum = 0u32;
    let mut double = false;
    for byte in digits.bytes().rev() {
        let mut digit = u32::from(byte.wrapping_sub(b'0'));
        if digit > 9 {
            return false;
        }
        if double {
            digit *= 2;
            if digit > 9 {
                digit -= 9;
            }
        }
        sum += digit;
        double = !double;
    }
    sum % 10 == 0
}

fn collect_connection_passwords(text: &str, spans: &mut Vec<Span>) {
    for captures in RE_CONNECTION_STRING.captures_iter(text) {
        let Some(password) = captures.get(1) else {
            continue;
        };
        spans.push(Span {
            start: password.start(),
            end: password.end(),
        });
    }
}

fn collect_custom_patterns(text: &str, patterns: &[String], spans: &mut Vec<Span>) {
    for pattern in patterns {
        let pattern = pattern.trim();
        if pattern.is_empty() {
            continue;
        }
        let Ok(regex) = Regex::new(pattern) else {
            // 用户写的正则不合法时跳过这一条，不影响其他类别。
            continue;
        };
        for matched in regex.find_iter(text) {
            if matched.start() == matched.end() {
                continue;
            }
            // 用户正则别把已经生成的占位符再替换一遍。
            let matched_text = matched.as_str();
            if RE_TOKEN
                .find(matched_text)
                .is_some_and(|token| token.start() == 0 && token.end() == matched_text.len())
            {
                continue;
            }
            spans.push(Span {
                start: matched.start(),
                end: matched.end(),
            });
        }
    }
}

fn collect_api_keys(text: &str, spans: &mut Vec<Span>) {
    for regex in RE_API_KEY.iter() {
        for matched in regex.find_iter(text) {
            if !has_word_boundary(text, matched.start(), matched.end()) {
                continue;
            }
            // Bearer 只替换凭据本身，保留 `Bearer ` 前缀。
            let matched_text = matched.as_str();
            let start = if matched_text
                .get(..6)
                .is_some_and(|head| head.eq_ignore_ascii_case("bearer"))
            {
                matched_text
                    .rfind([' ', '\t'])
                    .map(|index| matched.start() + index + 1)
                    .unwrap_or(matched.start())
            } else {
                matched.start()
            };
            spans.push(Span {
                start,
                end: matched.end(),
            });
        }
    }
}

fn collect_secret_assignments(text: &str, spans: &mut Vec<Span>) {
    for captures in RE_SECRET_ASSIGNMENT.captures_iter(text) {
        let Some(value) = captures.get(1) else {
            continue;
        };
        if !looks_like_secret_value(value.as_str()) {
            continue;
        }
        spans.push(Span {
            start: value.start(),
            end: value.end(),
        });
    }
}

fn looks_like_secret_value(value: &str) -> bool {
    // 已经是我们生成的占位符（重试 / 多轮里再次看到）时不要再替换一遍。
    if RE_TOKEN
        .find(value)
        .is_some_and(|matched| matched.start() == 0 && matched.end() == value.len())
    {
        return false;
    }
    // 只认「整段就是个占位符」的写法。用 contains 会把 `trueface0123` 这种真密钥
    // 误判成占位符放过，方向正相反。
    const PLACEHOLDERS: &[&str] = &[
        "your",
        "xxx",
        "example",
        "changeme",
        "placeholder",
        "redacted",
        "null",
        "true",
        "false",
        "none",
        "todo",
        "dummy",
        "sample",
    ];
    let lowered = value.to_ascii_lowercase();
    if PLACEHOLDERS.contains(&lowered.as_str()) {
        return false;
    }
    let Some(first) = value.chars().next() else {
        return false;
    };
    if value.chars().all(|c| c == first) {
        return false;
    }

    let has_digit = value.bytes().any(|b| b.is_ascii_digit());
    let has_alpha = value.bytes().any(|b| b.is_ascii_alphabetic());
    // 够长就算（哈希、base64），否则要求字母数字混合，避开 `token: the` 这类自然语言。
    value.len() >= 32 || (has_digit && has_alpha)
}

fn merge_spans(mut spans: Vec<Span>) -> Vec<Span> {
    spans.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut merged: Vec<Span> = Vec::with_capacity(spans.len());
    for span in spans {
        match merged.last_mut() {
            Some(last) if span.start < last.end => {
                if span.end > last.end {
                    last.end = span.end;
                }
            }
            _ => merged.push(span),
        }
    }
    merged
}

// ============================================================================
// 占位符与映射表
// ============================================================================

static MAP: LazyLock<RwLock<Mapping>> = LazyLock::new(|| RwLock::new(Mapping::default()));
static SALT: LazyLock<[u8; 32]> = LazyLock::new(|| {
    // 进程盐把 token 和明文解耦：上游拿不到盐背后的映射，也无法用彩虹表反查。
    // uuid v4 自带 getrandom 随机源，两段拼成 32 字节。
    let mut salt = [0u8; 32];
    salt[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    salt[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    salt
});

#[derive(Default)]
struct Mapping {
    by_token: HashMap<String, String>,
    by_plain: HashMap<String, String>,
    order: VecDeque<String>,
}

impl Mapping {
    fn insert(&mut self, token: String, plain: String) {
        if self.by_token.contains_key(&token) {
            return;
        }
        while self.order.len() >= MAX_ENTRIES {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.by_token.remove(&oldest) {
                self.by_plain.remove(&removed);
            }
        }
        self.order.push_back(token.clone());
        self.by_plain.insert(plain.clone(), token.clone());
        self.by_token.insert(token, plain);
    }
}

/// 明文对应的占位符；同一明文在同一进程内稳定。
pub fn token_for(plain: &str) -> String {
    if let Some(existing) = MAP
        .read()
        .ok()
        .and_then(|map| map.by_plain.get(plain).cloned())
    {
        return existing;
    }

    let mut hasher = Sha256::new();
    hasher.update(SALT.as_slice());
    hasher.update(plain.as_bytes());
    let digest = format!("{:x}", hasher.finalize());
    let token = format!("{TOKEN_PREFIX}{}", &digest[..TOKEN_HEX_LEN]);

    if let Ok(mut map) = MAP.write() {
        map.insert(token.clone(), plain.to_string());
    }
    token
}

fn lookup(token: &str) -> Option<String> {
    MAP.read()
        .ok()
        .and_then(|map| map.by_token.get(&token.to_ascii_lowercase()).cloned())
}

/// 非流式回填（字节版）：非 UTF-8 的二进制体原样返回。
pub fn restore_bytes(bytes: &[u8], escape_json: bool) -> bytes::Bytes {
    match std::str::from_utf8(bytes) {
        Ok(text) if RE_TOKEN_PREFIX.is_match(text) => {
            bytes::Bytes::from(restore_text(text, escape_json))
        }
        _ => bytes::Bytes::copy_from_slice(bytes),
    }
}

// ============================================================================
// 回填
// ============================================================================

/// 非流式回填：整段文本一次性替换。
///
/// `escape_json` 为真时，明文按 JSON 字符串内容转义后再拼接——上游引用占位符时
/// 它出现在 JSON 字符串里，不转义会破坏回包。
pub fn restore_text(text: &str, escape_json: bool) -> String {
    if !RE_TOKEN_PREFIX.is_match(text) {
        return text.to_string();
    }
    let mut restorer = TokenRestorer::new(escape_json);
    let mut output = restorer.push(text.as_bytes());
    output.push_str(&restorer.finish());
    output
}

/// 字节流回填器：跨 chunk 携带半个占位符。
#[derive(Debug)]
pub struct TokenRestorer {
    pending: String,
    utf8_remainder: Vec<u8>,
    escape_json: bool,
    in_string: bool,
    expect_escape: bool,
}

impl TokenRestorer {
    pub fn new(escape_json: bool) -> Self {
        Self {
            pending: String::new(),
            utf8_remainder: Vec::new(),
            escape_json,
            in_string: false,
            expect_escape: false,
        }
    }

    /// 送入一段字节，返回可以立刻发出的文本。
    pub fn push(&mut self, bytes: &[u8]) -> String {
        crate::proxy::sse::append_utf8_safe(&mut self.pending, &mut self.utf8_remainder, bytes);

        let emit_len = self.emit_len();
        let head: String = self.pending.drain(..emit_len).collect();
        self.emit(&head)
    }

    /// 流结束：把压住的尾巴（可能是不完整的占位符）原样放出。
    pub fn finish(mut self) -> String {
        let tail = std::mem::take(&mut self.pending);
        self.emit(&tail)
    }

    /// 可以安全发出的字节数：末尾若是个没写完的占位符（或它的开头），先压住。
    fn emit_len(&self) -> usize {
        // 末尾已经是完整占位符：整段发出。否则它末尾的十六进制字符可能恰好
        // 与前缀开头相同（如 `...c`），会被下面的前缀探测误当成新占位符的开头切开。
        if RE_TOKEN
            .find_iter(&self.pending)
            .any(|matched| matched.end() == self.pending.len())
        {
            return self.pending.len();
        }

        // 末尾若是「前缀 + 不足 16 位 hex」，先压住，等下一块补齐。
        let mut last_prefix_start = None;
        for matched in RE_TOKEN_PREFIX.find_iter(&self.pending) {
            last_prefix_start = Some(matched.start());
        }
        if let Some(start) = last_prefix_start {
            if self.pending.len() - start < TOKEN_LEN {
                return start;
            }
        }

        // 结尾可能是前缀的一部分（如 `ccs-` / `ccs-redact`），跨 chunk 时会续上。
        // 只在字符边界上切，否则末尾的多字节字符会被切坏。
        let max = (TOKEN_PREFIX.len() - 1).min(self.pending.len());
        for len in (1..=max).rev() {
            let index = self.pending.len() - len;
            if !self.pending.is_char_boundary(index) {
                continue;
            }
            if TOKEN_PREFIX.as_bytes()[..len]
                .eq_ignore_ascii_case(&self.pending.as_bytes()[index..])
            {
                return index;
            }
        }
        self.pending.len()
    }

    fn emit(&mut self, text: &str) -> String {
        if !RE_TOKEN_PREFIX.is_match(text) {
            self.advance(text);
            return text.to_string();
        }

        let mut output = String::with_capacity(text.len());
        let mut cursor = 0;
        for matched in RE_TOKEN.find_iter(text) {
            let start = matched.start();
            output.push_str(&text[cursor..start]);
            self.advance(&text[cursor..start]);
            let token = matched.as_str();
            match lookup(token) {
                Some(plain) => {
                    let rendered = self.render(&plain);
                    output.push_str(&rendered);
                    self.advance(&rendered);
                }
                None => {
                    output.push_str(token);
                    self.advance(token);
                }
            }
            cursor = matched.end();
        }
        output.push_str(&text[cursor..]);
        self.advance(&text[cursor..]);
        output
    }

    fn render(&self, plain: &str) -> String {
        if self.escape_json && self.in_string {
            escape_json_string(plain)
        } else {
            plain.to_string()
        }
    }

    /// 跟踪 JSON 字符串上下文，决定回填时要不要转义。
    fn advance(&mut self, text: &str) {
        if !self.escape_json {
            return;
        }
        for byte in text.bytes() {
            if self.expect_escape {
                self.expect_escape = false;
                continue;
            }
            match byte {
                b'\\' if self.in_string => self.expect_escape = true,
                b'"' => self.in_string = !self.in_string,
                _ => {}
            }
        }
    }
}

/// 把回填器包成 stream 适配器：跨 chunk 的占位符在内部拼好，流结束时放出尾巴。
pub fn restoring_stream(
    stream: impl futures::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send + 'static,
    escape_json: bool,
) -> impl futures::Stream<Item = Result<bytes::Bytes, std::io::Error>> + Send {
    async_stream::stream! {
        let mut restorer = TokenRestorer::new(escape_json);
        let mut stream = std::pin::pin!(stream);
        while let Some(chunk) = stream.next().await {
            match chunk {
                Ok(bytes) => yield Ok(bytes::Bytes::from(restorer.push(&bytes))),
                Err(error) => {
                    yield Err(error);
                    return;
                }
            }
        }
        let tail = restorer.finish();
        if !tail.is_empty() {
            yield Ok(bytes::Bytes::from(tail));
        }
    }
}

fn escape_json_string(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            '\u{08}' => escaped.push_str("\\b"),
            '\u{0c}' => escaped.push_str("\\f"),
            c if (c as u32) < 0x20 => escaped.push_str(&format!("\\u{:04x}", c as u32)),
            c => escaped.push(c),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn enabled() -> RedactionConfig {
        RedactionConfig {
            enabled: true,
            ..RedactionConfig::default()
        }
    }

    fn redact(text: &str) -> String {
        let mut value = json!({ "text": text });
        redact_json_strings(&mut value, &enabled());
        value["text"].as_str().unwrap().to_string()
    }

    #[test]
    fn redacts_valid_id_card_and_keeps_invalid() {
        // 11010519491231002X 是公开示例里的合法号码（校验位 X）。
        let redacted = redact("身份证 11010519491231002X 请查收");
        assert!(redacted.contains(TOKEN_PREFIX));
        assert!(!redacted.contains("11010519491231002X"));

        // 校验位不对：不是身份证号，不能动。
        let untouched = redact("编号 110105194912310021 请查收");
        assert_eq!(untouched, "编号 110105194912310021 请查收");
    }

    #[test]
    fn id_card_inside_longer_digit_run_is_ignored() {
        let text = "订单 9911010519491231002X999";
        assert_eq!(redact(text), text);
    }

    #[test]
    fn redacts_phone_numbers() {
        for phone in ["13812345678", "+86 138 1234 5678", "86-139-1234-5678"] {
            let redacted = redact(&format!("联系电话 {phone}"));
            assert!(!redacted.contains("13812345678"), "leaked: {redacted}");
            assert!(!redacted.contains("139"), "leaked: {redacted}");
            assert!(redacted.contains(TOKEN_PREFIX));
        }
    }

    #[test]
    fn phone_inside_longer_digit_run_is_ignored() {
        let text = "流水号 913812345678999";
        assert_eq!(redact(text), text);
    }

    #[test]
    fn redacts_luhn_valid_bank_cards_only() {
        // 4111 1111 1111 1111 是公开的 Luhn 合法测试卡号。
        let valid = "4111111111111111";
        let redacted = redact(&format!("卡号 {valid}"));
        assert!(!redacted.contains(valid));
        assert!(redacted.contains(TOKEN_PREFIX));

        // 末位改掉后 Luhn 不成立：不是卡号，不动。
        let invalid = "4111111111111112";
        assert_eq!(
            redact(&format!("编号 {invalid}")),
            format!("编号 {invalid}")
        );
    }

    #[test]
    fn redacts_passport_numbers() {
        let redacted = redact("护照 E12345678 已上传");
        assert!(!redacted.contains("E12345678"));
        assert!(redacted.contains(TOKEN_PREFIX));

        // 不在护照形态里的 E+8 位数字串不能误伤。
        let text = "版本 E12345678X";
        assert_eq!(redact(text), text);
    }

    #[test]
    fn redacts_connection_string_password_only() {
        let redacted = redact("postgres://app:s3cretPass@db.internal:5432/app");
        assert!(!redacted.contains("s3cretPass"));
        // scheme、用户名、主机名保留，模型还能看懂这是哪个库。
        assert!(redacted.contains("postgres://app:"));
        assert!(redacted.contains("@db.internal:5432/app"));
    }

    #[test]
    fn custom_patterns_are_applied_and_invalid_ones_ignored() {
        let config = RedactionConfig {
            enabled: true,
            custom_patterns: vec![
                r"工号-\d{6}".to_string(),
                r"([unclosed".to_string(),
                "  ".to_string(),
            ],
            ..RedactionConfig::default()
        };
        let mut value = json!({ "text": "请找 工号-123456 处理" });
        let replaced = redact_json_strings(&mut value, &config);
        let text = value["text"].as_str().unwrap();

        assert_eq!(replaced, 1);
        assert!(!text.contains("工号-123456"));
        assert!(text.contains(TOKEN_PREFIX));
    }

    #[test]
    fn disabled_categories_are_not_redacted() {
        let config = RedactionConfig {
            enabled: true,
            phone: false,
            bank_card: false,
            passport: false,
            connection_string: false,
            ..RedactionConfig::default()
        };
        let text = "电话 13812345678，卡 4111111111111111，护照 E12345678";
        let mut value = json!({ "text": text });
        redact_json_strings(&mut value, &config);
        assert_eq!(value["text"], text);
    }

    #[test]
    fn redacts_api_keys() {
        for key in [
            "sk-ant-api03-abcdefghijklmnopqrstuvwxyz012345",
            "ghp_0123456789abcdefghijABCDEFGHIJ",
            "AKIAIOSFODNN7EXAMPLE",
            "AIzaSyA1234567890abcdefghijklmnopqrstuv",
            "glpat-abcdefghijklmnopqrst",
        ] {
            let redacted = redact(&format!("key={key}"));
            assert!(!redacted.contains(key), "leaked: {redacted}");
            assert!(redacted.contains(TOKEN_PREFIX));
        }
    }

    #[test]
    fn sk_prefix_inside_a_word_is_not_a_key() {
        let text = "task-abcdefghijklmnopqrstuvwxyz0123";
        assert_eq!(redact(text), text);
    }

    #[test]
    fn redacts_private_key_block() {
        let pem =
            "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END RSA PRIVATE KEY-----";
        let redacted = redact(pem);
        assert!(!redacted.contains("MIIEowIBAAKCAQEA"));
        assert_eq!(redacted.matches(TOKEN_PREFIX).count(), 1);
    }

    #[test]
    fn redacts_jwt() {
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dBjftJeZ4CVPmB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let redacted = redact(jwt);
        assert!(!redacted.contains("eyJhbGciOiJIUzI1NiJ9"));
    }

    #[test]
    fn redacts_secret_assignment_but_not_prose() {
        let redacted = redact("password = \"hunter2hunter2\"");
        assert!(!redacted.contains("hunter2hunter2"));

        // 自然语言里出现的 `token: the` 不能被当成密钥。
        let prose = "token: the quick brown fox";
        assert_eq!(redact(prose), prose);
    }

    #[test]
    fn data_urls_are_skipped() {
        let payload = format!("data:image/png;base64,{}", "sk-abcdefghijklmnopqrstuvwxyz");
        let mut value = json!({ "image": payload });
        assert_eq!(redact_json_strings(&mut value, &enabled()), 0);
    }

    #[test]
    fn model_field_is_never_redacted() {
        let mut value = json!({ "model": "sk-abcdefghijklmnopqrstuvwxyz" });
        assert_eq!(redact_json_strings(&mut value, &enabled()), 0);
    }

    #[test]
    fn master_switch_off_leaves_body_untouched() {
        let mut value = json!({ "text": "AKIAIOSFODNN7EXAMPLE" });
        assert_eq!(
            redact_json_strings(&mut value, &RedactionConfig::default()),
            0
        );
        assert_eq!(value["text"], "AKIAIOSFODNN7EXAMPLE");
    }

    #[test]
    fn token_is_stable_for_the_same_secret() {
        assert_eq!(
            token_for("sk-abcdefghijklmnop"),
            token_for("sk-abcdefghijklmnop")
        );
        assert_ne!(
            token_for("sk-abcdefghijklmnop"),
            token_for("sk-abcdefghijklmnq")
        );
    }

    #[test]
    fn restores_plain_text() {
        let token = token_for("AKIAIOSFODNN7EXAMPLE");
        let restored = restore_text(&format!("key is {token}."), false);
        assert_eq!(restored, "key is AKIAIOSFODNN7EXAMPLE.");
    }

    #[test]
    fn restores_token_split_across_chunks() {
        let token = token_for("AKIAIOSFODNN7EXAMPLE");
        let text = format!("prefix {token} suffix");
        for split in 0..=text.len() {
            let mut restorer = TokenRestorer::new(false);
            let mut output = restorer.push(&text.as_bytes()[..split]);
            output.push_str(&restorer.push(&text.as_bytes()[split..]));
            output.push_str(&restorer.finish());
            assert_eq!(
                output, "prefix AKIAIOSFODNN7EXAMPLE suffix",
                "split {split}"
            );
        }
    }

    #[test]
    fn restores_byte_by_byte_stream() {
        let token = token_for("AKIAIOSFODNN7EXAMPLE");
        let text = format!("a{token}b");
        let mut restorer = TokenRestorer::new(false);
        let mut output = String::new();
        for byte in text.as_bytes() {
            output.push_str(&restorer.push(&[*byte]));
        }
        output.push_str(&restorer.finish());
        assert_eq!(output, "aAKIAIOSFODNN7EXAMPLEb");
    }

    #[test]
    fn token_ending_like_a_prefix_start_is_not_split() {
        // 令牌末位是十六进制，可能恰好等于前缀首字符（如 `c`），不能因此把它
        // 当成下一个占位符的开头切掉。
        let token = "ccs-redacted-001122334455667c";
        MAP.write()
            .expect("map lock")
            .insert(token.to_string(), "AKIAIOSFODNN7EXAMPLE".to_string());

        let text = format!("a{token}b");
        let mut restorer = TokenRestorer::new(false);
        let mut output = String::new();
        for byte in text.as_bytes() {
            output.push_str(&restorer.push(&[*byte]));
        }
        output.push_str(&restorer.finish());
        assert_eq!(output, "aAKIAIOSFODNN7EXAMPLEb");
    }

    #[test]
    fn partial_token_at_stream_end_is_flushed_verbatim() {
        let mut restorer = TokenRestorer::new(false);
        let mut output = restorer.push(b"tail ccs-redacted-abcd");
        output.push_str(&restorer.finish());
        assert_eq!(output, "tail ccs-redacted-abcd");
    }

    #[test]
    fn unknown_token_is_left_alone() {
        let text = "ccs-redacted-0011223344556677";
        assert_eq!(restore_text(text, false), text);
    }

    #[test]
    fn token_is_shell_and_template_safe() {
        let token = token_for("AKIAIOSFODNN7EXAMPLE");
        assert!(token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'));
        assert!(token.starts_with(TOKEN_PREFIX));
        assert_eq!(token.len(), TOKEN_LEN);
    }

    #[test]
    fn restores_case_changed_token() {
        let token = token_for("AKIAIOSFODNN7EXAMPLE");
        let upper = token.to_ascii_uppercase();
        assert_eq!(
            restore_text(&format!("key {upper} end"), false),
            "key AKIAIOSFODNN7EXAMPLE end"
        );
    }

    #[test]
    fn lookalike_text_is_left_alone() {
        for text in [
            "ccs-redacted-not-hex",
            "ccs-redacted-00112233445566",
            "{{ccs_0011223344556677}}",
        ] {
            assert_eq!(restore_text(text, false), text);
        }
    }

    #[test]
    fn existing_token_is_not_redacted_again() {
        let token = token_for("AKIAIOSFODNN7EXAMPLE");
        let text = format!("password = \"{token}\"");
        assert_eq!(redact(&text), text);
    }

    #[test]
    fn custom_patterns_do_not_rematch_tokens() {
        let config = RedactionConfig {
            enabled: true,
            custom_patterns: vec![r"ccs-redacted-[0-9a-f]{16}".to_string()],
            ..RedactionConfig::default()
        };
        let text = "ccs-redacted-0011223344556677";
        let mut value = json!({ "text": text });
        assert_eq!(redact_json_strings(&mut value, &config), 0);
        assert_eq!(value["text"], text);
    }

    #[test]
    fn partial_prefix_at_stream_end_is_flushed_verbatim() {
        let mut restorer = TokenRestorer::new(false);
        let mut output = restorer.push(b"a ccs-redact");
        output.push_str(&restorer.finish());
        assert_eq!(output, "a ccs-redact");
    }

    #[test]
    fn restores_json_string_content_with_escaping() {
        let pem =
            "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END RSA PRIVATE KEY-----";
        let token = token_for(pem);
        let payload = serde_json::to_string(&json!({ "text": format!("key: {token}") })).unwrap();

        let restored = restore_text(&payload, true);

        let parsed: Value = serde_json::from_str(&restored).expect("restored JSON stays valid");
        assert_eq!(parsed["text"].as_str().unwrap(), format!("key: {pem}"));
    }

    #[test]
    fn json_tracker_survives_chunk_splits() {
        let pem =
            "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END RSA PRIVATE KEY-----";
        let token = token_for(pem);
        let payload = serde_json::to_string(&json!({ "text": format!("key: {token}") })).unwrap();

        for split in 0..=payload.len() {
            let mut restorer = TokenRestorer::new(true);
            let mut output = restorer.push(&payload.as_bytes()[..split]);
            output.push_str(&restorer.push(&payload.as_bytes()[split..]));
            output.push_str(&restorer.finish());
            let parsed: Value =
                serde_json::from_str(&output).unwrap_or_else(|e| panic!("split {split}: {e}"));
            assert_eq!(parsed["text"].as_str().unwrap(), format!("key: {pem}"));
        }
    }

    #[test]
    fn config_serde_defaults() {
        let config: RedactionConfig = serde_json::from_str("{}").unwrap();
        assert!(!config.enabled);
        assert!(config.id_card);
        assert!(config.phone);
        assert!(config.bank_card);
        assert!(config.passport);
        assert!(config.api_key);
        assert!(config.private_key);
        assert!(config.jwt);
        assert!(config.secret_assignment);
        assert!(config.connection_string);
        assert!(config.custom_patterns.is_empty());
    }
}
