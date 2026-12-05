//! Shared XML decoding for the two existing object-store listing APIs.
use crate::error::AppError;
use quick_xml::{events::Event, Reader};
use std::collections::BTreeSet;

pub(crate) fn names(
    bytes: &[u8],
    tag: &[u8],
    prefix: Option<&str>,
    max: usize,
) -> Result<Vec<String>, AppError> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(true);
    let mut active = false;
    let mut values = BTreeSet::new();
    let mut truncated = false;
    loop {
        match reader
            .read_event()
            .map_err(|_| AppError::Message("Invalid cloud directory listing".into()))?
        {
            Event::Start(t) if t.local_name().as_ref() == tag => active = true,
            Event::End(t) if t.local_name().as_ref() == tag => active = false,
            Event::Start(t) if t.local_name().as_ref() == b"IsTruncated" => truncated = true,
            Event::Text(t) if active => {
                let value = t
                    .decode()
                    .map_err(|_| AppError::Message("Invalid cloud object name".into()))?;
                let value = quick_xml::escape::unescape(&value)
                    .map_err(|_| AppError::Message("Invalid cloud object name".into()))?;
                let name = match prefix {
                    Some(prefix) => value.strip_prefix(prefix).unwrap_or_default(),
                    None => value.rsplit('/').next().unwrap_or_default(),
                };
                if !name.is_empty() && !name.contains('/') {
                    values.insert(name.to_string());
                }
                if values.len() > max {
                    return Err(AppError::Message("Too many session sync devices".into()));
                }
            }
            Event::Text(t) if truncated => {
                if t.decode().is_ok_and(|s| s == "true") {
                    return Err(AppError::Message("Too many session sync devices".into()));
                }
                truncated = false;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(values.into_iter().collect())
}
