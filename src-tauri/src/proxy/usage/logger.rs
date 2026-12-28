//! Usage Logger - 记录 API 请求使用情况

use super::calculator::{CostBreakdown, CostCalculator, ModelPricing};
use super::codex_pricing::SpeedTier;
use super::parser::TokenUsage;
use super::peak_pricing::{self, PeakTier};
use crate::app_config::AppType;
use crate::database::{Database, PRICING_SOURCE_REQUEST, PRICING_SOURCE_RESPONSE};
use crate::error::AppError;
use crate::provider::BillingRates;
use crate::services::sql_helpers::{INPUT_TOKEN_SEMANTICS_FRESH, INPUT_TOKEN_SEMANTICS_TOTAL};
use crate::services::usage_stats::is_placeholder_pricing_model;
use rusqlite::OptionalExtension;
use sha2::{Digest, Sha256};

/// `proxy_request_logs.error_message` 的字符数上限。上游错误体（中转站整页
/// HTML、长 JSON）原样入库时，高频报错能把库撑到数 GB（#6706）。按字符而非
/// 字节截断，不会切坏 UTF-8；取值与 Pi 会话导入的 errorMessage 上限一致。
pub(crate) const MAX_ERROR_MESSAGE_CHARS: usize = 4096;

/// 保留错误信息的前 `MAX_ERROR_MESSAGE_CHARS` 个字符：状态行、错误码和
/// 错误描述都在开头，定位问题足够。
fn bound_error_message(message: &str) -> &str {
    match message.char_indices().nth(MAX_ERROR_MESSAGE_CHARS) {
        Some((byte_index, _)) => &message[..byte_index],
        None => message,
    }
}

#[derive(Debug, PartialEq, Eq)]
struct UsageSemantic {
    app_type: String,
    provider_id: String,
    model: String,
    input_token_semantics: i64,
    input_tokens: u32,
    output_tokens: u32,
    cache_read_tokens: u32,
    cache_creation_tokens: u32,
    cache_creation_1h_tokens: u32,
    status_code: u16,
}

impl UsageSemantic {
    fn from_log(log: &RequestLog, input_token_semantics: i64) -> Self {
        let cache_creation_1h_tokens = log
            .usage
            .cache_creation_1h_tokens
            .min(log.usage.cache_creation_tokens);
        Self {
            app_type: log.app_type.clone(),
            provider_id: log.provider_id.clone(),
            model: log.model.clone(),
            input_token_semantics,
            input_tokens: log.usage.input_tokens,
            output_tokens: log.usage.output_tokens,
            cache_read_tokens: log.usage.cache_read_tokens,
            cache_creation_tokens: log.usage.cache_creation_tokens,
            cache_creation_1h_tokens,
            status_code: log.status_code,
        }
    }

    fn sha256(&self) -> String {
        let mut fields: Vec<serde_json::Value> = vec![
            self.app_type.as_str().into(),
            self.provider_id.as_str().into(),
            self.model.as_str().into(),
            self.input_token_semantics.into(),
            self.input_tokens.into(),
            self.output_tokens.into(),
            self.cache_read_tokens.into(),
            self.cache_creation_tokens.into(),
        ];
        // 旧行补列后 1h 数量为 0，重放时必须保留原来的九字段后备 ID。
        if self.cache_creation_1h_tokens != 0 {
            fields.push(self.cache_creation_1h_tokens.into());
        }
        fields.push(self.status_code.into());
        let encoded = serde_json::to_vec(&fields).expect("usage semantic fields are serializable");
        Sha256::digest(encoded)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

/// 请求日志
#[derive(Debug, Clone)]
pub struct RequestLog {
    pub request_id: String,
    pub provider_id: String,
    pub app_type: String,
    pub model: String,
    pub request_model: String,
    /// 写入时实际用于计价的模型名（pricing_model_source 解析后的结果）。
    /// 落库供回填使用：缺价行补价后必须按写入时的基准重算，而不是
    /// 用 model/request_model 猜——路由接管下三者可能各不相同。
    /// 错误行（未计价）为空字符串。
    pub pricing_model: String,
    pub usage: TokenUsage,
    pub cost: Option<CostBreakdown>,
    pub latency_ms: u64,
    pub first_token_ms: Option<u64>,
    pub status_code: u16,
    pub error_message: Option<String>,
    pub session_id: Option<String>,
    /// 供应商类型（如 claude, claude_auth, codex, codex_oauth, gemini, gemini_cli, openrouter, github_copilot, xai_oauth, grokbuild 等）
    pub provider_type: Option<String>,
    /// 是否为流式请求
    pub is_streaming: bool,
    /// 成本倍数
    pub cost_multiplier: String,
    /// 计价档位：Codex 加价（`fast` / `ultrafast_x3` / `ultrafast_x6` / `long_context`，逗号分隔，见 `codex_pricing::pricing_tier`）
    /// 或 DeepSeek 峰谷（`peak` / `off_peak`，见 `peak_pricing`）
    pub pricing_tier: Option<&'static str>,
}

/// 使用量记录器
pub struct UsageLogger<'a> {
    db: &'a Database,
    reasoning_effort: Option<&'a str>,
    speed: SpeedTier,
    stream_error: Option<(u16, String)>,
}

impl<'a> UsageLogger<'a> {
    pub fn new(db: &'a Database) -> Self {
        Self {
            db,
            reasoning_effort: None,
            speed: SpeedTier::Standard,
            stream_error: None,
        }
    }

    pub fn with_reasoning_effort(mut self, effort: Option<&'a str>) -> Self {
        self.reasoning_effort = effort;
        self
    }

    /// 请求跑在 Codex 的哪个速度档（上游回报或客户端请求的 service_tier），按它加价
    pub(crate) fn with_speed(mut self, speed: SpeedTier) -> Self {
        self.speed = speed;
        self
    }

    pub(crate) fn with_stream_error(mut self, error: Option<(u16, String)>) -> Self {
        self.stream_error = error;
        self
    }

    /// 记录成功的请求
    pub fn log_request(&self, log: &RequestLog) -> Result<(), AppError> {
        let conn = crate::database::lock_conn!(self.db.conn);

        let (input_cost, output_cost, cache_read_cost, cache_creation_cost, total_cost) =
            if let Some(cost) = &log.cost {
                (
                    cost.input_cost.to_string(),
                    cost.output_cost.to_string(),
                    cost.cache_read_cost.to_string(),
                    cost.cache_creation_cost.to_string(),
                    cost.total_cost.to_string(),
                )
            } else {
                (
                    "0".to_string(),
                    "0".to_string(),
                    "0".to_string(),
                    "0".to_string(),
                    "0".to_string(),
                )
            };

        let created_at = chrono::Utc::now().timestamp();
        let input_token_semantics =
            if crate::services::sql_helpers::is_cache_inclusive_app(log.app_type.as_str()) {
                INPUT_TOKEN_SEMANTICS_TOTAL
            } else {
                INPUT_TOKEN_SEMANTICS_FRESH
            };
        let semantic = UsageSemantic::from_log(log, input_token_semantics);
        let existing = Self::load_existing_semantic(&conn, &log.request_id)?;

        // agy may import counters before the stream callback. Enrich the row
        // with proxy diagnostics without replacing real counters with zeros.
        if log.app_type == "agy"
            && log.is_streaming
            && !log.usage.has_billable_tokens()
            && matches!(&existing, Some((Some(source), _)) if source == "agy_session")
        {
            conn.execute(
                "UPDATE proxy_request_logs SET provider_id=?2, latency_ms=?3, first_token_ms=COALESCE(?4,first_token_ms),
                    status_code=?5, error_message=?6, reasoning_effort=?7
                 WHERE request_id=?1 AND data_source='agy_session'",
                rusqlite::params![log.request_id, log.provider_id, log.latency_ms, log.first_token_ms,
                    log.status_code, log.error_message.as_deref().map(bound_error_message), self.reasoning_effort],
            )?;
            crate::usage_events::notify_log_recorded();
            return Ok(());
        }

        let (request_id, replace_session_log, collision) = match existing {
            None => (log.request_id.clone(), false, false),
            // 会话日志先导入了同一个请求（Antigravity 的 genai 请求和会话导入共用
            // `agy:<会话>:<步骤>`）：以代理这份为准，带着真实的供应商替换掉。
            Some((data_source, _existing_semantic))
                if matches!(data_source.as_deref(), Some("session_log" | "agy_session")) =>
            {
                (log.request_id.clone(), true, false)
            }
            Some((data_source, existing_semantic))
                if data_source.as_deref().unwrap_or("proxy") == "proxy"
                    && existing_semantic == semantic =>
            {
                return Ok(());
            }
            Some(_) => {
                let fallback = format!("{}:collision:{}", log.request_id, semantic.sha256());
                if let Some((data_source, existing_semantic)) =
                    Self::load_existing_semantic(&conn, &fallback)?
                {
                    if data_source.as_deref().unwrap_or("proxy") == "proxy"
                        && existing_semantic == semantic
                    {
                        return Ok(());
                    }
                    return Err(AppError::Database(format!(
                        "usage collision fallback 主键发生 SHA-256 冲突: {fallback}"
                    )));
                }
                (fallback, false, true)
            }
        };

        let cache_creation_1h_tokens = log
            .usage
            .cache_creation_1h_tokens
            .min(log.usage.cache_creation_tokens);
        let insert_verb = if replace_session_log {
            "INSERT OR REPLACE"
        } else {
            "INSERT OR IGNORE"
        };
        let error_message = log.error_message.as_deref().map(bound_error_message);
        let sql = format!(
            "{insert_verb} INTO proxy_request_logs (
                request_id, provider_id, app_type, model, request_model, pricing_model,
                input_tokens, output_tokens, cache_read_tokens, cache_creation_tokens,
                cache_creation_1h_tokens, input_token_semantics,
                input_cost_usd, output_cost_usd, cache_read_cost_usd, cache_creation_cost_usd, total_cost_usd,
                latency_ms, first_token_ms, status_code, error_message, session_id,
                provider_type, is_streaming, cost_multiplier, created_at, reasoning_effort,
                pricing_tier
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28)"
        );
        let affected_rows = conn
            .execute(
                &sql,
                rusqlite::params![
                    request_id,
                    log.provider_id,
                    log.app_type,
                    log.model,
                    log.request_model,
                    log.pricing_model,
                    log.usage.input_tokens,
                    log.usage.output_tokens,
                    log.usage.cache_read_tokens,
                    log.usage.cache_creation_tokens,
                    cache_creation_1h_tokens,
                    input_token_semantics,
                    input_cost,
                    output_cost,
                    cache_read_cost,
                    cache_creation_cost,
                    total_cost,
                    log.latency_ms as i64,
                    log.first_token_ms.map(|v| v as i64),
                    log.status_code as i64,
                    error_message,
                    log.session_id,
                    log.provider_type,
                    log.is_streaming as i64,
                    log.cost_multiplier,
                    created_at,
                    self.reasoning_effort,
                    log.pricing_tier,
                ],
            )
            .map_err(|e| AppError::Database(format!("记录请求日志失败: {e}")))?;

        if affected_rows > 0 {
            if collision {
                log::warn!(
                    "usage request_id collision: primary={}, fallback={request_id}",
                    log.request_id
                );
            }
            crate::usage_events::notify_log_recorded();
        }

        Ok(())
    }

    fn load_existing_semantic(
        conn: &rusqlite::Connection,
        request_id: &str,
    ) -> Result<Option<(Option<String>, UsageSemantic)>, AppError> {
        conn.query_row(
            "SELECT data_source, app_type, provider_id, model, input_token_semantics,
                    input_tokens, output_tokens, cache_read_tokens,
                    cache_creation_tokens, cache_creation_1h_tokens, status_code
             FROM proxy_request_logs WHERE request_id = ?1",
            [request_id],
            |row| {
                let cache_creation_tokens = row.get::<_, i64>(8)?.max(0) as u32;
                let cache_creation_1h_tokens =
                    (row.get::<_, i64>(9)?.max(0) as u32).min(cache_creation_tokens);
                Ok((
                    row.get(0)?,
                    UsageSemantic {
                        app_type: row.get(1)?,
                        provider_id: row.get(2)?,
                        model: row.get(3)?,
                        input_token_semantics: row.get(4)?,
                        input_tokens: row.get::<_, i64>(5)?.max(0) as u32,
                        output_tokens: row.get::<_, i64>(6)?.max(0) as u32,
                        cache_read_tokens: row.get::<_, i64>(7)?.max(0) as u32,
                        cache_creation_tokens,
                        cache_creation_1h_tokens,
                        status_code: row.get::<_, i64>(10)? as u16,
                    },
                ))
            },
        )
        .optional()
        .map_err(|error| AppError::Database(format!("查询 usage request_id 失败: {error}")))
    }

    /// 记录失败的请求（带请求上下文）
    ///
    /// `model` 是发往上游的模型名，`request_model` 是客户端请求里的原名（没映射时两者相同）。
    #[allow(clippy::too_many_arguments)]
    pub fn log_error_with_context(
        &self,
        request_id: String,
        provider_id: String,
        app_type: String,
        model: String,
        request_model: String,
        status_code: u16,
        error_message: String,
        latency_ms: u64,
        is_streaming: bool,
        session_id: Option<String>,
        provider_type: Option<String>,
    ) -> Result<(), AppError> {
        let log = RequestLog {
            request_id,
            provider_id,
            app_type,
            model,
            request_model,
            // 错误行未经过计价，留空（回填的 has_usage 闸门也不会碰全 0 行）
            pricing_model: String::new(),
            usage: TokenUsage::default(),
            cost: None,
            latency_ms,
            first_token_ms: None,
            status_code,
            error_message: Some(error_message),
            session_id,
            provider_type,
            is_streaming,
            cost_multiplier: "1.0".to_string(),
            pricing_tier: None,
        };

        self.log_request(&log)
    }

    /// 获取模型定价
    pub fn get_model_pricing(&self, model_id: &str) -> Result<Option<ModelPricing>, AppError> {
        self.db.cached_model_pricing(model_id)
    }

    /// 获取计费模式来源（按请求模型 / 按返回模型），只读应用级全局配置
    pub fn resolve_pricing_model_source(&self, app_type: &str) -> String {
        // Claude Desktop 网关没有独立的全局计费配置（proxy_config 的 CHECK 不含
        // claude-desktop），继承 claude 的设置。
        let default_app_type = match app_type.parse::<AppType>() {
            Ok(AppType::ClaudeDesktop) => AppType::Claude,
            Ok(app) => app,
            // 不认识的应用没有 proxy_config 行，和查不到行一样按返回模型计费。
            Err(_) => return PRICING_SOURCE_RESPONSE.to_string(),
        };
        match self.db.get_pricing_model_source_sync(&default_app_type) {
            Ok(value) if value == PRICING_SOURCE_RESPONSE || value == PRICING_SOURCE_REQUEST => {
                value
            }
            Ok(value) => {
                log::warn!("[USG-003] 计费模式无效 (app_type={app_type}): {value}");
                PRICING_SOURCE_RESPONSE.to_string()
            }
            Err(e) => {
                log::warn!("[USG-003] 获取计费模式失败 (app_type={app_type}): {e}");
                PRICING_SOURCE_RESPONSE.to_string()
            }
        }
    }

    /// 计算并记录请求。`rates` 是供应商的计费倍率和峰谷时段，Codex 速度档加价在这里叠上。
    #[allow(clippy::too_many_arguments)]
    pub fn log_with_calculation(
        &self,
        request_id: String,
        provider_id: String,
        rates: impl Into<BillingRates>,
        app_type: String,
        model: String,
        request_model: String,
        pricing_model: String,
        usage: TokenUsage,
        latency_ms: u64,
        first_token_ms: Option<u64>,
        status_code: u16,
        session_id: Option<String>,
        provider_type: Option<String>,
        is_streaming: bool,
    ) -> Result<(), AppError> {
        let rates = rates.into();
        // 按开始时间算：日志在请求结束时才记
        let started_at = chrono::Utc::now().timestamp() - (latency_ms / 1000) as i64;
        let multiplier = super::codex_pricing::proxy_multiplier(
            &app_type,
            &pricing_model,
            self.speed,
            started_at,
            rates.multiplier,
        );
        let peak_tier = peak_pricing::tier(rates.peak, &pricing_model, started_at);
        let pricing_tier = super::codex_pricing::pricing_tier(
            &app_type,
            &pricing_model,
            self.speed,
            started_at,
            usage.input_tokens,
        )
        .or(peak_tier.map(PeakTier::as_str));
        let mut pricing = self.get_model_pricing(&pricing_model)?;
        if let Some(price) = pricing.as_mut() {
            super::codex_pricing::adjust_context(
                price,
                &app_type,
                &pricing_model,
                usage.input_tokens,
            );
            if let Some(tier) = peak_tier {
                peak_pricing::adjust(price, &pricing_model, tier);
            }
        }

        let has_usage = usage.input_tokens > 0
            || usage.output_tokens > 0
            || usage.cache_read_tokens > 0
            || usage.cache_creation_tokens > 0;

        if pricing.is_none() && has_usage && !is_placeholder_pricing_model(&pricing_model) {
            log::warn!("[USG-002] 模型定价未找到，成本将记录为 0: {pricing_model}");
        }

        let cost =
            CostCalculator::try_calculate_for_app(&app_type, &usage, pricing.as_ref(), multiplier);

        let log = RequestLog {
            request_id,
            provider_id,
            app_type,
            model,
            request_model,
            pricing_model,
            usage,
            cost,
            latency_ms,
            first_token_ms,
            // Preserve both numeric codes, never the arbitrary contents of an SSE frame.
            status_code: self.stream_error.as_ref().map_or(status_code, |e| e.0),
            error_message: self
                .stream_error
                .as_ref()
                .map(|(_, reason)| format!("HTTP {status_code} / {reason}")),
            session_id,
            provider_type,
            is_streaming,
            cost_multiplier: multiplier.normalize().to_string(),
            pricing_tier,
        };

        self.log_request(&log)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal::Decimal;

    #[test]
    fn peak_tier_follows_the_request_start_and_stacks_with_the_multiplier() -> Result<(), AppError>
    {
        let db = Database::memory()?;
        let mut provider = crate::provider::Provider::with_id(
            "ds".into(),
            "DeepSeek".into(),
            serde_json::json!({"env": {"ANTHROPIC_BASE_URL": "https://api.deepseek.com/anthropic"}}),
            None,
        );
        provider.meta = Some(crate::provider::ProviderMeta {
            billing_multiplier: Some("0.5".into()),
            ..Default::default()
        });
        let mut disabled = provider.clone();
        disabled.meta.as_mut().unwrap().peak_pricing = Some(false);
        for (id, provider, start, model) in [
            ("peak", &provider, "2026-12-18T02:00:00Z", "deepseek-v4-pro"),
            ("off", &provider, "2026-12-18T04:00:00Z", "deepseek-v4-pro"),
            (
                "disabled",
                &disabled,
                "2026-12-18T04:00:00Z",
                "deepseek-v4-pro",
            ),
            ("other", &provider, "2026-12-18T04:00:00Z", "deepseek-v3.2"),
        ] {
            let start = chrono::DateTime::parse_from_rfc3339(start).unwrap();
            let elapsed = chrono::Utc::now().timestamp() - start.timestamp();
            UsageLogger::new(&db).log_with_calculation(
                id.into(),
                "ds".into(),
                crate::provider::billing_rates(provider),
                "claude".into(),
                model.into(),
                model.into(),
                model.into(),
                TokenUsage {
                    input_tokens: 1000000,
                    ..Default::default()
                },
                elapsed as u64 * 1000,
                None,
                200,
                None,
                None,
                false,
            )?;
        }
        let conn = crate::database::lock_conn!(db.conn);
        for (id, tier, total) in [
            ("peak", Some("peak"), Some(0.66)),
            ("off", Some("off_peak"), Some(0.33)),
            ("disabled", None, Some(0.66)),
            ("other", None, None),
        ] {
            let (stored, cost): (Option<String>, f64) = conn.query_row(
                "SELECT pricing_tier, CAST(total_cost_usd AS REAL) FROM proxy_request_logs
                 WHERE request_id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            assert_eq!(stored.as_deref(), tier, "{id}");
            if let Some(total) = total {
                assert!((cost - total).abs() < 1e-9, "{id}: {cost}");
            }
        }
        Ok(())
    }

    #[test]
    fn billing_multiplier_applies_to_all_models_and_preserves_history() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute_batch(r#"INSERT INTO providers (id, app_type, name, settings_config, meta)
              VALUES ('discount', 'claude', 'Discount', '{}', '{"billingMultiplier":"0.5","costMultiplier":"9"}'),
                     ('discount', 'codex', 'Other app', '{}', '{}');
              INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
              VALUES ('billing-a', 'A', '2', '10'), ('billing-b', 'B', '4', '20');"#)?;
        }
        let logger = UsageLogger::new(&db);
        for (id, app, model) in [
            ("first", "claude", "billing-a"),
            ("second", "claude", "billing-b"),
            ("other", "codex", "billing-a"),
            ("missing", "claude", "billing-missing"),
        ] {
            logger.log_with_calculation(
                id.into(),
                "discount".into(),
                crate::provider::billing_multiplier(
                    &db.get_provider_by_id("discount", &app.parse::<AppType>().unwrap())?
                        .unwrap(),
                ),
                app.into(),
                model.into(),
                model.into(),
                model.into(),
                TokenUsage {
                    input_tokens: 1000000,
                    ..Default::default()
                },
                1,
                None,
                200,
                None,
                None,
                false,
            )?;
        }
        {
            let conn = crate::database::lock_conn!(db.conn);
            for (id, expected) in [
                ("first", "1.000000"),
                ("second", "2.000000"),
                ("other", "2.000000"),
            ] {
                let total: String = conn.query_row(
                    "SELECT total_cost_usd FROM proxy_request_logs WHERE request_id=?1",
                    [id],
                    |r| r.get(0),
                )?;
                assert_eq!(
                    total.parse::<Decimal>().unwrap(),
                    expected.parse::<Decimal>().unwrap()
                );
            }
            let stored: String = conn.query_row(
                "SELECT cost_multiplier FROM proxy_request_logs WHERE request_id='missing'",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(stored, "0.5");
            conn.execute(
                "UPDATE providers SET meta='{}' WHERE id='discount' AND app_type='claude'",
                [],
            )?;
            let old: String = conn.query_row(
                "SELECT cost_multiplier FROM proxy_request_logs WHERE request_id='first'",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(old, "0.5");
        }
        logger.log_with_calculation(
            "reset".into(),
            "discount".into(),
            Decimal::ONE,
            "claude".into(),
            "billing-a".into(),
            "billing-a".into(),
            "billing-a".into(),
            TokenUsage {
                input_tokens: 1000000,
                ..Default::default()
            },
            1,
            None,
            200,
            None,
            None,
            true,
        )?;
        let conn = crate::database::lock_conn!(db.conn);
        let stored: String = conn.query_row(
            "SELECT cost_multiplier FROM proxy_request_logs WHERE request_id='reset'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(stored, "1");
        Ok(())
    }

    #[test]
    fn billing_multiplier_validates_decimal_bounds() {
        for raw in ["-1", "NaN", "inf", "1001", "abc", "", "1e2"] {
            assert!(
                crate::provider::parse_billing_multiplier(raw).is_err(),
                "{raw}"
            );
        }
        for raw in ["0", "0.5", "1", "1.5", "1000"] {
            assert!(
                crate::provider::parse_billing_multiplier(raw).is_ok(),
                "{raw}"
            );
        }
    }

    fn request_log(request_id: &str, input_tokens: u32) -> RequestLog {
        RequestLog {
            request_id: request_id.to_string(),
            provider_id: "provider-1".to_string(),
            app_type: "codex".to_string(),
            model: "gpt-5.6".to_string(),
            request_model: "gpt-5.6".to_string(),
            pricing_model: "gpt-5.6".to_string(),
            usage: TokenUsage {
                input_tokens,
                output_tokens: 5,
                cache_read_tokens: 2,
                cache_creation_tokens: 0,
                cache_creation_1h_tokens: 0,
                model: None,
                message_id: Some("resp-1".to_string()),
            },
            cost: None,
            latency_ms: 10,
            first_token_ms: Some(2),
            status_code: 200,
            error_message: None,
            session_id: None,
            provider_type: Some("codex".to_string()),
            is_streaming: true,
            cost_multiplier: "1".to_string(),
            pricing_tier: None,
        }
    }

    #[test]
    fn codex_surcharges_are_labelled_and_stack_on_the_provider_multiplier() -> Result<(), AppError>
    {
        let db = Database::memory()?;
        let log = |id: &str, speed: SpeedTier, input_tokens: u32| {
            UsageLogger::new(&db)
                .with_speed(speed)
                .log_with_calculation(
                    id.to_string(),
                    "provider-1".into(),
                    Decimal::new(15, 1),
                    "codex".into(),
                    "gpt-6.3-astra".into(),
                    "gpt-6.3-astra".into(),
                    "gpt-6.3-astra".into(),
                    TokenUsage {
                        input_tokens,
                        output_tokens: 5,
                        ..Default::default()
                    },
                    10,
                    None,
                    200,
                    None,
                    None,
                    false,
                )
        };
        log("standard", SpeedTier::Standard, 10)?;
        log("fast", SpeedTier::Fast, 10)?;
        log("both", SpeedTier::Fast, 300_000)?;
        log("long", SpeedTier::Standard, 300_000)?;

        for (id, multiplier, tier) in [
            ("standard", "1.5", None),
            ("fast", "3", Some("fast")),
            ("both", "3", Some("fast,long_context")),
            ("long", "1.5", Some("long_context")),
        ] {
            let detail = db.get_request_detail(id)?.expect("logged request");
            assert_eq!(detail.cost_multiplier, multiplier, "{id}");
            assert_eq!(detail.pricing_tier.as_deref(), tier, "{id}");
        }
        Ok(())
    }

    #[test]
    fn legacy_codex_session_rows_get_a_derived_tier() -> Result<(), AppError> {
        let db = Database::memory()?;
        crate::database::lock_conn!(db.conn).execute_batch(
            "INSERT INTO proxy_request_logs (request_id, provider_id, app_type, model,
                input_tokens, input_token_semantics, cost_multiplier, latency_ms, status_code,
                created_at, data_source)
             VALUES
                ('session-fast', '_codex_session', 'codex', 'gpt-6.3-astra', 10, 1, '2', 0, 200, 1, 'codex_session'),
                ('session-long', '_codex_session', 'codex', 'gpt-6.3-astra', 300000, 1, '1', 0, 200, 2, 'codex_session'),
                ('proxy-two', 'provider-1', 'codex', 'gpt-6.3-astra', 10, 1, '2', 0, 200, 3, 'proxy');",
        )?;
        for (id, tier) in [
            ("session-fast", Some("fast")),
            ("session-long", Some("long_context")),
            // A routed ×2 may be the provider's own multiplier.
            ("proxy-two", None),
        ] {
            let detail = db.get_request_detail(id)?.expect("stored request");
            assert_eq!(detail.pricing_tier.as_deref(), tier, "{id}");
        }
        Ok(())
    }

    #[test]
    fn test_reasoning_effort_round_trips_through_usage_queries() -> Result<(), AppError> {
        let db = Database::memory()?;
        UsageLogger::new(&db)
            .with_reasoning_effort(Some("xhigh"))
            .log_request(&request_log("with-effort", 10))?;
        UsageLogger::new(&db).log_request(&request_log("without-effort", 20))?;

        let logs =
            db.get_request_logs(&crate::services::usage_stats::LogFilters::default(), 0, 20)?;
        assert_eq!(logs.total, 2);
        for log in logs.data {
            let expected = (log.request_id == "with-effort").then_some("xhigh");
            assert_eq!(log.reasoning_effort.as_deref(), expected);
            let detail = db.get_request_detail(&log.request_id)?.unwrap();
            assert_eq!(detail.reasoning_effort.as_deref(), expected);
            let json = serde_json::to_value(&detail).unwrap();
            assert_eq!(
                json.get("reasoningEffort")
                    .and_then(serde_json::Value::as_str),
                expected
            );
        }
        Ok(())
    }

    #[test]
    fn test_log_request() -> Result<(), AppError> {
        let db = Database::memory()?;

        // 插入测试定价
        {
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
                 VALUES ('test-model', 'Test Model', '3.0', '15.0')",
                [],
            )
            .unwrap();
        }

        let logger = UsageLogger::new(&db);

        let usage = TokenUsage {
            input_tokens: 1000,
            output_tokens: 500,
            cache_read_tokens: 0,
            cache_creation_tokens: 0,
            cache_creation_1h_tokens: 0,
            model: None,
            message_id: None,
        };

        logger.log_with_calculation(
            "req-123".to_string(),
            "provider-1".to_string(),
            Decimal::ONE,
            "claude".to_string(),
            "test-model".to_string(),
            "req-model".to_string(),
            "test-model".to_string(),
            usage,
            100,
            None,
            200,
            None,
            Some("claude".to_string()),
            false,
        )?;

        // 验证记录已插入
        let conn = crate::database::lock_conn!(db.conn);
        let (count, request_model): (i64, String) = conn
            .query_row(
                "SELECT COUNT(*), request_model FROM proxy_request_logs WHERE request_id = 'req-123'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(count, 1);
        assert_eq!(request_model, "req-model");
        Ok(())
    }

    #[test]
    fn identical_replay_writes_and_notifies_once() -> Result<(), AppError> {
        let db = Database::memory()?;
        let logger = UsageLogger::new(&db);
        crate::usage_events::take_test_notify_count();
        let log = request_log("stable-id", 10);

        logger.log_request(&log)?;
        logger.log_request(&log)?;

        let conn = crate::database::lock_conn!(db.conn);
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM proxy_request_logs WHERE request_id = 'stable-id'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(count, 1);
        assert_eq!(crate::usage_events::take_test_notify_count(), 1);
        Ok(())
    }

    #[test]
    fn semantic_collision_uses_deterministic_idempotent_fallback() -> Result<(), AppError> {
        let db = Database::memory()?;
        let logger = UsageLogger::new(&db);
        crate::usage_events::take_test_notify_count();
        let first = request_log("shared-id", 10);
        let second = request_log("shared-id", 20);

        logger.log_request(&first)?;
        logger.log_request(&second)?;
        logger.log_request(&second)?;

        let conn = crate::database::lock_conn!(db.conn);
        let rows: Vec<(String, i64)> = conn
            .prepare(
                "SELECT request_id, input_tokens FROM proxy_request_logs ORDER BY input_tokens",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], ("shared-id".to_string(), 10));
        assert!(rows[1].0.starts_with("shared-id:collision:"));
        assert_eq!(rows[1].1, 20);
        assert_eq!(crate::usage_events::take_test_notify_count(), 2);
        Ok(())
    }

    #[test]
    fn replay_reuses_pre_upgrade_collision_id_without_notifying() -> Result<(), AppError> {
        let db = Database::memory()?;
        let logger = UsageLogger::new(&db);
        // The old writer hashed these nine fields, before the 1h column existed.
        let legacy = br#"["codex","provider-1","gpt-5.6",1,20,5,2,0,200]"#;
        let fallback = format!("shared-id:collision:{:x}", Sha256::digest(legacy));
        {
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, app_type, provider_id, model, input_token_semantics,
                    input_tokens, output_tokens, cache_read_tokens, latency_ms, status_code, created_at
                 ) VALUES
                    ('shared-id', 'codex', 'provider-1', 'gpt-5.6', 1, 10, 5, 2, 10, 200, 1),
                    (?1, 'codex', 'provider-1', 'gpt-5.6', 1, 20, 5, 2, 10, 200, 1)",
                [&fallback],
            )?;
        }
        crate::usage_events::take_test_notify_count();
        logger.log_request(&request_log("shared-id", 20))?;

        let conn = crate::database::lock_conn!(db.conn);
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM proxy_request_logs", [], |row| {
            row.get(0)
        })?;
        assert_eq!(count, 2);
        assert_eq!(crate::usage_events::take_test_notify_count(), 0);
        Ok(())
    }

    #[test]
    fn collision_ids_distinguish_one_hour_cache_writes() -> Result<(), AppError> {
        let db = Database::memory()?;
        let logger = UsageLogger::new(&db);
        let mut log = request_log("mixed-cache", 20);
        log.app_type = "claude".to_string();
        log.usage.cache_creation_tokens = 10;
        for one_hour in [0, 3, 7, 3, 7] {
            log.usage.cache_creation_1h_tokens = one_hour;
            logger.log_request(&log)?;
        }
        let conn = crate::database::lock_conn!(db.conn);
        let mut stmt = conn.prepare(
            "SELECT cache_creation_1h_tokens FROM proxy_request_logs ORDER BY cache_creation_1h_tokens",
        )?;
        let counts = stmt
            .query_map([], |row| row.get::<_, i64>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        assert_eq!(counts, [0, 3, 7]);
        Ok(())
    }

    #[test]
    fn only_session_log_primary_rows_may_be_replaced() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = crate::database::lock_conn!(db.conn);
            for (request_id, data_source) in [
                ("session-primary", "session_log"),
                ("codex-primary", "codex_session"),
            ] {
                conn.execute(
                    "INSERT INTO proxy_request_logs (
                        request_id, provider_id, app_type, model, input_tokens,
                        output_tokens, cache_read_tokens, cache_creation_tokens,
                        latency_ms, status_code, created_at, data_source
                     ) VALUES (?1, '_session', 'claude', 'old', 1, 1, 0, 0, 0, 200, 1, ?2)",
                    rusqlite::params![request_id, data_source],
                )?;
            }
        }
        let logger = UsageLogger::new(&db);

        let mut session_replacement = request_log("session-primary", 10);
        session_replacement.app_type = "claude".to_string();
        logger.log_request(&session_replacement)?;
        logger.log_request(&request_log("codex-primary", 20))?;

        let conn = crate::database::lock_conn!(db.conn);
        let session_source: String = conn.query_row(
            "SELECT data_source FROM proxy_request_logs WHERE request_id = 'session-primary'",
            [],
            |row| row.get(0),
        )?;
        let codex_input: i64 = conn.query_row(
            "SELECT input_tokens FROM proxy_request_logs WHERE request_id = 'codex-primary'",
            [],
            |row| row.get(0),
        )?;
        let fallback_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM proxy_request_logs
             WHERE request_id LIKE 'codex-primary:collision:%'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(session_source, "proxy");
        assert_eq!(codex_input, 1);
        assert_eq!(fallback_count, 1);
        Ok(())
    }

    #[test]
    fn claude_desktop_proxy_replaces_matching_session_log_row() -> Result<(), AppError> {
        let db = Database::memory()?;
        {
            let conn = crate::database::lock_conn!(db.conn);
            conn.execute(
                "INSERT INTO proxy_request_logs (
                    request_id, provider_id, app_type, model, input_tokens,
                    output_tokens, cache_read_tokens, cache_creation_tokens,
                    latency_ms, status_code, created_at, data_source
                 ) VALUES ('session:msg_desktop', '_session', 'claude',
                    'claude-sonnet-4-5', 10, 5, 2, 1, 0, 200, 1, 'session_log')",
                [],
            )?;
        }

        let usage = TokenUsage {
            input_tokens: 10,
            output_tokens: 5,
            cache_read_tokens: 2,
            cache_creation_tokens: 1,
            cache_creation_1h_tokens: 0,
            model: Some("claude-sonnet-4-5".to_string()),
            message_id: Some("msg_desktop".to_string()),
        };
        let request_id = usage.dedup_request_id(crate::proxy::usage::parser::dedup_scope_for_app(
            "claude-desktop",
            "desktop-provider",
        ));
        let mut proxy_log = request_log(&request_id, 10);
        proxy_log.provider_id = "desktop-provider".to_string();
        proxy_log.app_type = "claude-desktop".to_string();
        proxy_log.model = "claude-sonnet-4-5".to_string();
        proxy_log.request_model = "claude-sonnet-4-5".to_string();
        proxy_log.pricing_model = "claude-sonnet-4-5".to_string();
        proxy_log.usage = usage;

        UsageLogger::new(&db).log_request(&proxy_log)?;

        let conn = crate::database::lock_conn!(db.conn);
        let (count, source, app_type): (i64, String, String) = conn.query_row(
            "SELECT COUNT(*), data_source, app_type FROM proxy_request_logs
             WHERE request_id = 'session:msg_desktop'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        assert_eq!(count, 1);
        assert_eq!(source, "proxy");
        assert_eq!(app_type, "claude-desktop");
        Ok(())
    }

    #[test]
    fn test_log_error() -> Result<(), AppError> {
        let db = Database::memory()?;
        let logger = UsageLogger::new(&db);

        logger.log_error_with_context(
            "req-error".to_string(),
            "provider-1".to_string(),
            "claude".to_string(),
            "unknown-model".to_string(),
            "unknown-model".to_string(),
            500,
            "Internal Server Error".to_string(),
            50,
            false,
            None,
            None,
        )?;

        // 验证错误记录已插入
        let conn = crate::database::lock_conn!(db.conn);
        let (status, error): (i64, Option<String>) = conn
            .query_row(
                "SELECT status_code, error_message FROM proxy_request_logs WHERE request_id = 'req-error'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(status, 500);
        assert_eq!(error, Some("Internal Server Error".to_string()));
        Ok(())
    }

    #[test]
    fn bound_error_message_keeps_char_boundaries() {
        assert_eq!(bound_error_message(""), "");
        assert_eq!(bound_error_message("short"), "short");

        let exact = "e".repeat(MAX_ERROR_MESSAGE_CHARS);
        assert_eq!(bound_error_message(&exact), exact);

        // 3 字节（汉）与 4 字节（emoji）字符：按字符计数，截断点落在字符边界
        for unit in ["汉", "🦀"] {
            let long = unit.repeat(MAX_ERROR_MESSAGE_CHARS + 1);
            let bounded = bound_error_message(&long);
            assert_eq!(bounded.chars().count(), MAX_ERROR_MESSAGE_CHARS);
            assert_eq!(bounded, unit.repeat(MAX_ERROR_MESSAGE_CHARS));
        }
    }

    #[test]
    fn log_error_bounds_oversized_error_message() -> Result<(), AppError> {
        let db = Database::memory()?;
        let logger = UsageLogger::new(&db);

        // #6706：中转站返回数 MB 的整页 HTML 报错，不能原样入库
        let prefix = "HTTP 502 Bad Gateway: <html><title>上游错误</title>";
        let body = format!("{prefix}{}", "🦀".repeat(MAX_ERROR_MESSAGE_CHARS * 100));
        logger.log_error_with_context(
            "req-huge-error".to_string(),
            "provider-1".to_string(),
            "claude".to_string(),
            "claude-sonnet-4-5".to_string(),
            "claude-sonnet-4-5".to_string(),
            502,
            body,
            50,
            false,
            None,
            None,
        )?;

        let conn = crate::database::lock_conn!(db.conn);
        let stored: String = conn.query_row(
            "SELECT error_message FROM proxy_request_logs WHERE request_id = 'req-huge-error'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(stored.chars().count(), MAX_ERROR_MESSAGE_CHARS);
        assert!(stored.starts_with(prefix));
        Ok(())
    }

    #[test]
    fn grokbuild_logs_total_input_token_semantics() -> Result<(), AppError> {
        let db = Database::memory()?;
        let logger = UsageLogger::new(&db);
        let log = RequestLog {
            request_id: "grok-semantics".to_string(),
            provider_id: "grok-provider".to_string(),
            app_type: "grokbuild".to_string(),
            model: "grok-4.5".to_string(),
            request_model: "grok-4.5".to_string(),
            pricing_model: String::new(),
            usage: TokenUsage::default(),
            cost: None,
            latency_ms: 1,
            first_token_ms: None,
            status_code: 200,
            error_message: None,
            session_id: None,
            provider_type: Some("grokbuild".to_string()),
            is_streaming: false,
            cost_multiplier: "1".to_string(),
            pricing_tier: None,
        };

        logger.log_request(&log)?;

        let conn = crate::database::lock_conn!(db.conn);
        let semantics: i64 = conn.query_row(
            "SELECT input_token_semantics FROM proxy_request_logs WHERE request_id = 'grok-semantics'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(semantics, INPUT_TOKEN_SEMANTICS_TOTAL);
        Ok(())
    }

    #[test]
    fn log_request_persists_and_clamps_cache_creation_1h_tokens() -> Result<(), AppError> {
        let db = Database::memory()?;
        let logger = UsageLogger::new(&db);

        let mut mixed = request_log("req-1h-mixed", 100);
        mixed.app_type = "claude".to_string();
        mixed.usage.cache_creation_tokens = 600;
        mixed.usage.cache_creation_1h_tokens = 400;
        logger.log_request(&mixed)?;

        let mut clamped = request_log("req-1h-clamped", 100);
        clamped.app_type = "claude".to_string();
        clamped.usage.cache_creation_tokens = 300;
        clamped.usage.cache_creation_1h_tokens = 500;
        logger.log_request(&clamped)?;
        // 幂等重放也应按钳位后的 1h 数量匹配，不触发 collision 分支
        logger.log_request(&clamped)?;

        let conn = crate::database::lock_conn!(db.conn);
        let mixed_row: (i64, i64) = conn.query_row(
            "SELECT cache_creation_tokens, cache_creation_1h_tokens
             FROM proxy_request_logs WHERE request_id = 'req-1h-mixed'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let clamped_row: (i64, i64, i64) = conn.query_row(
            "SELECT cache_creation_tokens, cache_creation_1h_tokens,
                    (SELECT COUNT(*) FROM proxy_request_logs WHERE request_id LIKE 'req-1h-clamped%')
             FROM proxy_request_logs WHERE request_id = 'req-1h-clamped'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        assert_eq!(mixed_row, (600, 400));
        assert_eq!(clamped_row, (300, 300, 1));
        Ok(())
    }
}
