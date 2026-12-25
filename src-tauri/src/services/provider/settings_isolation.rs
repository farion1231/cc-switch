use std::cell::RefCell;
use std::io;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use serde_json::{Map, Value};

use crate::app_config::AppType;
use crate::database::Database;
use crate::error::AppError;
use crate::live::engine::{self, sha256_hex, DeviceStore, LiveFile};
use crate::live::patch::json::{parse, serialize, JsonPatch};
use crate::live::patch::{KeyPath, LivePatch, LiveWriteError, WholeFile};
use crate::live::project::claude::{
    direct_patch, ClaudeProjection, CLAUDE_HOT_UNSET_EXCLUSIVE_ENV,
};
use crate::mode::current::{self, Purpose};
use crate::mode::operation::FileChange;
use crate::mode::state::{ModeState, PendingTarget};
use crate::store::AppState;

use super::{claude_direct, claude_official, ProviderMutationResult};

const APP: AppType = AppType::Claude;
const ISOLATION_DIR: &str = "settings-isolation";
const OWNER_FILE: &str = "live-owner";
const OWN_FILE: &str = "settings.json";

fn owner_path(store: &DeviceStore) -> PathBuf {
    store
        .file(ISOLATION_DIR)
        .join(APP.as_str())
        .join(OWNER_FILE)
}

fn own_dir(store: &DeviceStore, provider_id: &str) -> PathBuf {
    store
        .file(ISOLATION_DIR)
        .join(APP.as_str())
        .join(&sha256_hex(provider_id.as_bytes())[..32])
}

fn own_path(store: &DeviceStore, provider_id: &str) -> PathBuf {
    own_dir(store, provider_id).join(OWN_FILE)
}

fn live_path() -> PathBuf {
    claude_direct::settings_file().path
}

fn is_enabled(store: &DeviceStore) -> bool {
    owner_path(store).exists()
}

fn owner_id(store: &DeviceStore) -> Result<Option<String>, AppError> {
    Ok(engine::read_current(&owner_path(store))?
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|owner_id| !owner_id.is_empty()))
}

fn direct_id(db: &Database) -> Result<Option<String>, AppError> {
    current::provider_for(db, &APP, Purpose::Direct)
}

fn is_blank(bytes: &[u8]) -> bool {
    bytes.trim_ascii().is_empty()
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), AppError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| AppError::io(parent, error))?;
    }
    crate::config::atomic_write_private(path, bytes)
}

fn live_strip_patch(db: &Database, owner_id: Option<&str>) -> Result<JsonPatch, AppError> {
    let mode = current::mode_state(&APP);
    let owned = match (mode.contract.filter(|_| mode.attached), owner_id) {
        (Some(contract), _) => Some(ClaudeProjection {
            exclusive: contract.exclusive,
            ..ClaudeProjection::default()
        }),
        (None, Some(owner_id)) => db
            .get_provider_rows(&APP)?
            .readable
            .get(owner_id)
            .map(|owner| ClaudeProjection::of(&owner.settings_config)),
        (None, None) => None,
    };
    Ok(strip_patch(owned.as_ref()))
}

fn strip_patch(owned: Option<&ClaudeProjection>) -> JsonPatch {
    let mut patch = direct_patch(owned, &ClaudeProjection::default());
    claude_official::strip_from_patch(&mut patch);
    let env = KeyPath::new(&["env"]);
    patch.remove_if.extend(
        CLAUDE_HOT_UNSET_EXCLUSIVE_ENV
            .iter()
            .map(|key| (env.child(key), vec![Value::String(String::new())])),
    );
    patch
}

pub fn enabled() -> bool {
    is_enabled(&DeviceStore::for_device())
}

pub fn set_enabled(state: &AppState, enabled: bool) -> Result<(), AppError> {
    let _switch_guard = crate::mode::controller::lock_settled_blocking(state, &APP)?;
    let store = DeviceStore::for_device();
    if !enabled {
        return match std::fs::remove_file(owner_path(&store)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                Err(AppError::io(owner_path(&store), error))
            }
            _ => Ok(()),
        };
    }
    if current::is_proxy(&APP) {
        return Err(AppError::localized(
            "settings_isolation.direct_mode_only",
            "请先切回直连模式，再开启独立设置",
            "Switch back to Direct mode before turning on separate settings",
        ));
    }
    let provider_ids: Vec<String> = state.db.get_all_providers(&APP)?.into_keys().collect();
    seed_missing(&state.db, &store, &provider_ids)?;
    if !is_enabled(&store) {
        let direct_id = direct_id(&state.db)?.unwrap_or_default();
        write_private(&owner_path(&store), direct_id.as_bytes())?;
    }
    Ok(())
}

fn seed_missing(
    db: &Database,
    store: &DeviceStore,
    provider_ids: &[String],
) -> Result<(), AppError> {
    let live_path = live_path();
    let Some(live) = engine::read_current(&live_path)?.filter(|live| !is_blank(live)) else {
        return Ok(());
    };
    let live_owner_id = owner_id(store)?.or(direct_id(db)?);
    let strip = live_strip_patch(db, live_owner_id.as_deref())?;
    let stripped = strip.apply(&live_path, Some(&live))?;
    for provider_id in provider_ids {
        let own_path = own_path(store, provider_id);
        if !own_path.exists() {
            write_private(&own_path, &stripped)?;
        }
    }
    Ok(())
}

pub(super) fn forget(app: &AppType, provider_id: &str) {
    if *app != APP {
        return;
    }
    let own_dir = own_dir(&DeviceStore::for_device(), provider_id);
    if let Err(error) = std::fs::remove_dir_all(&own_dir) {
        if error.kind() != io::ErrorKind::NotFound {
            log::warn!("Failed to remove {}: {error}", own_dir.display());
        }
    }
}

#[derive(Clone)]
struct EditScope {
    provider_id: String,
    own_path: Option<PathBuf>,
}

thread_local! {
    static EDIT_SCOPE: RefCell<Option<EditScope>> = const { RefCell::new(None) };
}

#[must_use]
pub(super) struct EditGuard {
    previous: Option<EditScope>,
    edits_own: bool,
    thread_bound: PhantomData<Rc<()>>,
}

impl EditGuard {
    pub(super) fn finish(self, outcome: ProviderMutationResult) -> ProviderMutationResult {
        if self.edits_own {
            ProviderMutationResult::UNCHANGED
        } else {
            outcome
        }
    }
}

impl Drop for EditGuard {
    fn drop(&mut self) {
        EDIT_SCOPE.replace(self.previous.take());
    }
}

fn edits_own_file(db: &Database, store: &DeviceStore, provider_id: &str) -> Result<bool, AppError> {
    Ok(is_enabled(store)
        && !current::is_proxy(&APP)
        && direct_id(db)?.is_some_and(|direct_id| direct_id != provider_id))
}

pub(super) fn enter_edit(state: &AppState, provider_id: &str) -> Result<EditGuard, AppError> {
    let store = DeviceStore::for_device();
    let edits_own = edits_own_file(&state.db, &store, provider_id)?;
    let scope = EditScope {
        provider_id: provider_id.to_string(),
        own_path: edits_own.then(|| own_path(&store, provider_id)),
    };
    Ok(EditGuard {
        previous: EDIT_SCOPE.replace(Some(scope)),
        edits_own,
        thread_bound: PhantomData,
    })
}

pub(super) fn enter_save(state: &AppState, provider_id: &str) -> Result<EditGuard, AppError> {
    let guard = enter_edit(state, provider_id)?;
    if guard.edits_own {
        let store = DeviceStore::for_device();
        seed_missing(&state.db, &store, &[provider_id.to_string()])?;
    }
    Ok(guard)
}

pub(super) fn read_current(path: &Path) -> Result<Option<Vec<u8>>, LiveWriteError> {
    let own_path = EDIT_SCOPE.with_borrow(|scope| {
        scope
            .as_ref()
            .and_then(|scope| scope.own_path.clone())
            .filter(|_| path == live_path())
    });
    if let Some(own_path) = own_path {
        if let Some(own) = engine::read_current(&own_path)? {
            return Ok(Some(own));
        }
    }
    engine::read_current(path)
}

fn carry_provider_part(
    path: &Path,
    own: &[u8],
    stripped: &[u8],
    live: &[u8],
) -> Result<Vec<u8>, LiveWriteError> {
    let (before, _) = parse(path, Some(stripped))?;
    let (after, _) = parse(path, Some(live))?;
    let (mut own_doc, own_style) = parse(path, Some(own))?;
    let mut patch = JsonPatch::default();
    if let Some(after) = after.as_object() {
        collect_added(
            &KeyPath::root(),
            before.as_object(),
            after,
            own_doc.as_object(),
            &mut patch,
        );
    }
    patch.apply_to(path, &mut own_doc)?;
    serialize(path, &own_doc, &own_style)
}

fn collect_added(
    parent: &KeyPath,
    before: Option<&Map<String, Value>>,
    after: &Map<String, Value>,
    own: Option<&Map<String, Value>>,
    patch: &mut JsonPatch,
) {
    for (key, new) in after {
        let old = before.and_then(|before| before.get(key));
        if old == Some(new) {
            continue;
        }
        let key_path = parent.child(key);
        let own_value = own.and_then(|own| own.get(key));
        let old_object = old.and_then(Value::as_object);
        let own_object = own_value.and_then(Value::as_object);
        match new.as_object() {
            Some(new_object) if old_object.is_some() || own_object.is_some() => {
                collect_added(&key_path, old_object, new_object, own_object, patch);
            }
            _ if own_value.is_none() => patch.set.push((key_path, new.clone())),
            _ => {}
        }
    }
}

fn restore_user_part(path: &Path, own: &[u8], written: Vec<u8>) -> Result<Vec<u8>, LiveWriteError> {
    let (own_doc, _) = parse(path, Some(own))?;
    let (mut written_doc, written_style) = parse(path, Some(&written))?;
    let mut patch = JsonPatch::default();
    if let (Some(own), Some(written)) = (own_doc.as_object(), written_doc.as_object()) {
        collect_lost(&KeyPath::root(), own, written, &mut patch);
    }
    if patch.set.is_empty() {
        return Ok(written);
    }
    patch.apply_to(path, &mut written_doc)?;
    serialize(path, &written_doc, &written_style)
}

fn collect_lost(
    parent: &KeyPath,
    own: &Map<String, Value>,
    written: &Map<String, Value>,
    patch: &mut JsonPatch,
) {
    for (key, own_value) in own {
        let key_path = parent.child(key);
        match (own_value, written.get(key)) {
            (Value::Object(own_object), Some(Value::Object(written_object))) => {
                collect_lost(&key_path, own_object, written_object, patch);
            }
            (_, None) => patch.set.push((key_path, own_value.clone())),
            (_, Some(Value::String(blank))) if blank.is_empty() && own_value != blank => {
                patch.set.push((key_path, own_value.clone()));
            }
            _ => {}
        }
    }
}

struct Swap<'a> {
    patch: Option<&'a dyn LivePatch>,
    strip: JsonPatch,
    previous_path: PathBuf,
    next: Option<Vec<u8>>,
}

impl Swap<'_> {
    fn apply_file(
        &self,
        path: &Path,
        pre: Option<&[u8]>,
    ) -> Result<Option<Vec<u8>>, LiveWriteError> {
        let base = match (&self.next, pre.filter(|live| !is_blank(live))) {
            (next, Some(live)) => {
                let stripped = self.strip.apply(path, Some(live))?;
                write_private(&self.previous_path, &stripped).map_err(|error| {
                    LiveWriteError::Io {
                        path: self.previous_path.clone(),
                        source: io::Error::other(error.to_string()),
                    }
                })?;
                match next {
                    Some(next) => Some(carry_provider_part(path, next, &stripped, live)?),
                    None => Some(live.to_vec()),
                }
            }
            (next, None) => next.clone(),
        };
        let written = match self.patch {
            Some(patch) => patch.apply_file(path, base.as_deref())?,
            None => base,
        };
        match (&self.next, written) {
            (Some(next), Some(written)) => restore_user_part(path, next, written).map(Some),
            (_, written) => Ok(written),
        }
    }
}

enum IsolatedPatch<'a> {
    Forward(&'a dyn LivePatch),
    Swap(Box<Swap<'a>>),
    RecordOwner(WholeFile),
}

impl LivePatch for IsolatedPatch<'_> {
    fn apply(&self, path: &Path, pre: Option<&[u8]>) -> Result<Vec<u8>, LiveWriteError> {
        Ok(self.apply_file(path, pre)?.unwrap_or_default())
    }

    fn apply_file(
        &self,
        path: &Path,
        pre: Option<&[u8]>,
    ) -> Result<Option<Vec<u8>>, LiveWriteError> {
        match self {
            Self::Forward(patch) => patch.apply_file(path, pre),
            Self::Swap(swap) => swap.apply_file(path, pre),
            Self::RecordOwner(owner_file) => owner_file.apply_file(path, pre),
        }
    }
}

struct IsolatedChange<'a> {
    file: LiveFile,
    patch: IsolatedPatch<'a>,
}

pub(crate) struct IsolatedChanges<'a>(Vec<IsolatedChange<'a>>);

impl IsolatedChanges<'_> {
    pub(crate) fn file_changes(&self) -> Vec<FileChange<'_>> {
        self.0
            .iter()
            .map(|change| FileChange {
                file: change.file.clone(),
                patch: &change.patch,
            })
            .collect()
    }
}

pub(crate) fn isolate<'a>(
    db: &Database,
    store: &DeviceStore,
    app: &str,
    changes: &'a [FileChange<'a>],
    target: &PendingTarget,
) -> Result<IsolatedChanges<'a>, AppError> {
    let mut isolated: Vec<IsolatedChange<'a>> = changes
        .iter()
        .map(|change| IsolatedChange {
            file: change.file.clone(),
            patch: IsolatedPatch::Forward(change.patch),
        })
        .collect();
    if app != APP.as_str() {
        return Ok(IsolatedChanges(isolated));
    }
    let live_path = live_path();
    let scope = EDIT_SCOPE.with_borrow(Clone::clone);
    if let Some(scope) = &scope {
        if edits_own_file(db, store, &scope.provider_id)? != scope.own_path.is_some() {
            return Err(AppError::localized(
                "settings_isolation.provider_switched",
                "保存期间当前供应商已切换，这次什么都没改，请重新保存",
                "The current provider changed during this save. Nothing was changed; please save again",
            ));
        }
        if let Some(own_path) = &scope.own_path {
            for change in &mut isolated {
                if change.file.path == live_path {
                    change.file = LiveFile::private(own_path.clone());
                }
            }
            return Ok(IsolatedChanges(isolated));
        }
    }
    let mode_after = target.state.as_ref().map(ModeState::is_proxy);
    if !is_enabled(store) || mode_after.unwrap_or_else(|| current::is_proxy(&APP)) {
        return Ok(IsolatedChanges(isolated));
    }

    let direct_id = direct_id(db)?;
    let healed_id = direct_id.as_deref().filter(|_| scope.is_none());
    let Some(next_id) = target.pointer.as_deref().or(healed_id) else {
        return Ok(IsolatedChanges(isolated));
    };
    let owner_id = owner_id(store)?;
    if owner_id.as_deref() == Some(next_id) {
        return Ok(IsolatedChanges(isolated));
    }
    if let Some(owner_id) = owner_id {
        let next_path = own_path(store, next_id);
        let next = match engine::read_current(&next_path)? {
            Some(own) => Some(strip_patch(None).apply(&next_path, Some(&own))?),
            None => None,
        };
        let live_index = changes
            .iter()
            .position(|change| change.file.path == live_path);
        let swap = IsolatedPatch::Swap(Box::new(Swap {
            patch: live_index.map(|index| changes[index].patch),
            strip: live_strip_patch(db, Some(&owner_id))?,
            previous_path: own_path(store, &owner_id),
            next,
        }));
        match live_index {
            Some(index) => isolated[index].patch = swap,
            None => isolated.push(IsolatedChange {
                file: claude_direct::settings_file(),
                patch: swap,
            }),
        }
    }
    isolated.push(IsolatedChange {
        file: LiveFile::private(owner_path(store)),
        patch: IsolatedPatch::RecordOwner(WholeFile::Write(next_id.as_bytes().to_vec())),
    });
    Ok(IsolatedChanges(isolated))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;
    use serial_test::serial;

    use super::super::{EditorSave, ProviderService};
    use super::*;
    use crate::mode::operation::{commit_target, AppWrite};
    use crate::mode::state::{op, Contract, Mode};
    use crate::provider::Provider;
    use crate::test_support::TestHome;

    const RELAY_KEY: &str = "sk-relay-secret";

    fn relay_settings() -> Value {
        json!({ "env": {
            "ANTHROPIC_BASE_URL": "https://relay.example",
            "ANTHROPIC_AUTH_TOKEN": RELAY_KEY,
            "CLAUDE_CODE_MAX_OUTPUT_TOKENS": "32000"
        }})
    }

    fn claude_state(live: Value) -> (TestHome, AppState) {
        let home = TestHome::new();
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        for (id, settings) in [
            ("official", json!({ "env": {}, "model": "opus" })),
            ("relay", relay_settings()),
            ("third", json!({ "env": {} })),
        ] {
            let mut provider = Provider::with_id(id.into(), id.into(), settings, None);
            provider.category = (id == "official").then(|| "official".into());
            state.db.save_provider(&APP, &provider).unwrap();
        }
        write_live(&live.to_string());
        switch(&state, "official");
        (home, state)
    }

    fn write_live(text: &str) {
        std::fs::create_dir_all(live_path().parent().unwrap()).unwrap();
        std::fs::write(live_path(), text).unwrap();
    }

    fn live() -> Value {
        serde_json::from_slice(&std::fs::read(live_path()).unwrap()).unwrap()
    }

    fn edit_live(edit: impl FnOnce(&mut Value)) {
        let mut doc = live();
        edit(&mut doc);
        write_live(&doc.to_string());
    }

    fn own(provider_id: &str) -> Value {
        let own_path = own_path(&DeviceStore::for_device(), provider_id);
        serde_json::from_slice(&std::fs::read(own_path).unwrap()).unwrap()
    }

    fn switch(state: &AppState, provider_id: &str) {
        ProviderService::switch(state, APP, provider_id).unwrap();
        claude_direct::settle_tombstones();
    }

    fn move_pointer(state: &AppState, provider_id: &str) {
        commit_target(
            &state.db,
            &DeviceStore::for_device(),
            APP.as_str(),
            &PendingTarget::pointer(Some(provider_id.into())),
        )
        .unwrap();
    }

    fn editor_save(base: Value) -> Option<EditorSave> {
        Some(EditorSave {
            base,
            draft: None,
            on_conflict: Default::default(),
        })
    }

    #[test]
    #[serial]
    fn every_provider_keeps_its_own_settings() {
        let (_home, state) = claude_state(json!({ "enabledPlugins": { "x": true } }));
        set_enabled(&state, true).unwrap();

        switch(&state, "relay");
        assert_eq!(live()["enabledPlugins"]["x"], true);
        edit_live(|live| {
            live["enabledPlugins"]["x"] = json!(false);
            live["env"]["OWN"] = json!("1");
            live["theme"] = json!("dark");
        });

        switch(&state, "official");
        assert_eq!(
            live(),
            json!({ "enabledPlugins": { "x": true }, "env": {}, "model": "opus" })
        );

        switch(&state, "relay");
        assert_eq!(
            live(),
            json!({
                "enabledPlugins": { "x": false },
                "env": {
                    "OWN": "1",
                    "ANTHROPIC_BASE_URL": "https://relay.example",
                    "ANTHROPIC_AUTH_TOKEN": RELAY_KEY,
                    "CLAUDE_CODE_MAX_OUTPUT_TOKENS": "32000"
                },
                "theme": "dark"
            })
        );
    }

    #[test]
    #[serial]
    fn settings_stay_shared_while_it_is_off() {
        let (_home, state) = claude_state(json!({ "enabledPlugins": { "x": true } }));
        switch(&state, "relay");
        edit_live(|live| live["enabledPlugins"]["x"] = json!(false));
        switch(&state, "official");
        assert_eq!(live()["enabledPlugins"]["x"], false);
        assert!(!DeviceStore::for_device().file(ISOLATION_DIR).exists());
    }

    #[test]
    #[serial]
    fn own_copies_hold_no_credentials_and_no_blanks() {
        let (_home, state) = claude_state(json!({ "theme": "light" }));
        set_enabled(&state, true).unwrap();
        for provider_id in ["relay", "official", "relay", "official"] {
            ProviderService::switch(&state, APP, provider_id).unwrap();
        }
        assert_eq!(live()["env"]["ANTHROPIC_BASE_URL"], "");
        claude_direct::settle_tombstones();
        assert_eq!(live()["env"], json!({}));
        for provider_id in ["relay", "official"] {
            let own = own(provider_id);
            assert_eq!(own["theme"], "light", "{provider_id}: {own}");
            assert!(
                own.get("env").is_none_or(|env| env == &json!({})),
                "{provider_id}: {own}"
            );
            assert!(own.get("model").is_none(), "{provider_id}: {own}");
        }
    }

    #[test]
    #[serial]
    fn a_value_set_by_both_the_user_and_the_provider_survives_every_switch() {
        let (_home, state) =
            claude_state(json!({ "env": { "CLAUDE_CODE_MAX_OUTPUT_TOKENS": "32000" } }));
        set_enabled(&state, true).unwrap();
        for provider_id in ["relay", "official", "relay", "official"] {
            switch(&state, provider_id);
            assert_eq!(
                live()["env"]["CLAUDE_CODE_MAX_OUTPUT_TOKENS"],
                "32000",
                "{provider_id}"
            );
        }
    }

    #[test]
    #[serial]
    fn editing_another_provider_changes_only_its_own_copy() {
        let (_home, state) = claude_state(json!({ "enabledPlugins": { "x": true } }));
        set_enabled(&state, true).unwrap();
        let before = live();

        let view = || {
            ProviderService::editor_view_with_meta(
                &state,
                APP,
                &relay_settings(),
                None,
                Some("relay"),
                None,
            )
            .unwrap()
            .settings
        };
        let base = view();
        let mut edited = base.clone();
        edited["enabledPlugins"]["x"] = json!(false);
        let outcome = ProviderService::update_from_editor_with_outcome(
            &state,
            APP,
            None,
            Provider::with_id("relay".into(), "relay".into(), edited.clone(), None),
            editor_save(base),
        )
        .unwrap();

        assert!(!outcome.client_config_changed);
        assert_eq!(live(), before);
        assert_eq!(view(), edited);
        switch(&state, "relay");
        assert_eq!(live()["enabledPlugins"]["x"], false);
        switch(&state, "official");
        assert_eq!(live()["enabledPlugins"]["x"], true);
    }

    #[test]
    #[serial]
    fn a_provider_added_later_starts_from_the_current_settings() {
        let (_home, state) = claude_state(json!({ "theme": "light", "verbose": true }));
        set_enabled(&state, true).unwrap();
        let base = live();
        let mut edited = base.clone();
        edited["theme"] = json!("dark");
        edited["env"] = json!({ "ANTHROPIC_BASE_URL": "https://later.example" });
        ProviderService::add_from_editor_with_outcome(
            &state,
            APP,
            Provider::with_id("later".into(), "later".into(), edited, None),
            true,
            editor_save(base),
        )
        .unwrap();
        assert_eq!(live()["theme"], "light");
        switch(&state, "later");
        assert_eq!(live()["theme"], "dark");
        assert_eq!(live()["verbose"], true);
    }

    #[test]
    #[serial]
    fn turning_it_on_again_keeps_the_copies_and_deleting_drops_them() {
        let (_home, state) = claude_state(json!({ "theme": "light" }));
        set_enabled(&state, true).unwrap();
        switch(&state, "relay");
        edit_live(|live| live["theme"] = json!("dark"));
        switch(&state, "official");
        set_enabled(&state, false).unwrap();
        assert!(!enabled());
        set_enabled(&state, true).unwrap();
        assert!(enabled());
        switch(&state, "relay");
        assert_eq!(live()["theme"], "dark");

        ProviderService::delete(&state, APP, "official").unwrap();
        let store = DeviceStore::for_device();
        assert!(!own_dir(&store, "official").exists());
        assert!(own_dir(&store, "relay").exists());
    }

    #[test]
    #[serial]
    fn a_missing_or_empty_live_file_keeps_the_saved_copy() {
        let (_home, state) = claude_state(json!({ "theme": "light" }));
        set_enabled(&state, true).unwrap();
        std::fs::remove_file(live_path()).unwrap();
        switch(&state, "relay");
        assert_eq!(live()["theme"], "light");
        write_live("");
        switch(&state, "official");
        assert_eq!(live()["theme"], "light");
        switch(&state, "relay");
        assert_eq!(live()["theme"], "light");
    }

    #[test]
    #[serial]
    fn a_pointer_moved_without_a_write_never_mixes_two_providers() {
        let (_home, state) = claude_state(json!({ "theme": "light" }));
        set_enabled(&state, true).unwrap();
        switch(&state, "relay");
        edit_live(|live| live["theme"] = json!("dark"));
        move_pointer(&state, "third");
        for (provider_id, theme) in [("official", "light"), ("third", "light"), ("relay", "dark")] {
            switch(&state, provider_id);
            assert_eq!(live()["theme"], theme, "{provider_id}");
        }
        assert_eq!(own("relay"), json!({ "theme": "dark", "env": {} }));
    }

    #[test]
    #[serial]
    fn repointing_swaps_the_settings_and_keeps_the_connection() {
        let (_home, state) = claude_state(json!({ "theme": "light" }));
        set_enabled(&state, true).unwrap();
        switch(&state, "relay");
        edit_live(|live| live["theme"] = json!("dark"));
        AppWrite::begin(&state.db, APP.as_str())
            .unwrap()
            .run(
                op::SWITCH,
                &[],
                PendingTarget::pointer(Some("official".into())),
            )
            .unwrap();
        assert_eq!(live()["theme"], "light");
        assert_eq!(live()["env"]["ANTHROPIC_AUTH_TOKEN"], RELAY_KEY);
        assert_eq!(direct_id(&state.db).unwrap().as_deref(), Some("official"));
        assert_eq!(own("relay")["theme"], "dark");
    }

    #[test]
    #[serial]
    fn leaving_routing_brings_the_current_providers_settings() {
        let (_home, state) = claude_state(json!({ "theme": "light" }));
        set_enabled(&state, true).unwrap();
        switch(&state, "relay");
        edit_live(|live| live["theme"] = json!("dark"));
        let route_env = json!({ "CLAUDE_CODE_MAX_CONTEXT_TOKENS": "200000" });
        let settle = |pointer: Option<&str>, mode| {
            let mut target = PendingTarget::mode(ModeState {
                mode: Some(mode),
                attached: mode == Mode::Proxy,
                contract: (mode == Mode::Proxy).then(|| Contract {
                    version: 1,
                    key: "route".into(),
                    exclusive: route_env.as_object().unwrap().clone(),
                }),
                ..ModeState::default()
            });
            target.pointer = pointer.map(str::to_string);
            AppWrite::begin(&state.db, APP.as_str())
                .unwrap()
                .run("mode", &[], target)
                .unwrap();
        };
        settle(None, Mode::Proxy);
        edit_live(|live| live["env"] = route_env.clone());
        settle(Some("official"), Mode::Proxy);
        assert_eq!(live()["theme"], "dark");
        settle(None, Mode::Direct);
        assert_eq!(live()["theme"], "light");
        assert_eq!(own("relay"), json!({ "theme": "dark", "env": {} }));
        switch(&state, "relay");
        assert_eq!(live()["theme"], "dark");
    }

    #[test]
    #[serial]
    fn a_save_that_meets_a_switch_changes_nothing() {
        let (_home, state) = claude_state(json!({ "theme": "light" }));
        set_enabled(&state, true).unwrap();
        for switched_id in ["relay", "official"] {
            let _guard = enter_save(&state, "relay").unwrap();
            move_pointer(&state, switched_id);
            let before = live();
            AppWrite::begin(&state.db, APP.as_str())
                .unwrap()
                .run("edit", &[], PendingTarget::default())
                .unwrap_err();
            assert_eq!(live(), before);
        }
    }
}
