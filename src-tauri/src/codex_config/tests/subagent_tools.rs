use super::*;

fn official_v2_rows() -> Vec<Value> {
    let mut rows = official_gpt_rows();
    for row in &mut rows {
        row["multi_agent_version"] = json!("v2");
    }
    rows
}

#[test]
fn per_model_classic_subagents_override_only_selected_rows_and_round_trip() {
    with_official_models(official_v2_rows(), || {
        for profile in [
            CodexCatalogToolProfile::NativeResponses,
            CodexCatalogToolProfile::ProxyChat,
        ] {
            let input = json!([
                { "model": "copilot/gpt-6-sol", "multiAgentVersion": "v1" },
                { "model": "gpt-6-sol" },
                { "model": "relay/gpt-6-sol" },
                { "model": "unknown", "multi_agent_version": "v1" },
                { "model": "invalid/gpt-6-sol", "multiAgentVersion": "v3" }
            ]);
            let models = catalog_for(input, "", profile);
            assert_eq!(models[0]["multi_agent_version"], "v1");
            assert_eq!(
                models[0]["model_messages"]["instructions_template"],
                "GPT-6 Sol prompt"
            );
            assert_eq!(models[3]["multi_agent_version"], "v1");
            for i in [1, 2, 4] {
                assert_eq!(models[i]["multi_agent_version"], "v2");
                assert!(models[i].get("cc_switch_multi_agent_version").is_none());
            }
            let restored =
                build_simplified_catalog_from_texts("", &json!({ "models": models }).to_string())
                    .unwrap();
            for i in [0, 3] {
                assert_eq!(restored["models"][i]["multiAgentVersion"], "v1");
            }
            for i in [1, 2, 4] {
                assert!(restored["models"][i].get("multiAgentVersion").is_none());
            }
            let regenerated = catalog_for(restored["models"].clone(), "", profile);
            assert_eq!(regenerated, models);
        }
    });
}

#[test]
fn per_model_classic_subagents_apply_to_all_converted_profiles() {
    for profile in [
        CodexCatalogToolProfile::Anthropic,
        CodexCatalogToolProfile::GeminiNative,
        CodexCatalogToolProfile::Copilot,
    ] {
        let models = catalog_for(
            json!([{ "model": "custom", "multiAgentVersion": "v1" }]),
            "",
            profile,
        );
        assert_eq!(models[0]["multi_agent_version"], "v1");
        let restored =
            build_simplified_catalog_from_texts("", &json!({ "models": models }).to_string())
                .unwrap();
        assert_eq!(restored["models"][0]["multiAgentVersion"], "v1");
    }
}

#[test]
fn per_model_classic_subagents_survive_stack_and_do_not_capture_global_defaults() {
    with_official_models(official_v2_rows(), || {
        let settings = json!({ "modelCatalog": { "models": [
            { "model": "copilot/gpt-6-sol", "multiAgentVersion": "v1" },
            { "model": "gpt-6-sol" }
        ] } });
        let empty = json!({});
        let row = || CodexCatalogRow {
            settings: &settings,
            config_text: "",
            profile: CodexCatalogToolProfile::NativeResponses,
        };
        for classic in [false, true] {
            let catalog = plan_codex_stack_catalog(
                CodexStackRoute::ThirdParty(row()),
                &[CodexStackCatalogMember {
                    key: "other",
                    provider_name: "Other",
                    row: CodexCatalogRow {
                        settings: &empty,
                        config_text: "model = \"custom\"",
                        profile: CodexCatalogToolProfile::NativeResponses,
                    },
                }],
                classic,
            )
            .unwrap();
            assert_eq!(catalog["models"][0]["multi_agent_version"], "v1");
            assert_eq!(
                catalog["models"][1]["multi_agent_version"],
                if classic { "v1" } else { "v2" }
            );
            let restored = build_simplified_catalog_from_texts("", &catalog.to_string()).unwrap();
            assert_eq!(restored["models"], settings["modelCatalog"]["models"]);
        }
        let catalog = plan_codex_stack_catalog(
            CodexStackRoute::ThirdParty(CodexCatalogRow {
                settings: &empty,
                config_text: "",
                profile: CodexCatalogToolProfile::NativeResponses,
            }),
            &[CodexStackCatalogMember {
                key: "copilot",
                provider_name: "Copilot",
                row: row(),
            }],
            false,
        )
        .unwrap();
        assert_eq!(
            catalog["models"][0]["slug"],
            "ccs-copilot/copilot/gpt-6-sol"
        );
        assert_eq!(catalog["models"][0]["multi_agent_version"], "v1");
        assert_eq!(catalog["models"][1]["multi_agent_version"], "v2");
    });
}
