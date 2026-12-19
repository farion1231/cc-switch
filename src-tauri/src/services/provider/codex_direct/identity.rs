use super::*;
use serde::{Deserialize, Serialize};

pub(super) const FILE: &str = "codex-direct-identity.json";

// Local to this device. Never put the remote account on the model provider's synced row.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Selection {
    pub model: String,
    pub official: Option<String>,
    #[serde(default)]
    pub(super) account: Option<String>,
}

impl Selection {
    pub(crate) fn new(model: &Provider, official: Option<&Provider>) -> Result<Self, AppError> {
        validate_model(model)?;
        if let Some(card) = official {
            if !is_official(card)
                || (managed_account(card).is_none()
                    && extract_codex_auth_api_key(&row_auth(card)).is_some())
            {
                return Err(AppError::Message("Select a ChatGPT login card".into()));
            }
        }
        Ok(Self {
            model: model.id.clone(),
            official: official.map(|p| p.id.clone()),
            account: official.and_then(managed_account),
        })
    }
}

fn validate_model(provider: &Provider) -> Result<(), AppError> {
    if !is_official(provider)
        && matches!(
            provider.meta.as_ref().and_then(|m| m.api_format.as_deref()),
            None | Some("openai_responses")
        )
    {
        if let Route::Custom {
            table,
            auth: RouteAuth::Bearer,
            ..
        } = project(provider)?.route
        {
            if table
                .get("wire_api")
                .and_then(Item::as_str)
                .unwrap_or("responses")
                == "responses"
                && table
                    .get("base_url")
                    .and_then(Item::as_str)
                    .is_some_and(|url| !url.trim().is_empty())
            {
                return Ok(());
            }
        }
    }
    Err(AppError::Message(
        "Choose a direct Responses provider with its own endpoint and API key".into(),
    ))
}

pub(crate) fn current() -> Result<Option<Selection>, AppError> {
    read_current(&DeviceStore::for_device().file(FILE))?
        .map(|bytes| {
            serde_json::from_slice(&bytes)
                .map_err(|e| AppError::Message(format!("Invalid Codex identity selection: {e}")))
        })
        .transpose()
}

pub(super) fn resolve(
    previous: Option<&Selection>,
    target: &Target<'_>,
    requested: Option<Selection>,
) -> Result<Option<Selection>, AppError> {
    let Target::Direct(Some(provider)) = target else {
        return Ok(None);
    };
    let next = requested.or_else(|| previous.filter(|p| p.model == provider.id).cloned());
    if next.is_some() {
        validate_model(provider)?;
    }
    Ok(next)
}

pub(super) fn account(previous: Option<&Selection>, owner: &Owner<'_>) -> Option<String> {
    previous
        .and_then(|p| p.account.clone())
        .or_else(|| owner.provider().and_then(managed_account))
}

pub(super) fn patch(prepared: &Prepared, store: &DeviceStore) -> Result<Option<Guarded>, AppError> {
    let before = read_current(&store.file(FILE))?;
    let expected = prepared
        .previous
        .as_ref()
        .map(sorted_json_bytes)
        .transpose()?;
    if before != expected {
        return Err(AppError::Message(
            "Codex identity changed; retry the switch".into(),
        ));
    }
    if prepared.previous == prepared.selection {
        return Ok(None);
    }
    let next = match &prepared.selection {
        Some(value) => WholeFile::Write(sorted_json_bytes(value)?),
        None => WholeFile::Delete,
    };
    Ok(Some(guarded(before.as_deref(), next)))
}
