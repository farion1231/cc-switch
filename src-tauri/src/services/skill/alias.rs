//! Local aliases for repository skills with conflicting installation directories.

use super::*;

const ALIAS_ID_PREFIX: &str = "alias:";
const REGISTRY_ALIAS_ID_PREFIX: &str = "alias:skills.sh:";
const MAX_ALIAS_LEN: usize = 64;
// Sidecar keeps the upstream text available for updates and alias removal.
const UNREWRITTEN_MANIFEST: &str = ".cc-switch-skill-references.json";

#[derive(Serialize, Deserialize)]
struct SkillReferenceManifest {
    original: String,
    rendered_hash: String,
}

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
        let (header, body) = Self::split_skill_frontmatter(text)?;
        let mut metadata = header
            .map(serde_yaml::from_str::<Option<serde_yaml::Mapping>>)
            .transpose()?
            .flatten()
            .unwrap_or_default();
        let original_name = metadata
            .get("name")
            .and_then(serde_yaml::Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(source_name);
        // OpenDesign catalogue entries refer to the upstream workflow by name.
        let catalogue_entry = Self::catalogue_upstream(&metadata).is_some();
        let body =
            Self::alias_skill_references(body, original_name, source_name, alias, !catalogue_entry);
        metadata.insert("name".into(), alias.into());
        Ok(format!("---\n{}---\n{body}", serde_yaml::to_string(&metadata)?).into_bytes())
    }

    fn split_skill_frontmatter(text: &str) -> Result<(Option<&str>, &str)> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
        if first.trim_end() != "---" {
            return Ok((None, text));
        }
        let mut offset = 0;
        for line in rest.split_inclusive('\n') {
            if line.trim_end() == "---" {
                return Ok((Some(&rest[..offset]), &rest[offset + line.len()..]));
            }
            offset += line.len();
        }
        Err(anyhow!(
            "Skill frontmatter is missing its closing delimiter"
        ))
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

    fn rewrite_repo_skill_references(
        text: &str,
        repo: &str,
        aliases: &HashMap<&str, Option<&str>>,
        catalogue_target: Option<(&str, &str)>,
    ) -> Result<String> {
        // Recognize explicit local invocations, same-repo qualified prose,
        // and phrases such as "the brainstorming skill" in using-superpowers.
        static REFERENCES: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(concat!(
                r"(?i:invoke this skill by name )\(`(?P<catalogue>[\w-]+)`\)",
                r"|`(?P<sigil>[/$])(?P<command>[\w-]+)`",
                r"|`?(?P<namespace>[\w-]+):(?P<member>[\w-]+)`?",
                r"|`+[^`\r\n]+`+",
                r"|(?P<name>\b[\w-]+\b)(?P<suffix>[ \t]+skill\b)",
            ))
            .expect("valid skill reference pattern")
        });
        let (_, body) = Self::split_skill_frontmatter(text)?;
        let mut result = text[..text.len() - body.len()].to_string();
        let mut fence = None;
        for line in body.split_inclusive('\n') {
            let trimmed = line.trim_start();
            if let Some(marker) = trimmed.chars().next().filter(|ch| matches!(ch, '`' | '~')) {
                let length = trimmed.chars().take_while(|ch| *ch == marker).count();
                if length >= 3 {
                    match fence {
                        None => fence = Some((marker, length)),
                        Some((open, min))
                            if open == marker
                                && length >= min
                                && trimmed[length..].trim().is_empty() =>
                        {
                            fence = None
                        }
                        _ => {}
                    }
                    result.push_str(line);
                    continue;
                }
            }
            if fence.is_some() || line.starts_with("    ") || line.starts_with('\t') {
                result.push_str(line);
                continue;
            }
            result.push_str(
                &REFERENCES.replace_all(line, |captures: &regex::Captures<'_>| {
                    let matched = captures.get(0).expect("whole reference");
                    let alias = |name: &str| aliases.get(name).copied().flatten();
                    if let Some(catalogue) = captures.name("catalogue") {
                        if let Some((name, alias)) = catalogue_target {
                            if catalogue.as_str() == name {
                                return format!(
                                    "{}{alias}{}",
                                    &line[matched.start()..catalogue.start()],
                                    &line[catalogue.end()..matched.end()]
                                );
                            }
                        }
                    } else if let Some(command) = captures.name("command") {
                        if let Some(alias) = alias(command.as_str()) {
                            return format!("`{}{}`", &captures["sigil"], alias);
                        }
                    } else if let Some(namespace) = captures.name("namespace") {
                        // Leave identifiers inside strings, paths or explicit tool calls.
                        let before = line[..matched.start()].chars().next_back();
                        let after = line[matched.end()..].chars().next();
                        if namespace.as_str().eq_ignore_ascii_case(repo)
                            && before.is_none_or(|ch| ch.is_whitespace() || ch == '(')
                            && after.is_none_or(|ch| {
                                ch.is_whitespace() || matches!(ch, ')' | '.' | ',' | ';')
                            })
                        {
                            if let Some(alias) = alias(&captures["member"]) {
                                return format!("`{alias}`");
                            }
                        }
                    } else if let Some(name) = captures.name("name") {
                        if let Some(alias) = alias(name.as_str()) {
                            return format!("`{alias}`{}", &captures["suffix"]);
                        }
                    }
                    matched.as_str().to_string()
                }),
            );
        }
        Ok(result)
    }

    /// Refresh managed siblings when either an alias or a referring skill changes.
    /// The caller holds the skill state write guard.
    pub(super) fn refresh_repo_skill_references(db: &Database, changed: &InstalledSkill) {
        if let Err(error) = Self::refresh_repo_skill_references_inner(db, changed) {
            log::warn!(
                "Could not refresh skill references for {}: {error}",
                changed.id
            );
        }
    }

    fn refresh_repo_skill_references_inner(db: &Database, changed: &InstalledSkill) -> Result<()> {
        let Some(changed_repo) = Self::reference_repo_key(changed) else {
            return Ok(());
        };
        let installed = db.get_all_installed_skills()?;
        let mut aliases_by_repo: HashMap<_, HashMap<_, _>> = HashMap::new();
        for skill in installed.values() {
            let (Some(key), Some(name)) = (
                Self::reference_repo_key(skill),
                Self::source_manifest_name(skill),
            ) else {
                continue;
            };
            aliases_by_repo
                .entry(key)
                .or_default()
                .entry(name)
                .and_modify(|entry| *entry = None)
                .or_insert_with(|| Self::skill_alias(skill));
        }
        for aliases in aliases_by_repo.values_mut() {
            aliases.retain(|_, alias| alias.is_some());
        }

        let ssot = Self::get_ssot_dir()?;
        for skill in installed.values() {
            let Some(key) = Self::reference_repo_key(skill) else {
                continue;
            };
            if key != changed_repo && Self::skill_alias(changed).is_none() {
                continue;
            }
            let Some(aliases) = aliases_by_repo.get(&key) else {
                continue;
            };
            if let Err(error) =
                Self::refresh_skill_reference_manifest(&ssot, skill, aliases, &installed)
            {
                log::warn!("Could not refresh references in {}: {error}", skill.id);
            }
        }
        Ok(())
    }

    fn reference_repo_key(
        skill: &InstalledSkill,
    ) -> Option<(String, String, String, Option<&str>)> {
        if Self::provisional_lock_import(skill) {
            return None;
        }
        Some((
            skill
                .repo_host
                .as_deref()
                .unwrap_or(GITHUB_HOST)
                .to_ascii_lowercase(),
            skill.repo_owner.as_deref()?.to_ascii_lowercase(),
            skill.repo_name.as_deref()?.to_ascii_lowercase(),
            skill.repo_branch.as_deref(),
        ))
    }

    fn source_manifest_name(skill: &InstalledSkill) -> Option<&str> {
        match Self::saved_skill_doc_path(skill)? {
            "SKILL.md" => skill.repo_name.as_deref(),
            path => path.strip_suffix("/SKILL.md")?.rsplit('/').next(),
        }
    }

    fn catalogue_upstream(metadata: &serde_yaml::Mapping) -> Option<&str> {
        metadata
            .get("od")?
            .get("upstream")?
            .as_str()
            .map(str::trim)
            .filter(|url| !url.is_empty())
    }

    fn catalogue_target<'a>(
        text: &str,
        skill: &'a InstalledSkill,
        installed: &'a IndexMap<String, InstalledSkill>,
    ) -> Option<(&'a str, &'a str)> {
        let name = Self::source_manifest_name(skill)?;
        let (Some(header), _) = Self::split_skill_frontmatter(text).ok()? else {
            return None;
        };
        let metadata: serde_yaml::Mapping = serde_yaml::from_str(header).ok()?;
        let upstream = url::Url::parse(Self::catalogue_upstream(&metadata)?).ok()?;
        let host = upstream.host_str()?;
        let (owner, repo) = upstream.path().trim_matches('/').split_once('/')?;
        let repo = repo.strip_suffix(".git").unwrap_or(repo);
        let mut matches = installed.values().filter(|candidate| {
            candidate.id != skill.id
                && Self::same_skill_repo(candidate, host, owner, repo)
                && Self::source_manifest_name(candidate) == Some(name)
                && !Self::provisional_lock_import(candidate)
        });
        let alias = Self::skill_alias(matches.next()?)?;
        matches.next().is_none().then_some((name, alias))
    }

    pub(super) fn original_skill_manifest(dir: &Path, current: &[u8]) -> Result<Option<String>> {
        let bytes = match fs::read(dir.join(UNREWRITTEN_MANIFEST)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let saved: SkillReferenceManifest = serde_json::from_slice(&bytes)?;
        if saved.rendered_hash != Self::skill_manifest_hash(current) {
            return Err(anyhow!("The rewritten SKILL.md has local changes"));
        }
        Ok(Some(saved.original))
    }

    fn refresh_skill_reference_manifest(
        ssot: &Path,
        skill: &InstalledSkill,
        aliases: &HashMap<&str, Option<&str>>,
        installed: &IndexMap<String, InstalledSkill>,
    ) -> Result<()> {
        let Some(repo) = &skill.repo_name else {
            return Ok(());
        };
        if Self::saved_skill_doc_path(skill).is_none() {
            return Ok(());
        }

        let directory = Self::require_valid_directory(&skill.directory)?;
        let source = ssot.join(&directory);
        let current = fs::read_to_string(source.join("SKILL.md"))?;
        let saved = Self::original_skill_manifest(&source, current.as_bytes())?;
        let original = saved.as_ref().unwrap_or(&current);
        let catalogue_target = Self::catalogue_target(original, skill, installed);
        if saved.is_none() && aliases.is_empty() && catalogue_target.is_none() {
            return Ok(());
        }
        let rendered =
            Self::rewrite_repo_skill_references(original, repo, aliases, catalogue_target)?;
        if current == rendered {
            return Ok(());
        }

        let mut deployments = Vec::new();
        for app in skill
            .apps
            .enabled_apps()
            .into_iter()
            .filter(|app| *app != AppType::ClaudeDesktop)
        {
            let destination = Self::get_distinct_app_skills_dir(ssot, &app)?.join(&directory);
            match Self::inspect_pi_skill_destination(&source, &destination, &directory, &app) {
                Ok(Some(deployment)) => deployments.push((destination, deployment, app)),
                Ok(None) => {}
                Err(error) => log::warn!("Could not refresh skill references in {app:?}: {error}"),
            }
        }

        let staging = tempfile::tempdir_in(ssot)?;
        Self::copy_dir_recursive(&source, staging.path())?;
        let saved = staging.path().join(UNREWRITTEN_MANIFEST);
        if rendered != *original {
            let record = SkillReferenceManifest {
                original: original.clone(),
                rendered_hash: Self::skill_manifest_hash(rendered.as_bytes()),
            };
            fs::write(saved, serde_json::to_vec(&record)?)?;
        } else if saved.exists() {
            fs::remove_file(saved)?;
        }
        fs::write(staging.path().join("SKILL.md"), rendered)?;
        Self::update_managed_skill_files(
            staging.path(),
            &source,
            &directory,
            &deployments,
            &[],
            || Ok(()),
        )
    }

    pub(super) fn saved_skill_doc_path(skill: &InstalledSkill) -> Option<&str> {
        Self::skill_install_doc_path(
            skill.readme_url.as_deref()?,
            skill.repo_branch.as_deref().unwrap_or("HEAD"),
        )
    }

    /// Remove the complete ref from a saved SKILL.md link, including refs with slashes.
    pub(super) fn skill_install_doc_path<'a>(url: &'a str, branch: &str) -> Option<&'a str> {
        let tail = Self::doc_url_ref_and_path(url)?;
        let path = tail.strip_prefix(branch)?.strip_prefix('/')?;
        (path == "SKILL.md" || path.ends_with("/SKILL.md")).then_some(path)
    }
}
