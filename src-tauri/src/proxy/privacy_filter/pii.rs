//! 结构化 PII：邮箱、手机号、身份证、银行卡、IPv4
//!
//! Rust `regex` 与 Go RE2 一样不支持前后向断言，数字边界在匹配后手工校验。

use super::custom::non_empty_replacement;
use super::secrets::{lookback_start, CONTEXT_LOOKBACK};
use super::{is_already_replaced, Kind, Placeholders, Replacement, Span, SpanOrigin};
use crate::proxy::types::{PrivacyBuiltinCategory, PrivacyBuiltinOverride, PrivacyBuiltinRuleInfo};
use regex::Regex;
use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::sync::LazyLock;

pub(super) const ID_EMAIL: &str = "pii:email";
pub(super) const ID_PHONE: &str = "pii:phone";
pub(super) const ID_ID_CARD: &str = "pii:id_card";
pub(super) const ID_BANK_CARD: &str = "pii:bank_card";
pub(super) const ID_IP: &str = "pii:ip";

pub(super) const PAT_EMAIL: &str = r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}";
pub(super) const PAT_PHONE_CN: &str = r"(?:\+?86[-\s]?)?1[3-9][0-9]{9}";
pub(super) const PAT_ID_CARD: &str = r"[1-9][0-9]{16}[0-9Xx]";
pub(super) const PAT_BANK_CARD: &str = r"[0-9]{13,19}";
pub(super) const PAT_IPV4: &str =
    r"(?:(?:25[0-5]|2[0-4][0-9]|1?[0-9]?[0-9])\.){3}(?:25[0-5]|2[0-4][0-9]|1?[0-9]?[0-9])";

static RE_EMAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(PAT_EMAIL).unwrap());
static RE_PHONE_CN: LazyLock<Regex> = LazyLock::new(|| Regex::new(PAT_PHONE_CN).unwrap());
static RE_ID_CARD: LazyLock<Regex> = LazyLock::new(|| Regex::new(PAT_ID_CARD).unwrap());
static RE_BANK_CARD: LazyLock<Regex> = LazyLock::new(|| Regex::new(PAT_BANK_CARD).unwrap());
static RE_IPV4: LazyLock<Regex> = LazyLock::new(|| Regex::new(PAT_IPV4).unwrap());

/// 紧贴在数字前面、说明它是卡号的词。不含单独的 card：UI 代码里 `card.createdAt: 1700000000000` 太常见
static RE_CARD_CONTEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)卡号|银行卡|信用卡|储蓄卡|借记卡|(?:bank|credit|debit|payment)[\s_-]?card|\bcard[\s_-]?(?:no|num|number)\b",
    )
    .unwrap()
});

/// 常见卡组织的卡号前缀：(前 4 位下界, 前 4 位上界, 最短位数, 最长位数)。
/// 只收发卡量大的段位，其余卡号靠 RE_CARD_CONTEXT 兜底。
const CARD_BINS: &[(u32, u32, usize, usize)] = &[
    (4000, 4999, 16, 16), // Visa
    (2221, 2720, 16, 16), // Mastercard 2 系列
    (5100, 5599, 16, 16), // Mastercard
    (3400, 3499, 15, 15), // American Express
    (3700, 3799, 15, 15), // American Express
    (3528, 3589, 16, 19), // JCB
    (6011, 6011, 16, 19), // Discover
    (6013, 6013, 16, 19), // 中国银行
    (6200, 6299, 16, 19), // 银联
    (6440, 6599, 16, 19), // Discover
    (8100, 8199, 16, 19), // 银联
    (9555, 9559, 16, 19), // 国内银行早期自编卡号（招行 9555、工行 9558、农行 9559）
];

/// 远程命令前缀。user@host 出现在这些命令上下文里通常是 SSH 目标，不是邮箱。
const SSH_COMMANDS: &[&str] = &[
    "ssh ",
    "scp ",
    "rsync ",
    "sftp ",
    "ssh-copy-id ",
    "ssh-keygen ",
];

pub(super) fn builtin_catalog_entries() -> Vec<PrivacyBuiltinRuleInfo> {
    vec![
        PrivacyBuiltinRuleInfo {
            id: ID_EMAIL.to_string(),
            category: PrivacyBuiltinCategory::Pii,
            name: "Email".to_string(),
            description: "Email addresses (skips SSH/git remote targets)".to_string(),
            default_pattern: PAT_EMAIL.to_string(),
            keywords: Vec::new(),
            placeholder_kind: "email".to_string(),
        },
        PrivacyBuiltinRuleInfo {
            id: ID_PHONE.to_string(),
            category: PrivacyBuiltinCategory::Pii,
            name: "Phone Number".to_string(),
            description: "Chinese mainland mobile phone numbers".to_string(),
            default_pattern: PAT_PHONE_CN.to_string(),
            keywords: Vec::new(),
            placeholder_kind: "phone".to_string(),
        },
        PrivacyBuiltinRuleInfo {
            id: ID_ID_CARD.to_string(),
            category: PrivacyBuiltinCategory::Pii,
            name: "ID Card".to_string(),
            description: "18-digit resident ID card numbers".to_string(),
            default_pattern: PAT_ID_CARD.to_string(),
            keywords: Vec::new(),
            placeholder_kind: "idCard".to_string(),
        },
        PrivacyBuiltinRuleInfo {
            id: ID_BANK_CARD.to_string(),
            category: PrivacyBuiltinCategory::Pii,
            name: "Bank Card".to_string(),
            description: "Bank card numbers (Luhn + BIN or card context)".to_string(),
            default_pattern: PAT_BANK_CARD.to_string(),
            keywords: Vec::new(),
            placeholder_kind: "bankCard".to_string(),
        },
        PrivacyBuiltinRuleInfo {
            id: ID_IP.to_string(),
            category: PrivacyBuiltinCategory::Pii,
            name: "IPv4 Address".to_string(),
            description: "IPv4 addresses (skips loopback, unspecified, broadcast)".to_string(),
            default_pattern: PAT_IPV4.to_string(),
            keywords: Vec::new(),
            placeholder_kind: "ip".to_string(),
        },
    ]
}

pub(super) fn default_pattern_for(id: &str) -> Option<&'static str> {
    match id {
        ID_EMAIL => Some(PAT_EMAIL),
        ID_PHONE => Some(PAT_PHONE_CN),
        ID_ID_CARD => Some(PAT_ID_CARD),
        ID_BANK_CARD => Some(PAT_BANK_CARD),
        ID_IP => Some(PAT_IPV4),
        _ => None,
    }
}

struct PiiRuleConfig {
    enabled: bool,
    custom_regex: Option<Regex>,
    replacement: Option<String>,
}

impl PiiRuleConfig {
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
                                "[PrivacyFilter] Skipped overridden PII rule {id} matching empty text"
                            );
                            enabled = false;
                            None
                        }
                        Err(e) => {
                            log::warn!(
                                "[PrivacyFilter] Skipped invalid overridden PII rule {id}: {e}"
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

pub(super) struct PiiDetector {
    email: PiiRuleConfig,
    phone: PiiRuleConfig,
    id_card: PiiRuleConfig,
    bank_card: PiiRuleConfig,
    ip: PiiRuleConfig,
    custom_replacements: Vec<String>,
}

impl Default for PiiDetector {
    fn default() -> Self {
        Self::from_overrides(&BTreeMap::new())
    }
}

impl PiiDetector {
    pub(super) fn from_overrides(overrides: &BTreeMap<String, PrivacyBuiltinOverride>) -> Self {
        let email = PiiRuleConfig::from_override(ID_EMAIL, PAT_EMAIL, overrides.get(ID_EMAIL));
        let phone = PiiRuleConfig::from_override(ID_PHONE, PAT_PHONE_CN, overrides.get(ID_PHONE));
        let id_card =
            PiiRuleConfig::from_override(ID_ID_CARD, PAT_ID_CARD, overrides.get(ID_ID_CARD));
        let bank_card =
            PiiRuleConfig::from_override(ID_BANK_CARD, PAT_BANK_CARD, overrides.get(ID_BANK_CARD));
        let ip = PiiRuleConfig::from_override(ID_IP, PAT_IPV4, overrides.get(ID_IP));

        let mut custom_replacements = Vec::new();
        for rule in [&email, &phone, &id_card, &bank_card, &ip] {
            if !rule.enabled {
                continue;
            }
            if let Some(ref rep) = rule.replacement {
                if !custom_replacements.contains(rep) {
                    custom_replacements.push(rep.clone());
                }
            }
        }

        Self {
            email,
            phone,
            id_card,
            bank_card,
            ip,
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
        let b = text.as_bytes();
        let mut spans = Vec::new();

        let push = |spans: &mut Vec<Span<'a>>,
                    start: usize,
                    end: usize,
                    kind: Kind,
                    custom_rep: Option<&'a str>| {
            if start >= end {
                return;
            }
            let replacement = match custom_rep {
                Some(rep) => Replacement::Custom(rep),
                None => Replacement::Kind(kind),
            };
            if custom_rep.is_some()
                && is_already_replaced(text, start, end, replacement.resolve(placeholders))
            {
                return;
            }
            spans.push(Span {
                start,
                end,
                replacement,
                origin: SpanOrigin::Builtin,
            });
        };

        // Email
        if self.email.enabled {
            let rep = self.email.replacement.as_deref();
            if let Some(re) = &self.email.custom_regex {
                for caps in re.captures_iter(text) {
                    let (s, e) = extract_custom_regex_match(&caps);
                    push(&mut spans, s, e, Kind::Email, rep);
                }
            } else if b.contains(&b'@') {
                for m in RE_EMAIL.find_iter(text) {
                    let (s, e) = (m.start(), m.end());
                    // SSH 风格 URL：user@host:path —— 紧接 ":" + 非空白字符 → 视作 git@ URL
                    if e + 1 < b.len() && b[e] == b':' && b[e + 1] != b' ' && b[e + 1] != b'\t' {
                        continue;
                    }
                    if is_in_ssh_command_context(text, s) {
                        continue;
                    }
                    push(&mut spans, s, e, Kind::Email, rep);
                }
            }
        }

        let has_digit = b.iter().any(u8::is_ascii_digit);

        // Phone
        if self.phone.enabled {
            let rep = self.phone.replacement.as_deref();
            if let Some(re) = &self.phone.custom_regex {
                for caps in re.captures_iter(text) {
                    let (s, e) = extract_custom_regex_match(&caps);
                    if digit_bounded_if_digit(b, s, e) {
                        push(&mut spans, s, e, Kind::Phone, rep);
                    }
                }
            } else if has_digit {
                for m in RE_PHONE_CN.find_iter(text) {
                    if digit_bounded(b, m.start(), m.end()) {
                        push(&mut spans, m.start(), m.end(), Kind::Phone, rep);
                    }
                }
            }
        }

        // ID Card
        if self.id_card.enabled {
            let rep = self.id_card.replacement.as_deref();
            if let Some(re) = &self.id_card.custom_regex {
                for caps in re.captures_iter(text) {
                    let (s, e) = extract_custom_regex_match(&caps);
                    if digit_bounded_if_digit(b, s, e) {
                        push(&mut spans, s, e, Kind::IdCard, rep);
                    }
                }
            } else if has_digit {
                for m in RE_ID_CARD.find_iter(text) {
                    if digit_bounded(b, m.start(), m.end()) {
                        push(&mut spans, m.start(), m.end(), Kind::IdCard, rep);
                    }
                }
            }
        }

        // IPv4
        if self.ip.enabled {
            let rep = self.ip.replacement.as_deref();
            if let Some(re) = &self.ip.custom_regex {
                for caps in re.captures_iter(text) {
                    let (s, e) = extract_custom_regex_match(&caps);
                    if ip_bounded_if_digit(b, s, e)
                        && text
                            .get(s..e)
                            .is_some_and(|slice| !is_non_identifying_ip(slice))
                    {
                        push(&mut spans, s, e, Kind::Ip, rep);
                    }
                }
            } else if has_digit && b.contains(&b'.') {
                for m in RE_IPV4.find_iter(text) {
                    if ip_bounded(b, m.start(), m.end()) && !is_non_identifying_ip(m.as_str()) {
                        push(&mut spans, m.start(), m.end(), Kind::Ip, rep);
                    }
                }
            }
        }

        // Bank Card
        if self.bank_card.enabled {
            let rep = self.bank_card.replacement.as_deref();
            if let Some(re) = &self.bank_card.custom_regex {
                // 用户自定义了银行卡正则时，不再套用纯数字 Luhn / BIN 校验，以便匹配带连字符等格式
                for caps in re.captures_iter(text) {
                    let (s, e) = extract_custom_regex_match(&caps);
                    push(&mut spans, s, e, Kind::BankCard, rep);
                }
            } else if has_digit {
                for m in RE_BANK_CARD.find_iter(text) {
                    if digit_bounded(b, m.start(), m.end())
                        && is_bank_card(text, m.start(), m.as_str())
                    {
                        push(&mut spans, m.start(), m.end(), Kind::BankCard, rep);
                    }
                }
            }
        }

        spans
    }
}

/// 兼容默认无覆盖检测（供单元测试使用）
#[cfg(test)]
pub(super) fn detect(text: &str) -> Vec<Span<'static>> {
    static DEFAULT: LazyLock<PiiDetector> = LazyLock::new(PiiDetector::default);
    DEFAULT.detect(text, &super::PLACEHOLDERS_ZH)
}

/// 自定义正则匹配区间：有非空捕获组时取第一个非空捕获组，否则取整段匹配
fn extract_custom_regex_match(caps: &regex::Captures<'_>) -> (usize, usize) {
    let whole = caps.get(0).unwrap();
    let m = caps
        .iter()
        .skip(1)
        .flatten()
        .find(|m| !m.is_empty())
        .unwrap_or(whole);
    (m.start(), m.end())
}

/// email 命中所在行（行首到命中起点）是否出现 ssh/scp/rsync 等命令前缀
fn is_in_ssh_command_context(text: &str, email_start: usize) -> bool {
    let line_start = text[..email_start].rfind('\n').map_or(0, |i| i + 1);
    let line = &text[line_start..email_start];
    SSH_COMMANDS.iter().any(|cmd| line.contains(cmd))
}

/// 匹配两侧不是数字
fn digit_bounded(b: &[u8], start: usize, end: usize) -> bool {
    !(start > 0 && b[start - 1].is_ascii_digit() || end < b.len() && b[end].is_ascii_digit())
}

/// 自定义正则的数字边界：仅当命中边界字节本身是 ASCII 数字时才检查外侧相邻字节
fn digit_bounded_if_digit(b: &[u8], start: usize, end: usize) -> bool {
    if start >= end || end > b.len() {
        return false;
    }
    !(start > 0 && b[start].is_ascii_digit() && b[start - 1].is_ascii_digit()
        || end < b.len() && b[end - 1].is_ascii_digit() && b[end].is_ascii_digit())
}

/// 匹配两侧不是数字或点
fn ip_bounded(b: &[u8], start: usize, end: usize) -> bool {
    let bad = |c: u8| c.is_ascii_digit() || c == b'.';
    !(start > 0 && bad(b[start - 1]) || end < b.len() && bad(b[end]))
}

/// 自定义 IP 正则边界：仅当命中边界字节本身是 ASCII 数字时才检查外侧相邻数字或点
fn ip_bounded_if_digit(b: &[u8], start: usize, end: usize) -> bool {
    if start >= end || end > b.len() {
        return false;
    }
    let bad = |c: u8| c.is_ascii_digit() || c == b'.';
    !(start > 0 && b[start].is_ascii_digit() && bad(b[start - 1])
        || end < b.len() && b[end - 1].is_ascii_digit() && bad(b[end]))
}

/// 回环 / 未指定 / 广播地址不指向具体主机，本地开发时随处可见，不算个人信息
fn is_non_identifying_ip(ip: &str) -> bool {
    ip.parse::<Ipv4Addr>()
        .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified() || ip.is_broadcast())
}

/// Luhn 校验，过滤掉「长得像卡号的普通数字串」
fn luhn_valid(num: &str) -> bool {
    if num.is_empty() || !num.bytes().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let mut sum = 0;
    let mut double = false;
    for c in num.bytes().rev() {
        let mut d = u32::from(c - b'0');
        if double {
            d *= 2;
            if d > 9 {
                d -= 9;
            }
        }
        sum += d;
        double = !double;
    }
    sum % 10 == 0
}

/// 前缀和位数落在已知卡组织范围内
fn has_card_bin(num: &str) -> bool {
    num.get(..4)
        .and_then(|s| s.parse::<u32>().ok())
        .is_some_and(|prefix| {
            CARD_BINS.iter().any(|&(lo, hi, min, max)| {
                (lo..=hi).contains(&prefix) && (min..=max).contains(&num.len())
            })
        })
}

/// 数字前面紧贴「卡号 / card number」这类词
fn has_card_context(text: &str, start: usize) -> bool {
    RE_CARD_CONTEXT.is_match(&text[lookback_start(text, start, CONTEXT_LOOKBACK)..start])
}

/// 卡号判定。Luhn 约有 1/10 的随机数字串能通过，13 位毫秒时间戳就在其中，
/// 所以还要有卡组织前缀或卡号上下文。
fn is_bank_card(text: &str, start: usize, num: &str) -> bool {
    luhn_valid(num) && (has_card_bin(num) || has_card_context(text, start))
}
