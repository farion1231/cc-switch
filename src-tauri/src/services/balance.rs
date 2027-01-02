//! 供应商余额查询服务
//!
//! 支持 DeepSeek、StepFun、SiliconFlow、OpenRouter、Novita AI、小米 MiMo、MiniMax、88API 的账户余额查询；
//! 智谱 GLM 的余额只作为套餐查询的回落（见 `query_zhipu_balance`），不参与自动检测。
//! 返回 UsageResult 格式，与现有用量系统无缝对接。
//!
//! 错误通道语义（与 coding_plan / subscription 两个服务保持一致）：
//! - `Err(String)` = 瞬时传输失败（网络不可达/超时/读体中断）。前端 invoke reject，
//!   react-query 触发 retry 并保留上一次成功的 data（天然 keep-last-good）。
//! - `Ok(success:false)` = 确定性失败（空 key/未知供应商/鉴权/非 2xx/响应体非法 JSON），
//!   立即透出错误文案。判定按 reqwest 错误种类在折叠点完成，不依赖错误文案匹配。

use super::usage_http::{parse_f64, send_for_json, JsonReply};
use crate::codex_config::codex_url_host_matches_any;
use crate::provider::{RemainingKind, UsageData, UsageResult};
use std::time::Duration;

// ── 供应商检测 ──────────────────────────────────────────────

enum BalanceProvider {
    DeepSeek,
    StepFun,
    SiliconFlow,
    SiliconFlowEn,
    OpenRouter,
    NovitaAI,
    /// 小米 MiMo 按量付费（`api.xiaomimimo.com`，`sk-` Key）。Token Plan 是另一套
    /// 地址和 `tp-` Key，走套餐额度查询。
    Mimo,
    /// MiniMax 按量付费余额。只认控制台单独创建的 Admin Key，推理 Key 会被拒
    /// （403 token_type_mismatch）。
    MiniMax {
        is_cn: bool,
    },
    /// 88API（New API 部署）。保存请求地址的 origin：88api.ai 和大陆直连域名
    /// 88api.net（及其子域名）都提供同一个余额接口，Codex 等应用的地址还带 `/v1`；
    /// 查询沿用用户填的域名，用 .net 的大陆用户就查 .net。
    Api88(String),
}

fn detect_provider(base_url: &str) -> Option<BalanceProvider> {
    let host_is = |hosts: &[&str]| codex_url_host_matches_any(base_url, hosts);
    if host_is(&["api.deepseek.com"]) {
        Some(BalanceProvider::DeepSeek)
    } else if host_is(&["api.stepfun.ai", "api.stepfun.com"]) {
        Some(BalanceProvider::StepFun)
    } else if host_is(&["api.siliconflow.cn"]) {
        Some(BalanceProvider::SiliconFlow)
    } else if host_is(&["api.siliconflow.com"]) {
        Some(BalanceProvider::SiliconFlowEn)
    } else if host_is(&["openrouter.ai"]) {
        Some(BalanceProvider::OpenRouter)
    } else if host_is(&["api.novita.ai"]) {
        Some(BalanceProvider::NovitaAI)
    } else if host_is(&["api.xiaomimimo.com"]) {
        Some(BalanceProvider::Mimo)
    } else if host_is(&["api.minimaxi.com", "api.minimax.cn"]) {
        Some(BalanceProvider::MiniMax { is_cn: true })
    } else if host_is(&["api.minimax.io"]) {
        Some(BalanceProvider::MiniMax { is_cn: false })
    } else {
        api88_origin(base_url).map(BalanceProvider::Api88)
    }
}

/// 只认 HTTPS 下的 88api.ai、88api.net 及其子域名（按 host 标签边界匹配），不认
/// 88api.ai.example.com 这类伪造后缀或出现在路径里的域名，避免把 Key 发给别的站。
fn api88_origin(base_url: &str) -> Option<String> {
    let url = url::Url::parse(base_url.trim()).ok()?;
    if url.scheme() != "https" {
        return None;
    }
    let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    if !codex_url_host_matches_any(&host, &["88api.ai", "88api.net"]) {
        return None;
    }
    Some(match url.port() {
        Some(port) => format!("https://{host}:{port}"),
        None => format!("https://{host}"),
    })
}

/// 按地址认出的余额供应商 id，取值与前端 `BALANCE_PROVIDERS` 的 `id` 一致（两站点的硅基流动同为 `siliconflow`）。
#[cfg(test)]
pub(crate) fn detect_provider_id(base_url: &str) -> Option<&'static str> {
    Some(match detect_provider(base_url)? {
        BalanceProvider::DeepSeek => "deepseek",
        BalanceProvider::StepFun => "stepfun",
        BalanceProvider::SiliconFlow | BalanceProvider::SiliconFlowEn => "siliconflow",
        BalanceProvider::OpenRouter => "openrouter",
        BalanceProvider::NovitaAI => "novita",
        BalanceProvider::Mimo => "mimo",
        BalanceProvider::MiniMax { .. } => "minimax",
        BalanceProvider::Api88(_) => "88api",
    })
}

fn make_error(msg: String) -> UsageResult {
    UsageResult {
        success: false,
        data: None,
        error: Some(msg),
    }
}

fn make_auth_error(status: reqwest::StatusCode) -> UsageResult {
    UsageResult {
        success: false,
        data: Some(vec![UsageData {
            plan_name: None,
            remaining: None,
            remaining_kind: None,
            total: None,
            used: None,
            unit: None,
            is_valid: Some(false),
            pace_window: Default::default(),
            invalid_message: Some(format!("Authentication failed (HTTP {status})")),
            extra: None,
            card_text: None,
        }]),
        error: Some(format!("Authentication failed (HTTP {status})")),
    }
}

// ── DeepSeek ────────────────────────────────────────────────
// GET https://api.deepseek.com/user/balance
// Response: { balance_infos: [{ currency, total_balance, granted_balance, topped_up_balance }], is_available }

async fn query_deepseek(api_key: &str) -> Result<UsageResult, String> {
    let client = crate::proxy::http_client::provider_scoped()?;

    let request = client
        .get("https://api.deepseek.com/user/balance")
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(15));
    let body = match send_for_json(request).await? {
        JsonReply::Body(body) => body,
        JsonReply::Denied(status) => return Ok(make_auth_error(status)),
        JsonReply::Failed(message) => return Ok(make_error(message)),
    };

    Ok(parse_deepseek_balance(&body))
}

// `is_available` 只表示余额够不够调用，不代表 Key 失效（失效是 401/403，上面已处理），
// 所以不拿它判 is_valid，否则零余额 / 欠费会被显示成「套餐已过期」；交给 UI 按余额红字显示（#8812）。
fn parse_deepseek_balance(body: &serde_json::Value) -> UsageResult {
    let mut data = Vec::new();

    if let Some(infos) = body.get("balance_infos").and_then(|v| v.as_array()) {
        for info in infos {
            let currency = info
                .get("currency")
                .and_then(|v| v.as_str())
                .unwrap_or("CNY");
            let total = parse_f64_field(info, "total_balance");

            data.push(UsageData {
                plan_name: Some(currency.to_string()),
                remaining: total,
                remaining_kind: None,
                total: None,
                used: None,
                unit: Some(currency.to_string()),
                is_valid: Some(true),
                pace_window: Default::default(),
                invalid_message: None,
                extra: None,
                card_text: None,
            });
        }
    }

    // 同一账号会列出 CNY / USD 两个币种钱包，扣费走有钱的那个。只要还有币种有余额，
    // 就不再列出空钱包：否则空的那一行会显示一条红字余额，两行还会让卡片自动展开（#8170）。
    if data.iter().any(|d| d.remaining.is_some_and(|v| v > 0.0)) {
        data.retain(|d| d.remaining.is_none_or(|v| v > 0.0));
    }

    UsageResult {
        success: true,
        data: if data.is_empty() { None } else { Some(data) },
        error: None,
    }
}

// ── StepFun ─────────────────────────────────────────────────
// GET https://api.stepfun.com/v1/accounts
// Response: { object, type, balance, total_cash_balance, total_voucher_balance }

async fn query_stepfun(api_key: &str) -> Result<UsageResult, String> {
    let client = crate::proxy::http_client::provider_scoped()?;

    let request = client
        .get("https://api.stepfun.com/v1/accounts")
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(15));
    let body = match send_for_json(request).await? {
        JsonReply::Body(body) => body,
        JsonReply::Denied(status) => return Ok(make_auth_error(status)),
        JsonReply::Failed(message) => return Ok(make_error(message)),
    };

    let balance = parse_f64_field(&body, "balance").unwrap_or(0.0);

    Ok(UsageResult {
        success: true,
        data: Some(vec![UsageData {
            plan_name: Some("StepFun".to_string()),
            remaining: Some(balance),
            remaining_kind: None,
            total: None,
            used: None,
            unit: Some("CNY".to_string()),
            is_valid: Some(true),
            pace_window: Default::default(),
            invalid_message: None,
            extra: None,
            card_text: None,
        }]),
        error: None,
    })
}

// ── SiliconFlow ─────────────────────────────────────────────
// GET https://api.siliconflow.cn/v1/user/info (or .com for EN)
// Response: { code, data: { balance, chargeBalance, totalBalance, status } }

async fn query_siliconflow(api_key: &str, is_cn: bool) -> Result<UsageResult, String> {
    let client = crate::proxy::http_client::provider_scoped()?;

    let domain = if is_cn {
        "api.siliconflow.cn"
    } else {
        "api.siliconflow.com"
    };
    let url = format!("https://{domain}/v1/user/info");

    let request = client
        .get(&url)
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(15));
    let body = match send_for_json(request).await? {
        JsonReply::Body(body) => body,
        JsonReply::Denied(status) => return Ok(make_auth_error(status)),
        JsonReply::Failed(message) => return Ok(make_error(message)),
    };

    let data = match body.get("data") {
        Some(d) => d,
        None => return Ok(make_error("Missing 'data' field in response".to_string())),
    };

    let total_balance = parse_f64_field(data, "totalBalance").unwrap_or(0.0);

    let unit = if is_cn { "CNY" } else { "USD" };
    let plan_name = if is_cn {
        "SiliconFlow"
    } else {
        "SiliconFlow (EN)"
    };

    Ok(UsageResult {
        success: true,
        data: Some(vec![UsageData {
            plan_name: Some(plan_name.to_string()),
            remaining: Some(total_balance),
            remaining_kind: None,
            total: None,
            used: None,
            unit: Some(unit.to_string()),
            is_valid: Some(true),
            pace_window: Default::default(),
            invalid_message: None,
            extra: None,
            card_text: None,
        }]),
        error: None,
    })
}

// ── OpenRouter ──────────────────────────────────────────────
// GET https://openrouter.ai/api/v1/credits
// Response: { data: { total_credits, total_usage } }
// Account owners and organization admins can use this endpoint to read account credits.
//
// GET https://openrouter.ai/api/v1/key
// Response: { data: { limit, limit_remaining, usage, ... } }
// Non-admin inference keys receive 403 from /credits and fall back to this key-scoped endpoint.

const OPENROUTER_API_BASE: &str = "https://openrouter.ai/api/v1";

async fn query_openrouter(api_key: &str) -> Result<UsageResult, String> {
    query_openrouter_at(OPENROUTER_API_BASE, api_key).await
}

async fn query_openrouter_at(base_url: &str, api_key: &str) -> Result<UsageResult, String> {
    let base_url = base_url.trim_end_matches('/');
    let client = crate::proxy::http_client::provider_scoped_for_url(base_url)?;
    let request = client
        .get(format!("{base_url}/credits"))
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(15));

    match send_for_json(request).await? {
        JsonReply::Body(body) => Ok(parse_openrouter_credits_balance(&body)),
        JsonReply::Denied(status) if status == reqwest::StatusCode::FORBIDDEN => {
            query_openrouter_key(base_url, api_key).await
        }
        JsonReply::Denied(status) => Ok(make_auth_error(status)),
        JsonReply::Failed(message) => Ok(make_error(message)),
    }
}

async fn query_openrouter_key(base_url: &str, api_key: &str) -> Result<UsageResult, String> {
    let client = crate::proxy::http_client::provider_scoped_for_url(base_url)?;

    let request = client
        .get(format!("{}/key", base_url.trim_end_matches('/')))
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(15));
    let body = match send_for_json(request).await? {
        JsonReply::Body(body) => body,
        JsonReply::Denied(status) => return Ok(make_auth_error(status)),
        JsonReply::Failed(message) => return Ok(make_error(message)),
    };

    Ok(parse_openrouter_key_balance(&body))
}

fn parse_openrouter_credits_balance(body: &serde_json::Value) -> UsageResult {
    let data = body.get("data").unwrap_or(body);
    let (Some(total_credits), Some(total_usage)) = (
        parse_f64_field(data, "total_credits").filter(|value| value.is_finite()),
        parse_f64_field(data, "total_usage").filter(|value| value.is_finite()),
    ) else {
        return make_error("Missing or invalid OpenRouter credit amounts".to_string());
    };
    let remaining = total_credits - total_usage;
    if !remaining.is_finite() {
        return make_error("Invalid OpenRouter credit balance".to_string());
    }

    UsageResult {
        success: true,
        data: Some(vec![UsageData {
            plan_name: Some("OpenRouter".to_string()),
            remaining: Some(remaining),
            remaining_kind: None,
            total: Some(total_credits),
            used: Some(total_usage),
            unit: Some("USD".to_string()),
            is_valid: Some(true),
            pace_window: Default::default(),
            invalid_message: None,
            extra: None,
            card_text: None,
        }]),
        error: None,
    }
}

fn parse_openrouter_key_balance(body: &serde_json::Value) -> UsageResult {
    let Some(data) = body
        .get("data")
        .filter(|value| value.is_object())
        .or_else(|| body.is_object().then_some(body))
    else {
        return make_error("Missing OpenRouter key data".to_string());
    };

    let Some(usage) = parse_f64_field(data, "usage").filter(|value| value.is_finite()) else {
        return make_error("Missing or invalid OpenRouter key usage".to_string());
    };
    let total = match data.get("limit") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => match parse_f64(value).filter(|value| value.is_finite()) {
            Some(limit) => Some(limit),
            None => return make_error("Invalid OpenRouter key limit".to_string()),
        },
    };
    let remaining = match data.get("limit_remaining") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => match parse_f64(value).filter(|value| value.is_finite()) {
            Some(limit_remaining) => Some(limit_remaining),
            None => return make_error("Invalid OpenRouter key limit_remaining".to_string()),
        },
    };
    if total.is_some() != remaining.is_some() {
        return make_error("Inconsistent OpenRouter key limit fields".to_string());
    }
    let used = match (total, remaining) {
        (Some(total), Some(remaining)) => total - remaining,
        _ => usage,
    };
    if !used.is_finite() {
        return make_error("Invalid OpenRouter key usage window".to_string());
    }

    UsageResult {
        success: true,
        data: Some(vec![UsageData {
            plan_name: Some("OpenRouter".to_string()),
            remaining,
            remaining_kind: total.is_some().then_some(RemainingKind::KeyLimit),
            total,
            used: Some(used),
            unit: Some("USD".to_string()),
            // An exhausted cap or zero usage does not mean the key is invalid.
            is_valid: Some(true),
            pace_window: Default::default(),
            invalid_message: None,
            extra: None,
            card_text: None,
        }]),
        error: None,
    }
}

// ── Novita AI ───────────────────────────────────────────────
// GET https://api.novita.ai/v3/user/balance
// Response: { availableBalance, cashBalance, creditLimit, outstandingInvoices }
// 金额单位：0.0001 USD

async fn query_novita(api_key: &str) -> Result<UsageResult, String> {
    let client = crate::proxy::http_client::provider_scoped()?;

    let request = client
        .get("https://api.novita.ai/v3/user/balance")
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(15));
    let body = match send_for_json(request).await? {
        JsonReply::Body(body) => body,
        JsonReply::Denied(status) => return Ok(make_auth_error(status)),
        JsonReply::Failed(message) => return Ok(make_error(message)),
    };

    Ok(parse_novita_balance(&body))
}

fn parse_novita_balance(body: &serde_json::Value) -> UsageResult {
    // Novita 金额单位为 0.0001 USD，需除以 10000 转为 USD
    let Some(available) = parse_f64_field(body, "availableBalance")
        .map(|v| v / 10000.0)
        .filter(|v| v.is_finite())
    else {
        return make_error("Missing or invalid Novita AI balance".to_string());
    };

    UsageResult {
        success: true,
        data: Some(vec![UsageData {
            plan_name: Some("Novita AI".to_string()),
            remaining: Some(available),
            remaining_kind: None,
            total: None,
            used: None,
            unit: Some("USD".to_string()),
            // 余额为 0 或负数不代表 key 失效：交给 UI 按余额红字显示，
            // 而不是标成套餐已过期（同 OpenRouter，#8175）
            is_valid: Some(true),
            pace_window: Default::default(),
            invalid_message: None,
            extra: None,
            card_text: None,
        }]),
        error: None,
    }
}

// ── 88API ───────────────────────────────────────────────────
// GET {origin}/api/usage/token/，用推理用的 API Key（Bearer）认证。
// Response: { code: true, message, data: { unlimited_quota, total_available, total_used,
//   total_granted, user_quota?: { total_available, total_used } } }
// - user_quota 是 Key 所属账户的钱包，只有在 88API 控制台给这个 Key 打开
//   「允许查询用户额度」后才返回（88API 的「填入 CC Switch」默认会打开）
// - 其余字段是 Key 自己的额度，只有设了上限（unlimited_quota=false）才有意义
// 额度单位：500000 = ¥1，站点按人民币结算。

const API88_QUOTA_PER_CNY: f64 = 500000.0;

async fn query_88api(origin: &str, api_key: &str) -> Result<UsageResult, String> {
    let client = crate::proxy::http_client::provider_scoped_for_url(origin)?;

    let request = client
        .get(format!("{origin}/api/usage/token/"))
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(15));
    let body = match send_for_json(request).await? {
        JsonReply::Body(body) => body,
        JsonReply::Denied(status) => return Ok(make_auth_error(status)),
        JsonReply::Failed(message) => return Ok(make_error(message)),
    };

    Ok(parse_88api_balance(&body))
}

fn parse_88api_balance(body: &serde_json::Value) -> UsageResult {
    let ok = body.get("code").and_then(|v| v.as_bool()) == Some(true);
    let Some(data) = body.get("data").filter(|d| ok && d.is_object()) else {
        let message = body
            .get("message")
            .and_then(|v| v.as_str())
            .filter(|m| !m.is_empty())
            .unwrap_or("Invalid 88API balance response");
        return make_error(message.to_string());
    };
    let amount = |obj: &serde_json::Value, field: &str| {
        parse_f64_field(obj, field)
            .map(|v| v / API88_QUOTA_PER_CNY)
            .filter(|v| v.is_finite())
    };

    let mut rows = Vec::new();
    if let Some(wallet) = data.get("user_quota").filter(|v| v.is_object()) {
        let Some(remaining) = amount(wallet, "total_available") else {
            return make_error("Missing or invalid 88API wallet balance".to_string());
        };
        rows.push(UsageData {
            plan_name: Some("88API".to_string()),
            pace_window: Default::default(),
            remaining: Some(remaining),
            remaining_kind: None,
            total: None,
            used: None,
            unit: Some("CNY".to_string()),
            // 余额用完不代表 Key 失效（同 OpenRouter，#8175）
            is_valid: Some(true),
            invalid_message: None,
            extra: None,
            card_text: None,
        });
    }
    if data.get("unlimited_quota").and_then(|v| v.as_bool()) == Some(false) {
        rows.push(UsageData {
            plan_name: Some("88API Key".to_string()),
            pace_window: Default::default(),
            remaining: amount(data, "total_available"),
            remaining_kind: None,
            total: amount(data, "total_granted"),
            used: amount(data, "total_used"),
            unit: Some("CNY".to_string()),
            is_valid: Some(true),
            invalid_message: None,
            extra: None,
            card_text: None,
        });
    }
    if rows.is_empty() {
        // 不限额的 Key 又没开「允许查询用户额度」：没有可显示的数字，说明原因
        return make_error(
            "Turn on \"Allow querying user quota\" for this key in the 88API console to show the wallet balance"
                .to_string(),
        );
    }
    UsageResult {
        success: true,
        data: Some(rows),
        error: None,
    }
}

// ── 智谱 GLM ────────────────────────────────────────────────
// GET {open.bigmodel.cn | api.z.ai}/api/biz/account/query-customer-account-report
// 没有公开文档。2026-10-18 用国内站按量 Key 实测：接受推理用的 API Key（带不带 Bearer
// 都行；同在 /api/biz/ 下的其他接口回 403 "APIKey not allow access"，这个是有意开放的），
// Response: { code, msg, success, data: { balance, availableBalance, frozenBalance, ... } }，
// 单位人民币。国际站路由存在（无效 Key 回 401 而非 404），返回结构与币种未实测：
// 按同一结构解析，币种记 USD。
//
// 只给智谱 token_plan 卡「账户没有 Coding Plan」时回落用（commands::provider），
// 不进 detect_provider：智谱卡默认注入 token_plan 模板，余额模板再自动认智谱会和它抢。

pub(crate) async fn query_zhipu_balance(
    base_url: &str,
    api_key: &str,
) -> Result<UsageResult, String> {
    let is_cn = codex_url_host_matches_any(base_url, &["bigmodel.cn"]);
    let host = if is_cn {
        "https://open.bigmodel.cn"
    } else {
        "https://api.z.ai"
    };
    let client = crate::proxy::http_client::provider_scoped()?;

    let request = client
        .get(format!(
            "{host}/api/biz/account/query-customer-account-report"
        ))
        .header("Authorization", api_key) // 与套餐接口一致，不加 Bearer
        .header("Accept", "application/json")
        .header("Accept-Language", "en-US,en")
        .timeout(Duration::from_secs(15));
    let body = match send_for_json(request).await? {
        JsonReply::Body(body) => body,
        JsonReply::Denied(status) => return Ok(make_auth_error(status)),
        JsonReply::Failed(message) => return Ok(make_error(message)),
    };

    Ok(parse_zhipu_balance(&body, is_cn))
}

fn parse_zhipu_balance(body: &serde_json::Value, is_cn: bool) -> UsageResult {
    if body.get("success").and_then(|v| v.as_bool()) == Some(false) {
        let msg = body
            .get("msg")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown error");
        return make_error(format!("API error: {msg}"));
    }
    let data = body.get("data").filter(|d| d.is_object()).unwrap_or(body);
    // availableBalance 是扣掉冻结后的可用余额；没有时退回 balance。
    let Some(available) = parse_f64_field(data, "availableBalance")
        .or_else(|| parse_f64_field(data, "balance"))
        .filter(|v| v.is_finite())
    else {
        return make_error("Missing or invalid Zhipu balance".to_string());
    };

    UsageResult {
        success: true,
        data: Some(vec![UsageData {
            plan_name: Some(if is_cn { "Zhipu GLM" } else { "Z.ai" }.to_string()),
            remaining: Some(available),
            remaining_kind: None,
            total: None,
            used: None,
            unit: Some(if is_cn { "CNY" } else { "USD" }.to_string()),
            // 余额为 0 不代表 Key 失效，交给 UI 按余额红字显示（同 OpenRouter，#8175）
            is_valid: Some(true),
            pace_window: Default::default(),
            invalid_message: None,
            extra: None,
            card_text: None,
        }]),
        error: None,
    }
}

// ── 小米 MiMo ───────────────────────────────────────────────
// GET https://api.xiaomimimo.com/v1/platform/balance（mimo.mi.com/docs/zh-CN/api/asset/balance-get）
// Response: { object, is_available, balance_infos: [{ currency, cash_balance, gift_balance,
//   frozen_balance, credit_limit, credit_available, total_available }] }，金额都是两位小数的字符串

async fn query_mimo(api_key: &str) -> Result<UsageResult, String> {
    let client = crate::proxy::http_client::provider_scoped()?;

    let request = client
        .get("https://api.xiaomimimo.com/v1/platform/balance")
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(15));
    let body = match send_for_json(request).await? {
        JsonReply::Body(body) => body,
        JsonReply::Denied(status) => return Ok(make_auth_error(status)),
        JsonReply::Failed(message) => return Ok(make_error(message)),
    };

    Ok(parse_mimo_balance(&body))
}

// 可用余额按文档里 `is_available` 的口径算：`total_available`（现金 + 赠金 + 可用授信，
// 已加回冻结部分）减去 `frozen_balance`。和 DeepSeek 一样不拿 `is_available` 判 Key 失效。
fn parse_mimo_balance(body: &serde_json::Value) -> UsageResult {
    let data: Vec<UsageData> = body
        .get("balance_infos")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|info| {
            let total = parse_f64_field(info, "total_available")?;
            let frozen = parse_f64_field(info, "frozen_balance").unwrap_or(0.0);
            let currency = info
                .get("currency")
                .and_then(|v| v.as_str())
                .unwrap_or("CNY");
            Some(UsageData {
                plan_name: Some("Xiaomi MiMo".to_string()),
                remaining: Some(total - frozen),
                remaining_kind: None,
                total: None,
                used: None,
                unit: Some(currency.to_string()),
                is_valid: Some(true),
                pace_window: Default::default(),
                invalid_message: None,
                extra: None,
                card_text: None,
            })
        })
        .collect();

    if data.is_empty() {
        return make_error("Unexpected balance response shape".to_string());
    }
    UsageResult {
        success: true,
        data: Some(data),
        error: None,
    }
}

// ── MiniMax 按量付费 ────────────────────────────────────────
// GET https://api.minimax.io/v1/admin/balance（国内 api.minimax.cn，旧域名 api.minimaxi.com 没有这个接口）
// 文档 platform.minimax.io/docs/api-reference/admin/account/balance
// Response: { available_amount, cash_balance, voucher_balance, overdraft_limit, owed_amount, currency, … }，
// 金额都是两位小数的字符串，没有 base_resp 外壳

/// 按地址认是不是 MiniMax：余额要用 Admin Key 查，调用方据此换凭据。
pub(crate) fn is_minimax(base_url: &str) -> bool {
    matches!(
        detect_provider(base_url),
        Some(BalanceProvider::MiniMax { .. })
    )
}

/// 查 MiniMax 按量余额。没填 Admin Key 时返回「成功但没有数据」，卡片和托盘就什么都不显示：
/// 这是可选项，不该让没填的卡一直挂着「查询失败」。
pub(crate) async fn query_minimax_balance(
    base_url: &str,
    admin_key: Option<&str>,
) -> Result<UsageResult, String> {
    match admin_key.map(str::trim).filter(|key| !key.is_empty()) {
        Some(key) => get_balance(base_url, key).await,
        None => Ok(UsageResult {
            success: true,
            data: None,
            error: None,
        }),
    }
}

async fn query_minimax(admin_key: &str, is_cn: bool) -> Result<UsageResult, String> {
    // Admin Key 能管理整个空间的 Key，只发往写死的官方域名，不用卡片里填的地址
    let host = if is_cn {
        "https://api.minimax.cn"
    } else {
        "https://api.minimax.io"
    };
    let request = crate::proxy::http_client::provider_scoped()?
        .get(format!("{host}/v1/admin/balance"))
        .header("Authorization", format!("Bearer {}", admin_key.trim()))
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(15));
    let body = match send_for_json(request).await? {
        JsonReply::Body(body) => body,
        JsonReply::Denied(status) => return Ok(make_auth_error(status)),
        JsonReply::Failed(message) => return Ok(make_error(message)),
    };

    Ok(parse_minimax_balance(&body, is_cn))
}

/// `available_amount` = 现金 + 代金券 + 透支额度 - 欠费，欠费时可以是负数。
fn parse_minimax_balance(body: &serde_json::Value, is_cn: bool) -> UsageResult {
    let Some(available) = parse_f64_field(body, "available_amount").filter(|v| v.is_finite())
    else {
        return make_error("Unexpected balance response shape".to_string());
    };
    let currency = body
        .get("currency")
        .and_then(|v| v.as_str())
        .unwrap_or(if is_cn { "CNY" } else { "USD" });

    UsageResult {
        success: true,
        data: Some(vec![UsageData {
            plan_name: Some("MiniMax".to_string()),
            remaining: Some(available),
            remaining_kind: None,
            total: None,
            used: None,
            unit: Some(currency.to_string()),
            is_valid: Some(true),
            pace_window: Default::default(),
            invalid_message: None,
            extra: None,
        }]),
        error: None,
    }
}

// ── 工具函数 ────────────────────────────────────────────────

/// 解析 JSON 字段为 f64，兼容数字和字符串格式
fn parse_f64_field(obj: &serde_json::Value, field: &str) -> Option<f64> {
    obj.get(field).and_then(parse_f64)
}

// ── 公开入口 ────────────────────────────────────────────────

/// 查询余额。瞬时传输失败返回 `Err`（前端 reject → retry + 保留上次成功值），
/// 确定性失败返回 `Ok(success:false)`（见模块级文档）。
pub async fn get_balance(base_url: &str, api_key: &str) -> Result<UsageResult, String> {
    if api_key.trim().is_empty() {
        return Ok(UsageResult {
            success: false,
            data: None,
            error: Some("API key is empty".to_string()),
        });
    }

    let provider = match detect_provider(base_url) {
        Some(p) => p,
        None => {
            return Ok(UsageResult {
                success: false,
                data: None,
                error: Some("Unknown balance provider".to_string()),
            })
        }
    };

    match provider {
        BalanceProvider::DeepSeek => query_deepseek(api_key).await,
        BalanceProvider::StepFun => query_stepfun(api_key).await,
        BalanceProvider::SiliconFlow => query_siliconflow(api_key, true).await,
        BalanceProvider::SiliconFlowEn => query_siliconflow(api_key, false).await,
        BalanceProvider::OpenRouter => query_openrouter(api_key).await,
        BalanceProvider::NovitaAI => query_novita(api_key).await,
        BalanceProvider::Mimo => query_mimo(api_key).await,
        BalanceProvider::MiniMax { is_cn } => query_minimax(api_key, is_cn).await,
        BalanceProvider::Api88(origin) => query_88api(&origin, api_key).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex, Once};

    #[tokio::test]
    #[serial_test::serial]
    async fn invalid_provider_proxy_stops_balance_but_not_loopback_requests() {
        use crate::proxy::http_client::{self, test_support::SystemProxyEnv};
        let _env = SystemProxyEnv::enter();
        http_client::apply_proxy(None).unwrap();
        http_client::scope_provider_proxy(Some("ftp://127.0.0.1:1"), async {
            assert!(http_client::provider_scoped().is_err());
            let error = query_openrouter_at("http://0.0.0.0:1", "test")
                .await
                .unwrap_err();
            assert!(error.contains("Invalid proxy scheme"), "{error}");
            let (base, _, server) = spawn_capture_server(vec![Some(http_response(
                "200 OK",
                r#"{"data":{"total_credits":12,"total_usage":2}}"#,
            ))]);
            assert!(query_openrouter_at(&base, "test").await.unwrap().success);
            server.join().unwrap();
        })
        .await;
    }

    fn ensure_no_proxy_for_loopback() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            std::env::set_var("NO_PROXY", "127.0.0.1,localhost");
            std::env::set_var("no_proxy", "127.0.0.1,localhost");
        });
    }

    fn http_response(status_line: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status_line}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    /// Starts a local server that serves each response in order and records every raw request.
    fn spawn_capture_server(
        responses: Vec<Option<String>>,
    ) -> (String, Arc<Mutex<Vec<String>>>, std::thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind local listener");
        let port = listener.local_addr().expect("local addr").port();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let captured_clone = captured.clone();
        let handle = std::thread::spawn(move || {
            for response in responses {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut buf = [0u8; 4096];
                    let read = stream.read(&mut buf).unwrap_or(0);
                    captured_clone
                        .lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&buf[..read]).into_owned());
                    if let Some(response) = response {
                        let _ = stream.write_all(response.as_bytes());
                        let _ = stream.flush();
                    }
                }
            }
        });
        (format!("http://127.0.0.1:{port}"), captured, handle)
    }

    fn request_paths(captured: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
        captured
            .lock()
            .unwrap()
            .iter()
            .map(|request| {
                request
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn openrouter_key_balance_maps_limit_remaining_and_current_window_usage() {
        for (limit, remaining, usage, expected_used) in [
            (0.0, 0.0, 0.0, 0.0),
            (100.0, 100.0, 0.0, 0.0),
            (100.0, 0.0, 100.0, 100.0),
            (100.0, -5.0, 105.0, 105.0),
            (100.0, 74.5, 25.5, 25.5),
            (10.0, 8.0, 32.0, 2.0),
        ] {
            let result = parse_openrouter_key_balance(&json!({
                "data": {
                    "label": "sk-or-v1-test",
                    "limit": limit,
                    "limit_remaining": remaining,
                    "usage": usage,
                    "is_free_tier": false
                }
            }));
            assert!(result.success);
            assert!(result.error.is_none());
            let data = result.data.unwrap();
            assert_eq!(data.len(), 1);
            let balance = &data[0];
            assert_eq!(balance.plan_name.as_deref(), Some("OpenRouter"));
            assert_eq!(balance.unit.as_deref(), Some("USD"));
            assert_eq!(balance.total, Some(limit));
            assert_eq!(balance.used, Some(expected_used));
            assert_eq!(balance.remaining, Some(remaining));
            assert_eq!(balance.remaining_kind, Some(RemainingKind::KeyLimit));
            assert_eq!(balance.is_valid, Some(true));
            assert!(balance.invalid_message.is_none());
        }
    }

    #[test]
    fn openrouter_key_without_spending_limit_reports_usage_only() {
        let result = parse_openrouter_key_balance(&json!({
            "data": { "limit": null, "limit_remaining": null, "usage": 12.5 }
        }));
        assert!(result.success);
        let balance = result.data.unwrap().remove(0);
        assert_eq!(balance.total, None);
        assert_eq!(balance.remaining, None);
        assert_eq!(balance.remaining_kind, None);
        assert_eq!(balance.used, Some(12.5));
        assert_eq!(balance.is_valid, Some(true));
    }

    #[test]
    fn openrouter_key_balance_accepts_numeric_strings_and_unwrapped_response() {
        let result = parse_openrouter_key_balance(&json!({
            "limit": "100.00", "limit_remaining": "74.50", "usage": "25.50"
        }));
        assert!(result.success);
        let balance = result.data.unwrap().remove(0);
        assert_eq!(balance.total, Some(100.0));
        assert_eq!(balance.used, Some(25.5));
        assert_eq!(balance.remaining, Some(74.5));
        assert_eq!(balance.remaining_kind, Some(RemainingKind::KeyLimit));
    }

    #[test]
    fn openrouter_key_limit_serializes_remaining_kind_for_frontend() {
        let result = parse_openrouter_key_balance(&json!({
            "data": { "limit": 50.0, "limit_remaining": 42.5, "usage": 49.0 }
        }));
        let data = result.data.unwrap();
        let balance = serde_json::to_value(&data[0]).unwrap();
        assert_eq!(balance["total"].as_f64(), Some(50.0));
        assert_eq!(balance["used"].as_f64(), Some(7.5));
        assert_eq!(balance["remaining"].as_f64(), Some(42.5));
        assert_eq!(balance["remainingKind"], json!("keyLimit"));

        let credits = parse_openrouter_credits_balance(&json!({
            "data": { "total_credits": 50.0, "total_usage": 7.5 }
        }));
        let data = credits.data.unwrap();
        let credits = serde_json::to_value(&data[0]).unwrap();
        assert!(credits.get("remainingKind").is_none());
    }

    #[test]
    fn openrouter_key_balance_rejects_missing_or_invalid_fields() {
        for body in [
            json!({}),
            json!({ "data": null }),
            json!({ "data": {} }),
            json!({ "data": { "limit": 100, "limit_remaining": 75 } }),
            json!({ "data": { "limit": 100, "limit_remaining": 75, "usage": null } }),
            json!({ "data": { "limit": 100, "limit_remaining": 75, "usage": "invalid" } }),
            json!({ "data": { "limit": 100, "limit_remaining": 75, "usage": "NaN" } }),
            json!({ "data": { "limit": 100, "limit_remaining": 75, "usage": "inf" } }),
            json!({ "data": { "limit": 100, "usage": 25 } }),
            json!({ "data": { "limit": null, "limit_remaining": 75, "usage": 25 } }),
            json!({ "data": { "limit": "NaN", "limit_remaining": 75, "usage": 25 } }),
            json!({ "data": { "limit": 100, "limit_remaining": "inf", "usage": 25 } }),
            json!({ "data": { "limit": 1e308, "limit_remaining": -1e308, "usage": 0 } }),
        ] {
            let result = parse_openrouter_key_balance(&body);
            assert!(!result.success, "unexpected success for {body}");
            assert!(result.data.is_none());
            assert!(result.error.is_some());
        }
    }

    #[test]
    fn openrouter_account_credits_keep_existing_mapping() {
        for (credits, usage, remaining) in [
            (0.0, 0.0, 0.0),
            (100.0, 100.0, 0.0),
            (100.0, 105.0, -5.0),
            (100.0, 25.5, 74.5),
        ] {
            let result = parse_openrouter_credits_balance(&json!({
                "data": { "total_credits": credits, "total_usage": usage }
            }));
            assert!(result.success);
            assert!(result.error.is_none());
            let balance = result.data.unwrap().remove(0);
            assert_eq!(balance.plan_name.as_deref(), Some("OpenRouter"));
            assert_eq!(balance.unit.as_deref(), Some("USD"));
            assert_eq!(balance.total, Some(credits));
            assert_eq!(balance.used, Some(usage));
            assert_eq!(balance.remaining, Some(remaining));
            assert_eq!(balance.remaining_kind, None);
            assert_eq!(balance.is_valid, Some(true));
        }
    }

    #[test]
    fn openrouter_account_credits_accept_numeric_strings_and_unwrapped_response() {
        let result = parse_openrouter_credits_balance(&json!({
            "total_credits": "100.00", "total_usage": "25.50"
        }));
        assert!(result.success);
        let balance = result.data.unwrap().remove(0);
        assert_eq!(balance.total, Some(100.0));
        assert_eq!(balance.used, Some(25.5));
        assert_eq!(balance.remaining, Some(74.5));
    }

    #[test]
    fn openrouter_account_credits_reject_missing_or_invalid_amounts() {
        for body in [
            json!({}),
            json!({ "data": null }),
            json!({ "data": { "total_credits": 100 } }),
            json!({ "data": { "total_usage": 0 } }),
            json!({ "data": { "total_credits": null, "total_usage": 0 } }),
            json!({ "data": { "total_credits": 100, "total_usage": "invalid" } }),
            json!({ "data": { "total_credits": "NaN", "total_usage": 0 } }),
            json!({ "data": { "total_credits": 100, "total_usage": "inf" } }),
            json!({ "data": { "total_credits": 1e308, "total_usage": -1e308 } }),
        ] {
            let result = parse_openrouter_credits_balance(&body);
            assert!(!result.success, "unexpected success for {body}");
            assert!(result.data.is_none());
            assert!(result.error.is_some());
        }
    }

    #[tokio::test]
    async fn openrouter_account_balance_uses_credits_endpoint_and_bearer_auth() {
        ensure_no_proxy_for_loopback();
        let body = json!({
            "data": { "total_credits": 50.0, "total_usage": 7.5 }
        })
        .to_string();
        let (base, captured, handle) =
            spawn_capture_server(vec![Some(http_response("200 OK", &body))]);

        let result = query_openrouter_at(&format!("{base}/api/v1/"), "sk-or-test")
            .await
            .unwrap();
        handle.join().unwrap();

        assert_eq!(request_paths(&captured), vec!["/api/v1/credits"]);
        let request = captured.lock().unwrap().remove(0).to_ascii_lowercase();
        assert!(request.contains("authorization: bearer sk-or-test"));
        assert!(result.success);
        let balance = result.data.unwrap().remove(0);
        assert_eq!(balance.total, Some(50.0));
        assert_eq!(balance.remaining, Some(42.5));
        assert_eq!(balance.used, Some(7.5));
        assert_eq!(balance.remaining_kind, None);
    }

    #[tokio::test]
    async fn openrouter_non_admin_key_falls_back_to_key_endpoint() {
        ensure_no_proxy_for_loopback();
        let body = json!({
            "data": { "limit": 50.0, "limit_remaining": 42.5, "usage": 49.0 }
        })
        .to_string();
        let (base, captured, handle) = spawn_capture_server(vec![
            Some(http_response("403 Forbidden", "{}")),
            Some(http_response("200 OK", &body)),
        ]);

        let result = query_openrouter_at(&format!("{base}/api/v1/"), "sk-or-inference")
            .await
            .unwrap();
        handle.join().unwrap();

        assert_eq!(
            request_paths(&captured),
            vec!["/api/v1/credits", "/api/v1/key"]
        );
        for request in captured.lock().unwrap().iter() {
            assert!(request
                .to_ascii_lowercase()
                .contains("authorization: bearer sk-or-inference"));
        }
        assert!(result.success);
        let balance = result.data.unwrap().remove(0);
        assert_eq!(balance.total, Some(50.0));
        assert_eq!(balance.remaining, Some(42.5));
        assert_eq!(balance.used, Some(7.5));
        assert_eq!(balance.remaining_kind, Some(RemainingKind::KeyLimit));
    }

    #[tokio::test]
    async fn openrouter_invalid_key_failures_are_readable() {
        ensure_no_proxy_for_loopback();

        let (base, captured, handle) =
            spawn_capture_server(vec![Some(http_response("401 Unauthorized", "{}"))]);
        let result = query_openrouter_at(&base, "sk-or-invalid").await.unwrap();
        handle.join().unwrap();
        assert_eq!(request_paths(&captured), vec!["/credits"]);
        assert!(!result.success);
        assert!(result
            .error
            .as_deref()
            .is_some_and(|error| error.contains("Authentication failed")));

        let (base, captured, handle) = spawn_capture_server(vec![
            Some(http_response("403 Forbidden", "{}")),
            Some(http_response("403 Forbidden", "{}")),
        ]);
        let result = query_openrouter_at(&base, "sk-or-invalid").await.unwrap();
        handle.join().unwrap();
        assert_eq!(request_paths(&captured), vec!["/credits", "/key"]);
        assert!(!result.success);
        let error = result.error.expect("auth error message");
        assert!(error.contains("Authentication failed"), "{error}");
        let data = result.data.expect("auth error details");
        assert_eq!(data[0].is_valid, Some(false));
        assert!(data[0]
            .invalid_message
            .as_deref()
            .is_some_and(|message| message.contains("Authentication failed")));
    }

    #[tokio::test]
    async fn openrouter_empty_key_is_rejected_before_request() {
        let result = get_balance(OPENROUTER_API_BASE, "").await.unwrap();
        assert!(!result.success);
        assert_eq!(result.error.as_deref(), Some("API key is empty"));
    }

    #[tokio::test]
    async fn openrouter_network_failure_is_transient() {
        ensure_no_proxy_for_loopback();
        let (base, _, handle) = spawn_capture_server(vec![None]);
        let result = query_openrouter_at(&base, "sk-or-test").await;
        handle.join().unwrap();

        let error = result.expect_err("connection close before response should be transient");
        assert!(error.contains("Network error"), "{error}");
    }

    #[test]
    fn deepseek_balance_hides_empty_wallets_when_another_has_funds() {
        let result = parse_deepseek_balance(&json!({
            "is_available": true,
            "balance_infos": [
                { "currency": "CNY", "total_balance": "0.00" },
                { "currency": "USD", "total_balance": "12.34" }
            ]
        }));
        assert!(result.success);
        let data = result.data.unwrap();
        assert_eq!(data.len(), 1);
        assert_eq!(data[0].unit.as_deref(), Some("USD"));
        assert_eq!(data[0].remaining, Some(12.34));
    }

    #[test]
    fn deepseek_balance_keeps_every_wallet_when_none_or_all_have_funds() {
        for (cny, usd, expected) in [("0.00", "0.00", 2), ("5.00", "1.00", 2)] {
            let result = parse_deepseek_balance(&json!({
                "is_available": cny != "0.00",
                "balance_infos": [
                    { "currency": "CNY", "total_balance": cny },
                    { "currency": "USD", "total_balance": usd }
                ]
            }));
            assert_eq!(result.data.unwrap().len(), expected);
        }

        let result = parse_deepseek_balance(&json!({
            "balance_infos": [{ "currency": "CNY", "total_balance": "0.00" }]
        }));
        assert_eq!(result.data.unwrap()[0].remaining, Some(0.0));
    }

    #[test]
    fn deepseek_unavailable_balance_does_not_determine_key_validity() {
        for (raw, expected) in [("-24.96", -24.96), ("-0.00", 0.0)] {
            let result = parse_deepseek_balance(&json!({
                "is_available": false,
                "balance_infos": [{ "currency": "CNY", "total_balance": raw }]
            }));
            assert!(result.success);
            let balance = result.data.unwrap().remove(0);
            assert_eq!(balance.remaining, Some(expected));
            assert_eq!(balance.is_valid, Some(true));
            assert!(balance.invalid_message.is_none());
        }
    }

    #[test]
    fn novita_balance_does_not_determine_key_validity() {
        for (raw, available) in [(0.0, 0.0), (-50000.0, -5.0), (255000.0, 25.5)] {
            let result = parse_novita_balance(&json!({ "availableBalance": raw }));
            assert!(result.success);
            let balance = result.data.unwrap().remove(0);
            assert_eq!(balance.remaining, Some(available));
            assert_eq!(balance.unit.as_deref(), Some("USD"));
            assert_eq!(balance.is_valid, Some(true));
            assert!(balance.invalid_message.is_none());
        }

        let result = parse_novita_balance(&json!({ "availableBalance": "10000" }));
        assert_eq!(result.data.unwrap()[0].remaining, Some(1.0));
    }

    #[test]
    fn novita_balance_rejects_missing_or_invalid_amount() {
        for body in [
            json!({}),
            json!({ "availableBalance": null }),
            json!({ "availableBalance": "invalid" }),
            json!({ "availableBalance": "inf" }),
            json!({ "cashBalance": 10000 }),
        ] {
            let result = parse_novita_balance(&body);
            assert!(!result.success, "unexpected success for {body}");
            assert!(result.data.is_none());
            assert!(result.error.is_some());
        }
    }

    /// 2026-10-18 国内站按量 Key 实测原文。
    #[test]
    fn minimax_balance_reads_available_amount() {
        // 官方文档示例
        let body = json!({
            "group_id": "1234567890",
            "available_amount": "152.35",
            "cash_balance": "102.35",
            "voucher_balance": "20.00",
            "overdraft_limit": "30.00",
            "owed_amount": "0.00",
            "currency": "USD",
            "balance_as_of": 1_780_000_000_i64
        });
        let balance = parse_minimax_balance(&body, false).data.unwrap().remove(0);
        assert_eq!(balance.remaining, Some(152.35));
        assert_eq!(balance.unit.as_deref(), Some("USD"));

        // 欠费是负数，不算 Key 失效；缺币种时按站点
        let body = json!({ "available_amount": "-3.20" });
        let balance = parse_minimax_balance(&body, true).data.unwrap().remove(0);
        assert_eq!(balance.remaining, Some(-3.2));
        assert_eq!(balance.unit.as_deref(), Some("CNY"));
        assert_eq!(balance.is_valid, Some(true));

        assert!(!parse_minimax_balance(&json!({}), true).success);
    }

    #[tokio::test]
    async fn minimax_balance_without_admin_key_shows_nothing() {
        for key in [None, Some(""), Some("  ")] {
            let result = query_minimax_balance("https://api.minimax.io/anthropic", key)
                .await
                .unwrap();
            assert!(result.success);
            assert!(result.data.is_none());
            assert!(result.error.is_none());
        }
    }

    const ZHIPU_BALANCE_BODY: &str = r#"{"code":200,"msg":"操作成功","data":{"balance":14.68002004,"rechargeAmount":15.0,"giveAmount":0.0,"totalSpendAmount":0.31997996,"todaySpendAmount":null,"availableBalance":14.68002004,"frozenBalance":0.0,"creditBalance":null,"availableCreditBalance":null,"creditStatus":"NOT_OPEN","modelSpendAmountList":null,"isKA":false},"success":true}"#;

    #[test]
    fn zhipu_balance_shows_available_balance_in_site_currency() {
        let body: serde_json::Value = serde_json::from_str(ZHIPU_BALANCE_BODY).unwrap();
        let result = parse_zhipu_balance(&body, true);
        assert!(result.success);
        let balance = result.data.unwrap().remove(0);
        assert_eq!(balance.remaining, Some(14.68002004));
        assert_eq!(balance.unit.as_deref(), Some("CNY"));
        assert_eq!(balance.plan_name.as_deref(), Some("Zhipu GLM"));
        assert_eq!(balance.is_valid, Some(true));

        // 国际站未实测：同结构、币种记 USD；可用余额缺失时退回 balance、数字串也认
        let result = parse_zhipu_balance(
            &json!({ "success": true, "data": { "balance": "3.5", "frozenBalance": 0 } }),
            false,
        );
        let balance = result.data.unwrap().remove(0);
        assert_eq!(balance.remaining, Some(3.5));
        assert_eq!(balance.unit.as_deref(), Some("USD"));

        // 用完不算 Key 失效
        let result = parse_zhipu_balance(&json!({ "data": { "availableBalance": 0 } }), true);
        assert_eq!(result.data.unwrap()[0].is_valid, Some(true));
    }

    #[test]
    fn zhipu_balance_rejects_business_errors_and_missing_amounts() {
        for body in [
            json!({ "code": 401, "msg": "令牌已过期或验证不正确", "success": false }),
            json!({ "code": 200, "success": true, "data": null }),
            json!({ "code": 200, "success": true, "data": { "availableBalance": "inf" } }),
            json!({}),
        ] {
            let result = parse_zhipu_balance(&body, true);
            assert!(!result.success, "unexpected success for {body}");
            assert!(result.data.is_none());
            assert!(result.error.is_some());
        }
        let msg = parse_zhipu_balance(
            &json!({ "msg": "令牌已过期或验证不正确", "success": false }),
            true,
        )
        .error
        .unwrap();
        assert!(msg.contains("令牌已过期"), "{msg}");
    }

    /// 官方文档示例原文（mimo.mi.com/docs/zh-CN/api/asset/balance-get，2026-11-03）。
    #[test]
    fn mimo_balance_shows_total_available_minus_frozen() {
        let result = parse_mimo_balance(&json!({
            "object": "balance",
            "is_available": true,
            "balance_infos": [{
                "currency": "CNY",
                "cash_balance": "100.50",
                "gift_balance": "20.00",
                "frozen_balance": "0.00",
                "credit_limit": "500.00",
                "credit_available": "380.00",
                "total_available": "500.50"
            }]
        }));
        assert!(result.success);
        let balance = result.data.unwrap().remove(0);
        assert_eq!(balance.remaining, Some(500.5));
        assert_eq!(balance.unit.as_deref(), Some("CNY"));
        assert_eq!(balance.is_valid, Some(true));

        let result = parse_mimo_balance(&json!({
            "is_available": false,
            "balance_infos": [{ "currency": "CNY", "frozen_balance": "12.00", "total_available": "12.00" }]
        }));
        let balance = result.data.unwrap().remove(0);
        assert_eq!(balance.remaining, Some(0.0));
        // 用完不算 Key 失效
        assert_eq!(balance.is_valid, Some(true));

        for body in [
            json!({}),
            json!({ "balance_infos": [] }),
            json!({ "balance_infos": [{}] }),
        ] {
            let result = parse_mimo_balance(&body);
            assert!(!result.success, "{body}");
            assert!(result.error.is_some());
        }
    }

    /// 余额接口只认供应商自己的域名（含子域、端口、大小写、末尾的点）；中转站地址里
    /// 带着这些域名不算，否则会拿中转站的 Key 去查供应商余额。
    #[test]
    fn balance_provider_is_detected_by_host_not_substring() {
        for url in [
            "https://api.deepseek.com/anthropic",
            "HTTPS://API.DEEPSEEK.COM",
            "https://eu.api.deepseek.com:8443/v1",
            "https://api.deepseek.com./v1",
            "api.deepseek.com/v1",
        ] {
            assert!(
                matches!(detect_provider(url), Some(BalanceProvider::DeepSeek)),
                "{url}"
            );
        }
        assert!(matches!(
            detect_provider("https://openrouter.ai/api/v1"),
            Some(BalanceProvider::OpenRouter)
        ));
        assert!(matches!(
            detect_provider("https://api.xiaomimimo.com/anthropic"),
            Some(BalanceProvider::Mimo)
        ));
        // Token Plan 地址是另一套 Key，不能拿去查按量余额
        assert!(detect_provider("https://token-plan-cn.xiaomimimo.com/anthropic").is_none());
        for url in [
            "https://relay.example.com/api.deepseek.com/v1",
            "https://relay.example.com/v1?upstream=https://api.deepseek.com",
            "https://api.deepseek.com.relay.example.com/v1",
            "https://xapi.deepseek.com/v1",
            "https://relay.example.com/openrouter.ai/api/v1",
            "https://openrouter.ai.cn/api",
        ] {
            assert!(detect_provider(url).is_none(), "{url}");
        }
    }

    #[test]
    fn api88_detection_uses_the_https_origin_of_88api_hosts_only() {
        for (base_url, origin) in [
            ("https://api.88api.ai", "https://api.88api.ai"),
            ("https://api.88api.ai/v1", "https://api.88api.ai"),
            ("https://88api.ai/v1/", "https://88api.ai"),
            ("HTTPS://API.88API.AI", "https://api.88api.ai"),
            ("https://api.88api.net", "https://api.88api.net"),
            ("https://api.88api.net/v1", "https://api.88api.net"),
            ("https://88api.net./v1", "https://88api.net"),
            ("https://api.88api.net:443/v1", "https://api.88api.net"),
        ] {
            assert_eq!(
                api88_origin(base_url).as_deref(),
                Some(origin),
                "{base_url}"
            );
        }
        for base_url in [
            "http://api.88api.ai",
            "https://88api.ai.example.com",
            "https://example.com/88api.ai",
            "https://not88api.ai",
            "http://api.88api.net/v1",
            "https://88api.net.example.com/v1",
            "https://example.com/88api.net/v1",
            "api.88api.net/v1",
            "",
        ] {
            assert!(api88_origin(base_url).is_none(), "{base_url}");
        }
        assert!(matches!(
            detect_provider("https://api.88api.ai/v1"),
            Some(BalanceProvider::Api88(_))
        ));
        assert!(matches!(
            detect_provider("https://api.88api.net/v1"),
            Some(BalanceProvider::Api88(origin)) if origin == "https://api.88api.net"
        ));
    }

    /// 2026-10-23 线上实测原文（Key 开了「允许查询用户额度」，不限额）。
    const API88_WALLET_BODY: &str = r#"{"code":true,"data":{"expires_at":0,"model_limits":{},"model_limits_enabled":false,"name":"test","object":"token_usage","total_available":-14386383,"total_granted":0,"total_used":14386383,"unlimited_quota":true,"user_quota":{"total_available":392024117933,"total_used":2702615323}},"message":"ok"}"#;

    #[test]
    fn api88_unlimited_key_shows_the_account_wallet_in_cny() {
        let body: serde_json::Value = serde_json::from_str(API88_WALLET_BODY).unwrap();
        let result = parse_88api_balance(&body);
        assert!(result.success);
        let data = result.data.unwrap();
        assert_eq!(data.len(), 1);
        assert_eq!(data[0].plan_name.as_deref(), Some("88API"));
        assert_eq!(data[0].remaining, Some(784048.235866));
        assert_eq!(data[0].unit.as_deref(), Some("CNY"));
        assert_eq!(data[0].is_valid, Some(true));
    }

    #[test]
    fn api88_limited_key_adds_its_own_quota_after_the_wallet() {
        let result = parse_88api_balance(&json!({
            "code": true,
            "data": {
                "unlimited_quota": false,
                "total_available": 2500000,
                "total_used": "2500000",
                "total_granted": 5000000,
                "user_quota": { "total_available": 500000, "total_used": 0 }
            }
        }));
        let data = result.data.unwrap();
        assert_eq!(data.len(), 2);
        assert_eq!(data[0].remaining, Some(1.0));
        assert_eq!(data[1].plan_name.as_deref(), Some("88API Key"));
        assert_eq!(data[1].remaining, Some(5.0));
        assert_eq!(data[1].used, Some(5.0));
        assert_eq!(data[1].total, Some(10.0));

        // 没开「允许查询用户额度」时只剩 Key 自己的额度
        let result = parse_88api_balance(&json!({
            "code": true,
            "data": { "unlimited_quota": false, "total_available": 500000, "total_used": 0, "total_granted": 500000 }
        }));
        let data = result.data.unwrap();
        assert_eq!(data.len(), 1);
        assert_eq!(data[0].plan_name.as_deref(), Some("88API Key"));
        assert_eq!(data[0].remaining, Some(1.0));
    }

    #[test]
    fn api88_reports_why_no_balance_can_be_shown() {
        let result = parse_88api_balance(&json!({
            "code": true,
            "data": { "unlimited_quota": true, "total_available": -100 }
        }));
        assert!(!result.success);
        assert!(result.data.is_none());
        assert!(result.error.unwrap().contains("Allow querying user quota"));

        for body in [
            json!({ "success": false, "message": "无效的令牌" }),
            json!({ "code": true, "data": null }),
            json!({ "code": true, "data": { "user_quota": { "total_available": "inf" } } }),
            json!({}),
        ] {
            let result = parse_88api_balance(&body);
            assert!(!result.success, "unexpected success for {body}");
            assert!(result.error.is_some());
        }
        let msg = parse_88api_balance(&json!({ "success": false, "message": "无效的令牌" }))
            .error
            .unwrap();
        assert_eq!(msg, "无效的令牌");
    }
}
