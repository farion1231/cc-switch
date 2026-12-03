//! Narrow recovery for OpenAI Responses gateways that reject optional sampling fields.
//!
//! Some Responses-compatible gateways reject `temperature` / `top_p`. When a
//! structured 400/422 error names one of those fields, the forwarder retries the
//! same route once with that field removed. This is intentionally narrow: only
//! explicit "unsupported parameter" errors trigger a retry, never value errors.

use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ResponsesOptionalParam {
    Temperature,
    TopP,
}

impl ResponsesOptionalParam {
    fn from_field_name(field: &str) -> Option<Self> {
        match field {
            "temperature" => Some(Self::Temperature),
            "top_p" => Some(Self::TopP),
            _ => None,
        }
    }

    pub(crate) fn field_name(self) -> &'static str {
        match self {
            Self::Temperature => "temperature",
            Self::TopP => "top_p",
        }
    }
}

/// Returns the optional parameter named by a structured 400/422 error.
pub(crate) fn optional_param_from_error(
    status: u16,
    body: Option<&str>,
) -> Option<ResponsesOptionalParam> {
    if !matches!(status, 400 | 422) {
        return None;
    }

    let parsed: Value = serde_json::from_str(body?).ok()?;
    let error = parsed.get("error")?;
    let param = error.get("param")?.as_str()?;
    let param = ResponsesOptionalParam::from_field_name(param)?;
    is_unsupported_parameter_error(error).then_some(param)
}

fn is_unsupported_parameter_error(error: &Value) -> bool {
    let code = error
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(
        code.as_str(),
        "invalid_value" | "invalid_parameter_value" | "invalid_enum_value" | "unsupported_value"
    ) {
        return false;
    }
    if matches!(
        code.as_str(),
        "unsupported_parameter" | "unknown_parameter" | "unrecognized_parameter"
    ) {
        return true;
    }

    let error_type = error
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if error_type.contains("unsupported") && error_type.contains("parameter") {
        return true;
    }

    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    message.contains("unsupported parameter")
        || message.contains("parameter is not supported")
        || message.contains("parameter not supported")
        || message.contains("unknown parameter")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn recognizes_structured_unsupported_optional_params() {
        for (param, expected) in [
            ("temperature", ResponsesOptionalParam::Temperature),
            ("top_p", ResponsesOptionalParam::TopP),
        ] {
            let body = json!({
                "error": {
                    "type": "invalid_request_error",
                    "param": param,
                    "message": format!("Unsupported parameter: {param}")
                }
            })
            .to_string();
            assert_eq!(optional_param_from_error(400, Some(&body)), Some(expected));
            assert_eq!(optional_param_from_error(422, Some(&body)), Some(expected));
        }
    }

    #[test]
    fn ignores_non_whitelisted_statuses_and_params() {
        let body = json!({
            "error": {
                "param": "temperature",
                "message": "Unsupported parameter: temperature"
            }
        })
        .to_string();

        assert_eq!(optional_param_from_error(500, Some(&body)), None);
        assert_eq!(optional_param_from_error(401, Some(&body)), None);

        let other = json!({
            "error": {
                "param": "max_tokens",
                "message": "Unsupported parameter: max_tokens"
            }
        })
        .to_string();
        assert_eq!(optional_param_from_error(400, Some(&other)), None);
    }

    #[test]
    fn ignores_value_errors_for_the_same_field() {
        for error in [
            json!({
                "param": "temperature",
                "code": "invalid_value",
                "message": "temperature must be <= 1.0"
            }),
            json!({
                "param": "temperature",
                "code": "unsupported_value",
                "message": "'temperature' does not support 0.2 with this model"
            }),
        ] {
            let body = json!({ "error": error }).to_string();
            assert_eq!(optional_param_from_error(400, Some(&body)), None);
        }
    }

    #[test]
    fn ignores_non_json_bodies() {
        assert_eq!(optional_param_from_error(400, Some("bad gateway")), None);
        assert_eq!(optional_param_from_error(400, None), None);
    }
}
