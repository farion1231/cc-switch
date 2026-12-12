//! 用量统计拉取接口
//!
//! 给本机的其他程序读应用内的用量数据（编辑器插件、状态栏、统计面板等）。路由
//! 模式下请求都经过本地代理，客户端自己的统计拿不到真实用量，只能从这里拉。
//!
//! ## 鉴权
//!
//! 只监听回环地址由代理本身保证，另外要求 `Authorization: Bearer <gateway token>`，
//! 令牌和应用里 Claude Desktop gateway 用的是同一个（首个请求时生成，存在 settings
//! 表里）。没有令牌也能读到用量就等于把本机数据库开放给了任何本地进程。

use super::server::ProxyState;
use crate::proxy::ProxyError;
use crate::services::usage_stats::{LogFilters, PaginatedLogs, UsageSummary};
use axum::{
    extract::{Query, State},
    http::{header, HeaderMap},
    Json,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// 拉取接口的版本。字段只增不改；不兼容变更时升版本并保留旧路径。
pub const USAGE_API_VERSION: u32 = 1;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageQuery {
    /// 起始时间（毫秒时间戳，含）
    pub start_date: Option<i64>,
    /// 结束时间（毫秒时间戳，含）
    pub end_date: Option<i64>,
    /// 应用类型：claude / codex / gemini / grokbuild …
    pub app_type: Option<String>,
    pub provider_name: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageApiMeta {
    pub version: u32,
    /// 代理进程启动时间（毫秒时间戳），方便调用方识别重启
    pub proxy_started_at: Option<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSnapshot {
    pub meta: UsageApiMeta,
    pub summary: UsageSummary,
    pub by_app: Vec<crate::services::usage_stats::UsageSummaryByApp>,
    pub daily: Vec<crate::services::usage_stats::DailyStats>,
    pub providers: Vec<crate::services::usage_stats::ProviderStats>,
    pub models: Vec<crate::services::usage_stats::ModelStats>,
}

/// 代理进程启动时刻（毫秒时间戳）。`ProxyState.start_time` 是 `Instant`，
/// 只能换算成相对 `now` 的墙钟时间。
fn started_at_millis(state: &ProxyState) -> Option<i64> {
    let started = state.start_time.try_read().ok().and_then(|guard| *guard)?;
    let elapsed = chrono::Duration::from_std(started.elapsed()).ok()?;
    Some((chrono::Utc::now() - elapsed).timestamp_millis())
}

/// `GET /api/usage/snapshot`：一次拿齐汇总、分应用、每日趋势、供应商与模型维度。
///
/// 外部统计一般每几分钟拉一次，一次请求拿全比五个端点省事，也保证各维度
/// 看到的是同一时刻的快照。
pub async fn usage_snapshot(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Query(query): Query<UsageQuery>,
) -> Result<Json<UsageSnapshot>, ProxyError> {
    authorize(&state, &headers)?;

    let UsageQuery {
        start_date,
        end_date,
        app_type,
        provider_name,
        model,
    } = query;
    let proxy_started_at = started_at_millis(&state);
    let db = state.db.clone();
    let snapshot = tokio::task::spawn_blocking(move || -> Result<UsageSnapshot, ProxyError> {
        let summary = db
            .get_usage_summary(
                start_date,
                end_date,
                app_type.as_deref(),
                provider_name.as_deref(),
                model.as_deref(),
            )
            .map_err(|error| ProxyError::DatabaseError(error.to_string()))?;
        let by_app = db
            .get_usage_summary_by_app(
                start_date,
                end_date,
                provider_name.as_deref(),
                model.as_deref(),
            )
            .map_err(|error| ProxyError::DatabaseError(error.to_string()))?;
        let daily = db
            .get_daily_trends(
                start_date,
                end_date,
                app_type.as_deref(),
                provider_name.as_deref(),
                model.as_deref(),
            )
            .map_err(|error| ProxyError::DatabaseError(error.to_string()))?;
        let providers = db
            .get_provider_stats(
                start_date,
                end_date,
                app_type.as_deref(),
                provider_name.as_deref(),
                model.as_deref(),
            )
            .map_err(|error| ProxyError::DatabaseError(error.to_string()))?;
        let models = db
            .get_model_stats(
                start_date,
                end_date,
                app_type.as_deref(),
                provider_name.as_deref(),
                model.as_deref(),
            )
            .map_err(|error| ProxyError::DatabaseError(error.to_string()))?;

        Ok(UsageSnapshot {
            meta: UsageApiMeta {
                version: USAGE_API_VERSION,
                proxy_started_at,
            },
            summary,
            by_app,
            daily,
            providers,
            models,
        })
    })
    .await
    .map_err(|error| ProxyError::Internal(format!("用量查询任务失败: {error}")))??;

    Ok(Json(snapshot))
}

/// `GET /api/usage/logs`：分页请求日志，字段与界面「请求日志」一致。
///
/// 这里不复用 `#[serde(flatten)]`：axum 的 Query 走 serde_urlencoded，扁平化
/// 反序列化不支持，字段会被静默丢掉。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageLogsQuery {
    pub app_type: Option<String>,
    pub provider_name: Option<String>,
    pub model: Option<String>,
    pub status_code: Option<u16>,
    pub start_date: Option<i64>,
    pub end_date: Option<i64>,
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub page_size: Option<u32>,
}

impl UsageLogsQuery {
    fn into_parts(self) -> (LogFilters, u32, u32) {
        let page = self.page.unwrap_or(1).max(1);
        // 上限一页 500 条：调用方多半按时间窗口轮询，给太大只会拖长查询。
        let page_size = self.page_size.unwrap_or(100).clamp(1, 500);
        (
            LogFilters {
                app_type: self.app_type,
                provider_name: self.provider_name,
                model: self.model,
                status_code: self.status_code,
                start_date: self.start_date,
                end_date: self.end_date,
            },
            page,
            page_size,
        )
    }
}

pub async fn usage_logs(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    Query(query): Query<UsageLogsQuery>,
) -> Result<Json<PaginatedLogs>, ProxyError> {
    authorize(&state, &headers)?;

    let (filters, page, page_size) = query.into_parts();
    let db = state.db.clone();

    let logs = tokio::task::spawn_blocking(move || {
        db.get_request_logs(&filters, page, page_size)
            .map_err(|error| ProxyError::DatabaseError(error.to_string()))
    })
    .await
    .map_err(|error| ProxyError::Internal(format!("请求日志查询任务失败: {error}")))??;

    Ok(Json(logs))
}

/// `GET /api/usage/meta`：不需要筛选条件的元信息，供工具探测接口是否可用。
pub async fn usage_meta(
    State(state): State<ProxyState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ProxyError> {
    authorize(&state, &headers)?;

    Ok(Json(json!({
        "version": USAGE_API_VERSION,
        "snapshot": "/api/usage/snapshot",
        "logs": "/api/usage/logs",
        "startedAt": started_at_millis(&state),
    })))
}

fn authorize(state: &ProxyState, headers: &HeaderMap) -> Result<(), ProxyError> {
    let expected = crate::claude_desktop_config::get_or_create_gateway_token(state.db.as_ref())
        .map_err(|error| ProxyError::AuthError(error.to_string()))?;

    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .and_then(|value| {
            value
                .strip_prefix("Bearer ")
                .or_else(|| value.strip_prefix("bearer "))
        })
        .map(str::trim)
        .unwrap_or("");

    // 定长比较，避免按字节短路泄露令牌长度前缀。
    if token.len() != expected.len() || !constant_time_eq(token.as_bytes(), expected.as_bytes()) {
        return Err(ProxyError::AuthError(
            "用量接口需要 Bearer 令牌（应用设置里的 gateway token）".to_string(),
        ));
    }
    Ok(())
}

/// 等长比较；长度不等由调用方先挡掉（`zip` 会截断）。
fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    debug_assert_eq!(left.len(), right.len());
    left.iter()
        .zip(right)
        .fold(0u8, |accumulator, (a, b)| accumulator | (a ^ b))
        == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn header_map(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, HeaderValue::from_str(value).unwrap());
        headers
    }

    #[test]
    fn rejects_missing_and_wrong_tokens() {
        let db = std::sync::Arc::new(crate::database::Database::memory().unwrap());
        let state = ProxyState::for_test(db.clone());
        let token = crate::claude_desktop_config::get_or_create_gateway_token(db.as_ref()).unwrap();

        assert!(authorize(&state, &HeaderMap::new()).is_err());
        assert!(authorize(&state, &header_map("Bearer wrong")).is_err());
        assert!(authorize(&state, &header_map(&format!("bearer {token}"))).is_ok());
        assert!(authorize(&state, &header_map(&format!("Bearer {token}"))).is_ok());
    }

    #[test]
    fn token_is_stable_across_calls() {
        let db = std::sync::Arc::new(crate::database::Database::memory().unwrap());
        let first = crate::claude_desktop_config::get_or_create_gateway_token(db.as_ref()).unwrap();
        let second =
            crate::claude_desktop_config::get_or_create_gateway_token(db.as_ref()).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn page_size_is_clamped() {
        let clamp = |value: Option<u32>| value.unwrap_or(100).clamp(1, 500);
        assert_eq!(clamp(None), 100);
        assert_eq!(clamp(Some(0)), 1);
        assert_eq!(clamp(Some(10_000)), 500);
    }

    #[test]
    fn constant_time_eq_matches_plain_equality() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(constant_time_eq(b"", b""));
    }
}
