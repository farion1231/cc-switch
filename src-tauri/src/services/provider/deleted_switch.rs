//! Retract the values a deleted provider owned on this device.
//!
//! The durable sync queue supplies the complete pre-deletion local row. A retry
//! must leave a newly selected provider and any externally changed values alone.

use std::path::Path;

use serde_json::{json, Value};
use toml_edit::{DocumentMut, Item, TableLike, Value as TomlValue};

use crate::app_config::AppType;
use crate::error::AppError;
use crate::live::engine::{DeviceStore, LiveFile};
use crate::live::floor;
use crate::live::patch::dotenv::DotenvPatch;
use crate::live::patch::json::{self as patch_json, JsonPatch};
use crate::live::patch::toml::{TomlDocPatch, TomlPatch};
use crate::live::patch::{Guarded, KeyPath, LivePatch, LiveWriteError, WholeFile};
use crate::live::project::claude::{
    self, ClaudeProjection, ProxyAuth, StackRoleModel, PROXY_TOKEN_PLACEHOLDER,
};
use crate::live::project::codex::{self, Route};
use crate::live::project::gemini::{self, GeminiProjection};
use crate::live::project::grok::GrokProjection;
use crate::mode::operation::{AppWrite, FileChange};
use crate::mode::state::{self as mode, op, Mode, PendingTarget};
use crate::provider::Provider;
use crate::store::AppState;

type Changes = Vec<(LiveFile, Box<dyn LivePatch>)>;

/// Called after the shared row deletion, without the per-app switch lock held.
/// `previous` and `was_current` must come from this device before that deletion.
pub(super) fn cleanup_deleted_switch(
    state: &AppState,
    app_type: &AppType,
    previous: &Provider,
    was_current: bool,
) -> Result<(), AppError> {
    if app_type.spec().additive {
        return Ok(());
    }
    let _switch_guard = crate::mode::controller::lock_settled_blocking(state, app_type)?;
    // A later merge or an explicit recreation supersedes this queued deletion.
    if state.db.provider_exists(&previous.id, app_type)? {
        return Ok(());
    }
    let store = DeviceStore::for_device();
    let mode = mode::mode_state(&store, app_type.as_str())?;
    let route_removed = mode.proxy_route.as_deref() == Some(previous.id.as_str());
    let proxy_owned = route_removed && mode.is_proxy() && mode.attached;
    let another_selected = crate::mode::current::provider_for(
        &state.db,
        app_type,
        crate::mode::current::Purpose::Direct,
    )?
    .is_some_and(|id| id != previous.id);
    let keep_proxy = mode.is_proxy() && mode.attached && !route_removed;
    let managed = previous
        .meta
        .as_ref()
        .and_then(|meta| meta.live_config_managed)
        != Some(false);
    let clean_live = !keep_proxy && (proxy_owned || (managed && was_current && !another_selected));
    let mut pending = PendingTarget::default();
    if route_removed {
        let mut next = mode.clone();
        next.proxy_route = None;
        if next.is_proxy() {
            next.mode = Some(Mode::Direct);
            next.attached = false;
            next.contract = None;
        }
        pending.state = Some(next);
    }
    let mut stack = mode::stack(&store, app_type.as_str())?;
    let previous_stack = stack.clone();
    stack.members.retain(|id| id != &previous.id);
    for role in [
        &mut stack.role_bindings.haiku,
        &mut stack.role_bindings.sonnet,
        &mut stack.role_bindings.opus,
        &mut stack.role_bindings.fable,
    ] {
        if role
            .as_ref()
            .is_some_and(|target| target.provider_id == previous.id)
        {
            *role = None;
        }
    }
    // Keep the permanent key registry so old published IDs cannot be reused.
    if stack != previous_stack {
        pending.stack = Some(stack);
    }
    if clean_live {
        let proxy = super::codex_direct::configured_proxy_base_url(&state.db);
        let origin = proxy.strip_suffix("/v1").unwrap_or(&proxy);
        let members = if proxy_owned {
            deleted_route_members(state, app_type, previous, &previous_stack)?
        } else {
            Vec::new()
        };
        match app_type {
            AppType::Claude => {
                let projection = ClaudeProjection::of(&previous.settings_config);
                let mut patch = JsonPatch::default();
                claude_owned(&mut patch, &projection);
                if proxy_owned {
                    let auth = if previous.uses_managed_account_auth() {
                        ProxyAuth::Managed {
                            auth_token: !previous.is_github_copilot()
                                || !previous.claude_uses_api_key_field(),
                        }
                    } else {
                        ProxyAuth::AuthToken
                    };
                    let (roles, _) = crate::mode::stack::claude_role_models(
                        &members,
                        &previous_stack.role_bindings,
                    );
                    let role_models = roles
                        .iter()
                        .map(|(role, model)| {
                            (
                                *role,
                                StackRoleModel {
                                    id: &model.id,
                                    name: &model.name,
                                },
                            )
                        })
                        .collect();
                    let mut contract = claude::proxy_projection(
                        &projection,
                        &previous.name,
                        origin,
                        auth,
                        (!roles.is_empty()).then_some(&role_models),
                    );
                    let models = crate::mode::stack::claude_published(&members);
                    if !models.is_empty() {
                        let options: Vec<_> = models.iter().map(|model| json!({
                            "model": model.id, "label": model.display_name, "description": model.description,
                        })).collect();
                        contract.top.insert(
                            "modelPicker".into(),
                            json!({"replaceBuiltInOptions": true, "options": options}),
                        );
                    }
                    claude_owned(&mut patch, &contract);
                    if let Some(contract) = &mode.contract {
                        for (key, value) in &contract.exclusive {
                            json_owned(&mut patch, KeyPath::new(&["env", key]), value);
                        }
                    }
                }
                if super::claude_direct::settings_file().path.exists() {
                    super::claude_direct::run(&state.db, op::APPLY, Some(&patch), pending)?;
                } else {
                    run_changes(state, app_type, Vec::new(), pending)?;
                }
            }
            AppType::Codex => {
                let changes = codex_changes(previous, proxy_owned, &proxy)?;
                run_changes(state, app_type, changes, pending)?;
            }
            AppType::Gemini => {
                let projection = super::gemini_direct::projection(previous)?;
                let mut env = DotenvPatch::default();
                let mut settings = JsonPatch::default();
                gemini_owned(&projection, &mut env, &mut settings);
                if proxy_owned {
                    gemini_owned(
                        &GeminiProjection::proxy_contract(
                            &projection,
                            origin,
                            PROXY_TOKEN_PLACEHOLDER,
                        ),
                        &mut env,
                        &mut settings,
                    );
                }
                run_changes(
                    state,
                    app_type,
                    vec![
                        (super::gemini_direct::env_file(), Box::new(env)),
                        (super::gemini_direct::settings_file(), Box::new(settings)),
                    ],
                    pending,
                )?;
            }
            AppType::GrokBuild => {
                let projection = super::grok_direct::projection(previous)?;
                let mut patch = OwnedToml::default();
                grok_owned(&projection, &mut patch);
                let retired = super::grok_direct::retired_tables(&store, Some(previous))?;
                for name in &retired {
                    if let Some((_, table)) = &projection.table {
                        grok_owned(
                            &GrokProjection {
                                table: Some((name.clone(), table.clone())),
                            },
                            &mut patch,
                        );
                    }
                }
                if proxy_owned {
                    let contract = GrokProjection::proxy_contract(
                        &projection,
                        &proxy,
                        PROXY_TOKEN_PLACEHOLDER,
                    )?;
                    grok_owned(&contract, &mut patch);
                    for name in &retired {
                        if let Some((_, table)) = &contract.table {
                            grok_owned(
                                &GrokProjection {
                                    table: Some((name.clone(), table.clone())),
                                },
                                &mut patch,
                            );
                        }
                    }
                }
                if let Some(mut written) = mode::written(&store, app_type.as_str())? {
                    written.tables.clear();
                    pending.written = Some(written);
                }
                run_changes(
                    state,
                    app_type,
                    vec![(super::grok_direct::config_file(), Box::new(patch))],
                    pending,
                )?;
            }
            AppType::Agy => {
                let projection = super::agy_direct::projection(previous)?;
                let mut patch = JsonPatch::default();
                for (key, value) in projection.top.iter().chain(&projection.exclusive) {
                    json_owned(&mut patch, KeyPath::new(&[key]), value);
                }
                if proxy_owned {
                    let mut proxy = crate::live::project::agy::AgyProjection::proxy_contract(
                        &projection,
                        origin,
                        PROXY_TOKEN_PLACEHOLDER,
                    );
                    proxy.append_stack_models(&crate::mode::stack::agy_published(
                        &members,
                        projection.wire_protocol(),
                    ));
                    for (key, value) in proxy.top.iter().chain(&proxy.exclusive) {
                        json_owned(&mut patch, KeyPath::new(&[key]), value);
                    }
                }
                run_changes(
                    state,
                    app_type,
                    vec![(super::agy_direct::config_file(), Box::new(PruneJson(patch)))],
                    pending,
                )?;
            }
            AppType::ClaudeDesktop => {
                let changes = desktop_changes(state, previous, proxy_owned, origin, &members)?;
                run_changes(state, app_type, changes, pending)?;
            }
            _ => {
                return Err(AppError::Message(format!(
                    "Unsupported switch-mode app: {app_type}"
                )))
            }
        }
    } else if !pending.is_empty() {
        run_changes(state, app_type, Vec::new(), pending)?;
    }
    // A queued retry may run after an explicit switch. Only remove this old pointer.
    if crate::mode::current::local_direct_pointer(app_type).as_deref() == Some(previous.id.as_str())
    {
        crate::settings::set_current_provider(app_type, None)?;
    }
    Ok(())
}

fn deleted_route_members(
    state: &AppState,
    app: &AppType,
    previous: &Provider,
    stack: &mode::StackState,
) -> Result<Vec<crate::mode::stack::Member>, AppError> {
    let mut members =
        crate::mode::stack::published_members(&state.db, app, stack, Some(&previous.id))?;
    if !stack.enabled || *app != AppType::Claude || !stack.is_member(&previous.id) {
        return Ok(members);
    }
    let Some(key) = stack.key_of(&previous.id) else {
        return Ok(members);
    };
    let models = crate::mode::stack::claude_models(key, previous);
    if models.is_empty() {
        return Ok(members);
    }
    let position = stack
        .members
        .iter()
        .take_while(|id| *id != &previous.id)
        .filter(|id| members.iter().any(|member| &member.provider.id == *id))
        .count();
    members.insert(
        position,
        crate::mode::stack::Member {
            provider: previous.clone(),
            key: key.into(),
            route: true,
            model_ids: models.into_iter().map(|model| model.id).collect(),
            unpublished: None,
        },
    );
    Ok(members)
}

fn run_changes(
    state: &AppState,
    app: &AppType,
    changes: Changes,
    pending: PendingTarget,
) -> Result<(), AppError> {
    let write = AppWrite::begin(&state.db, app.as_str())?;
    let files: Vec<_> = changes
        .iter()
        .filter(|(file, _)| file.path.exists())
        .map(|(file, patch)| FileChange {
            file: file.clone(),
            patch: patch.as_ref(),
        })
        .collect();
    write.run(op::APPLY, &files, pending).map(|_| ())
}

fn json_owned(patch: &mut JsonPatch, path: KeyPath, value: &Value) {
    if let Some(fields) = value.as_object().filter(|fields| !fields.is_empty()) {
        for (key, value) in fields {
            json_owned(patch, path.child(key), value);
        }
    } else {
        patch.remove_if.push((path, vec![value.clone()]));
    }
}

fn claude_owned(patch: &mut JsonPatch, projection: &ClaudeProjection) {
    for (key, value) in &projection.top {
        json_owned(patch, KeyPath::new(&[key]), value);
    }
    for (key, value) in projection.env.iter().chain(&projection.exclusive) {
        json_owned(patch, KeyPath::new(&["env", key]), value);
    }
}

fn gemini_owned(projection: &GeminiProjection, env: &mut DotenvPatch, settings: &mut JsonPatch) {
    for (key, value) in &projection.env {
        env.remove_if.push((key.clone(), vec![value.clone()]));
    }
    if let Some(selected) = projection.selected_type {
        settings
            .remove_if
            .push((gemini::selected_type_path(), vec![json!(selected)]));
    }
    if let Some(name) = &projection.model_name {
        settings
            .remove_if
            .push((gemini::model_name_path(), vec![name.clone()]));
    }
}

/// Remove empty containers only along the paths whose owned leaves were retracted.
struct PruneJson(JsonPatch);

impl LivePatch for PruneJson {
    fn apply(&self, path: &Path, pre: Option<&[u8]>) -> Result<Vec<u8>, LiveWriteError> {
        let (mut doc, style) = patch_json::parse(path, pre)?;
        let removed: Vec<_> = self
            .0
            .remove_if
            .iter()
            .filter_map(|(key, values)| {
                let current = key.0.iter().try_fold(&doc, |parent, key| parent.get(key))?;
                values.contains(current).then_some(key.clone())
            })
            .collect();
        self.0.apply_to(path, &mut doc)?;
        for key in removed {
            prune_json(&mut doc, &key.0);
        }
        patch_json::serialize(path, &doc, &style)
    }
}

fn prune_json(doc: &mut Value, path: &[String]) {
    let Some((key, rest)) = path.split_first() else {
        return;
    };
    let Some(fields) = doc.as_object_mut() else {
        return;
    };
    if let Some(value) = fields.get_mut(key) {
        prune_json(value, rest);
        if value.as_object().is_some_and(|fields| fields.is_empty()) {
            fields.shift_remove(key);
        }
    }
}

#[derive(Default)]
struct OwnedToml {
    patch: TomlPatch,
    containers: Vec<Vec<String>>,
}

impl OwnedToml {
    fn value(&mut self, path: KeyPath, value: TomlValue) {
        self.patch.remove_if.push((path, vec![value]));
    }

    fn table(&mut self, path: KeyPath, table: &dyn TableLike) {
        self.containers.push(path.0.clone());
        for (key, item) in table.iter() {
            let child = path.child(key);
            if let Some(table) = item.as_table_like() {
                self.table(child, table);
            } else if let Some(value) = item.as_value() {
                self.value(child, value.clone());
            }
        }
    }
}

impl TomlDocPatch for OwnedToml {
    fn apply_to(&self, path: &Path, doc: &mut DocumentMut) -> Result<(), LiveWriteError> {
        self.patch.apply_to(path, doc)?;
        let mut containers = self.containers.clone();
        containers.sort_by_key(|path| std::cmp::Reverse(path.len()));
        for path in containers {
            if super::editor_toml::item_at(doc, &path)
                .and_then(Item::as_table_like)
                .is_some_and(|table| table.is_empty())
            {
                super::editor_toml::remove_at(doc, &path);
            }
        }
        Ok(())
    }
}

fn grok_owned(projection: &GrokProjection, patch: &mut OwnedToml) {
    if let Some((name, table)) = &projection.table {
        patch.table(KeyPath::new(&["model", name]), table);
        patch.value(KeyPath::new(&["models", "default"]), name.as_str().into());
        patch.value(
            KeyPath::new(&["models", "session_summary"]),
            name.as_str().into(),
        );
        patch.containers.push(vec!["model".into()]);
        patch.containers.push(vec!["models".into()]);
    }
}

fn codex_changes(
    previous: &Provider,
    proxy_owned: bool,
    proxy_url: &str,
) -> Result<Changes, AppError> {
    let projection = super::codex_direct::project(previous)?;
    let auth_path = crate::codex_config::get_codex_auth_path();
    let auth_pre = crate::live::engine::read_current(&auth_path)?;
    let auth = auth_pre
        .as_deref()
        .map(|pre| {
            serde_json::from_slice::<Value>(pre)
                .map_err(|error| AppError::Config(format!("Invalid Codex auth.json: {error}")))
        })
        .transpose()?;
    let mut patch = OwnedToml::default();
    for (key, value) in projection
        .top
        .iter()
        .chain(super::codex_direct::exclusive_of(previous, &projection).iter())
    {
        patch.value(KeyPath::new(&[key]), value.clone());
    }
    for (path, value) in &projection.nested {
        patch.value(KeyPath(path.clone()), value.clone());
    }
    match &projection.route {
        Route::Custom {
            id,
            table,
            auth: kind,
        } => {
            patch.value(KeyPath::new(&["model_provider"]), id.as_str().into());
            let mut table = table.clone();
            if matches!(kind, codex::RouteAuth::Bearer | codex::RouteAuth::EnvKey) {
                let login = match crate::codex_config::codex_config_auth_store_mode(
                    &super::codex_direct::read_config_text(),
                ) {
                    crate::codex_config::CodexAuthStoreMode::File => auth
                        .as_ref()
                        .is_some_and(crate::codex_config::codex_auth_has_credential_login_material),
                    crate::codex_config::CodexAuthStoreMode::Ephemeral => false,
                    _ => proxy_owned || crate::settings::preserve_codex_official_auth_on_switch(),
                };
                table.insert(
                    "requires_openai_auth",
                    toml_edit::value(codex::requires_openai_auth(*kind, login)),
                );
            }
            patch.table(KeyPath::new(&["model_providers", id]), &table);
        }
        Route::BuiltIn { id, table } => {
            patch.value(KeyPath::new(&["model_provider"]), id.as_str().into());
            if let Some(table) = table {
                patch.table(KeyPath::new(&["model_providers", id]), table);
            }
        }
        _ => {}
    }
    // Legacy rows may still have their old selector/table and top-level upstream.
    if let Some(text) = previous
        .settings_config
        .get("config")
        .and_then(Value::as_str)
    {
        if let Ok(row) = text.parse::<DocumentMut>() {
            for key in [
                "model_provider",
                "openai_base_url",
                "base_url",
                "experimental_bearer_token",
            ] {
                if let Some(value) = row.get(key).and_then(Item::as_value) {
                    patch.value(KeyPath::new(&[key]), value.clone());
                }
            }
            if let Some(id) = row.get("model_provider").and_then(Item::as_str) {
                if let Some(table) = row
                    .get("model_providers")
                    .and_then(|tables| tables.get(id))
                    .and_then(Item::as_table_like)
                {
                    patch.table(KeyPath::new(&["model_providers", id]), table);
                }
            }
        }
    }
    let config_dir = crate::codex_config::get_codex_config_path();
    let catalog_pointer =
        codex::catalog_pointer_value(config_dir.parent().unwrap_or(Path::new("")));
    for pointer in [catalog_pointer.as_str(), codex::CATALOG_FILENAME] {
        patch.value(KeyPath::new(&[codex::MODEL_CATALOG_JSON]), pointer.into());
    }
    if proxy_owned {
        patch.value(KeyPath::new(&["openai_base_url"]), proxy_url.into());
        patch.value(KeyPath::new(&["model_provider"]), codex::ROUTE_ID.into());
        patch.table(
            KeyPath::new(&["model_providers", codex::ROUTE_ID]),
            &codex::proxy_route_table(codex::ROUTE_ID, proxy_url, true),
        );
        patch.table(
            KeyPath::new(&["model_providers", codex::ROUTE_ID]),
            &codex::official_mirror_table(Some(proxy_url), false),
        );
    }
    patch.containers.push(vec!["model_providers".into()]);
    let mut changes: Changes = vec![(
        LiveFile::private(crate::codex_config::get_codex_config_path()),
        Box::new(patch),
    )];
    if let (Some(pre), Some(auth)) = (&auth_pre, &auth) {
        let managed = match super::ProviderService::managed_codex_oauth_account_id(previous) {
            Some(account) => {
                crate::codex_config::codex_auth_matches_recorded_managed_oauth(auth, &account)?
            }
            None => false,
        };
        let old_key = previous
            .settings_config
            .get("auth")
            .and_then(crate::codex_config::extract_codex_auth_api_key);
        let residue = !super::codex_direct::is_official(previous)
            && crate::proxy::providers::has_explicit_codex_third_party_upstream(previous)
            && crate::codex_config::codex_live_auth_is_stale_third_party_residue(auth)
            && old_key.is_some()
            && crate::codex_config::extract_codex_auth_api_key(auth) == old_key;
        let then = if managed {
            Some(WholeFile::Delete)
        } else if residue {
            let mut patch = JsonPatch::default();
            patch.remove_if.push((
                KeyPath::new(&["OPENAI_API_KEY"]),
                vec![auth["OPENAI_API_KEY"].clone()],
            ));
            Some(WholeFile::Write(patch.apply(&auth_path, Some(pre))?))
        } else {
            None
        };
        if let Some(then) = then {
            changes.push((
                LiveFile::private(&auth_path),
                Box::new(Guarded {
                    expected_pre: crate::live::engine::digest(Some(pre)),
                    then,
                }),
            ));
        }
        if managed {
            let marker = crate::codex_config::get_codex_managed_oauth_live_auth_marker_path();
            let pre = std::fs::read(&marker).map_err(|error| AppError::io(&marker, error))?;
            changes.push((
                LiveFile::private(marker),
                Box::new(Guarded {
                    expected_pre: crate::live::engine::digest(Some(&pre)),
                    then: WholeFile::Delete,
                }),
            ));
        }
    }
    Ok(changes)
}

fn desktop_changes(
    state: &AppState,
    previous: &Provider,
    proxy_owned: bool,
    origin: &str,
    members: &[crate::mode::stack::Member],
) -> Result<Changes, AppError> {
    let profile = if proxy_owned {
        // Retraction must not mint a fresh credential when the old local token
        // was removed. The endpoint and protocol remain independently provable.
        let existing_token = state.db.get_setting("claude_desktop_gateway_token")?;
        Some(
            if existing_token.is_some_and(|token| !token.trim().is_empty()) {
                crate::claude_desktop_config::route_profile(
                    &state.db,
                    previous,
                    origin,
                    &crate::mode::stack::desktop_published(members),
                )?
            } else {
                json!({
                    "disableDeploymentModeChooser": true,
                    "inferenceGatewayBaseUrl": crate::claude_desktop_config::gateway_base_url(origin),
                    "inferenceGatewayAuthScheme": "bearer",
                    "inferenceProvider": "gateway",
                    "modelDiscoveryEnabled": true,
                })
            },
        )
    } else {
        crate::claude_desktop_config::direct_target(Some(previous))?
    };
    let Some(profile) = profile else {
        return Ok(Vec::new());
    };
    let library = crate::claude_desktop_config::get_config_library_path()?;
    let meta = LiveFile::shared(library.join("_meta.json"));
    let meta_pre = crate::live::engine::read_current(&meta.path)?;
    let meta_doc = patch_json::parse(&meta.path, meta_pre.as_deref())?.0;
    let applied = meta_doc.get("appliedId").and_then(Value::as_str)
        == Some(crate::claude_desktop_config::PROFILE_ID);
    let mut patch = JsonPatch::default();
    let mut legacy = JsonPatch::default();
    if let Some(fields) = profile.as_object() {
        for (key, value) in fields
            .iter()
            .filter(|(key, _)| floor::desktop_profile_floor(key))
        {
            json_owned(&mut patch, KeyPath::new(&[key]), value);
            if matches!(
                key.as_str(),
                "disableDeploymentModeChooser"
                    | "inferenceGatewayApiKey"
                    | "inferenceGatewayAuthScheme"
                    | "inferenceGatewayBaseUrl"
                    | "inferenceProvider"
            ) {
                json_owned(&mut legacy, KeyPath::new(&["enterpriseConfig", key]), value);
            }
        }
    }
    let mut changes: Changes = vec![
        (
            meta,
            Box::new(Guarded {
                expected_pre: crate::live::engine::digest(meta_pre.as_deref()),
                then: WholeFile::Write(
                    DesktopMeta.apply(&library.join("_meta.json"), meta_pre.as_deref())?,
                ),
            }),
        ),
        (
            LiveFile::private(
                library.join(format!("{}.json", crate::claude_desktop_config::PROFILE_ID)),
            ),
            Box::new(PruneJson(patch)),
        ),
    ];
    let [normal, threep] = crate::claude_desktop_config::get_config_paths()?;
    if applied {
        changes.push((LiveFile::shared(normal), Box::new(DesktopDeployment)));
    }
    changes.push((
        LiveFile::shared(threep),
        Box::new(DesktopLegacy {
            legacy: PruneJson(legacy),
            applied,
        }),
    ));
    Ok(changes)
}

struct DesktopDeployment;

impl LivePatch for DesktopDeployment {
    fn apply(&self, path: &Path, pre: Option<&[u8]>) -> Result<Vec<u8>, LiveWriteError> {
        let (mut doc, style) = patch_json::parse(path, pre)?;
        if doc.get("deploymentMode").and_then(Value::as_str) == Some("3p") {
            doc["deploymentMode"] = json!("1p");
        }
        patch_json::serialize(path, &doc, &style)
    }
}

struct DesktopLegacy {
    legacy: PruneJson,
    applied: bool,
}

impl LivePatch for DesktopLegacy {
    fn apply(&self, path: &Path, pre: Option<&[u8]>) -> Result<Vec<u8>, LiveWriteError> {
        let bytes = self.legacy.apply(path, pre)?;
        if self.applied {
            DesktopDeployment.apply(path, Some(&bytes))
        } else {
            Ok(bytes)
        }
    }
}

struct DesktopMeta;

impl LivePatch for DesktopMeta {
    fn apply(&self, path: &Path, pre: Option<&[u8]>) -> Result<Vec<u8>, LiveWriteError> {
        let (mut doc, style) = patch_json::parse(path, pre)?;
        if let Some(fields) = doc.as_object_mut() {
            if let Some(entries) = fields.get_mut("entries") {
                let entries = entries
                    .as_array_mut()
                    .ok_or_else(|| LiveWriteError::Shape {
                        path: path.to_path_buf(),
                        key_path: KeyPath::new(&["entries"]),
                        expected: "数组",
                    })?;
                entries.retain(|entry| {
                    entry.get("id").and_then(Value::as_str)
                        != Some(crate::claude_desktop_config::PROFILE_ID)
                });
            }
            if fields.get("appliedId").and_then(Value::as_str)
                == Some(crate::claude_desktop_config::PROFILE_ID)
            {
                fields.shift_remove("appliedId");
            }
        }
        patch_json::serialize(path, &doc, &style)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;
    use crate::test_support::TestHome;
    use serde_json::{json, Value};
    use std::sync::Arc;

    fn state() -> AppState {
        AppState::new(Arc::new(Database::memory().expect("memory db")))
    }

    fn provider(settings: Value) -> Provider {
        Provider::with_id("deleted".into(), "Deleted".into(), settings, None)
    }

    fn write(path: &Path, bytes: impl AsRef<[u8]>) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn write_json(path: &Path, value: &Value) {
        write(path, serde_json::to_vec_pretty(value).unwrap());
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    fn read_toml(path: &Path) -> DocumentMut {
        std::fs::read_to_string(path).unwrap().parse().unwrap()
    }

    fn codex_provider() -> Provider {
        provider(json!({
            "auth": {"OPENAI_API_KEY": "old-key"},
            "config": concat!(
                "model = \"gpt-old\"\nmodel_provider = \"relay\"\n",
                "[model_providers.relay]\nname = \"Relay\"\n",
                "base_url = \"https://old.example.test/v1\"\nwire_api = \"responses\"\n",
                "requires_openai_auth = true\n",
                "http_headers = { Authorization = \"Bearer old-header\", X-Client = \"old-client\" }\n"
            )
        }))
    }

    fn desktop_override(home: &TestHome) {
        let mut settings = crate::settings::get_settings();
        settings.claude_desktop_config_dir =
            Some(home.path().join("desktop").to_string_lossy().into_owned());
        crate::settings::update_settings(settings).unwrap();
    }

    #[test]
    #[serial_test::serial]
    fn deleted_current_claude_retracts_its_key_and_keeps_a_manually_changed_endpoint() {
        let _home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().expect("memory db")));
        let previous = Provider::with_id(
            "deleted".into(),
            "Deleted".into(),
            json!({"env": {
                "ANTHROPIC_BASE_URL": "https://old.example.test",
                "ANTHROPIC_AUTH_TOKEN": "old-key"
            }}),
            None,
        );
        crate::settings::set_current_provider(&AppType::Claude, Some(&previous.id))
            .expect("old local selection");
        let path = crate::config::get_claude_settings_path();
        std::fs::create_dir_all(path.parent().unwrap()).expect("settings directory");
        std::fs::write(
            &path,
            serde_json::to_vec_pretty(&json!({
                "env": {
                    "ANTHROPIC_BASE_URL": "https://manual.example.test",
                    "ANTHROPIC_AUTH_TOKEN": "old-key",
                    "MY_VARIABLE": "keep"
                },
                "permissions": {"allow": ["Read"]}
            }))
            .unwrap(),
        )
        .expect("seed live settings");

        cleanup_deleted_switch(&state, &AppType::Claude, &previous, true)
            .expect("remove deleted provider projection");
        super::super::claude_direct::settle_tombstones();

        let live: Value = crate::config::read_json_file(&path).expect("read live settings");
        assert!(live["env"].get("ANTHROPIC_AUTH_TOKEN").is_none());
        assert_eq!(
            live["env"]["ANTHROPIC_BASE_URL"],
            "https://manual.example.test"
        );
        assert_eq!(live["env"]["MY_VARIABLE"], "keep");
        assert_eq!(live["permissions"], json!({"allow": ["Read"]}));
        assert!(crate::settings::get_current_provider(&AppType::Claude).is_none());
    }

    #[test]
    #[serial_test::serial]
    fn deleted_codex_retracts_its_key_and_inline_headers_but_keeps_manual_values() {
        let _home = TestHome::new();
        let state = state();
        let previous = codex_provider();
        let config = crate::codex_config::get_codex_config_path();
        write(&config, concat!(
            "model = \"manual-model\"\nmodel_provider = \"relay\"\napproval_policy = \"never\"\n",
            "[model_providers.relay]\nname = \"Relay\"\n",
            "base_url = \"https://old.example.test/v1\"\nwire_api = \"responses\"\n",
            "experimental_bearer_token = \"old-key\"\nrequires_openai_auth = false\n",
            "http_headers = { Authorization = \"Bearer old-header\", X-Client = \"manual-client\", X-User = \"keep\" }\n",
            "[model_providers.mine]\nbase_url = \"https://mine.example.test\"\n"
        ));
        let auth = crate::codex_config::get_codex_auth_path();
        write_json(
            &auth,
            &json!({"OPENAI_API_KEY": "old-key", "auth_mode": "apikey", "note": "keep"}),
        );

        cleanup_deleted_switch(&state, &AppType::Codex, &previous, true).unwrap();

        let live = read_toml(&config);
        assert_eq!(live["model"].as_str(), Some("manual-model"));
        assert_eq!(live["approval_policy"].as_str(), Some("never"));
        assert!(live.get("model_provider").is_none());
        let table = &live["model_providers"]["relay"];
        assert!(table.get("experimental_bearer_token").is_none());
        assert!(table.get("base_url").is_none());
        assert!(table.get("requires_openai_auth").is_none());
        assert!(table["http_headers"].get("Authorization").is_none());
        assert_eq!(
            table["http_headers"]["X-Client"].as_str(),
            Some("manual-client")
        );
        assert_eq!(table["http_headers"]["X-User"].as_str(), Some("keep"));
        assert_eq!(
            live["model_providers"]["mine"]["base_url"].as_str(),
            Some("https://mine.example.test")
        );
        assert_eq!(
            read_json(&auth),
            json!({"auth_mode": "apikey", "note": "keep"})
        );
    }

    #[test]
    #[serial_test::serial]
    fn deleted_codex_keeps_native_login_and_a_later_api_key() {
        for auth in [
            json!({"OPENAI_API_KEY": "old-key", "tokens": {"access_token": "native-access", "refresh_token": "native-refresh"}}),
            json!({"OPENAI_API_KEY": "manual-key", "auth_mode": "apikey"}),
        ] {
            let _home = TestHome::new();
            let state = state();
            let previous = codex_provider();
            let auth_path = crate::codex_config::get_codex_auth_path();
            write_json(&auth_path, &auth);
            let bytes = std::fs::read(&auth_path).unwrap();

            cleanup_deleted_switch(&state, &AppType::Codex, &previous, true).unwrap();

            assert_eq!(std::fs::read(&auth_path).unwrap(), bytes);
            assert!(!crate::codex_config::get_codex_config_path().exists());
        }
    }

    #[test]
    #[serial_test::serial]
    fn deleted_gemini_preserves_dotenv_comments_and_changed_native_auth() {
        let _home = TestHome::new();
        let state = state();
        let previous = provider(json!({
            "env": {"GEMINI_API_KEY": "old-key", "GOOGLE_GEMINI_BASE_URL": "https://old.example.test"},
            "config": {"model": {"name": "old-model"}}
        }));
        let env = crate::gemini_config::get_gemini_env_path();
        write(&env, "# user settings\nGEMINI_API_KEY=old-key\nGOOGLE_GEMINI_BASE_URL=https://manual.example.test\nMY_VARIABLE=keep\n");
        let settings = crate::gemini_config::get_gemini_settings_path();
        write_json(
            &settings,
            &json!({
                "security": {"auth": {"selectedType": "oauth-personal", "useExternal": true}},
                "model": {"name": "old-model", "compressionThreshold": 0.5},
                "mcpServers": {"mine": {"command": "keep"}}
            }),
        );

        cleanup_deleted_switch(&state, &AppType::Gemini, &previous, true).unwrap();

        assert_eq!(std::fs::read_to_string(env).unwrap(), "# user settings\nGOOGLE_GEMINI_BASE_URL=https://manual.example.test\nMY_VARIABLE=keep\n");
        let live = read_json(&settings);
        assert_eq!(live["security"]["auth"]["selectedType"], "oauth-personal");
        assert_eq!(live["security"]["auth"]["useExternal"], true);
        assert!(live["model"].get("name").is_none());
        assert_eq!(live["model"]["compressionThreshold"], 0.5);
        assert_eq!(live["mcpServers"]["mine"]["command"], "keep");
    }

    #[test]
    #[serial_test::serial]
    fn deleted_grok_removes_only_matching_table_fields_and_preserves_native_login() {
        let _home = TestHome::new();
        let state = state();
        let text = concat!(
            "[models]\ndefault = \"relay\"\nsession_summary = \"relay\"\n",
            "[model.relay]\nname = \"Relay\"\nmodel = \"grok-4\"\n",
            "base_url = \"https://old.example.test/v1\"\napi_key = \"old-key\"\n",
            "api_backend = \"responses\"\ncontext_window = 128000\n",
            "extra_headers = { X-Client = \"old-client\", Authorization = \"Bearer old-header\" }\n"
        );
        let previous = provider(json!({"config": text}));
        let config = crate::grok_config::get_grok_config_path();
        write(
            &config,
            text.replace("old-client", "manual-client") + "\n[model.mine]\napi_key = \"keep\"\n",
        );
        let auth = crate::grok_auth::auth_path();
        let native = json!({(crate::grok_auth::oidc_scope()): {"user_id": "native-user", "refresh_token": "native-refresh"}});
        write_json(&auth, &native);

        cleanup_deleted_switch(&state, &AppType::GrokBuild, &previous, true).unwrap();

        let live = read_toml(&config);
        assert!(live.get("models").is_none());
        let table = &live["model"]["relay"];
        assert!(table.get("api_key").is_none());
        assert!(table.get("base_url").is_none());
        assert!(table["extra_headers"].get("Authorization").is_none());
        assert_eq!(
            table["extra_headers"]["X-Client"].as_str(),
            Some("manual-client")
        );
        assert_eq!(live["model"]["mine"]["api_key"].as_str(), Some("keep"));
        assert_eq!(read_json(&auth), native);
    }

    #[test]
    #[serial_test::serial]
    fn deleted_agy_retracts_gateway_leaves_and_keeps_manual_nested_fields() {
        let _home = TestHome::new();
        let state = state();
        let previous = provider(json!({
            "env": {"GEMINI_API_KEY": "old-key", "GOOGLE_GEMINI_BASE_URL": "https://old.example.test/v1beta"},
            "gateway": {"customHeaders": {"X-Client": "old-client"}, "caCertPath": "/old/ca.pem"}
        }));
        let config = crate::agy_config::gateway_config_path();
        let projection = super::super::agy_direct::projection(&previous).unwrap();
        let mut live = Value::Object(projection.top);
        for (key, value) in projection.exclusive {
            live[key] = value;
        }
        live["gateway"]["url"] = json!("https://manual.example.test");
        live["gateway"]["customHeaders"]["X-User"] = json!("keep");
        live["sidecars"] = json!({"enabled": true});
        write_json(&config, &live);

        cleanup_deleted_switch(&state, &AppType::Agy, &previous, true).unwrap();

        assert_eq!(
            read_json(&config),
            json!({
                "gateway": {"url": "https://manual.example.test", "customHeaders": {"X-User": "keep"}},
                "sidecars": {"enabled": true}
            })
        );
    }

    #[test]
    #[serial_test::serial]
    fn deleted_desktop_retracts_gateway_and_restores_only_owned_deployment_modes() {
        let home = TestHome::new();
        desktop_override(&home);
        let state = state();
        let previous = provider(json!({"env": {
            "ANTHROPIC_BASE_URL": "https://old.example.test", "ANTHROPIC_AUTH_TOKEN": "old-key"
        }}));
        crate::claude_desktop_config::apply_provider(&state.db, &previous).unwrap();
        let library = crate::claude_desktop_config::get_config_library_path().unwrap();
        let profile = library.join(format!("{}.json", crate::claude_desktop_config::PROFILE_ID));
        let mut live = read_json(&profile);
        live["inferenceGatewayBaseUrl"] = json!("https://manual.example.test");
        live["customPolicy"] = json!(true);
        write_json(&profile, &live);
        let [normal, threep] = crate::claude_desktop_config::get_config_paths().unwrap();
        let mut config = read_json(&threep);
        config["deploymentMode"] = json!("manual-mode");
        config["mine"] = json!(true);
        write_json(&threep, &config);

        cleanup_deleted_switch(&state, &AppType::ClaudeDesktop, &previous, true).unwrap();

        let live = read_json(&profile);
        assert!(live.get("inferenceGatewayApiKey").is_none());
        assert_eq!(
            live["inferenceGatewayBaseUrl"],
            "https://manual.example.test"
        );
        assert_eq!(live["customPolicy"], true);
        assert_eq!(live["coworkEgressAllowedHosts"], json!(["*"]));
        assert_eq!(read_json(&normal)["deploymentMode"], "1p");
        assert_eq!(read_json(&threep), config);
        let meta = read_json(&library.join("_meta.json"));
        assert!(meta.get("appliedId").is_none());
        assert_eq!(meta["entries"], json!([]));
    }

    #[test]
    #[serial_test::serial]
    fn deleted_desktop_keeps_another_applied_profile_and_its_deployment_mode() {
        let home = TestHome::new();
        desktop_override(&home);
        let state = state();
        let previous = provider(json!({"env": {
            "ANTHROPIC_BASE_URL": "https://old.example.test", "ANTHROPIC_AUTH_TOKEN": "old-key"
        }}));
        crate::claude_desktop_config::apply_provider(&state.db, &previous).unwrap();
        let library = crate::claude_desktop_config::get_config_library_path().unwrap();
        let meta = library.join("_meta.json");
        write_json(
            &meta,
            &json!({"appliedId": "mine", "entries": [
                {"id": "mine", "name": "Mine"},
                {"id": crate::claude_desktop_config::PROFILE_ID, "name": "CC Switch"}
            ]}),
        );

        cleanup_deleted_switch(&state, &AppType::ClaudeDesktop, &previous, true).unwrap();

        assert_eq!(
            read_json(&meta),
            json!({"appliedId": "mine", "entries": [{"id": "mine", "name": "Mine"}]})
        );
        for path in crate::claude_desktop_config::get_config_paths().unwrap() {
            assert_eq!(read_json(&path)["deploymentMode"], "3p");
        }
    }

    #[test]
    #[serial_test::serial]
    fn deleted_provider_retry_preserves_a_new_selection_and_a_recreated_row() {
        for recreated in [false, true] {
            let _home = TestHome::new();
            let state = state();
            let previous = provider(json!({"env": {"ANTHROPIC_AUTH_TOKEN": "shared-key"}}));
            let mut next = previous.clone();
            if !recreated {
                next.id = "new-selection".into();
            }
            state.db.save_provider(&AppType::Claude, &next).unwrap();
            crate::settings::set_current_provider(&AppType::Claude, Some(&next.id)).unwrap();
            let path = crate::config::get_claude_settings_path();
            write_json(&path, &previous.settings_config);
            let before = std::fs::read(&path).unwrap();

            cleanup_deleted_switch(&state, &AppType::Claude, &previous, true).unwrap();

            assert_eq!(std::fs::read(&path).unwrap(), before);
            assert_eq!(
                crate::settings::get_current_provider(&AppType::Claude),
                Some(next.id)
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn deleted_provider_retry_preserves_an_existing_database_selection() {
        let _home = TestHome::new();
        let state = state();
        let previous = provider(json!({"env": {"ANTHROPIC_AUTH_TOKEN": "shared-key"}}));
        let mut next = previous.clone();
        next.id = "new-selection".into();
        state.db.save_provider(&AppType::Claude, &next).unwrap();
        state
            .db
            .set_current_provider(&AppType::Claude, &next.id)
            .unwrap();
        let path = crate::config::get_claude_settings_path();
        write_json(&path, &previous.settings_config);
        let before = std::fs::read(&path).unwrap();

        cleanup_deleted_switch(&state, &AppType::Claude, &previous, true).unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(crate::settings::get_current_provider(&AppType::Claude).is_none());
    }

    #[test]
    #[serial_test::serial]
    fn malformed_codex_auth_keeps_all_files_for_a_later_retry() {
        let _home = TestHome::new();
        let state = state();
        let previous = codex_provider();
        let config = crate::codex_config::get_codex_config_path();
        write(
            &config,
            previous.settings_config["config"].as_str().unwrap(),
        );
        let auth = crate::codex_config::get_codex_auth_path();
        write(&auth, "{invalid");
        let before = std::fs::read(&config).unwrap();

        assert!(cleanup_deleted_switch(&state, &AppType::Codex, &previous, true).is_err());

        assert_eq!(std::fs::read(&config).unwrap(), before);
        assert_eq!(std::fs::read_to_string(&auth).unwrap(), "{invalid");
        assert!(
            mode::pending(&DeviceStore::for_device(), AppType::Codex.as_str())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    #[serial_test::serial]
    fn deleted_managed_codex_retracts_only_a_matching_marked_identity() {
        use crate::provider::{AuthBinding, AuthBindingSource, ProviderMeta};

        for (has_marker, same_user) in [(true, true), (false, true), (true, false)] {
            let _home = TestHome::new();
            let state = state();
            let mut previous = provider(json!({"auth": {}, "config": ""}));
            previous.category = Some("official".into());
            previous.meta = Some(ProviderMeta {
                auth_binding: Some(AuthBinding {
                    source: AuthBindingSource::ManagedAccount,
                    auth_provider: Some("codex_oauth".into()),
                    account_id: Some("local-managed-account".into()),
                }),
                ..Default::default()
            });
            let mut auth = crate::codex_config::codex_managed_oauth_auth_value(
                "workspace",
                "access",
                Some(&crate::codex_config::test_codex_id_token("old-user")),
                "refresh",
                "2026-12-24T00:00:00Z",
            );
            let marker = crate::codex_config::get_codex_managed_oauth_live_auth_marker_path();
            if has_marker {
                write(
                    &marker,
                    crate::codex_config::codex_managed_oauth_marker_bytes(
                        &auth,
                        "local-managed-account",
                    )
                    .unwrap()
                    .unwrap(),
                );
            }
            if !same_user {
                auth["tokens"]["id_token"] =
                    json!(crate::codex_config::test_codex_id_token("new-user"));
            }
            let auth_path = crate::codex_config::get_codex_auth_path();
            write_json(&auth_path, &auth);

            cleanup_deleted_switch(&state, &AppType::Codex, &previous, true).unwrap();

            if has_marker && same_user {
                assert!(!auth_path.exists());
                assert!(!marker.exists());
            } else {
                assert_eq!(read_json(&auth_path), auth);
                assert_eq!(marker.exists(), has_marker);
            }
        }
    }

    #[test]
    #[serial_test::serial]
    fn deleted_proxy_route_retracts_the_contract_without_replacing_the_direct_selection() {
        let _home = TestHome::new();
        let state = state();
        let previous = provider(json!({"env": {"GEMINI_API_KEY": "old-key"}}));
        let mut direct = previous.clone();
        direct.id = "direct-selection".into();
        state.db.save_provider(&AppType::Gemini, &direct).unwrap();
        crate::settings::set_current_provider(&AppType::Gemini, Some(&direct.id)).unwrap();
        let proxy = super::super::codex_direct::configured_proxy_base_url(&state.db);
        let origin = proxy.strip_suffix("/v1").unwrap();
        let projection = GeminiProjection::proxy_contract(
            &super::super::gemini_direct::projection(&previous).unwrap(),
            origin,
            PROXY_TOKEN_PLACEHOLDER,
        );
        super::super::gemini_direct::run(
            &state.db,
            op::APPLY,
            Some(&projection),
            PendingTarget::default(),
        )
        .unwrap();
        let store = DeviceStore::for_device();
        mode::update(&store, |live| {
            let app = live
                .apps
                .entry(AppType::Gemini.as_str().into())
                .or_default();
            app.set_mode_state(mode::ModeState {
                mode: Some(Mode::Proxy),
                attached: true,
                proxy_route: Some(previous.id.clone()),
                contract: Some(crate::mode::contract::gemini(&projection)),
            });
            app.stack.members = vec![previous.id.clone(), direct.id.clone()];
            app.stack
                .keys
                .insert("deleted-key".into(), previous.id.clone());
            app.stack
                .keys
                .insert("direct-key".into(), direct.id.clone());
            app.stack.role_bindings.haiku = Some(mode::StackRoleTarget {
                provider_id: previous.id.clone(),
                model_id: "old-model".into(),
            });
        })
        .unwrap();

        cleanup_deleted_switch(&state, &AppType::Gemini, &previous, false).unwrap();

        let mode = mode::mode_state(&store, AppType::Gemini.as_str()).unwrap();
        assert_eq!(mode.mode, Some(Mode::Direct));
        assert!(!mode.attached);
        assert!(mode.proxy_route.is_none());
        assert!(mode.contract.is_none());
        let env = std::fs::read_to_string(crate::gemini_config::get_gemini_env_path()).unwrap();
        assert!(!env.contains(PROXY_TOKEN_PLACEHOLDER));
        assert!(!env.contains(origin));
        assert_eq!(
            crate::settings::get_current_provider(&AppType::Gemini),
            Some(direct.id.clone())
        );
        let stack = mode::stack(&store, AppType::Gemini.as_str()).unwrap();
        assert_eq!(stack.members, vec![direct.id]);
        assert!(stack.role_bindings.haiku.is_none());
        assert_eq!(stack.key_of(&previous.id), Some("deleted-key"));
    }

    #[test]
    #[serial_test::serial]
    fn deletion_of_a_noncurrent_or_unmanaged_provider_keeps_live_files() {
        for unmanaged in [false, true] {
            let _home = TestHome::new();
            let state = state();
            let mut previous = provider(json!({"env": {"ANTHROPIC_AUTH_TOKEN": "old-key"}}));
            if unmanaged {
                previous.meta = Some(crate::provider::ProviderMeta {
                    live_config_managed: Some(false),
                    ..Default::default()
                });
            }
            let path = crate::config::get_claude_settings_path();
            write_json(&path, &previous.settings_config);
            let before = std::fs::read(&path).unwrap();

            cleanup_deleted_switch(&state, &AppType::Claude, &previous, unmanaged).unwrap();

            assert_eq!(std::fs::read(&path).unwrap(), before);
        }
    }

    #[test]
    #[serial_test::serial]
    fn malformed_gemini_settings_does_not_partially_retract_env_or_stack() {
        let _home = TestHome::new();
        let state = state();
        let previous = provider(json!({"env": {"GEMINI_API_KEY": "old-key"}}));
        let env = crate::gemini_config::get_gemini_env_path();
        let settings = crate::gemini_config::get_gemini_settings_path();
        write(&env, "GEMINI_API_KEY=old-key\n");
        write(&settings, "{invalid");
        let store = DeviceStore::for_device();
        mode::update(&store, |live| {
            live.apps
                .entry(AppType::Gemini.as_str().into())
                .or_default()
                .stack
                .members
                .push(previous.id.clone());
        })
        .unwrap();

        assert!(cleanup_deleted_switch(&state, &AppType::Gemini, &previous, true).is_err());

        assert_eq!(
            std::fs::read_to_string(&env).unwrap(),
            "GEMINI_API_KEY=old-key\n"
        );
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), "{invalid");
        assert_eq!(
            mode::stack(&store, AppType::Gemini.as_str())
                .unwrap()
                .members,
            vec![previous.id]
        );
    }
}
