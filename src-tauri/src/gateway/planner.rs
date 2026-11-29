//! 两级路由的纯规划器：先选模型成员，再只在该成员的账号里选账号。
//!
//! 这里不读数据库、不发网络请求。L1 的输入只包含成员的聚合健康，L2 才接触账号明细；
//! 组合阶段只消费已经定序的两层结果，不重新给成员或账号打分。

use super::types::{
    AccountFailover, AccountRoutePolicy, AccountStrategy, GatewayAccountSnapshot,
    GatewayAffinityUpdate, GatewayAttempt, GatewayDecision, GatewayGroupSnapshot,
    GatewayMemberSnapshot, GatewayPlan, GatewayPlanInput, GatewayPlannerState, GatewayTrace,
    ModelFailover, ModelRoutePolicy, ModelStrategy, RouteStage, SmartWeights, StageMode,
};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

/// 单层排序所用的聚合指标。
#[derive(Debug, Clone, PartialEq)]
pub struct RankedModel {
    pub member_id: String,
    pub offering_id: String,
    pub model_id: String,
    pub provider_id: String,
    pub upstream_model: String,
    pub score: f64,
    pub breakdown: BTreeMap<String, f64>,
    pub priority: i64,
    pub weight: f64,
    pub rank: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RankedAccount {
    pub account_id: String,
    pub provider_id: String,
    pub score: f64,
    pub breakdown: BTreeMap<String, f64>,
    pub priority: i64,
    pub weight: f64,
    pub rank: i64,
}

/// L1 的可见成员快照。刻意不含账号 ID、冷却与额度，避免成员层偷读 L2。
#[derive(Debug, Clone, PartialEq)]
pub struct ModelCandidate {
    pub member_id: String,
    pub offering_id: String,
    pub model_id: String,
    pub provider_id: String,
    pub upstream_model: String,
    pub priority: i64,
    pub weight: f64,
    pub enabled: bool,
    pub healthy_fraction: f64,
    pub quota_percent: Option<f64>,
    pub earliest_reset_at: Option<i64>,
    pub latency_p95_ms: Option<f64>,
    pub request_count: u64,
    pub token_count: u64,
    pub cost_usd: Option<f64>,
}

/// L2 的账号候选只属于当前已选成员。
#[derive(Debug, Clone, PartialEq)]
pub struct AccountCandidate {
    pub account_id: String,
    pub provider_id: String,
    pub enabled: bool,
    pub draining: bool,
    pub needs_reauth: bool,
    pub cooldown_until: Option<i64>,
    pub consecutive_failures: u32,
    pub priority: i64,
    pub weight: f64,
    pub quota_percent: Option<f64>,
    pub earliest_reset_at: Option<i64>,
    pub latency_p95_ms: Option<f64>,
    pub request_count: u64,
    pub token_count: u64,
    pub cost_usd: Option<f64>,
    pub active_concurrency: u32,
}

/// 组合两层结果所需的策略。
fn normalized_weight(weight: f64) -> f64 {
    if weight.is_finite() && weight > 0.0 {
        weight
    } else {
        1.0
    }
}

fn lower_is_better(value: Option<f64>) -> f64 {
    value
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(1.0)
}

fn normalize_metric(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.5
    }
}

#[allow(clippy::too_many_arguments)]
fn rank_breakdown(
    quota: Option<f64>,
    reset_at: Option<i64>,
    now: i64,
    latency: Option<f64>,
    failures: u32,
    weight: f64,
    cost: Option<f64>,
    smart: &SmartWeights,
) -> (f64, BTreeMap<String, f64>) {
    let quota_score = quota.map(|q| normalize_metric(q / 100.0));
    let reset_score = reset_at.map(|reset| {
        let delta = (reset.saturating_sub(now)).max(0) as f64;
        normalize_metric(1.0 - (delta / 86_400.0).min(1.0))
    });
    let latency_score = latency.map(|latency| normalize_metric(1.0 - latency / 30_000.0));
    let failure_score = normalize_metric(1.0 - failures.min(10) as f64 / 10.0);
    let cost_score = cost.map(|cost| normalize_metric(1.0 - cost / 10.0));
    let weight_score = normalize_metric(weight / 100.0);

    let mut weights = smart.clone();
    // 没有额度数据时，把这一项权重按比例交给延迟和权重，不能把未知当 0 分。
    if quota_score.is_none() {
        weights.latency += weights.quota * 0.5;
        weights.weight += weights.quota * 0.5;
        weights.quota = 0.0;
    }
    let total = weights.quota
        + weights.reset
        + weights.weight
        + weights.latency
        + weights.failure
        + weights.cost;
    let total = if total > 0.0 { total } else { 1.0 };
    let mut breakdown = BTreeMap::new();
    breakdown.insert(
        "quota".into(),
        weights.quota / total * quota_score.unwrap_or(0.0),
    );
    breakdown.insert(
        "reset".into(),
        weights.reset / total * reset_score.unwrap_or(0.0),
    );
    breakdown.insert("weight".into(), weights.weight / total * weight_score);
    breakdown.insert(
        "latency".into(),
        weights.latency / total * latency_score.unwrap_or(0.0),
    );
    breakdown.insert("failure".into(), weights.failure / total * failure_score);
    breakdown.insert(
        "cost".into(),
        weights.cost / total * cost_score.unwrap_or(0.0),
    );
    let score = breakdown.values().sum();
    (score, breakdown)
}

/// 第一层候选：一个可发布的客户端模型。它不含任何供应商或账号信息。
#[derive(Debug, Clone, PartialEq)]
pub struct GatewayModelCandidate {
    pub group_model_id: String,
    pub model_id: String,
    pub client_id: String,
    pub priority: i64,
    pub weight: f64,
    pub enabled: bool,
    pub healthy_fraction: f64,
    pub request_count: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RankedGatewayModel {
    pub group_model_id: String,
    pub model_id: String,
    pub client_id: String,
    pub score: f64,
    pub breakdown: BTreeMap<String, f64>,
    pub priority: i64,
    pub weight: f64,
    pub rank: i64,
}

fn compare_gateway_models(a: &RankedGatewayModel, b: &RankedGatewayModel) -> Ordering {
    b.score
        .partial_cmp(&a.score)
        .unwrap_or(Ordering::Equal)
        .then_with(|| a.priority.cmp(&b.priority))
        .then_with(|| a.group_model_id.cmp(&b.group_model_id))
}

/// 第一层：只在路由组发布的模型之间排序，不看供应商和账号。
pub fn plan_gateway_stage(
    policy: &ModelRoutePolicy,
    candidates: &[GatewayModelCandidate],
    state: &GatewayPlannerState,
) -> (Vec<RankedGatewayModel>, Vec<GatewayDecision>) {
    let mut decisions = Vec::new();
    let mut ranked = Vec::new();
    for candidate in candidates {
        if !candidate.enabled {
            decisions.push(GatewayDecision {
                stage: RouteStage::Gateway,
                rank: -1,
                target_id: candidate.group_model_id.clone(),
                score: None,
                score_breakdown: BTreeMap::new(),
                reason: None,
                excluded_reason: Some("group_model_disabled".into()),
            });
            continue;
        }
        if candidate.healthy_fraction <= 0.0 {
            decisions.push(GatewayDecision {
                stage: RouteStage::Gateway,
                rank: -1,
                target_id: candidate.group_model_id.clone(),
                score: None,
                score_breakdown: BTreeMap::new(),
                reason: None,
                excluded_reason: Some("no_healthy_supplier".into()),
            });
            continue;
        }
        let (mut score, mut breakdown) = rank_breakdown(
            None,
            None,
            0,
            None,
            0,
            candidate.weight.max(candidate.healthy_fraction),
            None,
            &policy.smart_weights,
        );
        let reason: Option<String> = match policy.strategy {
            ModelStrategy::Smart => None,
            ModelStrategy::Order | ModelStrategy::Manual => {
                score = 1.0 / (candidate.priority as f64 + 1.0);
                breakdown.clear();
                breakdown.insert("priority".into(), score);
                Some("priority_order".into())
            }
            ModelStrategy::Weight => {
                score = normalized_weight(candidate.weight);
                breakdown.clear();
                breakdown.insert("weight".into(), score);
                Some("weighted".into())
            }
            ModelStrategy::RoundRobin => {
                score = 1.0;
                breakdown.clear();
                Some("round_robin".into())
            }
            ModelStrategy::LeastUsed => {
                score = 1.0 / (candidate.request_count as f64 + 1.0);
                breakdown.clear();
                breakdown.insert("request_count".into(), score);
                Some("least_used".into())
            }
            ModelStrategy::EarliestReset => {
                score = 1.0;
                breakdown.clear();
                Some("earliest_reset".into())
            }
        };
        let _ = reason;
        ranked.push(RankedGatewayModel {
            group_model_id: candidate.group_model_id.clone(),
            model_id: candidate.model_id.clone(),
            client_id: candidate.client_id.clone(),
            score,
            breakdown,
            priority: candidate.priority,
            weight: normalized_weight(candidate.weight),
            rank: -1,
        });
    }
    ranked.sort_by(compare_gateway_models);
    apply_gateway_strategy(policy, &mut ranked, state);
    for (index, model) in ranked.iter_mut().enumerate() {
        model.rank = index as i64;
        decisions.push(GatewayDecision {
            stage: RouteStage::Gateway,
            rank: index as i64,
            target_id: model.group_model_id.clone(),
            score: Some(model.score),
            score_breakdown: model.breakdown.clone(),
            reason: None,
            excluded_reason: None,
        });
    }
    (ranked, decisions)
}

fn apply_gateway_strategy(
    policy: &ModelRoutePolicy,
    models: &mut Vec<RankedGatewayModel>,
    state: &GatewayPlannerState,
) {
    match policy.strategy {
        ModelStrategy::RoundRobin if !models.is_empty() => {
            let shift = (state.gateway_cursor as usize) % models.len();
            models.rotate_left(shift);
        }
        ModelStrategy::Weight => {
            let slots: Vec<usize> = models
                .iter()
                .enumerate()
                .flat_map(|(index, model)| {
                    std::iter::repeat_n(index, model.weight.max(1.0) as usize)
                })
                .collect();
            if !slots.is_empty() {
                let mut order = Vec::new();
                let shift = (state.gateway_cursor as usize) % slots.len();
                for offset in 0..slots.len() {
                    let index = slots[(shift + offset) % slots.len()];
                    if !order.contains(&index) {
                        order.push(index);
                    }
                }
                let mut reordered: Vec<RankedGatewayModel> = order
                    .into_iter()
                    .map(|index| models[index].clone())
                    .collect();
                for model in models.clone() {
                    if !reordered
                        .iter()
                        .any(|item| item.group_model_id == model.group_model_id)
                    {
                        reordered.push(model);
                    }
                }
                *models = reordered;
            }
        }
        _ => {}
    }
    if let Some(sticky) = &state.gateway_affinity {
        if let Some(index) = models
            .iter()
            .position(|model| &model.group_model_id == sticky)
        {
            models.rotate_left(index);
        }
    }
}

fn compare_ranked(a: &RankedModel, b: &RankedModel) -> Ordering {
    b.score
        .partial_cmp(&a.score)
        .unwrap_or(Ordering::Equal)
        .then_with(|| a.priority.cmp(&b.priority))
        .then_with(|| a.member_id.cmp(&b.member_id))
}

/// L1：只接收成员的聚合快照并返回有序成员。
pub fn plan_model_stage(
    input: &GatewayPlanInput,
    policy: &ModelRoutePolicy,
    candidates: &[ModelCandidate],
) -> (Vec<RankedModel>, Vec<GatewayDecision>) {
    let mut decisions = Vec::new();
    let mut eligible = Vec::new();
    let mut excluded_scores = HashMap::new();
    for candidate in candidates {
        if !candidate.enabled {
            decisions.push(GatewayDecision {
                stage: RouteStage::Model,
                rank: -1,
                target_id: candidate.member_id.clone(),
                score: None,
                score_breakdown: BTreeMap::new(),
                reason: None,
                excluded_reason: Some("member_disabled".into()),
            });
            continue;
        }
        if candidate.healthy_fraction <= 0.0 {
            decisions.push(GatewayDecision {
                stage: RouteStage::Model,
                rank: -1,
                target_id: candidate.member_id.clone(),
                score: None,
                score_breakdown: BTreeMap::new(),
                reason: None,
                excluded_reason: Some("no_healthy_accounts".into()),
            });
            continue;
        }
        let (mut score, mut breakdown) = rank_breakdown(
            candidate.quota_percent,
            candidate.earliest_reset_at,
            input.now,
            candidate.latency_p95_ms,
            0,
            candidate.weight.max(candidate.healthy_fraction),
            candidate.cost_usd,
            &policy.smart_weights,
        );
        let mut reason = None;
        match policy.strategy {
            ModelStrategy::Smart => {}
            ModelStrategy::Order | ModelStrategy::Manual => {
                score = 1.0 / (candidate.priority as f64 + 1.0);
                breakdown.clear();
                breakdown.insert("priority".into(), score);
                reason = Some("priority_order".into());
            }
            ModelStrategy::Weight => {
                score = normalized_weight(candidate.weight);
                breakdown.clear();
                breakdown.insert("weight".into(), score);
                reason = Some("weighted".into());
            }
            ModelStrategy::RoundRobin => {
                score = 1.0;
                breakdown.clear();
                reason = Some("round_robin".into());
            }
            ModelStrategy::LeastUsed => {
                score = 1.0 / (candidate.request_count as f64 + 1.0);
                breakdown.clear();
                breakdown.insert("request_count".into(), score);
                reason = Some("least_used".into());
            }
            ModelStrategy::EarliestReset => {
                score = lower_is_better(
                    candidate
                        .earliest_reset_at
                        .map(|t| (t - input.now).max(0) as f64 / 86_400.0),
                );
                breakdown.clear();
                breakdown.insert("earliest_reset".into(), score);
                reason = Some("earliest_reset".into());
            }
        }
        let ranked = RankedModel {
            member_id: candidate.member_id.clone(),
            offering_id: candidate.offering_id.clone(),
            model_id: candidate.model_id.clone(),
            provider_id: candidate.provider_id.clone(),
            upstream_model: candidate.upstream_model.clone(),
            score,
            breakdown: breakdown.clone(),
            priority: candidate.priority,
            weight: normalized_weight(candidate.weight),
            rank: -1,
        };
        excluded_scores.insert(candidate.member_id.clone(), (breakdown, reason));
        eligible.push(ranked);
    }
    eligible.sort_by(compare_ranked);
    apply_model_strategy(
        input,
        policy,
        &mut eligible,
        &GatewayPlannerState::default(),
    );
    for (index, ranked) in eligible.iter_mut().enumerate() {
        ranked.rank = index as i64;
        let (breakdown, reason) = excluded_scores
            .get(&ranked.member_id)
            .cloned()
            .unwrap_or_default();
        decisions.push(GatewayDecision {
            stage: RouteStage::Model,
            rank: index as i64,
            target_id: ranked.member_id.clone(),
            score: Some(ranked.score),
            score_breakdown: breakdown,
            reason,
            excluded_reason: None,
        });
    }
    (eligible, decisions)
}

fn compare_accounts(a: &RankedAccount, b: &RankedAccount) -> Ordering {
    b.score
        .partial_cmp(&a.score)
        .unwrap_or(Ordering::Equal)
        .then_with(|| a.priority.cmp(&b.priority))
        .then_with(|| a.account_id.cmp(&b.account_id))
}

/// L2：只接收当前成员的账号候选，绝不改变成员顺序。
pub fn plan_account_stage(
    input: &GatewayPlanInput,
    policy: &AccountRoutePolicy,
    candidates: &[AccountCandidate],
) -> (Vec<RankedAccount>, Vec<GatewayDecision>) {
    let mut decisions = Vec::new();
    let mut ranked = Vec::new();
    for candidate in candidates {
        if !candidate.enabled {
            decisions.push(GatewayDecision {
                stage: RouteStage::Account,
                rank: -1,
                target_id: candidate.account_id.clone(),
                score: None,
                score_breakdown: BTreeMap::new(),
                reason: None,
                excluded_reason: Some("account_disabled".into()),
            });
            continue;
        }
        if candidate.needs_reauth && policy.rules.iter().all(|rule| rule.exclude_needs_reauth) {
            decisions.push(GatewayDecision {
                stage: RouteStage::Account,
                rank: -1,
                target_id: candidate.account_id.clone(),
                score: None,
                score_breakdown: BTreeMap::new(),
                reason: None,
                excluded_reason: Some("needs_reauth".into()),
            });
            continue;
        }
        if candidate
            .cooldown_until
            .is_some_and(|until| until > input.now)
        {
            decisions.push(GatewayDecision {
                stage: RouteStage::Account,
                rank: -1,
                target_id: candidate.account_id.clone(),
                score: None,
                score_breakdown: BTreeMap::new(),
                reason: None,
                excluded_reason: Some("cooldown".into()),
            });
            continue;
        }
        if qos_blocked(policy, candidate) {
            decisions.push(GatewayDecision {
                stage: RouteStage::Account,
                rank: -1,
                target_id: candidate.account_id.clone(),
                score: None,
                score_breakdown: BTreeMap::new(),
                reason: None,
                excluded_reason: Some("concurrency_or_rpm".into()),
            });
            continue;
        }
        if candidate
            .quota_percent
            .is_some_and(|quota| quota < policy.quota_guard_percent)
            && policy
                .rules
                .iter()
                .any(|rule| rule.min_quota_percent.is_some())
        {
            decisions.push(GatewayDecision {
                stage: RouteStage::Account,
                rank: -1,
                target_id: candidate.account_id.clone(),
                score: None,
                score_breakdown: BTreeMap::new(),
                reason: None,
                excluded_reason: Some("quota_guard".into()),
            });
            continue;
        }
        let (mut score, mut breakdown) = rank_breakdown(
            candidate.quota_percent,
            candidate.earliest_reset_at,
            input.now,
            candidate.latency_p95_ms,
            candidate.consecutive_failures,
            candidate.weight,
            candidate.cost_usd,
            &policy.smart_weights,
        );
        let mut reason = None;
        match policy.strategy {
            AccountStrategy::Smart => {}
            AccountStrategy::Order | AccountStrategy::Manual => {
                score = 1.0 / (candidate.priority as f64 + 1.0);
                breakdown.clear();
                breakdown.insert("priority".into(), score);
                reason = Some("priority_order".into());
            }
            AccountStrategy::Weight => {
                score = normalized_weight(candidate.weight);
                breakdown.clear();
                breakdown.insert("weight".into(), score);
                reason = Some("weighted".into());
            }
            AccountStrategy::RoundRobin => {
                score = 1.0;
                breakdown.clear();
                reason = Some("round_robin".into());
            }
            AccountStrategy::LeastUsed => {
                score = 1.0 / (candidate.request_count as f64 + 1.0);
                breakdown.clear();
                breakdown.insert("request_count".into(), score);
                reason = Some("least_used".into());
            }
            AccountStrategy::EarliestReset => {
                score = lower_is_better(
                    candidate
                        .earliest_reset_at
                        .map(|t| (t - input.now).max(0) as f64 / 86_400.0),
                );
                breakdown.clear();
                breakdown.insert("earliest_reset".into(), score);
                reason = Some("earliest_reset".into());
            }
            AccountStrategy::Drain => {
                score = if candidate.draining { 0.0 } else { 1.0 };
                breakdown.clear();
                breakdown.insert("draining".into(), score);
                reason = Some("drain_last".into());
            }
        }
        ranked.push(RankedAccount {
            account_id: candidate.account_id.clone(),
            provider_id: candidate.provider_id.clone(),
            score,
            breakdown: breakdown.clone(),
            priority: candidate.priority,
            weight: normalized_weight(candidate.weight),
            rank: -1,
        });
        decisions.push(GatewayDecision {
            stage: RouteStage::Account,
            rank: -1,
            target_id: candidate.account_id.clone(),
            score: Some(score),
            score_breakdown: breakdown,
            reason,
            excluded_reason: None,
        });
    }
    ranked.sort_by(compare_accounts);
    apply_account_strategy(
        input,
        policy,
        &mut ranked,
        &GatewayPlannerState::default(),
        "",
    );
    for (index, account) in ranked.iter_mut().enumerate() {
        account.rank = index as i64;
    }
    let mut decision_index: HashMap<String, usize> = HashMap::new();
    for (index, decision) in decisions.iter().enumerate() {
        decision_index.insert(decision.target_id.clone(), index);
    }
    for (rank, account) in ranked.iter().enumerate() {
        if let Some(index) = decision_index.get(&account.account_id) {
            decisions[*index].rank = rank as i64;
        }
    }
    (ranked, decisions)
}

fn qos_blocked(policy: &AccountRoutePolicy, candidate: &AccountCandidate) -> bool {
    let concurrency_full =
        policy.max_concurrency > 0 && candidate.active_concurrency >= policy.max_concurrency;
    let rpm_full = policy.rpm_limit > 0 && candidate.request_count >= policy.rpm_limit as u64;
    concurrency_full || rpm_full
}

/// 按各成员自己的 L2 策略组合两层结果。
///
/// `NextAccount` 展开成员的账号；`NextMember` 只保留首个账号；`Stop` 保留首个账号并让
/// 整个尝试序列在此结束。`StageMode` 只决定展开顺序，不能改变成员顺序。
pub fn compose_attempts(
    stage_mode: StageMode,
    model_policy: &ModelRoutePolicy,
    default_account_policy: &AccountRoutePolicy,
    member_account_policies: &HashMap<String, AccountRoutePolicy>,
    models: &[RankedModel],
    accounts_by_member: &HashMap<String, Vec<RankedAccount>>,
    max_attempts: usize,
) -> (Vec<GatewayAttempt>, Vec<String>) {
    let mut errors = Vec::new();
    let limit = max_attempts.max(1);
    let policy_for = |member_id: &str| -> &AccountRoutePolicy {
        member_account_policies
            .get(member_id)
            .unwrap_or(default_account_policy)
    };
    let mut allowed_accounts = |model: &RankedModel| -> Vec<&RankedAccount> {
        let Some(accounts) = accounts_by_member.get(&model.member_id) else {
            errors.push(format!("成员 {} 没有可用账号", model.member_id));
            return Vec::new();
        };
        if accounts.is_empty() {
            errors.push(format!("成员 {} 没有可用账号", model.member_id));
            return Vec::new();
        }
        let policy = policy_for(&model.member_id);
        let take = match policy.failover {
            AccountFailover::Stop | AccountFailover::NextMember => 1,
            AccountFailover::NextAccount => (policy.max_attempts as usize).max(1),
        };
        for skipped in accounts.iter().skip(take) {
            let reason = match policy.failover {
                AccountFailover::Stop => "Stop",
                AccountFailover::NextMember => "NextMember",
                AccountFailover::NextAccount => continue,
            };
            errors.push(format!(
                "成员 {} 的账号 {} 因 {reason} 被跳过（skipped_by_policy）",
                model.member_id, skipped.account_id
            ));
        }
        accounts.iter().take(take).collect()
    };

    let member_accounts: Vec<(&RankedModel, Vec<&RankedAccount>)> = models
        .iter()
        .map(|model| (model, allowed_accounts(model)))
        .collect();

    let mut ordered: Vec<(&RankedModel, &RankedAccount)> = Vec::new();
    match stage_mode {
        StageMode::Separate => {
            for (model, accounts) in &member_accounts {
                for account in accounts {
                    ordered.push((model, account));
                }
            }
        }
        StageMode::Interleave => {
            let max_len = member_accounts
                .iter()
                .map(|(_, accounts)| accounts.len())
                .max()
                .unwrap_or(0);
            for round in 0..max_len {
                for (model, accounts) in &member_accounts {
                    if let Some(account) = accounts.get(round) {
                        ordered.push((model, account));
                    }
                }
            }
        }
    }

    // Stop 是成员级终止：排到该成员第一个账号之后，不再尝试任何成员。
    let stop_member = models.iter().find(|model| {
        policy_for(&model.member_id).failover == AccountFailover::Stop
            && accounts_by_member
                .get(&model.member_id)
                .is_some_and(|accounts| !accounts.is_empty())
    });
    if let Some(stop_member) = stop_member {
        let position = ordered
            .iter()
            .position(|(model, _)| model.member_id == stop_member.member_id)
            .unwrap_or(ordered.len());
        ordered.truncate(position.saturating_add(1));
    }
    if model_policy.failover == ModelFailover::Stop {
        if let Some(first_member) = models
            .iter()
            .find(|model| {
                accounts_by_member
                    .get(&model.member_id)
                    .is_some_and(|accounts| !accounts.is_empty())
            })
            .map(|model| model.member_id.as_str())
        {
            // 交错模式里同一成员的账号可能被其他成员隔开，不能按位置截断；
            // 保留首个成员的全部账号，只移除其他成员。
            ordered.retain(|(model, _)| model.member_id == first_member);
        }
    }

    let attempts = ordered
        .into_iter()
        .take(limit)
        .enumerate()
        .map(|(index, (model, account))| attempt(model, account, model_policy, index))
        .collect();
    (attempts, errors)
}

/// Round-robin/weight 按运行时游标重排。亲和性把粘住的成员放到最前，但只作用于
/// 当前会话；`SessionStrict` 找不到粘住对象时由调用方报错。
fn apply_model_strategy(
    _input: &GatewayPlanInput,
    policy: &ModelRoutePolicy,
    models: &mut Vec<RankedModel>,
    state: &GatewayPlannerState,
) {
    match policy.strategy {
        ModelStrategy::RoundRobin if !models.is_empty() => {
            let shift = (state.model_cursor as usize) % models.len();
            models.rotate_left(shift);
        }
        ModelStrategy::Weight => {
            let slots: Vec<usize> = models
                .iter()
                .enumerate()
                .flat_map(|(index, model)| {
                    std::iter::repeat_n(index, model.weight.max(1.0) as usize)
                })
                .collect();
            if !slots.is_empty() {
                let mut order = Vec::new();
                let shift = (state.model_cursor as usize) % slots.len();
                for offset in 0..slots.len() {
                    let index = slots[(shift + offset) % slots.len()];
                    if !order.contains(&index) {
                        order.push(index);
                    }
                }
                let mut ranked: Vec<RankedModel> =
                    order.into_iter().map(|i| models[i].clone()).collect();
                for model in models.clone() {
                    if !ranked.iter().any(|r| r.member_id == model.member_id) {
                        ranked.push(model);
                    }
                }
                *models = ranked;
            }
        }
        _ => {}
    }
    if let Some(sticky) = &state.model_affinity {
        if let Some(index) = models.iter().position(|model| &model.member_id == sticky) {
            models.rotate_left(index);
        }
    }
}

fn apply_account_strategy(
    _input: &GatewayPlanInput,
    policy: &AccountRoutePolicy,
    accounts: &mut Vec<RankedAccount>,
    state: &GatewayPlannerState,
    affinity_key: &str,
) {
    match policy.strategy {
        AccountStrategy::RoundRobin if !accounts.is_empty() => {
            let shift = (state.account_cursor as usize) % accounts.len();
            accounts.rotate_left(shift);
        }
        AccountStrategy::Weight => {
            let slots: Vec<usize> = accounts
                .iter()
                .enumerate()
                .flat_map(|(index, account)| {
                    std::iter::repeat_n(index, account.weight.max(1.0) as usize)
                })
                .collect();
            if !slots.is_empty() {
                let mut order = Vec::new();
                let shift = (state.account_cursor as usize) % slots.len();
                for offset in 0..slots.len() {
                    let index = slots[(shift + offset) % slots.len()];
                    if !order.contains(&index) {
                        order.push(index);
                    }
                }
                let mut ranked: Vec<RankedAccount> =
                    order.into_iter().map(|i| accounts[i].clone()).collect();
                for account in accounts.clone() {
                    if !ranked.iter().any(|r| r.account_id == account.account_id) {
                        ranked.push(account);
                    }
                }
                *accounts = ranked;
            }
        }
        _ => {}
    }
    if !affinity_key.is_empty() {
        if let Some(sticky) = state.account_affinity.get(affinity_key) {
            if let Some(index) = accounts
                .iter()
                .position(|account| &account.account_id == sticky)
            {
                accounts.rotate_left(index);
            }
        }
    }
}

fn attempt(
    model: &RankedModel,
    account: &RankedAccount,
    _policy: &ModelRoutePolicy,
    _index: usize,
) -> GatewayAttempt {
    GatewayAttempt {
        member_id: model.member_id.clone(),
        offering_id: model.offering_id.clone(),
        provider_id: model.provider_id.clone(),
        account_id: account.account_id.clone(),
        model_id: model.model_id.clone(),
        upstream_model: model.upstream_model.clone(),
        member_rank: model.rank,
        account_rank: account.rank,
        force_upstream_model: true,
        succeeded: None,
        elapsed_ms: None,
        error: None,
    }
}

fn trace_request_id(input: &GatewayPlanInput) -> String {
    format!("{}-{}", input.agent_id, uuid::Uuid::new_v4())
}

pub(crate) fn member_belongs_to_group_model(
    member: &GatewayMemberSnapshot,
    group_model: &crate::gateway::types::GatewayGroupModel,
) -> bool {
    group_model.id.starts_with("legacy-group-model-")
        || member.member.group_model_id.as_deref() == Some(group_model.id.as_str())
        || (member.member.group_model_id.is_none()
            && member.offering.model_id == group_model.model_id)
}

/// 把客户端发来的模型名解析到当前组的组模型。
///
/// 优先认发布给客户端的 id 和组模型的 model_id；同时兼容统一模型的标准显示名、别名，
/// 以及来源供应商的上游模型名。最后一项让旧会话在切到网关后仍能继续使用它们已经记住的
/// 路由模型名，而不是被拒绝为“模型或路由组不存在”。
pub(crate) fn resolve_explicit_group_model<'a>(
    snapshot: &'a GatewayGroupSnapshot,
    requested_model: &str,
) -> Option<&'a crate::gateway::types::GatewayGroupModel> {
    let requested = requested_model.trim();
    if requested.is_empty() {
        return None;
    }
    // 先按发布给客户端的 id 和组模型 id 精确匹配，避免标准名与别名冲突时被
    // 另一个模型的兼容名抢走。
    if let Some(group_model) = snapshot.group_models.iter().find(|group_model| {
        group_model_client_id(snapshot, group_model).eq_ignore_ascii_case(requested)
            || group_model.model_id.eq_ignore_ascii_case(requested)
    }) {
        return Some(group_model);
    }
    // 旧会话的模型名可能来自历史供应商：标准名、别名和上游名都可能出现。兼容名只
    // 用于定位它所属的统一模型；同名的旧组模型没有成员时，会回落到有成员的组模型。
    let matched_model_id = snapshot
        .members
        .iter()
        .find(|member| {
            member.model.client_id.eq_ignore_ascii_case(requested)
                || member.model.display_name.trim() == requested
                || member
                    .model
                    .aliases
                    .iter()
                    .any(|alias| alias.eq_ignore_ascii_case(requested))
                || member
                    .offering
                    .upstream_model
                    .eq_ignore_ascii_case(requested)
        })
        .map(|member| member.model.id.as_str())?;
    snapshot
        .group_models
        .iter()
        .find(|group_model| {
            group_model.model_id == matched_model_id
                && snapshot
                    .members
                    .iter()
                    .any(|member| member_belongs_to_group_model(member, group_model))
        })
        .or_else(|| {
            snapshot
                .group_models
                .iter()
                .find(|group_model| group_model.model_id == matched_model_id)
        })
}

fn group_model_client_id(
    snapshot: &GatewayGroupSnapshot,
    group_model: &crate::gateway::types::GatewayGroupModel,
) -> String {
    snapshot
        .members
        .iter()
        .find(|member| member_belongs_to_group_model(member, group_model))
        .map(|member| member.model.client_id.clone())
        .unwrap_or_else(|| group_model.model_id.clone())
}

/// 第一层候选：组模型及其供应商聚合健康。只给网关层看，不带供应商或账号 ID。
pub fn gateway_model_candidates_from(
    snapshot: &GatewayGroupSnapshot,
) -> Vec<GatewayModelCandidate> {
    snapshot
        .group_models
        .iter()
        .map(|group_model| {
            let members: Vec<&GatewayMemberSnapshot> = snapshot
                .members
                .iter()
                .filter(|member| member_belongs_to_group_model(member, group_model))
                .collect();
            let total = members.len().max(1) as f64;
            let healthy = members
                .iter()
                .filter(|member| {
                    member.member.enabled
                        && member.offering.enabled
                        && member.provider.enabled
                        && member
                            .accounts
                            .iter()
                            .any(|account| account.account.enabled && !account.state.needs_reauth)
                })
                .count() as f64;
            let request_count = members
                .iter()
                .flat_map(|member| &member.accounts)
                .map(|account| account.state.request_count)
                .sum();
            GatewayModelCandidate {
                group_model_id: group_model.id.clone(),
                model_id: group_model.model_id.clone(),
                client_id: group_model_client_id(snapshot, group_model),
                priority: group_model.priority,
                weight: group_model.weight as f64,
                enabled: group_model.enabled,
                healthy_fraction: healthy / total,
                request_count,
            }
        })
        .collect()
}

/// 从读库快照提取 L1 候选。账号明细在这里聚合，但不会把 account_id 带出去。
pub fn model_candidates_from(snapshot: &GatewayGroupSnapshot) -> Vec<ModelCandidate> {
    snapshot
        .members
        .iter()
        .map(|member| {
            let usable: Vec<&GatewayAccountSnapshot> = member
                .accounts
                .iter()
                .filter(|account| account.account.enabled && !account.state.needs_reauth)
                .collect();
            let total = member.accounts.len().max(1) as f64;
            let healthy_fraction = usable.len() as f64 / total;
            let quota_percent = if usable.is_empty() {
                None
            } else {
                Some(
                    usable
                        .iter()
                        .filter_map(|account| account.quota_percent)
                        .sum::<f64>()
                        / usable.len() as f64,
                )
            };
            let earliest_reset_at = usable
                .iter()
                .filter_map(|account| account.state.cooldown_until)
                .min();
            let latency_p95_ms = usable
                .iter()
                .filter_map(|account| account.latency_p95_ms)
                .reduce(f64::max);
            ModelCandidate {
                member_id: member.member.id.clone(),
                offering_id: member.offering.id.clone(),
                model_id: member.model.id.clone(),
                provider_id: member.provider.id.clone(),
                upstream_model: member.offering.upstream_model.clone(),
                priority: member.member.priority,
                weight: member.member.weight as f64,
                enabled: member.member.enabled
                    && member.offering.enabled
                    && member.provider.enabled,
                healthy_fraction,
                quota_percent,
                earliest_reset_at,
                latency_p95_ms,
                request_count: usable.iter().map(|a| a.state.request_count).sum(),
                token_count: usable.iter().map(|a| a.state.token_count).sum(),
                cost_usd: None,
            }
        })
        .collect()
}

/// 从快照提取当前成员的 L2 候选。
pub fn account_candidates_for(
    snapshot: &GatewayGroupSnapshot,
    member_id: &str,
) -> (Vec<AccountCandidate>, AccountRoutePolicy) {
    let member = snapshot
        .members
        .iter()
        .find(|member| member.member.id == member_id);
    let default_policy = snapshot.group.account_policy.clone();
    let Some(member) = member else {
        return (Vec::new(), default_policy);
    };
    let policy = member
        .member
        .account_policy_override
        .clone()
        .unwrap_or_else(|| default_policy.clone());
    let mut accounts: Vec<AccountCandidate> = member
        .accounts
        .iter()
        .map(|item| AccountCandidate {
            account_id: item.account.id.clone(),
            provider_id: item.account.provider_id.clone(),
            enabled: item.account.enabled,
            draining: item.account.draining,
            needs_reauth: item.state.needs_reauth,
            cooldown_until: item.state.cooldown_until,
            consecutive_failures: item.state.consecutive_failures,
            priority: item.account.priority,
            weight: item.account.weight as f64,
            quota_percent: item.quota_percent,
            earliest_reset_at: item.state.cooldown_until,
            latency_p95_ms: item.latency_p95_ms,
            request_count: item.state.request_count,
            token_count: item.state.token_count,
            cost_usd: item.cost_usd,
            active_concurrency: item.active_concurrency,
        })
        .collect();
    accounts.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then(a.account_id.cmp(&b.account_id))
    });
    (accounts, policy)
}

/// 完整规划：先 L1，再对选出的成员逐个 L2，最后组合。
#[cfg(test)]
pub fn plan(input: &GatewayPlanInput, snapshot: &GatewayGroupSnapshot) -> GatewayPlan {
    plan_with_state(input, snapshot, &GatewayPlannerState::default())
}

pub fn plan_with_state(
    input: &GatewayPlanInput,
    snapshot: &GatewayGroupSnapshot,
    state: &GatewayPlannerState,
) -> GatewayPlan {
    // 旧库或旧测试夹具没有组模型行：按成员的模型 ID 合成一层，保留原有行为。
    let synthetic_snapshot;
    let snapshot = if snapshot.group_models.is_empty() {
        // v30 之前的组只有成员、没有组模型。旧语义是整组作为一个客户端模型，
        // 因此合成为一个条目；新数据必须显式建组模型。
        let now = input.now;
        let model_id = snapshot
            .group
            .default_model_id
            .clone()
            .unwrap_or_else(|| snapshot.group.client_id.clone());
        synthetic_snapshot = GatewayGroupSnapshot {
            group: snapshot.group.clone(),
            group_models: vec![crate::gateway::types::GatewayGroupModel {
                id: format!("legacy-group-model-{}", snapshot.group.id),
                group_id: snapshot.group.id.clone(),
                model_id,
                priority: 0,
                weight: 1,
                enabled: true,
                model_policy: snapshot.group.model_policy.clone(),
                created_at: now,
                updated_at: now,
            }],
            members: snapshot.members.clone(),
        };
        &synthetic_snapshot
    } else {
        snapshot
    };
    // 第一层：显式模型直接落到对应组模型；auto/default 才按网关层策略选择。
    let explicit_model = input.requested_model.trim();
    let explicit_group_model = resolve_explicit_group_model(snapshot, explicit_model)
        .map(|group_model| group_model.id.clone());
    let (selected_group_model, decisions) = if let Some(group_model_id) = explicit_group_model {
        (Some(group_model_id), Vec::new())
    } else {
        let gateway_candidates = gateway_model_candidates_from(snapshot);
        let (ranked, decisions) =
            plan_gateway_stage(&snapshot.group.gateway_policy, &gateway_candidates, state);
        let selected = ranked.first().map(|model| model.group_model_id.clone());
        (selected, decisions)
    };
    let Some(selected_group_model) = selected_group_model else {
        let trace = GatewayTrace {
            request_id: trace_request_id(input),
            app: input.app.clone(),
            agent_id: input.agent_id.clone(),
            group_id: input.group_id.clone(),
            requested_model: input.requested_model.clone(),
            resolved_model: String::new(),
            stage_mode: snapshot.group.stage_mode,
            decisions,
            attempts: Vec::new(),
            final_target: None,
            errors: vec!["没有可用的组模型".into()],
            created_at: input.now,
            completed: false,
        };
        return GatewayPlan {
            attempts: Vec::new(),
            trace,
            model_policy: snapshot.group.model_policy.clone(),
            member_model_policies: HashMap::new(),
            account_policy: snapshot.group.account_policy.clone(),
            member_account_policies: HashMap::new(),
            fatal_error: Some("没有可用的组模型".into()),
            selected_group_model: None,
            selected_member: None,
            selected_account: None,
            affinity_updates: Vec::new(),
        };
    };
    let selected_group = snapshot
        .group_models
        .iter()
        .find(|group_model| group_model.id == selected_group_model);
    let selected_model_policy = selected_group
        .map(|group_model| group_model.model_policy.clone())
        .unwrap_or_else(|| snapshot.group.model_policy.clone());
    let restricted = GatewayGroupSnapshot {
        group: snapshot.group.clone(),
        group_models: snapshot.group_models.clone(),
        members: snapshot
            .members
            .iter()
            .filter(|member| {
                member.member.group_model_id.as_deref() == Some(selected_group_model.as_str())
                    || selected_group.is_some_and(|group_model| {
                        member_belongs_to_group_model(member, group_model)
                    })
            })
            .cloned()
            .collect(),
    };
    let snapshot = &restricted;
    let model_candidates = model_candidates_from(snapshot);
    let (mut models, mut decisions) =
        plan_model_stage(input, &selected_model_policy, &model_candidates);
    apply_model_strategy(input, &selected_model_policy, &mut models, state);
    for (index, model) in models.iter_mut().enumerate() {
        model.rank = index as i64;
    }
    let mut account_decisions = HashMap::<String, Vec<GatewayDecision>>::new();
    let mut accounts_by_member = HashMap::new();
    let mut member_account_policies = HashMap::new();
    let mut member_model_policies = HashMap::new();
    let default_account_policy = snapshot.group.account_policy.clone();
    for model in &models {
        member_model_policies.insert(model.member_id.clone(), selected_model_policy.clone());
        let (mut candidates, policy) = account_candidates_for(snapshot, &model.member_id);
        for candidate in &mut candidates {
            if let Some(active) = state.active_accounts.get(&candidate.account_id) {
                candidate.active_concurrency = *active;
            }
        }
        let (mut accounts, account_decision) = plan_account_stage(input, &policy, &candidates);
        let affinity_key = format!(
            "{}:{}:{}",
            input.group_id, model.member_id, input.session_id
        );
        apply_account_strategy(input, &policy, &mut accounts, state, &affinity_key);
        for (index, account) in accounts.iter_mut().enumerate() {
            account.rank = index as i64;
        }
        member_account_policies.insert(model.member_id.clone(), policy);
        account_decisions.insert(model.member_id.clone(), account_decision);
        accounts_by_member.insert(model.member_id.clone(), accounts);
    }
    for model in &models {
        if let Some(decisions_for_member) = account_decisions.remove(&model.member_id) {
            decisions.extend(decisions_for_member);
        }
    }
    let (attempts, mut errors) = compose_attempts(
        snapshot.group.stage_mode,
        &selected_model_policy,
        &default_account_policy,
        &member_account_policies,
        &models,
        &accounts_by_member,
        selected_model_policy.max_attempts as usize,
    );
    let mut fatal_error = None;
    if selected_model_policy.affinity == crate::gateway::types::AffinityMode::SessionStrict {
        if let Some(sticky) = &state.model_affinity {
            if !models.iter().any(|model| &model.member_id == sticky) {
                fatal_error = Some(format!(
                    "严格会话亲和：成员 {sticky} 当前不可用，拒绝回退到其他成员"
                ));
            }
        }
    }
    let mut attempts = attempts;
    if fatal_error.is_none() {
        if let Some(first) = attempts.first() {
            let member_id = first.member_id.clone();
            let account_id = first.account_id.clone();
            let policy = member_account_policies
                .get(&member_id)
                .unwrap_or(&default_account_policy);
            let key = format!("{}:{}:{}", input.group_id, member_id, input.session_id);
            if policy.affinity == crate::gateway::types::AffinityMode::SessionStrict {
                if let Some(sticky) = state.account_affinity.get(&key) {
                    if sticky != &account_id {
                        fatal_error = Some(format!(
                            "严格会话亲和：账号 {sticky} 当前不可用，拒绝回退到 {account_id}"
                        ));
                    }
                }
            }
        }
    }
    if let Some(error) = &fatal_error {
        errors.push(error.clone());
        attempts.clear();
    }
    let trace = GatewayTrace {
        request_id: trace_request_id(input),
        app: input.app.clone(),
        agent_id: input.agent_id.clone(),
        group_id: input.group_id.clone(),
        requested_model: input.requested_model.clone(),
        resolved_model: selected_group
            .map(|group_model| group_model_client_id(snapshot, group_model))
            .unwrap_or_else(|| input.requested_model.clone()),
        stage_mode: snapshot.group.stage_mode,
        decisions,
        attempts: attempts.clone(),
        final_target: attempts.last().map(|attempt| attempt.account_id.clone()),
        errors,
        created_at: input.now,
        completed: false,
    };
    let selected_member = attempts.first().map(|attempt| attempt.member_id.clone());
    let selected_account = attempts.first().map(|attempt| attempt.account_id.clone());
    let now = input.now;
    let mut affinity_updates = Vec::new();
    if matches!(
        snapshot.group.gateway_policy.affinity,
        crate::gateway::types::AffinityMode::Session
            | crate::gateway::types::AffinityMode::SessionStrict
    ) {
        affinity_updates.push(GatewayAffinityUpdate {
            stage: RouteStage::Gateway,
            key: format!("{}:{}", input.group_id, input.session_id),
            target_id: selected_group_model.clone(),
            expires_at: now + snapshot.group.gateway_policy.affinity_ttl_seconds as i64,
        });
    }
    if matches!(
        selected_model_policy.affinity,
        crate::gateway::types::AffinityMode::Session
            | crate::gateway::types::AffinityMode::SessionStrict
    ) {
        if let Some(member_id) = &selected_member {
            affinity_updates.push(GatewayAffinityUpdate {
                stage: RouteStage::Model,
                key: format!("{}:{}", input.group_id, input.session_id),
                target_id: member_id.clone(),
                expires_at: now + selected_model_policy.affinity_ttl_seconds as i64,
            });
        }
    }
    if let (Some(member_id), Some(account_id)) = (&selected_member, &selected_account) {
        let policy = member_account_policies
            .get(member_id)
            .unwrap_or(&default_account_policy);
        if matches!(
            policy.affinity,
            crate::gateway::types::AffinityMode::Session
                | crate::gateway::types::AffinityMode::SessionStrict
        ) {
            affinity_updates.push(GatewayAffinityUpdate {
                stage: RouteStage::Account,
                key: format!("{}:{}:{}", input.group_id, member_id, input.session_id),
                target_id: account_id.clone(),
                expires_at: now + policy.affinity_ttl_seconds as i64,
            });
        }
    }
    GatewayPlan {
        attempts,
        trace,
        model_policy: selected_model_policy,
        member_model_policies,
        account_policy: default_account_policy,
        member_account_policies,
        fatal_error,
        selected_group_model: None,
        selected_member,
        selected_account,
        affinity_updates,
    }
}

#[cfg(test)]
mod tests_support {
    use super::*;
    use crate::gateway::types::{
        AccountRoutePolicy, GatewayAccount, GatewayAccountState, GatewayCredentialKind,
        GatewayGroup, GatewayGroupMember, GatewayMemberSnapshot, GatewayModel, GatewayOffering,
        GatewayProvider, ModelRoutePolicy, StageMode, UpstreamProtocol,
    };
    use std::collections::BTreeMap;

    pub fn input() -> GatewayPlanInput {
        GatewayPlanInput {
            app: "claude".into(),
            agent_id: "claude".into(),
            group_id: "g".into(),
            requested_model: "group/model".into(),
            session_id: "s".into(),
            request_tokens: None,
            has_images: false,
            reasoning_effort: None,
            now: 1_000,
        }
    }

    pub fn member(id: &str, accounts: Vec<GatewayAccountSnapshot>) -> GatewayMemberSnapshot {
        GatewayMemberSnapshot {
            member: GatewayGroupMember {
                id: id.into(),
                group_id: "g".into(),
                offering_id: format!("o-{id}"),
                priority: 0,
                weight: 1,
                enabled: true,
                group_model_id: None,
                account_policy_override: None,
                created_at: 1,
                updated_at: 1,
            },
            offering: GatewayOffering {
                id: format!("o-{id}"),
                provider_id: format!("p-{id}"),
                model_id: format!("m-{id}"),
                upstream_model: format!("up-{id}"),
                protocol_override: None,
                enabled: true,
                context_window_override: None,
                input_modalities_override: None,
                reasoning_levels_override: None,
                created_at: 1,
                updated_at: 1,
            },
            provider: GatewayProvider {
                id: format!("p-{id}"),
                name: id.into(),
                protocol: UpstreamProtocol::AnthropicMessages,
                base_url: "https://example.test".into(),
                headers: BTreeMap::new(),
                proxy_url: None,
                extra_body: serde_json::json!({}),
                enabled: true,
                source_kind: None,
                source_ref: None,
                source_fingerprint: None,
                created_at: 1,
                updated_at: 1,
            },
            model: GatewayModel {
                id: format!("m-{id}"),
                client_id: format!("m-{id}"),
                display_name: id.into(),
                family: None,
                context_window: Some(100_000),
                max_output_tokens: Some(8_000),
                input_modalities: vec!["text".into()],
                reasoning_levels: vec![],
                default_reasoning_level: None,
                aliases: vec![],
                enabled: true,
                created_at: 1,
                updated_at: 1,
            },
            accounts,
        }
    }

    pub fn account(member: &str, account: &str) -> GatewayAccountSnapshot {
        GatewayAccountSnapshot {
            account: GatewayAccount {
                id: account.into(),
                provider_id: format!("p-{member}"),
                label: account.into(),
                kind: GatewayCredentialKind::ApiKey,
                credential_key: account.into(),
                auth_provider: None,
                managed_account_id: None,
                enabled: true,
                weight: 1,
                priority: 0,
                draining: false,
                source_kind: None,
                source_ref: None,
                source_fingerprint: None,
                created_at: 1,
                updated_at: 1,
            },
            state: GatewayAccountState {
                account_id: account.into(),
                updated_at: 1,
                ..GatewayAccountState::default()
            },
            latency_p95_ms: Some(100.0),
            cost_usd: None,
            active_concurrency: 0,
            rpm_used: 0,
            quota_percent: Some(80.0),
        }
    }

    pub fn snapshot() -> GatewayGroupSnapshot {
        GatewayGroupSnapshot {
            group_models: Vec::new(),
            group: GatewayGroup {
                id: "g".into(),
                client_id: "group".into(),
                name: "Group".into(),
                description: None,
                default_model_id: None,
                role_mapping: Default::default(),
                gateway_policy: Default::default(),
                model_policy: ModelRoutePolicy::default(),
                account_policy: AccountRoutePolicy::default(),
                stage_mode: StageMode::Separate,
                auto_generated: false,
                source_model_id: None,
                enabled: true,
                created_at: 1,
                updated_at: 1,
            },
            members: vec![
                member("A", vec![account("A", "a1"), account("A", "a2")]),
                member("B", vec![account("B", "b1")]),
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::types::{
        AccountRoutePolicy, GatewayAccount, GatewayAccountState, GatewayCredentialKind,
        GatewayGroup, GatewayGroupMember, GatewayMemberSnapshot, GatewayModel, GatewayOffering,
        GatewayProvider, ModelRoutePolicy, StageMode, UpstreamProtocol,
    };
    use std::collections::BTreeMap;

    fn input() -> GatewayPlanInput {
        GatewayPlanInput {
            app: "claude".into(),
            agent_id: "claude".into(),
            group_id: "g".into(),
            requested_model: "group/model".into(),
            session_id: "s".into(),
            request_tokens: None,
            has_images: false,
            reasoning_effort: None,
            now: 1_000,
        }
    }

    fn member(id: &str, accounts: Vec<GatewayAccountSnapshot>) -> GatewayMemberSnapshot {
        GatewayMemberSnapshot {
            member: GatewayGroupMember {
                id: id.into(),
                group_id: "g".into(),
                offering_id: format!("o-{id}"),
                priority: 0,
                weight: 1,
                enabled: true,
                group_model_id: None,
                account_policy_override: None,
                created_at: 1,
                updated_at: 1,
            },
            offering: GatewayOffering {
                id: format!("o-{id}"),
                provider_id: format!("p-{id}"),
                model_id: format!("m-{id}"),
                upstream_model: format!("up-{id}"),
                protocol_override: None,
                enabled: true,
                context_window_override: None,
                input_modalities_override: None,
                reasoning_levels_override: None,
                created_at: 1,
                updated_at: 1,
            },
            provider: GatewayProvider {
                id: format!("p-{id}"),
                name: id.into(),
                protocol: UpstreamProtocol::AnthropicMessages,
                base_url: "https://example.test".into(),
                headers: BTreeMap::new(),
                proxy_url: None,
                extra_body: serde_json::json!({}),
                enabled: true,
                source_kind: None,
                source_ref: None,
                source_fingerprint: None,
                created_at: 1,
                updated_at: 1,
            },
            model: GatewayModel {
                id: format!("m-{id}"),
                client_id: format!("m-{id}"),
                display_name: id.into(),
                family: None,
                context_window: Some(100_000),
                max_output_tokens: Some(8_000),
                input_modalities: vec!["text".into()],
                reasoning_levels: vec![],
                default_reasoning_level: None,
                aliases: vec![],
                enabled: true,
                created_at: 1,
                updated_at: 1,
            },
            accounts,
        }
    }

    fn account(member: &str, account: &str) -> GatewayAccountSnapshot {
        GatewayAccountSnapshot {
            account: GatewayAccount {
                id: account.into(),
                provider_id: format!("p-{member}"),
                label: account.into(),
                kind: GatewayCredentialKind::ApiKey,
                credential_key: account.into(),
                auth_provider: None,
                managed_account_id: None,
                enabled: true,
                weight: 1,
                priority: 0,
                draining: false,
                source_kind: None,
                source_ref: None,
                source_fingerprint: None,
                created_at: 1,
                updated_at: 1,
            },
            state: GatewayAccountState {
                account_id: account.into(),
                updated_at: 1,
                ..GatewayAccountState::default()
            },
            latency_p95_ms: Some(100.0),
            cost_usd: None,
            active_concurrency: 0,
            rpm_used: 0,
            quota_percent: Some(80.0),
        }
    }

    fn snapshot() -> GatewayGroupSnapshot {
        GatewayGroupSnapshot {
            group_models: Vec::new(),
            group: GatewayGroup {
                id: "g".into(),
                client_id: "group".into(),
                name: "Group".into(),
                description: None,
                default_model_id: None,
                role_mapping: Default::default(),
                gateway_policy: Default::default(),
                model_policy: ModelRoutePolicy::default(),
                account_policy: AccountRoutePolicy::default(),
                stage_mode: StageMode::Separate,
                auto_generated: false,
                source_model_id: None,
                enabled: true,
                created_at: 1,
                updated_at: 1,
            },
            members: vec![
                member("A", vec![account("A", "a1"), account("A", "a2")]),
                member("B", vec![account("B", "b1")]),
            ],
        }
    }

    #[test]
    fn separate_uses_member_then_account_order() {
        let snapshot = snapshot();
        let policy = AccountRoutePolicy {
            strategy: AccountStrategy::Order,
            ..AccountRoutePolicy::default()
        };
        let snapshot = GatewayGroupSnapshot {
            group: GatewayGroup {
                account_policy: policy,
                ..snapshot.group
            },
            group_models: snapshot.group_models,
            members: snapshot.members,
        };
        let plan = plan(&input(), &snapshot);
        assert_eq!(
            plan.attempts
                .iter()
                .map(|a| a.account_id.as_str())
                .collect::<Vec<_>>(),
            ["a1", "a2", "b1"]
        );
    }

    #[test]
    fn l1_does_not_see_account_ids() {
        let snapshot = snapshot();
        let candidates = model_candidates_from(&snapshot);
        assert_eq!(candidates.len(), 2);
        // L1 接口本身没有账号字段。检查序列化后的 JSON 只是补充证据，
        // 主要保证成员候选结构无法携带具体 account_id 或冷却明细。
        let debug = format!("{candidates:?}");
        assert!(!debug.contains("account_id"));
        assert!(!debug.contains("a1"));
        assert!(!debug.contains("b1"));
    }

    #[test]
    fn cooldown_account_is_excluded() {
        let snapshot = snapshot();
        let mut account = account("A", "a1");
        account.state.cooldown_until = Some(2_000);
        let snapshot = GatewayGroupSnapshot {
            members: vec![
                member("A", vec![account, self::account("A", "a2")]),
                member("B", vec![self::account("B", "b1")]),
            ],
            ..snapshot
        };
        let plan = plan(&input(), &snapshot);
        assert!(plan.trace.decisions.iter().any(|decision| {
            decision.stage == RouteStage::Account
                && decision.target_id == "a1"
                && decision.excluded_reason.as_deref() == Some("cooldown")
        }));
    }

    #[test]
    fn next_member_skips_remaining_accounts() {
        let mut snapshot = snapshot();
        snapshot.group.account_policy.failover = AccountFailover::NextMember;
        let plan = plan(&input(), &snapshot);
        assert_eq!(plan.attempts[0].account_id, "a1");
        assert!(plan
            .trace
            .errors
            .iter()
            .any(|error| error.contains("NextMember")));
    }

    #[test]
    fn member_override_controls_its_own_account_failover() {
        let mut snapshot = snapshot();
        snapshot.members[0].member.account_policy_override = Some(AccountRoutePolicy {
            failover: AccountFailover::NextMember,
            strategy: AccountStrategy::Order,
            ..AccountRoutePolicy::default()
        });
        snapshot.group.account_policy.strategy = AccountStrategy::Order;
        snapshot.members[1].accounts.push(account("B", "b2"));
        let plan = plan(&input(), &snapshot);
        assert_eq!(
            plan.attempts
                .iter()
                .map(|attempt| attempt.account_id.as_str())
                .collect::<Vec<_>>(),
            ["a1", "b1", "b2"],
            "A 覆盖为 NextMember 只跳过 A/a2，B 仍按默认 NextAccount 使用 b1、b2"
        );
        assert_eq!(
            plan.account_policy_for("A").failover,
            AccountFailover::NextMember
        );
        assert_eq!(
            plan.account_policy_for("B").failover,
            AccountFailover::NextAccount
        );
        assert!(plan
            .trace
            .errors
            .iter()
            .any(|error| error.contains("a2") && error.contains("skipped_by_policy")));
    }

    #[test]
    fn member_stop_policy_truncates_after_its_first_account() {
        let mut snapshot = snapshot();
        snapshot.members[0].member.account_policy_override = Some(AccountRoutePolicy {
            failover: AccountFailover::Stop,
            strategy: AccountStrategy::Order,
            ..AccountRoutePolicy::default()
        });
        snapshot.group.account_policy.strategy = AccountStrategy::Order;
        let plan = plan(&input(), &snapshot);
        assert_eq!(
            plan.attempts
                .iter()
                .map(|attempt| attempt.account_id.as_str())
                .collect::<Vec<_>>(),
            ["a1"],
            "A 的 Stop 只试 a1，不再尝试 A 的第二个账号或成员 B"
        );
    }

    #[test]
    fn empty_account_list_is_reported() {
        let snapshot = GatewayGroupSnapshot {
            members: vec![member("A", vec![]), member("B", vec![account("B", "b1")])],
            ..snapshot()
        };
        let plan = plan(&input(), &snapshot);
        assert!(
            plan.trace.decisions.iter().any(|decision| {
                decision.stage == RouteStage::Model
                    && decision.target_id == "A"
                    && decision.excluded_reason.as_deref() == Some("no_healthy_accounts")
            }),
            "空账号成员应在 L1 被排除，而不是进入组合阶段"
        );
        assert_eq!(
            plan.attempts
                .iter()
                .map(|attempt| attempt.account_id.as_str())
                .collect::<Vec<_>>(),
            ["b1"],
            "空账号成员被跳过，健康的 B 应顶上来"
        );
        assert_eq!(
            plan.trace.final_target.as_deref(),
            Some("b1"),
            "trace 的最终目标必须与实际尝试一致"
        );
    }
}

#[cfg(test)]
mod routing_matrix_tests {
    use super::tests_support::*;
    use super::*;
    use crate::gateway::types::{AffinityMode, GatewayPlannerState, StageMode};

    #[test]
    fn interleave_orders_first_account_of_each_member_before_second_round() {
        let mut snapshot = snapshot();
        snapshot.group.stage_mode = StageMode::Interleave;
        snapshot.group.account_policy.failover = AccountFailover::NextAccount;
        let plan = plan(&input(), &snapshot);
        assert_eq!(
            plan.attempts
                .iter()
                .map(|a| a.account_id.as_str())
                .collect::<Vec<_>>(),
            ["a1", "b1", "a2"]
        );
        assert!(
            plan.trace.errors.is_empty(),
            "Interleave must be implemented, not reported as unsupported: {:?}",
            plan.trace.errors
        );
    }

    #[test]
    fn model_stop_in_interleave_keeps_all_accounts_of_the_first_member() {
        let mut snapshot = snapshot();
        snapshot.group.stage_mode = StageMode::Interleave;
        snapshot.group.model_policy.failover = crate::gateway::types::ModelFailover::Stop;
        snapshot.group.account_policy.failover = AccountFailover::NextAccount;
        let plan = plan(&input(), &snapshot);
        assert_eq!(
            plan.attempts
                .iter()
                .map(|a| a.account_id.as_str())
                .collect::<Vec<_>>(),
            ["a1", "a2"],
            "模型层 Stop 只限制成员，不截掉首个成员的第二个账号"
        );
        assert!(plan.attempts.iter().all(|attempt| attempt.member_id == "A"));
    }

    #[test]
    fn order_strategy_respects_member_and_account_ranks() {
        let mut snapshot = snapshot();
        snapshot.members[0].member.priority = 10;
        snapshot.members[1].member.priority = 0;
        snapshot.group.model_policy.strategy = crate::gateway::types::ModelStrategy::Order;
        snapshot.group.account_policy.strategy = crate::gateway::types::AccountStrategy::Order;
        let mut plan_result = plan(&input(), &snapshot);
        assert_eq!(plan_result.attempts[0].member_id, "B");
        // The member rank recorded in trace/attempts must be the member's actual rank, not attempt index.
        assert_eq!(plan_result.attempts[0].member_rank, 0);

        snapshot.members[0].accounts[0].account.weight = 1;
        snapshot.members[0].accounts[1].account.weight = 50;
        snapshot.group.model_policy.strategy = crate::gateway::types::ModelStrategy::Order;
        snapshot.group.account_policy.strategy = crate::gateway::types::AccountStrategy::Order;
        plan_result = plan(&input(), &snapshot);
        assert_eq!(plan_result.attempts[0].member_id, "B");
    }

    #[test]
    fn order_strategy_uses_account_priority_before_account_id() {
        let snapshot = snapshot();
        let mut accounts = snapshot.members[0].accounts.clone();
        accounts.sort_by(|a, b| a.account.id.cmp(&b.account.id));
        accounts[0].account.priority = 2;
        accounts[1].account.priority = 0;
        let mut snapshot = snapshot;
        snapshot.members[0].accounts = accounts;
        snapshot.group.account_policy.strategy = crate::gateway::types::AccountStrategy::Order;
        snapshot.group.model_policy.failover = crate::gateway::types::ModelFailover::Stop;
        let plan = plan(&input(), &snapshot);
        assert_eq!(plan.attempts[0].account_id, "a2");
    }

    #[test]
    fn session_affinity_keeps_member_and_account_for_the_same_session() {
        let snapshot = snapshot();
        let state = GatewayPlannerState {
            model_affinity: Some("B".into()),
            account_affinity: [("g:B:s".to_string(), "b1".to_string())]
                .into_iter()
                .collect(),
            ..GatewayPlannerState::default()
        };
        let plan = plan_with_state(&input(), &snapshot, &state);
        assert_eq!(plan.attempts[0].member_id, "B");
        assert_eq!(plan.attempts[0].account_id, "b1");
        assert!(plan.affinity_updates.iter().any(|u| u.target_id == "B"));
        assert!(plan.affinity_updates.iter().any(|u| u.target_id == "b1"));
    }

    #[test]
    fn round_robin_uses_runtime_cursor_without_reordering_trace_ranks() {
        let mut snapshot = snapshot();
        snapshot.group.model_policy.strategy = crate::gateway::types::ModelStrategy::RoundRobin;
        snapshot.group.account_policy.strategy = crate::gateway::types::AccountStrategy::RoundRobin;
        let first = plan_with_state(&input(), &snapshot, &GatewayPlannerState::default());
        let state = GatewayPlannerState {
            model_cursor: 1,
            account_cursor: 1,
            ..GatewayPlannerState::default()
        };
        let second = plan_with_state(&input(), &snapshot, &state);
        assert_ne!(first.attempts[0].member_id, second.attempts[0].member_id);
        assert_eq!(
            second.attempts[0].member_rank, 0,
            "rotated list starts at rank 0"
        );
    }

    #[test]
    fn affinity_off_creates_no_updates() {
        let mut snapshot = snapshot();
        snapshot.group.gateway_policy.affinity = AffinityMode::Off;
        snapshot.group.model_policy.affinity = AffinityMode::Off;
        snapshot.group.account_policy.affinity = AffinityMode::Off;
        let plan = plan(&input(), &snapshot);
        assert!(plan.affinity_updates.is_empty());
    }

    #[test]
    fn strict_member_affinity_fails_when_the_sticky_member_is_unavailable() {
        let snapshot = snapshot();
        let state = GatewayPlannerState {
            model_affinity: Some("gone".into()),
            ..GatewayPlannerState::default()
        };
        let mut snapshot = snapshot;
        snapshot.group.model_policy.affinity = AffinityMode::SessionStrict;
        let plan = plan_with_state(&input(), &snapshot, &state);
        assert!(plan.attempts.is_empty());
        assert!(plan
            .fatal_error
            .as_deref()
            .is_some_and(|error| error.contains("严格会话亲和")));
    }

    #[test]
    fn strict_account_affinity_fails_when_the_sticky_account_is_unavailable() {
        let mut snapshot = snapshot();
        snapshot.group.model_policy.affinity = AffinityMode::Session;
        snapshot.group.account_policy.affinity = AffinityMode::SessionStrict;
        let state = GatewayPlannerState {
            model_affinity: Some("B".into()),
            account_affinity: [("g:B:s".to_string(), "b-missing".to_string())]
                .into_iter()
                .collect(),
            ..GatewayPlannerState::default()
        };
        let plan = plan_with_state(&input(), &snapshot, &state);
        assert!(plan.attempts.is_empty());
        assert!(plan
            .fatal_error
            .as_deref()
            .is_some_and(|error| error.contains("严格会话亲和")));
    }
}
