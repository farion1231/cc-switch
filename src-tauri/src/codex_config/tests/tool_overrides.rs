use super::*;

#[test]
fn tool_overrides_survive_catalog_generation_and_recovery() {
    with_official_models(official_gpt_rows(), || {
        for (model, config) in [
            ("copilot/gemini-4-neon", ""),
            ("gpt-6-sol", ""),
            ("deepseek-v4-flash", "model_provider = \"deepseek\"\n[model_providers.deepseek]\nbase_url = \"https://api.deepseek.com\"\n"),
        ] {
            for (mode, multi_agent) in [("code_mode_only", true), ("direct", false)] {
                let models = json!([{
                    "model": model,
                    "toolMode": mode,
                    "multiAgentToolsInCodeMode": multi_agent,
                }]);
                let catalog = json!({"models": catalog_for(
                    models, config, CodexCatalogToolProfile::NativeResponses,
                )});
                assert_eq!(catalog["models"][0]["tool_mode"], mode);
                assert_eq!(
                    catalog["models"][0]["multi_agent_tools_in_code_mode"],
                    multi_agent
                );
                let recovered =
                    build_simplified_catalog_from_texts(config, &catalog.to_string()).unwrap();
                let regenerated = codex_model_catalog_from_settings(
                    &json!({"modelCatalog": recovered}),
                    config,
                    CodexCatalogToolProfile::NativeResponses,
                )
                .unwrap()
                .unwrap();
                assert_eq!(regenerated["models"][0]["tool_mode"], mode);
                assert_eq!(
                    regenerated["models"][0]["multi_agent_tools_in_code_mode"],
                    multi_agent
                );
                assert_eq!(
                    regenerated["models"][0]["multi_agent_version"],
                    catalog["models"][0]["multi_agent_version"]
                );
                assert_eq!(
                    regenerated["models"][0]["comp_hash"],
                    catalog["models"][0]["comp_hash"]
                );
            }
        }
    });
}

#[test]
fn absent_or_invalid_tool_overrides_preserve_model_defaults() {
    with_official_models(official_gpt_rows(), || {
        for model in ["copilot/gemini-4-neon", "gpt-6-sol"] {
            let original = catalog_for(
                json!([{"model": model}]),
                "",
                CodexCatalogToolProfile::NativeResponses,
            );
            let invalid = catalog_for(
                json!([{
                    "model": model, "toolMode": "unsupported", "multiAgentToolsInCodeMode": "true",
                }]),
                "",
                CodexCatalogToolProfile::NativeResponses,
            );
            assert_eq!(invalid, original);
        }
        let entries = catalog_for(
            json!([{
                "model": "copilot/gemini-4-neon", "tool_mode": "code_mode_only",
                "multi_agent_tools_in_code_mode": false,
            }]),
            "",
            CodexCatalogToolProfile::NativeResponses,
        );
        assert_eq!(entries[0]["tool_mode"], "code_mode_only");
        assert_eq!(entries[0]["multi_agent_tools_in_code_mode"], false);
    });
}
