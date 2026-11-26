//! 两级路由策略校验。
//!
//! L1（模型层）只允许选择组内成员；L2（账号层）只允许选择当前成员的账号。
//! 这里先拒绝跨层引用，执行器之后再按成员和账号的快照分别规划。

use super::types::{
    AccountFailover, AccountRoutePolicy, AccountStrategy, ModelRoutePolicy, ModelStrategy,
    SmartWeights, StageMode,
};

fn validate_weight_map(
    weights: &std::collections::BTreeMap<String, f64>,
    label: &str,
) -> Result<(), String> {
    for (target, weight) in weights {
        if target.trim().is_empty() {
            return Err(format!("{label}的目标不能为空"));
        }
        if !weight.is_finite() || *weight < 0.0 {
            return Err(format!("{label}的权重必须是非负有限数: {target}"));
        }
    }
    Ok(())
}

fn validate_smart_weights(weights: &SmartWeights, label: &str) -> Result<(), String> {
    let values = [
        weights.quota,
        weights.reset,
        weights.weight,
        weights.latency,
        weights.failure,
        weights.cost,
    ];
    if values
        .iter()
        .any(|value| !value.is_finite() || *value < 0.0)
    {
        return Err(format!("{label}的 Smart 权重必须是非负有限数"));
    }
    if values.iter().sum::<f64>() <= f64::EPSILON {
        return Err(format!("{label}至少需要一个非零 Smart 权重"));
    }
    Ok(())
}

fn validate_common_timeouts(first: u64, idle: u64, total: u64) -> Result<(), String> {
    if first == 0 || idle == 0 || total == 0 {
        return Err("路由超时必须大于 0".to_string());
    }
    if first > idle || idle > total {
        return Err("路由超时必须满足 first_token <= idle <= total".to_string());
    }
    Ok(())
}

/// 校验 L1 策略。模型规则不得直接点名账号。
pub fn validate_model_policy(policy: &ModelRoutePolicy) -> Result<(), String> {
    validate_weight_map(&policy.weights, "模型成员")?;
    validate_smart_weights(&policy.smart_weights, "模型层")?;
    if policy.max_attempts == 0 || policy.max_attempts > 20 {
        return Err("模型层 max_attempts 必须在 1–20 之间".to_string());
    }
    validate_common_timeouts(
        policy.first_token_timeout_ms,
        policy.idle_timeout_ms,
        policy.total_timeout_ms,
    )?;
    if policy.affinity_ttl_seconds == 0
        && matches!(
            policy.affinity,
            crate::gateway::types::AffinityMode::Session
                | crate::gateway::types::AffinityMode::SessionStrict
        )
    {
        return Err("会话亲和性开启时 affinity_ttl_seconds 必须大于 0".to_string());
    }
    for rule in &policy.rules {
        if !rule.account_ids.is_empty() {
            return Err(format!("L1 规则 {} 不能直接引用账号；账号属于 L2", rule.id));
        }
        if rule
            .min_input_tokens
            .is_some_and(|min| min > rule.max_input_tokens.unwrap_or(u64::MAX))
        {
            return Err(format!("L1 规则 {} 的 token 下限大于上限", rule.id));
        }
        for member in &rule.member_ids {
            if member.trim().is_empty() {
                return Err(format!("L1 规则 {} 的成员 ID 不能为空", rule.id));
            }
        }
    }
    if policy.strategy.requires_weights() && policy.weights.values().all(|weight| *weight <= 0.0) {
        return Err("按权重路由至少需要一个正权重".to_string());
    }
    Ok(())
}

/// 校验 L2 策略。账号规则不得反向改变成员顺序。
pub fn validate_account_policy(policy: &AccountRoutePolicy) -> Result<(), String> {
    validate_weight_map(&policy.weights, "账号")?;
    validate_smart_weights(&policy.smart_weights, "账号层")?;
    if policy.max_attempts == 0 || policy.max_attempts > 20 {
        return Err("账号层 max_attempts 必须在 1–20 之间".to_string());
    }
    validate_common_timeouts(
        policy.first_token_timeout_ms,
        policy.idle_timeout_ms,
        policy.total_timeout_ms,
    )?;
    if policy.affinity_ttl_seconds == 0
        && matches!(
            policy.affinity,
            crate::gateway::types::AffinityMode::Session
                | crate::gateway::types::AffinityMode::SessionStrict
        )
    {
        return Err("会话亲和性开启时 affinity_ttl_seconds 必须大于 0".to_string());
    }
    if !(0.0..=100.0).contains(&policy.quota_guard_percent) {
        return Err("账号额度保护阈值必须在 0–100 之间".to_string());
    }
    if policy.queue_wait_ms == 0 && policy.queue_limit > 0 {
        return Err("排队开启时 queue_wait_ms 必须大于 0".to_string());
    }
    if policy.circuit_failure_threshold == 0
        || policy.circuit_success_threshold == 0
        || policy.circuit_timeout_seconds == 0
    {
        return Err("熔断阈值和恢复时间必须大于 0".to_string());
    }
    if !(0.0..=1.0).contains(&policy.circuit_error_rate_threshold) {
        return Err("熔断错误率阈值必须在 0–1 之间".to_string());
    }
    for rule in &policy.rules {
        if !rule.member_ids.is_empty() {
            return Err(format!("L2 规则 {} 不能改变成员顺序；成员属于 L1", rule.id));
        }
        if rule
            .min_quota_percent
            .is_some_and(|value| !(0.0..=100.0).contains(&value))
        {
            return Err(format!("L2 规则 {} 的额度阈值必须在 0–100 之间", rule.id));
        }
    }
    if policy.strategy.requires_weights() && policy.weights.values().all(|weight| *weight <= 0.0) {
        return Err("按权重路由至少需要一个正权重".to_string());
    }
    Ok(())
}

/// 把组合阶段的互斥提示与保存分开：默认允许保存，但调用方可据此展示提示。
pub fn interleave_next_member_warning(
    stage_mode: StageMode,
    policy: &AccountRoutePolicy,
) -> Option<&'static str> {
    if stage_mode == StageMode::Interleave && policy.failover == AccountFailover::NextMember {
        Some("交错展开配合“账号失败立即换模型”时，实际尝试顺序会跳过同一成员的后备账号")
    } else {
        None
    }
}

impl ModelStrategy {
    pub fn requires_weights(self) -> bool {
        self == Self::Weight
    }
}

impl AccountStrategy {
    pub fn requires_weights(self) -> bool {
        self == Self::Weight
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::types::{AccountRule, ModelRule};

    #[test]
    fn defaults_are_valid_and_keep_layers_separate() {
        validate_model_policy(&ModelRoutePolicy::default()).unwrap();
        validate_account_policy(&AccountRoutePolicy::default()).unwrap();
    }

    #[test]
    fn model_rule_rejects_account_reference() {
        let mut policy = ModelRoutePolicy::default();
        policy.rules.push(ModelRule {
            id: "bad".into(),
            account_ids: vec!["account-a".into()],
            ..ModelRule::default()
        });
        let error = validate_model_policy(&policy).unwrap_err();
        assert!(error.contains("不能直接引用账号"), "{error}");
    }

    #[test]
    fn account_rule_rejects_member_reference() {
        let mut policy = AccountRoutePolicy::default();
        policy.rules.push(AccountRule {
            id: "bad".into(),
            member_ids: vec!["member-a".into()],
            ..AccountRule::default()
        });
        let error = validate_account_policy(&policy).unwrap_err();
        assert!(error.contains("不能改变成员顺序"), "{error}");
    }

    #[test]
    fn invalid_guard_and_weights_are_rejected() {
        let policy = AccountRoutePolicy {
            quota_guard_percent: 101.0,
            ..AccountRoutePolicy::default()
        };
        assert!(validate_account_policy(&policy).is_err());
        let policy = AccountRoutePolicy {
            quota_guard_percent: 90.0,
            weights: [("a".to_string(), -1.0)].into_iter().collect(),
            ..AccountRoutePolicy::default()
        };
        assert!(validate_account_policy(&policy).is_err());
    }

    #[test]
    fn interleave_next_member_is_warned_not_rejected() {
        let policy = AccountRoutePolicy {
            failover: AccountFailover::NextMember,
            ..AccountRoutePolicy::default()
        };
        let warning = interleave_next_member_warning(StageMode::Interleave, &policy).unwrap();
        assert!(warning.contains("跳过"));
        assert!(validate_account_policy(&policy).is_ok());
    }
}
