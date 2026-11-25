//! Read path and URL assignments from .gitmodules. Includes are never followed.

use super::*;
use regex::Regex;
use std::sync::LazyLock;

#[derive(Debug, Clone, Default)]
pub(super) struct ModuleConfig {
    pub(super) path: String,
    pub(super) url: String,
}

impl SkillService {
    pub(super) fn parse_submodule_config(bytes: &[u8]) -> Result<Vec<ModuleConfig>> {
        static HEADER: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"^\[([a-zA-Z0-9.-]+)(?:[ \t]+"((?:[^"\\]|\\.)*)")?\]"#).unwrap()
        });
        let text =
            std::str::from_utf8(bytes).context("Git submodule configuration is not UTF-8")?;
        let mut lines = text.trim_start_matches('\u{feff}').lines();
        let mut modules = HashMap::<String, ModuleConfig>::new();
        let mut section = None;
        while let Some(line) = lines.next() {
            let mut line = line.trim_start();
            if line.starts_with('[') {
                let header = HEADER
                    .captures(line)
                    .context("Invalid Git config section")?;
                let name = &header[1];
                // Git folds legacy [section.name] subsections to lowercase.
                let subsection = match (name.split_once('.'), header.get(2)) {
                    (None, Some(sub)) if name.eq_ignore_ascii_case("submodule") => {
                        let mut chars = sub.as_str().chars();
                        let mut name = String::new();
                        while let Some(c) = chars.next() {
                            name.push(if c == '\\' { chars.next().unwrap() } else { c });
                        }
                        Some(name)
                    }
                    (Some((kind, sub)), None) if kind.eq_ignore_ascii_case("submodule") => {
                        Some(sub.to_ascii_lowercase())
                    }
                    _ => None,
                };
                section = subsection.map(|name| modules.entry(name).or_default());
                line = line[header.get(0).unwrap().end()..].trim_start();
            }
            if line.is_empty() || line.starts_with(['#', ';']) {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue; // An implicit boolean has no path or URL value.
            };
            let value = read_value(value.trim_start(), &mut lines)?;
            if let Some(module) = &mut section {
                let key = key.trim_end();
                if key.eq_ignore_ascii_case("path") {
                    module.path = value;
                } else if key.eq_ignore_ascii_case("url") {
                    module.url = value;
                }
            }
        }
        // The tree is authoritative. Planning rejects a gitlink without a usable mapping.
        Ok(modules
            .into_values()
            .filter(|m| !m.path.is_empty() && !m.url.is_empty())
            .collect())
    }
}

fn read_value<'a>(mut line: &'a str, lines: &mut std::str::Lines<'a>) -> Result<String> {
    let mut value = String::new();
    let mut quoted = false;
    let mut keep = 0;
    'continued: loop {
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => quoted = !quoted,
                ';' | '#' if !quoted => break,
                '\\' => match chars.next() {
                    Some('n') => value.push('\n'),
                    Some('t') => value.push('\t'),
                    Some('b') => value.push('\x08'),
                    Some(c @ ('"' | '\\')) => value.push(c),
                    None => {
                        line = lines.next().unwrap_or_default();
                        continue 'continued;
                    }
                    _ => anyhow::bail!("Invalid escape in Git config value"),
                },
                ' ' | '\t' if !quoted => {
                    value.push(c);
                    continue;
                }
                c => value.push(c),
            }
            keep = value.len();
        }
        anyhow::ensure!(!quoted, "Unterminated quote in Git config value");
        value.truncate(keep);
        return Ok(value);
    }
}
