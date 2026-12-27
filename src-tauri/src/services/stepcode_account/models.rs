//! Models a Step Plan account can use (`GET /step_plan/v1/models`).

use std::time::Duration;

use serde_json::Value;

const CN_MODELS_URL: &str = "https://api.stepfun.com/step_plan/v1/models";
const OVERSEA_MODELS_URL: &str = "https://api.stepfun.ai/step_plan/v1/models";
/// Switching accounts waits for this request, so give up quickly.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// Best effort: any failure returns an empty list and must not block switching.
pub(super) async fn fetch_model_ids(profile: &str, api_key: &str) -> Vec<String> {
    let url = if profile == super::PROFILE_OVERSEA {
        OVERSEA_MODELS_URL
    } else {
        CN_MODELS_URL
    };
    match request(url, api_key).await {
        Ok(body) => parse_model_ids(&body),
        Err(e) => {
            log::warn!("[StepCodeAccount] Failed to list account models: {e}");
            Vec::new()
        }
    }
}

async fn request(url: &str, api_key: &str) -> Result<Value, String> {
    crate::proxy::http_client::no_redirect_for_url(url)?
        .get(url)
        .header("Authorization", format!("Bearer {}", api_key.trim()))
        .header("Accept", "application/json")
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .and_then(|resp| resp.error_for_status())
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())
}

fn parse_model_ids(body: &Value) -> Vec<String> {
    body["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|model| model["id"].as_str())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_model_ids_and_tolerates_unexpected_bodies() {
        let body = json!({"data": [{"id": "step-5"}, {"name": "no id"}, {"id": "step-3.7-flash"}]});
        assert_eq!(parse_model_ids(&body), ["step-5", "step-3.7-flash"]);
        assert!(parse_model_ids(&json!({"error": "denied"})).is_empty());
    }
}
