//! Codex API estimates shared by proxy requests, session imports and missing-price backfills.
//! https://developers.openai.com/api/docs/models/gpt-6.3-astra
//! https://openai.com/api-fast-mode/

use super::calculator::ModelPricing;
use rust_decimal::Decimal;
use serde_json::Value;
use std::str::FromStr;

pub(crate) fn fast_tier(settings: &Value) -> Option<bool> {
    settings
        .get("service_tier")
        .map(|tier| matches!(tier.as_str(), Some("priority" | "fast")))
}

/// `thread_settings_applied` carries a complete `ThreadSettingsSnapshot`, which
/// skips `service_tier` once it is cleared: a missing tier means Standard here,
/// unlike a partial `turn_context`, where it means "unchanged".
pub(crate) fn snapshot_fast(thread_settings: &Value) -> bool {
    fast_tier(thread_settings).unwrap_or(false)
}

pub(crate) fn response_tier(value: &Value) -> Option<bool> {
    // An absent/null response tier gives us no evidence of a server override.
    let reported = |v: &Value| {
        v.get("service_tier")?
            .as_str()
            .filter(|tier| !tier.is_empty())
            .map(|tier| matches!(tier, "priority" | "fast"))
    };
    value
        .get("response")
        .and_then(reported)
        .or_else(|| reported(value))
}

pub(crate) fn stream_fast(events: &[Value], requested_fast: bool) -> bool {
    events
        .iter()
        .rev()
        .find_map(response_tier)
        .unwrap_or(requested_fast)
}

pub(crate) fn proxy_multiplier(app: &str, model: &str, fast: bool, provider: Decimal) -> Decimal {
    if app == "codex" {
        provider * multiplier(model, fast)
    } else {
        provider
    }
}

pub(crate) const TIERED_MODELS: &[&str] = &[
    "gpt-6.3-astra",
    "gpt-6.2-astra",
    "gpt-6.2-sol",
    "gpt-6.1-sol",
    "gpt-6.1-terra",
    "gpt-6-astra",
    "gpt-6-sol",
    "gpt-6-luna",
];

pub(crate) fn supports_tiers(model: &str) -> bool {
    let normalized = crate::services::usage_stats::codex_pricing_model(model);
    TIERED_MODELS.contains(&normalized.as_str())
}

pub(crate) fn multiplier(model: &str, fast: bool) -> Decimal {
    if fast && supports_tiers(model) {
        Decimal::TWO
    } else {
        Decimal::ONE
    }
}

pub(crate) const LONG_CONTEXT_THRESHOLD: u32 = 272_000;

// The threshold includes cache reads and writes, and applies to the entire request.
// Change a per-request copy, never the cached base rates. Fast stacks on top.
pub(crate) fn adjust_context(price: &mut ModelPricing, app: &str, model: &str, input: u32) {
    if app == "codex" && input > LONG_CONTEXT_THRESHOLD && supports_tiers(model) {
        price.input_cost_per_million *= Decimal::TWO;
        price.output_cost_per_million *= Decimal::new(15, 1);
        price.cache_read_cost_per_million *= Decimal::TWO;
        price.cache_creation_cost_per_million *= Decimal::TWO;
    }
}

/// The Codex surcharges applied to a request, stored as `pricing_tier`.
/// Same conditions as [`multiplier`] and [`adjust_context`]: comma-separated
/// `fast` / `long_context`, or None when the request is billed at standard rates.
pub(crate) fn pricing_tier(app: &str, model: &str, fast: bool, input: u32) -> Option<&'static str> {
    if app != "codex" || !supports_tiers(model) {
        return None;
    }
    match (fast, input > LONG_CONTEXT_THRESHOLD) {
        (true, true) => Some("fast,long_context"),
        (true, false) => Some("fast"),
        (false, true) => Some("long_context"),
        (false, false) => None,
    }
}

/// SQL predicate matching `proxy_request_logs` rows priced with the Codex
/// long-context surcharge — including legacy `codex_session` rows written
/// before `pricing_tier` existed, mirroring `with_legacy_pricing_tier`.
pub(crate) fn long_context_condition_sql(alias: &str) -> String {
    let models = TIERED_MODELS
        .iter()
        .map(|model| format!("'{model}'"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "(instr(COALESCE({alias}.pricing_tier, ''), 'long_context') > 0 \
         OR ({alias}.pricing_tier IS NULL \
             AND {alias}.data_source = 'codex_session' \
             AND {alias}.app_type = 'codex' \
             AND {alias}.input_tokens > {LONG_CONTEXT_THRESHOLD} \
             AND lower({alias}.model) IN ({models})))"
    )
}

/// SQL expression for the extra USD added by the Codex long-context surcharge
/// on a `proxy_request_logs` row (0 for rows without long-context pricing).
///
/// Long-context scales input/cache ×2 (surcharge = 1/2 of stored) and output
/// ×1.5 (surcharge = 1/3 of stored), before `cost_multiplier` (Fast × provider).
pub(crate) fn long_context_surcharge_sql(alias: &str) -> String {
    let cond = long_context_condition_sql(alias);
    format!(
        "CASE WHEN {cond} THEN \
            MIN(CAST({alias}.total_cost_usd AS REAL), \
                (CAST({alias}.input_cost_usd AS REAL) * 0.5 \
                 + CAST({alias}.cache_read_cost_usd AS REAL) * 0.5 \
                 + CAST({alias}.cache_creation_cost_usd AS REAL) * 0.5 \
                 + CAST({alias}.output_cost_usd AS REAL) / 3.0) \
                * CASE WHEN {alias}.cost_multiplier IS NULL OR trim({alias}.cost_multiplier) = '' \
                       THEN 1.0 ELSE CAST({alias}.cost_multiplier AS REAL) END) \
         ELSE 0.0 END"
    )
}

/// SQL expression for a `proxy_request_logs` row's display/aggregate cost.
pub(crate) fn effective_log_cost_sql(alias: &str, include_long_context: bool) -> String {
    if include_long_context {
        format!("CAST({alias}.total_cost_usd AS REAL)")
    } else {
        let surcharge = long_context_surcharge_sql(alias);
        format!("MAX(0.0, CAST({alias}.total_cost_usd AS REAL) - ({surcharge}))")
    }
}

/// SQL expression for a `usage_daily_rollups` row's display/aggregate cost.
pub(crate) fn effective_rollup_cost_sql(alias: &str, include_long_context: bool) -> String {
    if include_long_context {
        format!("CAST({alias}.total_cost_usd AS REAL)")
    } else {
        format!(
            "MAX(0.0, CAST({alias}.total_cost_usd AS REAL) \
             - COALESCE(CAST({alias}.long_context_surcharge_usd AS REAL), 0.0))"
        )
    }
}

pub(crate) fn has_long_context_tier(pricing_tier: Option<&str>) -> bool {
    pricing_tier.is_some_and(|raw| raw.split(',').any(|part| part == "long_context"))
}

pub(crate) fn strip_long_context_tier(pricing_tier: Option<&str>) -> Option<String> {
    let remaining: Vec<&str> = pricing_tier?
        .split(',')
        .filter(|part| !part.is_empty() && *part != "long_context")
        .collect();
    if remaining.is_empty() {
        None
    } else {
        Some(remaining.join(","))
    }
}

fn format_adjusted_cost(value: Decimal) -> String {
    // Round repeating decimals (e.g. output ÷ 1.5) to 12 dp while keeping at
    // least 6 decimals so tiny costs stay non-zero and consistent with stored rows.
    let value = value.round_dp(12).normalize();
    if value.scale() < 6 {
        format!("{value:.6}")
    } else {
        value.to_string()
    }
}

/// Strip the Codex long-context surcharge (input/cache ÷2, output ÷1.5) from a
/// request's cost breakdown in-place when long-context pricing is disabled.
pub(crate) fn strip_long_context_costs(
    input_cost_usd: &mut String,
    output_cost_usd: &mut String,
    cache_read_cost_usd: &mut String,
    cache_creation_cost_usd: &mut String,
    total_cost_usd: &mut String,
    cost_multiplier: &str,
) {
    let input = Decimal::from_str(input_cost_usd).unwrap_or(Decimal::ZERO);
    let output = Decimal::from_str(output_cost_usd).unwrap_or(Decimal::ZERO);
    let cache_read = Decimal::from_str(cache_read_cost_usd).unwrap_or(Decimal::ZERO);
    let cache_creation = Decimal::from_str(cache_creation_cost_usd).unwrap_or(Decimal::ZERO);

    let has_breakdown =
        !input.is_zero() || !output.is_zero() || !cache_read.is_zero() || !cache_creation.is_zero();
    if !has_breakdown {
        return;
    }

    let multiplier = Decimal::from_str(cost_multiplier.trim()).unwrap_or(Decimal::ONE);
    let adj_input = input / Decimal::TWO;
    let adj_output = output / Decimal::new(15, 1);
    let adj_cache_read = cache_read / Decimal::TWO;
    let adj_cache_creation = cache_creation / Decimal::TWO;
    let adj_total = (adj_input + adj_output + adj_cache_read + adj_cache_creation) * multiplier;

    *input_cost_usd = format_adjusted_cost(adj_input);
    *output_cost_usd = format_adjusted_cost(adj_output);
    *cache_read_cost_usd = format_adjusted_cost(adj_cache_read);
    *cache_creation_cost_usd = format_adjusted_cost(adj_cache_creation);
    *total_cost_usd = format_adjusted_cost(adj_total);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn last_reported_tier_wins_and_null_is_unknown() {
        let mut events = vec![json!({"response":{"service_tier":"priority"}})];
        assert!(stream_fast(&events, false));
        events.push(json!({"response":{"service_tier":"default"}}));
        assert!(!stream_fast(&events, true));
        assert!(stream_fast(&[json!({"service_tier":null})], true));
        assert_eq!(response_tier(&json!({"service_tier":"fast"})), Some(true));
    }

    #[test]
    fn pricing_tier_names_the_surcharges_that_apply() {
        let over = LONG_CONTEXT_THRESHOLD + 1;
        assert_eq!(
            pricing_tier("codex", "gpt-6.3-astra", true, 10),
            Some("fast")
        );
        assert_eq!(
            pricing_tier("codex", "gpt-6.3-astra", false, over),
            Some("long_context")
        );
        assert_eq!(
            pricing_tier("codex", "gpt-6.3-astra", true, over),
            Some("fast,long_context")
        );
        assert_eq!(
            pricing_tier("codex", "gpt-6.3-astra", false, LONG_CONTEXT_THRESHOLD),
            None
        );
        assert_eq!(pricing_tier("codex", "gpt-5.5", true, over), None);
        assert_eq!(pricing_tier("claude", "gpt-6.3-astra", true, over), None);
    }

    #[test]
    fn fast_stacks_with_provider_only_for_supported_codex_models() {
        let provider = Decimal::new(75, 2);
        for model in [
            "gpt-6.3-astra",
            "OpenAI/GPT-6.1-SOL@HIGH",
            "gpt-6.2-astra-2026-07-01",
        ] {
            assert_eq!(
                proxy_multiplier("codex", model, true, provider),
                Decimal::new(15, 1)
            );
            assert_eq!(proxy_multiplier("codex", model, false, provider), provider);
            assert_eq!(proxy_multiplier("claude", model, true, provider), provider);
        }
        assert_eq!(
            proxy_multiplier("codex", "gpt-6.3-astra-custom", true, provider),
            provider
        );
    }

    #[test]
    fn strip_long_context_preserves_fast_and_reverses_surcharge() {
        assert_eq!(
            strip_long_context_tier(Some("fast,long_context")).as_deref(),
            Some("fast")
        );
        assert_eq!(strip_long_context_tier(Some("long_context")), None);
        assert_eq!(
            strip_long_context_tier(Some("fast")).as_deref(),
            Some("fast")
        );
        assert_eq!(strip_long_context_tier(None), None);

        let mut input = "10.000000".to_string();
        let mut output = "15.000000".to_string();
        let mut cache_read = "2.000000".to_string();
        let mut cache_creation = "0.000000".to_string();
        let mut total = "54.000000".to_string();
        strip_long_context_costs(
            &mut input,
            &mut output,
            &mut cache_read,
            &mut cache_creation,
            &mut total,
            "2",
        );
        assert_eq!(input, "5.000000");
        assert_eq!(output, "10.000000");
        assert_eq!(cache_read, "1.000000");
        assert_eq!(cache_creation, "0.000000");
        assert_eq!(total, "32.000000");

        // Synthetic rows with only total_cost_usd populated must not be zeroed out.
        let mut zero_in = "0".to_string();
        let mut zero_out = "0".to_string();
        let mut zero_cr = "0".to_string();
        let mut zero_cc = "0".to_string();
        let mut only_total = "12.500000".to_string();
        strip_long_context_costs(
            &mut zero_in,
            &mut zero_out,
            &mut zero_cr,
            &mut zero_cc,
            &mut only_total,
            "1",
        );
        assert_eq!(only_total, "12.500000");
    }
}
