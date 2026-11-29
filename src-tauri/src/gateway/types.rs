//! 网关目录与两级路由的序列化契约。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UpstreamProtocol {
    #[default]
    AnthropicMessages,
    OpenAiChat,
    OpenAiResponses,
    GeminiNative,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GatewayCredentialKind {
    #[default]
    ApiKey,
    ClaudeOauth,
    CodexOauth,
    Copilot,
    XaiOauth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ModelStrategy {
    #[default]
    Smart,
    Order,
    Weight,
    LeastUsed,
    EarliestReset,
    RoundRobin,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AccountStrategy {
    #[default]
    Smart,
    Order,
    Weight,
    LeastUsed,
    EarliestReset,
    RoundRobin,
    Drain,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AffinityMode {
    Off,
    #[default]
    Session,
    SessionStrict,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ModelFailover {
    #[default]
    NextMember,
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AccountFailover {
    #[default]
    NextAccount,
    NextMember,
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StageMode {
    #[default]
    Separate,
    Interleave,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmartWeights {
    pub quota: f64,
    pub reset: f64,
    pub weight: f64,
    pub latency: f64,
    pub failure: f64,
    pub cost: f64,
}

impl Default for SmartWeights {
    fn default() -> Self {
        Self {
            quota: 0.35,
            reset: 0.20,
            weight: 0.15,
            latency: 0.15,
            failure: 0.10,
            cost: 0.05,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ModelRule {
    pub id: String,
    pub member_ids: Vec<String>,
    #[serde(default)]
    pub account_ids: Vec<String>,
    pub min_input_tokens: Option<u64>,
    pub max_input_tokens: Option<u64>,
    pub requires_vision: Option<bool>,
    pub reasoning_effort: Option<String>,
    pub agent_ids: Vec<String>,
    pub session_prefixes: Vec<String>,
    pub time_window: Option<TimeWindow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountRule {
    pub id: String,
    #[serde(default)]
    pub member_ids: Vec<String>,
    pub kinds: Vec<GatewayCredentialKind>,
    pub min_quota_percent: Option<f64>,
    pub max_requests_in_window: Option<u64>,
    pub exclude_needs_reauth: bool,
    pub exclude_draining: bool,
}

impl Default for AccountRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            member_ids: Vec::new(),
            kinds: Vec::new(),
            min_quota_percent: None,
            max_requests_in_window: None,
            exclude_needs_reauth: true,
            exclude_draining: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeWindow {
    pub start_minute: u16,
    pub end_minute: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelRoutePolicy {
    pub strategy: ModelStrategy,
    pub weights: BTreeMap<String, f64>,
    pub smart_weights: SmartWeights,
    pub rules: Vec<ModelRule>,
    pub affinity: AffinityMode,
    pub affinity_ttl_seconds: u64,
    pub failover: ModelFailover,
    pub max_attempts: u32,
    pub cooldown_seconds: u64,
    pub first_token_timeout_ms: u64,
    pub idle_timeout_ms: u64,
    pub total_timeout_ms: u64,
}

impl Default for ModelRoutePolicy {
    fn default() -> Self {
        Self {
            strategy: ModelStrategy::Smart,
            weights: BTreeMap::new(),
            smart_weights: SmartWeights::default(),
            rules: Vec::new(),
            affinity: AffinityMode::Session,
            affinity_ttl_seconds: 1800,
            failover: ModelFailover::NextMember,
            max_attempts: 3,
            cooldown_seconds: 60,
            first_token_timeout_ms: 60_000,
            idle_timeout_ms: 120_000,
            total_timeout_ms: 600_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountRoutePolicy {
    pub strategy: AccountStrategy,
    pub weights: BTreeMap<String, f64>,
    pub smart_weights: SmartWeights,
    pub rules: Vec<AccountRule>,
    pub affinity: AffinityMode,
    pub affinity_ttl_seconds: u64,
    pub failover: AccountFailover,
    pub max_attempts: u32,
    pub cooldown_seconds: u64,
    pub circuit_failure_threshold: u32,
    pub circuit_success_threshold: u32,
    pub circuit_timeout_seconds: u64,
    pub circuit_error_rate_threshold: f64,
    pub circuit_min_requests: u32,
    pub max_concurrency: u32,
    pub rpm_limit: u32,
    pub queue_limit: u32,
    pub queue_wait_ms: u64,
    pub quota_guard_percent: f64,
    pub usage_window_seconds: u64,
    pub drain_existing_concurrency: bool,
    pub first_token_timeout_ms: u64,
    pub idle_timeout_ms: u64,
    pub total_timeout_ms: u64,
}

impl Default for AccountRoutePolicy {
    fn default() -> Self {
        Self {
            strategy: AccountStrategy::Smart,
            weights: BTreeMap::new(),
            smart_weights: SmartWeights::default(),
            rules: Vec::new(),
            affinity: AffinityMode::Session,
            affinity_ttl_seconds: 1800,
            failover: AccountFailover::NextAccount,
            max_attempts: 3,
            cooldown_seconds: 60,
            circuit_failure_threshold: 4,
            circuit_success_threshold: 2,
            circuit_timeout_seconds: 60,
            circuit_error_rate_threshold: 0.6,
            circuit_min_requests: 10,
            max_concurrency: 4,
            rpm_limit: 0,
            queue_limit: 32,
            queue_wait_ms: 5000,
            quota_guard_percent: 95.0,
            usage_window_seconds: 3600,
            drain_existing_concurrency: true,
            first_token_timeout_ms: 60_000,
            idle_timeout_ms: 120_000,
            total_timeout_ms: 600_000,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_defaults_match_spec() {
        let model = ModelRoutePolicy::default();
        assert_eq!(model.strategy, ModelStrategy::Smart);
        assert_eq!(model.affinity, AffinityMode::Session);
        assert_eq!(model.failover, ModelFailover::NextMember);
        assert_eq!(model.max_attempts, 3);
        let account = AccountRoutePolicy::default();
        assert_eq!(account.strategy, AccountStrategy::Smart);
        assert_eq!(account.failover, AccountFailover::NextAccount);
        assert_eq!(account.quota_guard_percent, 95.0);
        assert_eq!(account.max_concurrency, 4);
    }

    #[test]
    fn policies_round_trip_through_json() {
        let model = ModelRoutePolicy::default();
        let text = serde_json::to_string(&model).unwrap();
        assert_eq!(
            serde_json::from_str::<ModelRoutePolicy>(&text).unwrap(),
            model
        );
        let account = AccountRoutePolicy::default();
        let text = serde_json::to_string(&account).unwrap();
        assert_eq!(
            serde_json::from_str::<AccountRoutePolicy>(&text).unwrap(),
            account
        );
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayProvider {
    pub id: String,
    pub name: String,
    pub protocol: UpstreamProtocol,
    pub base_url: String,
    pub headers: BTreeMap<String, String>,
    pub proxy_url: Option<String>,
    pub extra_body: serde_json::Value,
    pub enabled: bool,
    pub source_kind: Option<String>,
    pub source_ref: Option<String>,
    pub source_fingerprint: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayAccount {
    pub id: String,
    pub provider_id: String,
    pub label: String,
    pub kind: GatewayCredentialKind,
    pub credential_key: String,
    pub auth_provider: Option<String>,
    pub managed_account_id: Option<String>,
    pub enabled: bool,
    pub weight: u32,
    /// 同供应商内“按顺序 / 手动”策略使用的账号优先级。越小越先尝试。
    #[serde(default)]
    pub priority: i64,
    pub draining: bool,
    pub source_kind: Option<String>,
    pub source_ref: Option<String>,
    pub source_fingerprint: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayModel {
    pub id: String,
    pub client_id: String,
    pub display_name: String,
    pub family: Option<String>,
    pub context_window: Option<u64>,
    pub max_output_tokens: Option<u64>,
    pub input_modalities: Vec<String>,
    pub reasoning_levels: Vec<String>,
    pub default_reasoning_level: Option<String>,
    pub aliases: Vec<String>,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayOffering {
    pub id: String,
    pub provider_id: String,
    pub model_id: String,
    pub upstream_model: String,
    pub protocol_override: Option<UpstreamProtocol>,
    pub enabled: bool,
    pub context_window_override: Option<u64>,
    pub input_modalities_override: Option<Vec<String>>,
    pub reasoning_levels_override: Option<Vec<String>>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// 网关层与模型层使用同一套完整选路参数；同名别名让三层契约清楚，
/// 又避免为网关层复制一份无法校验的结构。
pub type GatewayRoutePolicy = ModelRoutePolicy;

/// Claude 模型角色到组内统一模型的映射。值存组内模型的 `model_id`；
/// 为空时该角色回落到默认模型。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoleModelMapping {
    #[serde(default)]
    pub sonnet: Option<String>,
    #[serde(default)]
    pub opus: Option<String>,
    #[serde(default)]
    pub fable: Option<String>,
    #[serde(default)]
    pub haiku: Option<String>,
    #[serde(default)]
    pub subagent: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayGroup {
    pub id: String,
    pub client_id: String,
    pub name: String,
    pub description: Option<String>,
    pub default_model_id: Option<String>,
    /// Claude 各模型角色使用的组内统一模型；只影响 Claude Code 的 `/model` 档位。
    #[serde(default)]
    pub role_mapping: RoleModelMapping,
    /// 第一层：网关在 auto model 下选择模型。
    #[serde(default)]
    pub gateway_policy: GatewayRoutePolicy,
    /// 第二层：模型选择供应商。
    pub model_policy: ModelRoutePolicy,
    pub account_policy: AccountRoutePolicy,
    pub stage_mode: StageMode,
    pub auto_generated: bool,
    pub source_model_id: Option<String>,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

/// 路由组内的一个模型条目。一个模型可关联多个供应商，因此模型层策略挂在这里，
/// 而不是挂在某一家供应商的成员上。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayGroupModel {
    pub id: String,
    pub group_id: String,
    pub model_id: String,
    pub priority: i64,
    pub weight: u32,
    pub enabled: bool,
    /// 第二层：该模型如何在多个供应商之间选择。
    pub model_policy: ModelRoutePolicy,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayGroupMember {
    pub id: String,
    pub group_id: String,
    /// 所属的组内模型条目；旧数据为空时按 offering 的 model_id 归并。
    #[serde(default)]
    pub group_model_id: Option<String>,
    pub offering_id: String,
    pub priority: i64,
    pub weight: u32,
    pub enabled: bool,
    /// 第三层：该供应商提供的这个模型如何在其账号池中选择账号。
    pub account_policy_override: Option<AccountRoutePolicy>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// 从现有 Agent 供应商、UniversalProvider 或授权中心账号扫描出的导入候选。
/// 只描述来源和指纹，不包含任何密钥明文。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayImportCandidate {
    pub source_kind: String,
    pub source_ref: String,
    pub display_name: String,
    pub protocol: UpstreamProtocol,
    pub base_url: String,
    pub models: Vec<String>,
    pub auth_kind: GatewayCredentialKind,
    pub auth_provider: Option<String>,
    pub managed_account_id: Option<String>,
    pub fingerprint: String,
    pub already_imported: bool,
    pub changed: bool,
    /// 来源是 API Key 供应商：导入只建账号，密钥需要用户稍后在网关页补填。
    #[serde(default)]
    pub needs_api_key: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayAgentRoute {
    pub agent_id: String,
    pub display_name: String,
    pub default_group_id: Option<String>,
    pub default_model_id: Option<String>,
    pub allowed_group_ids: Vec<String>,
    pub enabled: bool,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayKey {
    pub id: String,
    pub agent_id: String,
    pub token_hash: String,
    pub token_prefix: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub revoked_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GatewayAccountState {
    pub account_id: String,
    pub cooldown_until: Option<i64>,
    pub consecutive_failures: u32,
    pub last_success_at: Option<i64>,
    pub last_failure_at: Option<i64>,
    pub last_error: Option<String>,
    pub window_start: Option<i64>,
    pub request_count: u64,
    pub token_count: u64,
    pub weighted_cursor: i64,
    pub round_robin_cursor: i64,
    pub needs_reauth: bool,
    pub updated_at: i64,
}

/// 一次请求进入规划器的不可变输入。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayPlanInput {
    pub app: String,
    pub agent_id: String,
    pub group_id: String,
    pub requested_model: String,
    pub session_id: String,
    pub request_tokens: Option<u64>,
    pub has_images: bool,
    pub reasoning_effort: Option<String>,
    pub now: i64,
}

/// 组内一个成员的账号快照。L1 只能看到聚合结果；这些明细只交给 L2。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayAccountSnapshot {
    pub account: GatewayAccount,
    pub state: GatewayAccountState,
    pub latency_p95_ms: Option<f64>,
    pub cost_usd: Option<f64>,
    pub active_concurrency: u32,
    pub rpm_used: u32,
    pub quota_percent: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayMemberSnapshot {
    pub member: GatewayGroupMember,
    pub offering: GatewayOffering,
    pub provider: GatewayProvider,
    pub model: GatewayModel,
    pub accounts: Vec<GatewayAccountSnapshot>,
}

/// 读库后交给 planner 的完整组快照。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayGroupSnapshot {
    pub group: GatewayGroup,
    /// 组内模型及其第二层供应商策略。
    pub group_models: Vec<GatewayGroupModel>,
    pub members: Vec<GatewayMemberSnapshot>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteStage {
    Gateway,
    Model,
    Account,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayDecision {
    pub stage: RouteStage,
    pub rank: i64,
    pub target_id: String,
    pub score: Option<f64>,
    pub score_breakdown: BTreeMap<String, f64>,
    pub reason: Option<String>,
    pub excluded_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayAttempt {
    pub member_id: String,
    pub offering_id: String,
    pub provider_id: String,
    pub account_id: String,
    pub model_id: String,
    pub upstream_model: String,
    pub member_rank: i64,
    pub account_rank: i64,
    pub force_upstream_model: bool,
    /// 执行结果：`None` 表示尚未试到，`true` 成功，`false` 失败。
    #[serde(default)]
    pub succeeded: Option<bool>,
    /// 该次尝试的耗时（毫秒），尚未试到时为空。
    #[serde(default)]
    pub elapsed_ms: Option<u64>,
    /// 该次尝试的错误摘要，成功时为空。
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayTrace {
    pub request_id: String,
    pub app: String,
    pub agent_id: String,
    pub group_id: String,
    pub requested_model: String,
    pub resolved_model: String,
    pub stage_mode: StageMode,
    pub decisions: Vec<GatewayDecision>,
    pub attempts: Vec<GatewayAttempt>,
    pub final_target: Option<String>,
    pub errors: Vec<String>,
    pub created_at: i64,
    /// 整个请求记录是否已由执行器回填结果。
    #[serde(default)]
    pub completed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayAffinityUpdate {
    pub stage: RouteStage,
    pub key: String,
    pub target_id: String,
    pub expires_at: i64,
}

/// 规划器看到的运行时快照。由 `GatewayRuntime` 生成，规划器本身仍然只读。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GatewayPlannerState {
    /// 当前会话粘住的组内模型（`group:session` 已解出）。
    pub gateway_affinity: Option<String>,
    /// 当前会话粘住的供应商成员（`group:session` 已解出）。
    pub model_affinity: Option<String>,
    /// 各成员当前会话粘住的账号，键是 `group:member:session`。
    pub account_affinity: std::collections::HashMap<String, String>,
    pub gateway_cursor: u64,
    pub model_cursor: u64,
    pub account_cursor: u64,
    /// 账号当前并发数（运行时租约统计）。
    pub active_accounts: std::collections::HashMap<String, u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayPlan {
    pub attempts: Vec<GatewayAttempt>,
    pub trace: GatewayTrace,
    pub model_policy: ModelRoutePolicy,
    /// 每个成员实际生效的第二层策略。成员没有覆盖时回落到组默认值。
    #[serde(default)]
    pub member_model_policies: std::collections::HashMap<String, ModelRoutePolicy>,
    /// 组默认的账号策略；成员没有覆盖时使用。
    pub account_policy: AccountRoutePolicy,
    /// 每个成员实际生效的账号策略。执行器按 attempt 的成员读取，不能再统一用组默认值。
    #[serde(default)]
    pub member_account_policies: std::collections::HashMap<String, AccountRoutePolicy>,
    /// 严格亲和缺失等不能回退的规划错误；有值时 `attempts` 为空。
    #[serde(default)]
    pub fatal_error: Option<String>,
    pub selected_group_model: Option<String>,
    pub selected_member: Option<String>,
    pub selected_account: Option<String>,
    pub affinity_updates: Vec<GatewayAffinityUpdate>,
}

impl GatewayPlan {
    /// 某个成员实际生效的 L2 策略；成员没有覆盖时回落到组默认值。
    pub fn account_policy_for(&self, member_id: &str) -> &AccountRoutePolicy {
        self.member_account_policies
            .get(member_id)
            .unwrap_or(&self.account_policy)
    }
}
