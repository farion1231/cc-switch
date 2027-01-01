use std::str::FromStr;

use cc_switch_lib::AppType;

#[test]
fn parse_known_apps_case_insensitive_and_trim() {
    assert!(matches!(AppType::from_str("claude"), Ok(AppType::Claude)));
    assert!(matches!(AppType::from_str("codex"), Ok(AppType::Codex)));
    assert!(matches!(
        AppType::from_str("grokbuild"),
        Ok(AppType::GrokBuild)
    ));
    assert!(matches!(
        AppType::from_str("Grok-Build"),
        Ok(AppType::GrokBuild)
    ));
    assert!(matches!(
        AppType::from_str(" ClAuDe \n"),
        Ok(AppType::Claude)
    ));
    assert!(matches!(AppType::from_str("\tcoDeX\t"), Ok(AppType::Codex)));
    assert!(matches!(
        AppType::from_str("commandcode"),
        Ok(AppType::CommandCode)
    ));
    assert!(matches!(
        AppType::from_str("Command-Code"),
        Ok(AppType::CommandCode)
    ));
}

#[test]
fn parse_unknown_app_returns_localized_error_message() {
    let err = AppType::from_str("unknown").unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("可选值") || msg.contains("Allowed"));
    assert!(msg.contains("unknown"));
}

#[test]
fn qoder_is_one_app_for_both_editions() {
    assert_eq!(AppType::from_str("qoder").unwrap(), AppType::Qoder);
    assert_eq!(AppType::from_str("qodercli").unwrap(), AppType::Qoder);
    assert!(AppType::from_str("qoder-cn").is_err());
    assert_eq!(AppType::Qoder.as_str(), "qoder");
}

#[test]
fn parse_stepcode_aliases() {
    assert_eq!(AppType::from_str("stepcode").unwrap(), AppType::StepCode);
    assert_eq!(AppType::from_str("step-code").unwrap(), AppType::StepCode);
    assert_eq!(AppType::from_str("step_code").unwrap(), AppType::StepCode);
    assert_eq!(AppType::StepCode.as_str(), "stepcode");
}
