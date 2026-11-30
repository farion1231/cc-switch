//! Local aliases for repository skills with conflicting installation directories.

use super::*;

const ALIAS_ID_PREFIX: &str = "alias:";
const REGISTRY_ALIAS_ID_PREFIX: &str = "alias:skills.sh:";
const MAX_ALIAS_LEN: usize = 64;

impl SkillService {
    pub(super) fn skill_alias(skill: &InstalledSkill) -> Option<&str> {
        skill
            .id
            .starts_with(ALIAS_ID_PREFIX)
            .then_some(skill.directory.as_str())
    }

    pub(super) fn aliased_install_id(skill: &DiscoverableSkill, doc_path: &str) -> String {
        if let Some(id) = Self::registry_alias_id(skill) {
            return id;
        }
        format!(
            "{ALIAS_ID_PREFIX}{}/{}/{}:{doc_path}",
            skill.repo_host, skill.repo_owner, skill.repo_name
        )
    }

    pub(super) fn registry_alias_id(skill: &DiscoverableSkill) -> Option<String> {
        // Configured repositories use owner/repo:directory discovery keys.
        let registry_key = format!(
            "{}/{}/{}",
            skill.repo_owner, skill.repo_name, skill.directory
        );
        (skill.repo_host == GITHUB_HOST && skill.key.eq_ignore_ascii_case(&registry_key))
            .then(|| format!("{REGISTRY_ALIAS_ID_PREFIX}{}", skill.key))
    }

    fn valid_skill_alias(alias: &str) -> bool {
        // Aliases can be synced from another platform into a Windows skills directory.
        let windows_device = matches!(alias, "con" | "prn" | "aux" | "nul")
            || ["com", "lpt"].into_iter().any(|prefix| {
                alias
                    .strip_prefix(prefix)
                    .is_some_and(|rest| matches!(rest.as_bytes(), [b'0'..=b'9']))
            });
        alias.len() <= MAX_ALIAS_LEN
            && !windows_device
            && alias.split('-').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            })
    }

    pub(super) fn choose_install_directory(
        installed: &IndexMap<String, InstalledSkill>,
        ssot: &Path,
        app_dir: &Path,
        repo_name: &str,
        install_name: &str,
        alias: Option<&str>,
    ) -> Result<String> {
        let mut occupied: HashSet<String> = installed
            .values()
            .map(|skill| skill.directory.to_ascii_lowercase())
            .collect();
        Self::add_occupied_skill_dirs(ssot, &mut occupied)?;
        Self::add_occupied_skill_dirs(app_dir, &mut occupied)?;
        // The frontend can enable more apps immediately after installing. Reserve
        // their existing folders too, including skills outside CC Switch's database.
        for other_dir in AppType::all()
            .filter_map(|app| Self::get_app_skills_dir(&app).ok())
            .filter(|dir| dir.as_path() != app_dir)
        {
            if let Err(error) = Self::add_occupied_skill_dirs(&other_dir, &mut occupied) {
                log::debug!(
                    "Could not check skill aliases at {}: {error}",
                    other_dir.display()
                );
            }
        }
        if alias.is_none() && !occupied.contains(&install_name.to_ascii_lowercase()) {
            return Ok(install_name.to_string());
        }

        occupied.extend(
            installed
                .values()
                .map(|skill| skill.name.to_ascii_lowercase()),
        );
        if let Some(alias) = alias.filter(|alias| !alias.is_empty()) {
            if !Self::valid_skill_alias(alias) {
                return Err(anyhow!(format_skill_error(
                    "INVALID_SKILL_ALIAS",
                    &[],
                    None
                )));
            }
            if occupied.contains(alias) {
                return Err(anyhow!(format_skill_error(
                    "SKILL_ALIAS_TAKEN",
                    &[("alias", alias)],
                    None,
                )));
            }
            return Ok(alias.to_string());
        }

        let slug = format!("{repo_name}-{install_name}")
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("-")
            .to_ascii_lowercase();
        let base = if slug.is_empty() { "skill" } else { &slug };
        for index in 1.. {
            let suffix = if index == 1 {
                String::new()
            } else {
                format!("-{index}")
            };
            let end = base.len().min(MAX_ALIAS_LEN - suffix.len());
            let candidate = format!("{}{suffix}", base[..end].trim_end_matches('-'));
            if Self::valid_skill_alias(&candidate) && !occupied.contains(&candidate) {
                // An empty alias explicitly confirms the generated suggestion.
                return if alias.is_some() {
                    Ok(candidate)
                } else {
                    Err(anyhow!(format_skill_error(
                        "SKILL_ALIAS_REQUIRED",
                        &[("directory", install_name), ("alias", &candidate)],
                        None,
                    )))
                };
            }
        }
        unreachable!("there are finitely many occupied directory names")
    }

    fn add_occupied_skill_dirs(root: &Path, occupied: &mut HashSet<String>) -> Result<()> {
        let entries = match fs::read_dir(root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        for entry in entries {
            occupied.insert(entry?.file_name().to_string_lossy().to_ascii_lowercase());
        }
        Ok(())
    }

    pub(super) fn alias_skill_manifest(
        content: &[u8],
        alias: &str,
        source_name: &str,
    ) -> Result<Vec<u8>> {
        let text = std::str::from_utf8(content)?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
        let (mut metadata, body) = if first.trim_end() == "---" {
            let mut offset = 0;
            let mut header_end = None;
            for line in rest.split_inclusive('\n') {
                if line.trim_end() == "---" {
                    header_end = Some((offset, offset + line.len()));
                    break;
                }
                offset += line.len();
            }
            let (yaml_end, body_start) =
                header_end.context("Skill frontmatter is missing its closing delimiter")?;
            let metadata = serde_yaml::from_str::<Option<serde_yaml::Mapping>>(&rest[..yaml_end])?
                .unwrap_or_default();
            (metadata, &rest[body_start..])
        } else {
            (serde_yaml::Mapping::new(), text)
        };
        let original_name = metadata
            .get("name")
            .and_then(serde_yaml::Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(source_name);
        // OpenDesign catalogue entries use "this skill" to refer to the upstream
        // workflow that the reader installs separately.
        let catalogue_entry = metadata
            .get("od")
            .and_then(|catalogue| catalogue.get("upstream"))
            .and_then(serde_yaml::Value::as_str)
            .is_some_and(|upstream| !upstream.trim().is_empty());
        let body =
            Self::alias_skill_references(body, original_name, source_name, alias, !catalogue_entry);
        metadata.insert("name".into(), alias.into());
        Ok(format!("---\n{}---\n{body}", serde_yaml::to_string(&metadata)?).into_bytes())
    }

    fn alias_skill_references(
        body: &str,
        original_name: &str,
        source_name: &str,
        alias: &str,
        rewrite_prose: bool,
    ) -> String {
        // Rewrite explicit Claude Code / Codex invocations and a named
        // self-reference in prose. Leave paths and plugin-qualified names alone.
        static INLINE_CODE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(
                r"(?i)(?P<self_ref>\binvoke this skill by name \()?(?P<open>`+)(?P<code>[^`\r\n]+)(?P<close>`+)",
            )
            .expect("valid inline code pattern")
        });
        INLINE_CODE
            .replace_all(body, |captures: &regex::Captures<'_>| {
                let code = &captures["code"];
                let prefix = captures.name("self_ref").map_or("", |m| m.as_str());
                let (sigil, name) = match code.as_bytes().first() {
                    Some(b'/' | b'$') => code.split_at(1),
                    _ => ("", code),
                };
                if &captures["open"] == "`"
                    && &captures["close"] == "`"
                    && (!sigil.is_empty() || (rewrite_prose && !prefix.is_empty()))
                    && (name == original_name || name == source_name)
                {
                    format!("{prefix}`{sigil}{alias}`")
                } else {
                    captures[0].to_string()
                }
            })
            .into_owned()
    }

    pub(super) fn apply_skill_alias(source: &Path, alias: &str, source_name: &str) -> Result<()> {
        let path = source.join("SKILL.md");
        fs::write(
            &path,
            Self::alias_skill_manifest(&fs::read(&path)?, alias, source_name)?,
        )?;
        Ok(())
    }

    pub(super) fn saved_skill_doc_path(skill: &InstalledSkill) -> Option<&str> {
        Self::skill_install_doc_path(skill.readme_url.as_deref()?, skill.repo_branch.as_deref()?)
    }

    /// Remove the complete ref from a saved SKILL.md link, including refs with slashes.
    pub(super) fn skill_install_doc_path<'a>(url: &'a str, branch: &str) -> Option<&'a str> {
        let tail = Self::doc_url_ref_and_path(url)?;
        let path = tail.strip_prefix(branch)?.strip_prefix('/')?;
        (path == "SKILL.md" || path.ends_with("/SKILL.md")).then_some(path)
    }
}
