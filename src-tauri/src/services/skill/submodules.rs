//! Materialize Git submodules at the commits recorded by the parent repository.

use super::download::{ArchiveSymlinks, RepoArchive};
use super::submodule_config::ModuleConfig;
use super::*;
use futures::{stream, StreamExt, TryStreamExt};
use std::sync::atomic::AtomicU64;

const MAX_SUBMODULES: usize = 256;
const MAX_SUBMODULE_DEPTH: usize = 8;
const MAX_MODULES_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_TREE_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const SUBMODULE_DOWNLOAD_CONCURRENCY: usize = 8;

#[derive(Default)]
pub(super) struct SubmoduleBudget {
    downloaded: AtomicU64,
    pub(super) expanded: Mutex<u64>,
}

impl SubmoduleBudget {
    pub(super) fn charge_download(&self, bytes: u64) -> Result<()> {
        let total = self
            .downloaded
            .fetch_add(bytes, Ordering::Relaxed)
            .saturating_add(bytes);
        if total > MAX_ARCHIVE_DOWNLOAD_BYTES {
            let limit_mb = (MAX_ARCHIVE_DOWNLOAD_BYTES / 1024 / 1024).to_string();
            return Err(anyhow!(format_skill_error(
                "ARCHIVE_DOWNLOAD_TOO_LARGE",
                &[("limit_mb", &limit_mb)],
                None,
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct ModuleLink {
    path: String,
    revision: String,
}

#[derive(Clone)]
struct PendingRepo {
    repo: SkillRepo,
    revision: String,
    root: PathBuf,
    depth: usize,
    ancestors: Vec<(String, String, String, String)>,
}

#[derive(Clone)]
pub(super) struct SubmoduleMount {
    root: PathBuf,
    pub(super) repo: SkillRepo,
    revision: String,
    platform: RepoPlatform,
}

#[derive(Default)]
pub(super) struct SubmoduleSources {
    pub(super) mounts: Vec<SubmoduleMount>,
    directory_aliases: HashMap<PathBuf, PathBuf>,
}

impl SubmoduleSources {
    fn original_directory(&self, source: &Path) -> Option<PathBuf> {
        let mut source = source.to_owned();
        let mut followed = HashSet::new();
        while let Some((alias, original)) = source
            .ancestors()
            .find_map(|path| self.directory_aliases.get_key_value(path))
        {
            if !followed.insert(alias) {
                return None;
            }
            source = original.join(source.strip_prefix(alias).ok()?);
        }
        Some(source)
    }
}

impl SkillService {
    pub(super) fn submodule_load_error(error: anyhow::Error) -> anyhow::Error {
        localized_submodule_error("SUBMODULE_LOAD_FAILED", error)
    }

    pub(super) async fn unpack_with_submodules(
        &self,
        repo: &SkillRepo,
        platform: RepoPlatform,
        token: Option<&str>,
        archive: RepoArchive,
        verified_sha: Option<&str>,
    ) -> Result<(tempfile::TempDir, SubmoduleSources)> {
        // Only an unverified branch fallback needs a separate revision lookup and pinned ZIP.
        let (archive, revision) = match verified_sha {
            Some(sha) => (archive, sha.to_owned()),
            None => {
                // Discard the branch ZIP but keep its transfer charged to this checkout.
                drop(archive.zip);
                let budget = archive.budget;
                let revision = self
                    .repo_branch_revision(repo, platform, &repo.branch, token)
                    .await
                    .map_err(|error| {
                        localized_submodule_error("SUBMODULE_TREE_UNAVAILABLE", error)
                    })?;
                let file = self
                    .download_commit_archive_bounded(repo, platform, &revision, token, &budget)
                    .await?;
                (RepoArchive::open(file, budget).await?, revision)
            }
        };
        let budget = Arc::clone(&archive.budget);
        let (snapshot, links) = tokio::task::spawn_blocking(move || archive.extract()).await??;
        let snapshot = Arc::new(snapshot);
        let sources = self
            .materialize_submodules(repo, &revision, &snapshot, budget, links)
            .await?;
        let snapshot = Arc::try_unwrap(snapshot)
            .map_err(|_| anyhow!("Submodule extraction is still active"))?;
        Ok((snapshot, sources))
    }

    async fn materialize_submodules(
        &self,
        repo: &SkillRepo,
        revision: &str,
        snapshot: &Arc<tempfile::TempDir>,
        budget: Arc<SubmoduleBudget>,
        root_links: ArchiveSymlinks,
    ) -> Result<SubmoduleSources> {
        let configured_hosts: HashSet<String> = self
            .repo_token_list()
            .map(|tokens| tokens.hosts.into_iter().collect())
            .unwrap_or_default();
        let mut pending = vec![(
            PendingRepo {
                repo: repo.clone(),
                revision: revision.to_owned(),
                root: snapshot.path().to_path_buf(),
                depth: 0,
                ancestors: vec![Self::module_identity(repo, revision)],
            },
            root_links,
        )];
        let mut deferred = Vec::new();
        let mut total_modules = 0;
        let mut sources = SubmoduleSources::default();

        while let Some((parent, symlinks)) = pending.pop() {
            let modules_file = parent.root.join(".gitmodules");
            if !modules_file.is_file() {
                deferred.push((parent.root, symlinks));
                continue;
            }
            if fs::metadata(&modules_file)?.len() > MAX_MODULES_FILE_BYTES {
                return Err(submodule_limit_error(
                    "Git submodule configuration is too large",
                ));
            }
            let config = Self::parse_submodule_config(&fs::read(&modules_file)?)
                .map_err(submodule_config_error)?;
            let epoch = self.credential_epoch.load(Ordering::SeqCst);
            let parent_token = self.repo_token(&parent.repo.host).await?;
            let platform = self
                .resolve_platform(&parent.repo.host, parent_token.as_deref(), epoch)
                .await;
            let links = self
                .repo_gitlinks(
                    &parent.repo,
                    platform,
                    &parent.revision,
                    parent_token.as_deref(),
                )
                .await
                .map_err(|error| localized_submodule_error("SUBMODULE_TREE_UNAVAILABLE", error))?;
            if parent.depth >= MAX_SUBMODULE_DEPTH && !links.is_empty() {
                return Err(submodule_limit_error(
                    "Git submodule nesting exceeds the supported depth",
                ));
            }
            let plans = Self::plan_submodules(&parent.repo, config, links, &configured_hosts)
                .map_err(submodule_config_error)?;
            total_modules += plans.len();
            if total_modules > MAX_SUBMODULES {
                return Err(submodule_limit_error(
                    "Repository exceeds the Git submodule limit",
                ));
            }

            // A parent archive may link *to* a mount, but its link destinations
            // must not write over the gitlink or any of its pinned contents.
            let link_paths: Vec<PathBuf> = symlinks
                .iter()
                .map(|(path, _)| {
                    Ok(PathBuf::from(
                        path.strip_prefix(&parent.root)?
                            .to_string_lossy()
                            .to_lowercase(),
                    ))
                })
                .collect::<Result<_>>()?;
            let mut children = Vec::with_capacity(plans.len());
            for (path, child_repo, child_revision) in plans {
                let mount = PathBuf::from(path.to_string_lossy().to_lowercase());
                if link_paths
                    .iter()
                    .any(|link| link.starts_with(&mount) || mount.starts_with(link))
                {
                    return Err(submodule_config_error(anyhow!(
                        "Git submodule path overlaps an archive symlink"
                    )));
                }
                let identity = Self::module_identity(&child_repo, &child_revision);
                if parent.ancestors.contains(&identity) {
                    return Err(submodule_config_error(anyhow!(
                        "Git submodule cycle detected"
                    )));
                }
                let child_root = Self::prepare_submodule_destination(&parent.root, &path, &budget)?;
                let mut ancestors = parent.ancestors.clone();
                ancestors.push(identity);
                children.push(PendingRepo {
                    repo: child_repo,
                    revision: child_revision,
                    root: child_root,
                    depth: parent.depth + 1,
                    ancestors,
                });
            }

            deferred.push((parent.root, symlinks));
            let downloaded: Vec<_> = stream::iter(children)
                .map(|child| {
                    let budget = Arc::clone(&budget);
                    async move {
                        let epoch = self.credential_epoch.load(Ordering::SeqCst);
                        let token = self.repo_token(&child.repo.host).await?;
                        let platform = self
                            .resolve_platform(&child.repo.host, token.as_deref(), epoch)
                            .await;
                        let url = Self::build_commit_archive_url(
                            &child.repo,
                            platform,
                            &child.revision,
                            token.is_some(),
                        )?;
                        let file = self
                            .download_archive_file(&child.repo, &url, token.as_deref(), &budget)
                            .await?;
                        // Keep the parent alive if the async download is cancelled during extraction.
                        let snapshot = Arc::clone(snapshot);
                        let dest = child.root.clone();
                        let links = tokio::task::spawn_blocking(move || {
                            let _snapshot = snapshot;
                            Self::extract_repo_entries_with_budget(
                                Self::open_downloaded_archive(file)?,
                                &dest,
                                &mut budget.expanded.lock_recover(),
                            )
                        })
                        .await??;
                        Ok::<_, anyhow::Error>((child, links))
                    }
                })
                .buffer_unordered(SUBMODULE_DOWNLOAD_CONCURRENCY)
                .try_collect()
                .await?;
            for (child, links) in downloaded {
                sources.mounts.push(SubmoduleMount {
                    root: child.root.clone(),
                    repo: child.repo.clone(),
                    revision: child.revision.clone(),
                    platform: self.known_platform(&child.repo.host),
                });
                pending.push((child, links));
            }
        }
        // Parents enter the queue before their descendants. Finish child links first
        // so a parent copying a directory also sees its fully materialized contents.
        let snapshot = Arc::clone(snapshot);
        tokio::task::spawn_blocking(move || {
            let _snapshot = snapshot;
            let mut expanded = budget.expanded.lock_recover();
            for (root, links) in deferred.into_iter().rev() {
                if !links.is_empty() {
                    Self::resolve_archive_links(
                        &root,
                        &links,
                        &mut expanded,
                        &mut |alias, target| {
                            sources
                                .directory_aliases
                                .insert(root.join(alias), root.join(target));
                        },
                    )?;
                }
            }
            Ok::<_, anyhow::Error>(sources)
        })
        .await?
    }

    pub(super) fn submodule_doc_url(source: &Path, sources: &SubmoduleSources) -> Option<String> {
        if sources.mounts.is_empty() {
            return None;
        }
        let source = sources.original_directory(source)?;
        let mount = sources
            .mounts
            .iter()
            .filter(|mount| source.starts_with(&mount.root))
            .max_by_key(|mount| mount.root.components().count())?;
        let relative = source.strip_prefix(&mount.root).ok()?;
        let mut url = url::Url::parse(&format!("https://{}/", mount.repo.host)).ok()?;
        {
            let mut parts = url.path_segments_mut().ok()?;
            parts.extend(mount.repo.owner.split('/'));
            parts.push(&mount.repo.name);
            if mount.repo.is_github() {
                parts.push("blob");
            } else if mount.platform == RepoPlatform::Gitea {
                parts.extend(["src", "commit"]);
            } else {
                parts.extend(["-", "blob"]);
            }
            parts.push(&mount.revision);
            for component in relative.components() {
                let Component::Normal(name) = component else {
                    return None;
                };
                parts.push(name.to_str()?);
            }
            parts.push("SKILL.md");
        }
        Some(url.into())
    }

    /// Reuse a discovered pinned document when installation adopts an existing directory.
    pub(super) fn pinned_discovery_doc_url(
        &self,
        parent: &SkillRepo,
        candidate: Option<&str>,
    ) -> Option<String> {
        let url = url::Url::parse(candidate?).ok()?;
        if url.query().is_some() || url.fragment().is_some() {
            return None;
        }
        let doc = self.https_doc_path(&url, |doc| doc.pinned_revision().is_some())?;
        let repository = doc.repository_url(&url);
        Self::validate_repo(parent).ok()?;
        let hosts = self
            .repo_token_list()
            .map(|list| list.hosts.into_iter().collect())
            .unwrap_or_default();
        Self::resolve_submodule_repo(parent, &repository, &hosts).ok()?;
        Some(url.into())
    }

    pub(super) fn apply_submodule_doc_urls(
        root: &Path,
        skills: &mut [DiscoverableSkill],
        sources: &SubmoduleSources,
    ) {
        for skill in skills {
            if Self::is_repo_root_skill(skill) {
                continue;
            }
            if let Some(url) = Self::submodule_doc_url(&root.join(&skill.directory), sources) {
                skill.readme_url = Some(url);
            }
        }
    }

    fn module_identity(repo: &SkillRepo, revision: &str) -> (String, String, String, String) {
        (
            repo.host.clone(),
            repo.owner.clone(),
            repo.name.clone(),
            revision.to_owned(),
        )
    }

    fn plan_submodules(
        parent: &SkillRepo,
        configs: Vec<ModuleConfig>,
        links: Vec<ModuleLink>,
        configured_hosts: &HashSet<String>,
    ) -> Result<Vec<(PathBuf, SkillRepo, String)>> {
        if links.len() > MAX_SUBMODULES {
            return Err(submodule_limit_error(
                "Repository exceeds the Git submodule limit",
            ));
        }
        let gitlink_paths: HashSet<_> = links.iter().map(|link| link.path.as_str()).collect();
        let mut by_path = HashMap::new();
        for config in configs {
            if gitlink_paths.contains(config.path.as_str())
                && by_path.insert(config.path, config.url).is_some()
            {
                return Err(anyhow!("Duplicate Git submodule path"));
            }
        }
        let mut plans = Vec::new();
        let mut paths: Vec<String> = Vec::new();
        for link in links {
            if !Self::valid_git_object_id(&link.revision) {
                return Err(anyhow!("Invalid Git submodule revision"));
            }
            let path = Self::safe_submodule_path(&link.path)?;
            let folded = link.path.to_lowercase();
            if paths.iter().any(|old| {
                old == &folded
                    || folded.starts_with(&format!("{old}/"))
                    || old.starts_with(&format!("{folded}/"))
            }) {
                return Err(anyhow!("Git submodule paths overlap"));
            }
            paths.push(folded);
            let url = by_path
                .remove(&link.path)
                .ok_or_else(|| anyhow!("Git submodule has no URL in .gitmodules"))?;
            let child = Self::resolve_submodule_repo(parent, &url, configured_hosts)?;
            plans.push((path, child, link.revision));
        }
        Ok(plans)
    }

    fn safe_submodule_path(raw: &str) -> Result<PathBuf> {
        if raw.len() > 4096
            || raw.contains('\\')
            || raw.chars().any(char::is_control)
            || raw.split('/').count() > 64
            || raw
                .split('/')
                .any(|part| part.len() > 255 || part.eq_ignore_ascii_case(".git"))
        {
            return Err(anyhow!("Invalid Git submodule path"));
        }
        let path = Self::sanitize_skill_source_path(raw)
            .ok_or_else(|| anyhow!("Invalid Git submodule path"))?;
        if path.to_string_lossy().replace('\\', "/") != raw {
            return Err(anyhow!("Invalid Git submodule path"));
        }
        Ok(path)
    }

    fn prepare_submodule_destination(
        root: &Path,
        relative: &Path,
        budget: &SubmoduleBudget,
    ) -> Result<PathBuf> {
        let mut dest = root.to_path_buf();
        for component in relative.components() {
            let Component::Normal(name) = component else {
                return Err(submodule_config_error(anyhow!(
                    "Invalid Git submodule path"
                )));
            };
            dest.push(name);
            match fs::symlink_metadata(&dest) {
                Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                    return Err(submodule_config_error(anyhow!(
                        "Unsafe Git submodule destination"
                    )));
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    let mut expanded = budget.expanded.lock_recover();
                    Self::charge_archive_budget(&mut expanded, DIRECTORY_BUDGET_COST)?;
                    fs::create_dir(&dest)?;
                }
                Err(error) => return Err(error.into()),
            }
        }
        if fs::read_dir(&dest)?.next().is_some() {
            return Err(submodule_config_error(anyhow!(
                "Git submodule destination is not empty"
            )));
        }
        Ok(dest)
    }

    fn resolve_submodule_repo(
        parent: &SkillRepo,
        raw: &str,
        configured_hosts: &HashSet<String>,
    ) -> Result<SkillRepo> {
        if raw.contains('\\') || raw.contains('?') || raw.contains('#') {
            return Err(anyhow!("Unsupported Git submodule URL"));
        }
        let url = if raw.starts_with("../") || raw.starts_with("./") {
            let base = format!("https://{}/{}/{}/", parent.host, parent.owner, parent.name);
            url::Url::parse(&base)?.join(raw)?
        } else if let Some(rest) = raw.strip_prefix("git@") {
            let (host, path) = rest
                .split_once(':')
                .ok_or_else(|| anyhow!("Invalid Git URL"))?;
            let mut target = url::Url::parse(&format!("https://{host}/{path}"))?;
            let parent_origin = url::Url::parse(&format!("https://{}", parent.host))?;
            if target.username().is_empty()
                && target.password().is_none()
                && target.host_str() == parent_origin.host_str()
            {
                target
                    .set_port(parent_origin.port())
                    .map_err(|_| anyhow!("Invalid Git URL"))?;
            }
            target
        } else {
            let parsed = url::Url::parse(raw).map_err(|_| anyhow!("Invalid Git URL"))?;
            if parsed.scheme() == "ssh" && parsed.username() == "git" && parsed.password().is_none()
            {
                let hostname = parsed
                    .host_str()
                    .ok_or_else(|| anyhow!("Invalid Git URL"))?;
                let parent_origin = url::Url::parse(&format!("https://{}", parent.host))?;
                let target_host = if parent_origin.host_str() == Some(hostname) {
                    parent.host.as_str()
                } else {
                    hostname
                };
                url::Url::parse(&format!("https://{target_host}{}", parsed.path()))?
            } else {
                parsed
            }
        };
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(anyhow!("Unsupported Git submodule URL"));
        }
        let host = match url.port() {
            Some(port) => format!("{}:{port}", url.host_str().unwrap_or_default()),
            None => url.host_str().unwrap_or_default().to_owned(),
        };
        if host != parent.host
            && host != GITHUB_HOST
            && host != "gitlab.com"
            && !configured_hosts.contains(&host)
        {
            return Err(anyhow!(format_skill_error(
                "SUBMODULE_HOST_UNCONFIGURED",
                &[("host", &host)],
                None,
            )));
        }
        let mut segments: Vec<&str> = url
            .path_segments()
            .ok_or_else(|| anyhow!("Invalid Git URL"))?
            .collect();
        while segments.last() == Some(&"") {
            segments.pop();
        }
        let name = segments.pop().ok_or_else(|| anyhow!("Invalid Git URL"))?;
        let name = name.strip_suffix(".git").unwrap_or(name).to_owned();
        let child = SkillRepo {
            host,
            owner: segments.join("/"),
            name,
            branch: "main".to_owned(),
            enabled: true,
        };
        Self::validate_repo(&child)?;
        Ok(child)
    }

    pub(super) fn valid_git_object_id(value: &str) -> bool {
        matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
    }

    fn repo_api_url(repo: &SkillRepo, platform: RepoPlatform, tail: &[&str]) -> Result<url::Url> {
        Self::validate_repo(repo)?;
        let origin = if repo.is_github() {
            "https://api.github.com".to_owned()
        } else {
            format!("https://{}", repo.host)
        };
        let mut url = url::Url::parse(&origin)?;
        {
            let mut parts = url
                .path_segments_mut()
                .map_err(|_| anyhow!("Invalid repository host"))?;
            if repo.is_github() {
                parts.extend(["repos", &repo.owner, &repo.name]);
            } else if platform == RepoPlatform::Gitea {
                if repo.owner.contains('/') {
                    return Err(anyhow!("Invalid Gitea repository owner"));
                }
                parts.extend(["api", "v1", "repos", &repo.owner, &repo.name]);
            } else {
                parts.extend([
                    "api",
                    "v4",
                    "projects",
                    &format!("{}/{}", repo.owner, repo.name),
                ]);
            }
            parts.extend(tail.iter().copied());
        }
        Ok(url)
    }

    async fn repo_branch_revision(
        &self,
        repo: &SkillRepo,
        platform: RepoPlatform,
        branch: &str,
        token: Option<&str>,
    ) -> Result<String> {
        let tail = if platform == RepoPlatform::GitLab && !repo.is_github() {
            vec!["repository", "branches", branch]
        } else {
            vec!["branches", branch]
        };
        let url = Self::repo_api_url(repo, platform, &tail)?;
        let json = self.submodule_api_json(repo, url, token).await?;
        let id = json
            .pointer("/commit/sha")
            .or_else(|| json.pointer("/commit/id"))
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| anyhow!("Repository branch has no commit ID"))?;
        if !Self::valid_git_object_id(id) {
            return Err(anyhow!("Invalid repository commit ID"));
        }
        Ok(id.to_owned())
    }

    async fn repo_gitlinks(
        &self,
        repo: &SkillRepo,
        platform: RepoPlatform,
        revision: &str,
        token: Option<&str>,
    ) -> Result<Vec<ModuleLink>> {
        let mut links = Vec::new();
        let mut seen_entries = 0usize;
        let mut seen_paths = HashSet::new();
        for page in 1..=301 {
            let gitlab = platform == RepoPlatform::GitLab && !repo.is_github();
            let tail = if gitlab {
                vec!["repository", "tree"]
            } else {
                vec!["git", "trees", revision]
            };
            let mut url = Self::repo_api_url(repo, platform, &tail)?;
            {
                let mut query = url.query_pairs_mut();
                query.append_pair("recursive", if gitlab { "true" } else { "1" });
                if gitlab {
                    query.append_pair("ref", revision);
                }
                if !repo.is_github() {
                    query.append_pair("per_page", if gitlab { "100" } else { "1000" });
                    query.append_pair("page", &page.to_string());
                }
            }
            let json = self.submodule_api_json(repo, url, token).await?;
            let entries = if gitlab {
                json.as_array()
            } else {
                json.get("tree").and_then(serde_json::Value::as_array)
            }
            .ok_or_else(|| anyhow!("Invalid repository tree response"))?;
            seen_entries += entries.len();
            if seen_entries > MAX_ARCHIVE_ENTRIES {
                return Err(submodule_limit_error(
                    "Repository tree has too many entries",
                ));
            }
            for entry in entries {
                let path = entry
                    .get("path")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| anyhow!("Repository tree entry has no path"))?;
                if !seen_paths.insert(path.to_owned()) {
                    return Err(anyhow!("Repository tree contains duplicate entries"));
                }
                let kind = entry.get("type").and_then(serde_json::Value::as_str);
                let mode = entry.get("mode").and_then(serde_json::Value::as_str);
                if kind != Some("commit") && mode != Some("160000") {
                    continue;
                }
                let id = entry
                    .get("sha")
                    .or_else(|| entry.get("id"))
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| anyhow!("Gitlink has no commit ID"))?;
                links.push(ModuleLink {
                    path: path.to_owned(),
                    revision: id.to_owned(),
                });
            }
            if repo.is_github() {
                if json.get("truncated").and_then(serde_json::Value::as_bool) == Some(true) {
                    return Err(anyhow!("Repository tree is truncated"));
                }
                return Ok(links);
            }
            if !gitlab {
                if let Some(total) = json.get("total_count").and_then(serde_json::Value::as_u64) {
                    if seen_entries as u64 >= total {
                        return Ok(links);
                    }
                    if entries.is_empty() {
                        return Err(anyhow!("Repository tree is incomplete"));
                    }
                    continue;
                }
                if json.get("truncated").and_then(serde_json::Value::as_bool) == Some(true) {
                    if entries.is_empty() {
                        return Err(anyhow!("Repository tree is incomplete"));
                    }
                    continue;
                }
            }
            let page_size = if gitlab { 100 } else { 1000 };
            if entries.len() < page_size {
                return Ok(links);
            }
        }
        Err(submodule_limit_error(
            "Repository tree exceeds the page limit",
        ))
    }

    async fn submodule_api_json(
        &self,
        repo: &SkillRepo,
        url: url::Url,
        token: Option<&str>,
    ) -> Result<serde_json::Value> {
        #[cfg(test)]
        if let Some(responses) = &self.submodule_http_fixture {
            let bytes = responses
                .get(url.as_str())
                .ok_or_else(|| anyhow!("Missing API fixture: {url}"))?;
            return serde_json::from_slice(bytes).context("Invalid Git repository API response");
        }
        let mut request = Self::http_client(token.is_some())?
            .get(url)
            .header(reqwest::header::USER_AGENT, SKILL_DOWNLOAD_USER_AGENT);
        if let Some(token) = token {
            request = Self::with_bearer(request, token)?;
        }
        let mut response = timeout(DOWNLOAD_STALL_TIMEOUT, request.send())
            .await
            .map_err(|_| Self::download_stalled_error(repo))??;
        if !response.status().is_success() {
            let status = response.status().as_u16().to_string();
            return Err(anyhow!(format_skill_error(
                "DOWNLOAD_FAILED",
                &[("status", &status)],
                Some(Self::download_failure_hint(
                    &status,
                    token.is_some(),
                    repo.is_github()
                )),
            )));
        }
        let mut body = Vec::new();
        while let Some(chunk) = timeout(DOWNLOAD_STALL_TIMEOUT, response.chunk())
            .await
            .map_err(|_| Self::download_stalled_error(repo))??
        {
            if body.len().saturating_add(chunk.len()) > MAX_TREE_RESPONSE_BYTES {
                return Err(submodule_limit_error(
                    "Git repository API response is too large",
                ));
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&body).context("Invalid Git repository API response")
    }
}

fn localized_submodule_error(code: &str, error: anyhow::Error) -> anyhow::Error {
    if serde_json::from_str::<serde_json::Value>(&error.to_string())
        .is_ok_and(|value| value["code"].is_string() && value["context"].is_object())
    {
        return error;
    }
    log::warn!("Git submodule load failed: {error:#}");
    anyhow!(format_skill_error(code, &[], None))
}

fn submodule_config_error(error: anyhow::Error) -> anyhow::Error {
    localized_submodule_error("SUBMODULE_CONFIG_INVALID", error)
}

fn submodule_limit_error(detail: &'static str) -> anyhow::Error {
    localized_submodule_error("SUBMODULE_LIMIT_EXCEEDED", anyhow!(detail))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const PARENT_SHA: &str = "1111111111111111111111111111111111111111";
    const CHILD_SHA: &str = "2222222222222222222222222222222222222222";
    const HELPER_SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn advertised_main(sha: &str) -> Vec<u8> {
        let line = format!("{sha} refs/heads/main\n");
        format!("{:04x}{line}0000", line.len() + 4).into_bytes()
    }

    fn repo() -> SkillRepo {
        SkillRepo {
            host: GITHUB_HOST.to_owned(),
            owner: "example".to_owned(),
            name: "catalog".to_owned(),
            branch: "main".to_owned(),
            enabled: true,
        }
    }

    fn archive(files: &[(&str, &str)], dirs: &[&str]) -> Vec<u8> {
        archive_with_links(files, dirs, &[])
    }

    fn archive_with_links(
        files: &[(&str, &str)],
        dirs: &[&str],
        links: &[(&str, &str)],
    ) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        for dir in dirs {
            writer.add_directory(*dir, options).unwrap();
        }
        for (name, content) in files {
            writer.start_file(*name, options).unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        for (path, target) in links {
            writer.add_symlink(*path, *target, options).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn submodule_discovery_materializes_the_pinned_skill() {
        let test_home = crate::test_support::TestHome::new();
        let modules = "[submodule \"skills/child\"]\n path = skills/child\n url = ../child.git\n";
        let parent = archive_with_links(
            &[
                ("catalog/.gitmodules", modules),
                ("catalog/docs/template.md", "# Shared template"),
            ],
            &["catalog/skills/child/"],
            &[
                ("catalog/shortcuts/tool", "../skills/child"),
                ("catalog/shortcuts/guide", "tool/scripts/manual"),
                ("catalog/skills/alias", "base"),
                ("catalog/skills/base/SKILL.md", "../../docs/template.md"),
                ("catalog/skills/base/missing", "absent"),
                ("catalog/a/SKILL.md", "../b/SKILL.md"),
                ("catalog/b/SKILL.md", "../docs/template.md"),
                ("catalog/cycle-a/SKILL.md", "../cycle-b/SKILL.md"),
                ("catalog/cycle-b/SKILL.md", "../cycle-a/SKILL.md"),
                ("catalog/skills/local/SKILL.md", "../child/local.md"),
                (
                    "catalog/skills/local/scripts/helper.txt",
                    "../../child/scripts/helper.txt",
                ),
                ("catalog/skills/local/tools", "../child/scripts"),
            ],
        );
        let child = archive_with_links(
            &[
                (
                    "child/SKILL.md",
                    "---\nname: child\ndescription: pinned\n---\n",
                ),
                ("child/scripts/check.txt", "pinned child content"),
                ("child/scripts/manual/SKILL.md", "---\nname: manual\n---\n"),
                ("child/local.md", "---\nname: local\n---\n"),
                (
                    "child/.gitmodules",
                    "[submodule \"shared\"]\n path = scripts/shared\n url = https://gitlab.com/example/helper.git\n",
                ),
            ],
            &["child/scripts/shared/"],
            &[("child/scripts/helper.txt", "shared/tool.txt")],
        );
        let helper = archive(&[("helper/tool.txt", "nested submodule content")], &[]);
        let tree = serde_json::json!({"truncated": false, "tree": [
            {"path": "skills/child", "mode": "160000", "type": "commit", "sha": CHILD_SHA}
        ]});
        let mut responses = HashMap::new();
        responses.insert(
            "https://github.com/example/catalog/archive/refs/heads/main.zip".into(),
            parent.clone(),
        );
        responses.insert(
            format!("https://github.com/example/catalog/archive/{PARENT_SHA}.zip"),
            parent,
        );
        responses.insert(
            SkillService::build_git_info_refs_url(&repo()).unwrap(),
            advertised_main(PARENT_SHA),
        );
        responses.insert(
            format!(
                "https://api.github.com/repos/example/catalog/git/trees/{PARENT_SHA}?recursive=1"
            ),
            tree.to_string().into_bytes(),
        );
        responses.insert(
            format!("https://github.com/example/child/archive/{CHILD_SHA}.zip"),
            child,
        );
        responses.insert(
            format!("https://api.github.com/repos/example/child/git/trees/{CHILD_SHA}?recursive=1"),
            serde_json::json!({"truncated":false,"tree":[{"path":"scripts/shared","mode":"160000","type":"commit","sha":HELPER_SHA}]}).to_string().into_bytes(),
        );
        responses.insert(
            format!("https://gitlab.com/api/v4/projects/example%2Fhelper/repository/archive.zip?sha={HELPER_SHA}"),
            helper,
        );

        let credentials_dir = tempfile::tempdir().unwrap();
        let (store, _) =
            crate::services::skill_repo_tokens::tests::memory_store(credentials_dir.path());
        let mut service = SkillService::new().with_repo_tokens(store);
        service.submodule_http_fixture = Some(Arc::new(responses));
        service
            .platform_cache
            .lock_recover()
            .insert("gitlab.com".into(), RepoPlatform::GitLab);
        // A v1 scan saw no children, even at this exact parent SHA.
        let path = SkillService::discovery_cache_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            serde_json::to_vec(&serde_json::json!([{
                "scan_version": 1, "host": "github.com", "owner": "example", "name": "catalog",
                "branch": "main", "resolved_branch": "main", "commit_sha": PARENT_SHA, "skills": []
            }]))
            .unwrap(),
        )
        .unwrap();
        let result = service.discover_repo(&repo()).await;
        assert!(result.failures.is_empty(), "{:?}", result.failures);
        let names: HashSet<&str> = result
            .skills
            .iter()
            .map(|skill| skill.name.as_str())
            .collect();
        assert_eq!(
            names,
            HashSet::from([
                "a",
                "skills/alias",
                "b",
                "skills/base",
                "child",
                "local",
                "manual"
            ])
        );
        let discovered = |directory: &str| {
            result
                .skills
                .iter()
                .find(|s| s.directory == directory)
                .unwrap()
        };
        let child_skill = discovered("skills/child");
        let alias_skill = discovered("shortcuts/tool");
        assert_eq!(
            child_skill.readme_url.as_deref(),
            Some(format!("https://github.com/example/child/blob/{CHILD_SHA}/SKILL.md").as_str())
        );
        assert_eq!(alias_skill.readme_url, child_skill.readme_url);
        assert_eq!(
            discovered("shortcuts/guide").readme_url.as_deref(),
            Some(
                format!(
                    "https://github.com/example/child/blob/{CHILD_SHA}/scripts/manual/SKILL.md"
                )
                .as_str()
            )
        );

        // Even a nested dependency with no SKILL.md must invalidate the catalog after restart.
        let mut restart = SkillService::new();
        restart.submodule_http_fixture = Some(Arc::new(HashMap::from([(
            SkillService::build_git_info_refs_url(&repo()).unwrap(),
            advertised_main(PARENT_SHA),
        )])));
        let (cached, _, _) = restart
            .fetch_repo_skills_cached(&repo(), true)
            .await
            .unwrap();
        assert_eq!(cached.len(), result.skills.len());
        restart.forget_platform("gitlab.com");
        assert!(restart.discovery_cache.lock_recover().is_empty());
        let after = SkillService::new();
        after.ensure_discovery_cache_loaded();
        assert!(after.discovery_cache.lock_recover().is_empty());

        let (snapshot, branch, _) = service.download_repo_bounded(&repo()).await.unwrap();
        assert_eq!(branch, "main");
        assert_eq!(
            fs::read_to_string(snapshot.path().join("a/SKILL.md")).unwrap(),
            "# Shared template"
        );
        assert!(!snapshot.path().join("cycle-a/SKILL.md").exists());
        assert!(!snapshot.path().join("cycle-b/SKILL.md").exists());
        let source =
            SkillService::resolve_skill_source_dir(snapshot.path(), &child_skill.directory)
                .unwrap();
        assert_eq!(
            fs::read_to_string(source.join("scripts/check.txt")).unwrap(),
            "pinned child content"
        );
        assert_eq!(
            fs::read_to_string(source.join("scripts/shared/tool.txt")).unwrap(),
            "nested submodule content"
        );

        let db = Arc::new(Database::memory().unwrap());
        for stale_url in [
            format!("https://github.com/example/other/blob/{CHILD_SHA}/SKILL.md"),
            format!("https://github.com/example/child/blob/{CHILD_SHA}/other/SKILL.md"),
        ] {
            let stale = DiscoverableSkill {
                readme_url: Some(stale_url),
                ..child_skill.clone()
            };
            let error = service
                .install(&db, &stale, &AppType::Claude)
                .await
                .unwrap_err();
            assert!(error.to_string().contains("SKILL_DIR_NOT_FOUND"), "{error}");
        }
        let installed_alias = service
            .install(&db, alias_skill, &AppType::Claude)
            .await
            .unwrap();
        assert_eq!(installed_alias.directory, "tool");
        assert_eq!(installed_alias.readme_url, child_skill.readme_url);
        let updated_alias = service
            .update_skill(&db, &installed_alias.id)
            .await
            .unwrap();
        assert_eq!(updated_alias.readme_url, child_skill.readme_url);
        SkillService::uninstall(&db, &installed_alias.id).unwrap();
        let local = result.skills.iter().find(|s| s.name == "local").unwrap();
        let local_install = service.install(&db, local, &AppType::Claude).await.unwrap();
        let local_dir = SkillService::get_installed_skill_dir(&local_install.directory).unwrap();
        for path in ["scripts/helper.txt", "tools/helper.txt"] {
            assert_eq!(
                fs::read_to_string(local_dir.join(path)).unwrap(),
                "nested submodule content"
            );
        }
        SkillService::uninstall(&db, &local_install.id).unwrap();
        let installed = service
            .install(&db, child_skill, &AppType::Claude)
            .await
            .unwrap();
        assert_eq!(installed.readme_url, child_skill.readme_url);
        let installed_dir = SkillService::get_installed_skill_dir(&installed.directory).unwrap();
        assert!(installed_dir.starts_with(test_home.path()));
        assert_eq!(
            fs::read_to_string(installed_dir.join("scripts/check.txt")).unwrap(),
            "pinned child content"
        );
        assert_eq!(
            fs::read_to_string(installed_dir.join("scripts/shared/tool.txt")).unwrap(),
            "nested submodule content"
        );

        let next_parent = "3333333333333333333333333333333333333333";
        let next_child = "4444444444444444444444444444444444444444";
        // GitHub treats the new spelling as the same repository.
        let updated_modules =
            modules.replace("../child.git", "https://github.com/Example/Child.git");
        let updated_parent = archive_with_links(
            &[
                ("catalog/.gitmodules", &updated_modules),
                ("catalog/skills/local/SKILL.md", "---\nname: local\n---\n"),
            ],
            &["catalog/skills/child/"],
            // The update scan sees both paths, even though discovery lists one.
            &[("catalog/vendor/child", "../skills/child")],
        );
        let updated_child = archive(
            &[
                (
                    "child/SKILL.md",
                    "---\nname: child\ndescription: updated\n---\n",
                ),
                ("child/scripts/check.txt", "updated child content"),
            ],
            &[],
        );
        let fixtures = Arc::get_mut(service.submodule_http_fixture.as_mut().unwrap()).unwrap();
        fixtures.insert(
            SkillService::build_git_info_refs_url(&repo()).unwrap(),
            advertised_main(next_parent),
        );
        fixtures.insert(
            format!("https://github.com/example/catalog/archive/{next_parent}.zip"),
            updated_parent,
        );
        fixtures.insert(format!("https://api.github.com/repos/example/catalog/git/trees/{next_parent}?recursive=1"), serde_json::json!({"truncated": false,"tree":[{"path":"skills/child","mode":"160000","type":"commit","sha":next_child}]}).to_string().into_bytes());
        fixtures.insert(
            format!("https://github.com/Example/Child/archive/{next_child}.zip"),
            updated_child,
        );

        let updates = service.check_updates_report(&db).await.unwrap();
        assert!(updates.failures.is_empty(), "{:?}", updates.failures);
        assert_eq!(updates.updates.len(), 1);
        let updated = service.update_skill(&db, &installed.id).await.unwrap();
        assert_eq!(
            updated.readme_url.as_deref(),
            Some(format!("https://github.com/Example/Child/blob/{next_child}/SKILL.md").as_str())
        );
        assert_eq!(
            fs::read_to_string(installed_dir.join("scripts/check.txt")).unwrap(),
            "updated child content"
        );
        assert!(!installed_dir.join("scripts/shared/tool.txt").exists());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn catalog_branch_starting_with_an_object_id_keeps_its_root_skill() {
        let _home = crate::test_support::TestHome::new();
        let db = Arc::new(Database::memory().unwrap());
        let fixture = tempfile::tempdir().unwrap();
        fs::write(fixture.path().join("SKILL.md"), "---\nname: root\n---\n").unwrap();
        let service = SkillService {
            repo_fixture: Some(fixture.path().to_owned()),
            ..SkillService::new()
        };
        let mut catalog = repo();
        catalog.branch = format!("{CHILD_SHA}/release");
        let root = service.discover_repo(&catalog).await.skills.remove(0);
        let installed = service.install(&db, &root, &AppType::Claude).await.unwrap();
        assert_eq!(installed.readme_url, root.readme_url);
        let child_url =
            format!("https://github.com/example/child/blob/{CHILD_SHA}/release/SKILL.md");
        assert!(
            service
                .document_source(&child_url, &catalog)
                .unwrap()
                .pinned
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn stale_submodule_selection_cannot_install_another_source() {
        let _home = crate::test_support::TestHome::new();
        let db = Arc::new(Database::memory().unwrap());
        let fixture = tempfile::tempdir().unwrap();
        let other = fixture.path().join("vendor/child");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("SKILL.md"), "---\nname: other\n---\n").unwrap();
        let service = SkillService {
            repo_fixture: Some(fixture.path().to_owned()),
            ..SkillService::new()
        };
        let current = service.discover_repo(&repo()).await.skills.remove(0);
        let mut selected = current.clone();
        selected.name = "child".into();
        // A child can even be an earlier commit of this same catalog.
        for (path, child) in [
            ("vendor/child", "child"),
            ("skills/child", "child"),
            ("vendor/child", "catalog"),
        ] {
            selected.readme_url = Some(format!(
                "https://github.com/example/{child}/blob/{CHILD_SHA}/SKILL.md"
            ));
            selected.directory = path.into();
            selected.key = format!("example/catalog:{path}");
            let error = service
                .install(&db, &selected, &AppType::Claude)
                .await
                .unwrap_err();
            assert!(error.to_string().contains("SKILL_DIR_NOT_FOUND"), "{error}");
            assert!(db.get_all_installed_skills().unwrap().is_empty());
            assert!(!SkillService::get_installed_skill_dir("child")
                .unwrap()
                .exists());
        }

        // An existing installation of the self-submodule has the same catalog key.
        let mut installed = service
            .install(&db, &current, &AppType::Claude)
            .await
            .unwrap();
        installed.readme_url = Some(format!(
            "https://github.com/example/catalog/blob/{CHILD_SHA}/vendor/child/SKILL.md"
        ));
        installed.content_hash = Some("previous".into());
        db.save_skill(&installed).unwrap();
        let report = service.check_updates_report(&db).await.unwrap();
        assert!(report.failures.is_empty());
        assert!(report.updates.is_empty());
        let error = service.update_skill(&db, &installed.id).await.unwrap_err();
        assert!(error.to_string().contains("SKILL_DIR_NOT_FOUND"), "{error}");
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn first_install_after_restart_keeps_cached_gitlab_documents_under_src_commit() {
        let home = crate::test_support::TestHome::new();
        let catalog = SkillRepo {
            host: "git.example.test".into(),
            owner: "team/child/src/commit".into(),
            name: "tools".into(),
            ..repo()
        };
        let api = "https://git.example.test/api/v4/projects/team%2Fchild%2Fsrc%2Fcommit";
        let modules = "[submodule \"helper\"]\npath = helper\nurl = ../helper.git\n";
        let parent = archive(
            &[
                ("tools/.gitmodules", modules),
                ("tools/local/SKILL.md", "---\nname: local\n---\n"),
            ],
            &[],
        );
        let child = archive(&[("helper/SKILL.md", "---\nname: helper\n---\n")], &[]);
        let tree = serde_json::json!([{"path":"helper","type":"commit","id":CHILD_SHA}]);
        let responses = Arc::new(HashMap::from([
            (
                "https://git.example.test/api/v1/version".into(),
                b"<html>Sign in</html>".to_vec(),
            ),
            (
                SkillService::build_git_info_refs_url(&catalog).unwrap(),
                advertised_main(PARENT_SHA),
            ),
            (format!("{api}%2Ftools/repository/archive.zip?sha={PARENT_SHA}"), parent),
            (
                format!("{api}%2Ftools/repository/tree?recursive=true&ref={PARENT_SHA}&per_page=100&page=1"),
                tree.to_string().into_bytes(),
            ),
            (format!("{api}%2Fhelper/repository/archive.zip?sha={CHILD_SHA}"), child),
        ]));
        let new_service = || {
            let (store, _) = crate::services::skill_repo_tokens::tests::memory_store(home.path());
            SkillService {
                submodule_http_fixture: Some(Arc::clone(&responses)),
                ..SkillService::new().with_repo_tokens(store)
            }
        };
        new_service()
            .fetch_repo_skills_cached(&catalog, false)
            .await
            .unwrap();

        let db = Arc::new(Database::memory().unwrap());
        let key = SkillService::discovery_cache_key(&catalog);
        for (directory, document) in [
            ("local", "tools/-/blob/main/local/SKILL.md".to_owned()),
            ("helper", format!("helper/-/blob/{CHILD_SHA}/SKILL.md")),
        ] {
            let service = new_service();
            service.ensure_discovery_cache_loaded();
            let skill = service.discovery_cache.lock_recover()[&key]
                .skills
                .iter()
                .find(|s| s.directory == directory)
                .unwrap()
                .clone();
            assert!(service.platform_cache.lock_recover().is_empty());
            if directory == "helper" {
                // A failed probe leaves the host unknown. The catalog can
                // still download successfully after replacing the child.
                let mut changed = new_service();
                let fixtures = Arc::make_mut(changed.submodule_http_fixture.as_mut().unwrap());
                fixtures.remove("https://git.example.test/api/v1/version");
                fixtures.insert(
                    format!("{api}%2Ftools/repository/archive.zip?sha={PARENT_SHA}"),
                    archive(&[("tools/helper/SKILL.md", "replacement")], &[]),
                );
                let error = changed
                    .install(&db, &skill, &AppType::Claude)
                    .await
                    .unwrap_err();
                assert!(error.to_string().contains("SKILL_DIR_NOT_FOUND"), "{error}");
            }
            let installed = service
                .install(&db, &skill, &AppType::Claude)
                .await
                .unwrap();
            assert_eq!(
                service.platform_cache.lock_recover().get(&catalog.host),
                Some(&RepoPlatform::GitLab)
            );
            assert_eq!(
                installed.readme_url,
                Some(format!(
                    "https://git.example.test/team/child/src/commit/{document}"
                ))
            );
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn root_skill_keeps_its_source_when_a_submodule_uses_its_alias() {
        let test_home = crate::test_support::TestHome::new();
        let modules = "[submodule \"child\"]\n path = catalog\n url = ../child.git\n";
        let parent = archive(
            &[
                ("catalog/.gitmodules", modules),
                ("catalog/SKILL.md", "---\nname: parent\n---\n"),
                ("catalog/version.txt", "parent content"),
            ],
            &["catalog/catalog/"],
        );
        let child = archive(
            &[
                ("child/SKILL.md", "---\nname: child\n---\n"),
                ("child/version.txt", "child content"),
            ],
            &[],
        );
        let mut responses = HashMap::new();
        responses.insert(
            "https://github.com/example/catalog/archive/refs/heads/main.zip".into(),
            parent.clone(),
        );
        responses.insert(
            format!("https://github.com/example/catalog/archive/{PARENT_SHA}.zip"),
            parent,
        );
        responses.insert(
            SkillService::build_git_info_refs_url(&repo()).unwrap(),
            advertised_main(PARENT_SHA),
        );
        responses.insert(
            format!(
                "https://api.github.com/repos/example/catalog/git/trees/{PARENT_SHA}?recursive=1"
            ),
            serde_json::json!({"truncated":false,"tree":[
                {"path":"catalog","mode":"160000","type":"commit","sha":CHILD_SHA}
            ]})
            .to_string()
            .into_bytes(),
        );
        responses.insert(
            format!("https://github.com/example/child/archive/{CHILD_SHA}.zip"),
            child,
        );
        let credentials_dir = tempfile::tempdir().unwrap();
        let (store, _) =
            crate::services::skill_repo_tokens::tests::memory_store(credentials_dir.path());
        let mut service = SkillService::new().with_repo_tokens(store);
        service.submodule_http_fixture = Some(Arc::new(responses));

        let discovery = service.discover_repo(&repo()).await;
        assert!(discovery.failures.is_empty(), "{:?}", discovery.failures);
        assert_eq!(discovery.skills.len(), 1);
        let skill = &discovery.skills[0];
        assert_eq!(skill.name, "parent");
        assert_eq!(skill.directory, "catalog");
        assert_eq!(
            skill.readme_url.as_deref(),
            Some("https://github.com/example/catalog/blob/main/SKILL.md")
        );

        let db = Arc::new(Database::memory().unwrap());
        let installed = service.install(&db, skill, &AppType::Claude).await.unwrap();
        let child = DiscoverableSkill {
            name: "child".into(),
            readme_url: Some(format!(
                "https://github.com/example/child/blob/{CHILD_SHA}/SKILL.md"
            )),
            ..skill.clone()
        };
        let conflict = service
            .install(&db, &child, &AppType::Gemini)
            .await
            .unwrap_err();
        assert!(conflict.to_string().contains("SKILL_DIRECTORY_CONFLICT"));
        // A search result has only a homepage until its download finishes.
        // Check the second install guard with the child that download resolved.
        let search_child = DiscoverableSkill {
            key: "example/catalog/catalog".into(),
            readme_url: Some("https://github.com/example/catalog".into()),
            ..child.clone()
        };
        let conflict = service
            .install(&db, &search_child, &AppType::Gemini)
            .await
            .unwrap_err();
        assert!(conflict.to_string().contains("SKILL_DIRECTORY_CONFLICT"));
        let source = service
            .document_source(child.readme_url.as_deref().unwrap(), &repo())
            .unwrap();
        {
            let _guard = skill_state_write_guard();
            let conflict = service
                .reuse_existing_install(
                    &db,
                    &search_child,
                    Some(&source),
                    "catalog",
                    &AppType::Gemini,
                )
                .unwrap_err();
            assert!(conflict.to_string().contains("SKILL_DIRECTORY_CONFLICT"));
        }
        assert!(
            !db.get_installed_skill(&installed.id)
                .unwrap()
                .unwrap()
                .apps
                .gemini
        );
        let installed_dir = SkillService::get_installed_skill_dir(&installed.directory).unwrap();
        assert!(installed_dir.starts_with(test_home.path()));
        assert_eq!(
            fs::read_to_string(installed_dir.join("version.txt")).unwrap(),
            "parent content"
        );
        assert_eq!(
            fs::read_to_string(installed_dir.join("catalog/version.txt")).unwrap(),
            "child content"
        );
        let report = service.check_updates_report(&db).await.unwrap();
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert!(report.updates.is_empty(), "{:?}", report.updates);
        let updated = service.update_skill(&db, &installed.id).await.unwrap();
        assert_eq!(updated.readme_url, skill.readme_url);
        assert_eq!(
            fs::read_to_string(installed_dir.join("version.txt")).unwrap(),
            "parent content"
        );

        SkillService::uninstall(&db, &installed.id).unwrap();
        let search_result = DiscoverableSkill {
            key: "example/catalog/catalog".into(),
            readme_url: Some("https://github.com/example/catalog".into()),
            ..skill.clone()
        };
        let installed = service
            .install(&db, &search_result, &AppType::Claude)
            .await
            .unwrap();
        assert_eq!(
            fs::read_to_string(installed_dir.join("version.txt")).unwrap(),
            "parent content"
        );
        assert_eq!(installed.readme_url, skill.readme_url);
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn skills_sh_children_under_a_root_skill_keep_their_sources_during_updates() {
        let _home = crate::test_support::TestHome::new();
        let catalog = repo();
        let snapshot = |parent_sha: &str, child_sha: &str, version: &str| {
            let parent = archive(
                &[
                    ("catalog/SKILL.md", "---\nname: parent\n---\n"),
                    ("catalog/version.txt", "parent"),
                    ("catalog/plain/SKILL.md", "---\nname: plain\n---\n"),
                    ("catalog/plain/version.txt", version),
                    (
                        "catalog/.gitmodules",
                        "[submodule \"child\"]\npath = catalog\nurl = ../child.git\n",
                    ),
                ],
                &[],
            );
            let child = archive(
                &[
                    ("child/SKILL.md", "---\nname: child\n---\n"),
                    ("child/version.txt", version),
                    ("child/nested/SKILL.md", "---\nname: nested\n---\n"),
                    ("child/nested/version.txt", version),
                ],
                &[],
            );
            let tree = serde_json::json!({"truncated": false, "tree": [
                {"path": "catalog", "type": "commit", "sha": child_sha}
            ]});
            Arc::new(HashMap::from([
                (SkillService::build_git_info_refs_url(&catalog).unwrap(), advertised_main(parent_sha)),
                (format!("https://github.com/example/catalog/archive/{parent_sha}.zip"), parent),
                (format!("https://api.github.com/repos/example/catalog/git/trees/{parent_sha}?recursive=1"), tree.to_string().into_bytes()),
                (format!("https://github.com/example/child/archive/{child_sha}.zip"), child),
            ]))
        };
        let credentials_dir = tempfile::tempdir().unwrap();
        let (store, _) =
            crate::services::skill_repo_tokens::tests::memory_store(credentials_dir.path());
        let mut service = SkillService::new().with_repo_tokens(store);
        service.submodule_http_fixture = Some(snapshot(PARENT_SHA, CHILD_SHA, "first"));
        let discovery = service.discover_repo(&catalog).await;
        assert!(discovery.failures.is_empty(), "{:?}", discovery.failures);
        assert_eq!(discovery.skills.len(), 1);
        assert_eq!(discovery.skills[0].name, "parent");

        let db = Arc::new(Database::memory().unwrap());
        let mut installed = Vec::new();
        for (directory, name) in [
            ("catalog", "child"),
            ("nested", "nested"),
            ("plain", "plain"),
        ] {
            let search_result = DiscoverableSkill {
                key: format!("example/catalog/{directory}"),
                name: name.into(),
                directory: directory.into(),
                readme_url: Some(SkillService::skills_sh_repo_homepage("example", "catalog")),
                ..discovery.skills[0].clone()
            };
            let item = service
                .install(&db, &search_result, &AppType::Claude)
                .await
                .unwrap();
            let dir = SkillService::get_installed_skill_dir(&item.directory).unwrap();
            assert_eq!(
                fs::read_to_string(dir.join("version.txt")).unwrap(),
                "first"
            );
            installed.push((item, dir));
        }
        let report = service.check_updates_report(&db).await.unwrap();
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert!(report.updates.is_empty(), "{:?}", report.updates);

        let next_parent = "3333333333333333333333333333333333333333";
        service.submodule_http_fixture = Some(snapshot(next_parent, HELPER_SHA, "second"));
        let report = service.check_updates_report(&db).await.unwrap();
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert_eq!(report.updates.len(), installed.len());
        for (item, dir) in installed {
            let updated = service.update_skill(&db, &item.id).await.unwrap();
            assert_eq!(
                fs::read_to_string(dir.join("version.txt")).unwrap(),
                "second"
            );
            assert_eq!(updated.name, item.name);
            assert_eq!(
                updated.readme_url,
                item.readme_url
                    .map(|url| url.replace(CHILD_SHA, HELPER_SHA))
            );
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn removed_child_named_after_repository_requires_metadata_to_move_to_root() {
        let _home = crate::test_support::TestHome::new();
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path();
        fs::write(root.join("SKILL.md"), "---\nname: parent\n---\n").unwrap();
        fs::write(root.join("version.txt"), "parent").unwrap();
        let child = root.join("catalog");
        fs::create_dir(&child).unwrap();
        fs::write(child.join("SKILL.md"), "---\nname: child\n---\n").unwrap();
        fs::write(child.join("version.txt"), "child").unwrap();
        let service = SkillService {
            repo_fixture: Some(root.to_owned()),
            ..SkillService::new()
        };
        let repo = repo();
        let discovery = service.discover_repo(&repo).await;
        let selected = DiscoverableSkill {
            name: "child".into(),
            readme_url: Some(SkillService::skills_sh_repo_homepage(
                &repo.owner,
                &repo.name,
            )),
            ..discovery.skills[0].clone()
        };
        let db = Arc::new(Database::memory().unwrap());
        let item = service
            .install(&db, &selected, &AppType::Claude)
            .await
            .unwrap();
        let dir = SkillService::get_installed_skill_dir(&item.directory).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("version.txt")).unwrap(),
            "child"
        );
        fs::remove_dir_all(&child).unwrap();
        let oversized = format!(
            "---\nname: child\n#{}\n---\n",
            "x".repeat(MAX_SKILL_MD_BYTES as usize)
        );
        for unrelated in [
            "---\nname: catalog\n---\n",
            "# Root without a metadata name",
            &oversized,
        ] {
            fs::write(root.join("SKILL.md"), unrelated).unwrap();
            let report = service.check_updates_report(&db).await.unwrap();
            assert!(report.failures.is_empty(), "{:?}", report.failures);
            assert!(report.updates.is_empty(), "{:?}", report.updates);
            let error = service.update_skill(&db, &item.id).await.unwrap_err();
            assert!(error.to_string().contains("SKILL_DIR_NOT_FOUND"), "{error}");
            assert_eq!(
                fs::read_to_string(dir.join("version.txt")).unwrap(),
                "child"
            );
        }
        fs::write(root.join("SKILL.md"), "---\nname: child\n---\n").unwrap();
        let report = service.check_updates_report(&db).await.unwrap();
        assert_eq!(report.updates.len(), 1);
        let moved = service.update_skill(&db, &item.id).await.unwrap();
        assert_eq!(moved.readme_url, discovery.skills[0].readme_url);
        assert_eq!(
            fs::read_to_string(dir.join("version.txt")).unwrap(),
            "parent"
        );
    }

    #[test]
    fn skills_sh_homepage_preserves_the_selected_child_and_explicit_paths() {
        let root = tempfile::tempdir().unwrap();
        let child = root.path().join("catalog");
        fs::create_dir(&child).unwrap();
        let root_doc = root.path().join("SKILL.md");
        fs::write(&root_doc, "---\nname: catalog\n---\n").unwrap();
        fs::write(child.join("SKILL.md"), "---\nname: child\n---\n").unwrap();
        let mut skill = DiscoverableSkill {
            key: "example/catalog/catalog".into(),
            name: "child".into(),
            description: String::new(),
            directory: "catalog".into(),
            readme_url: Some("https://github.com/example/catalog".into()),
            repo_owner: "example".into(),
            repo_name: "catalog".into(),
            repo_branch: "main".into(),
            repo_host: GITHUB_HOST.into(),
        };
        let resolve = |skill: &DiscoverableSkill| {
            SkillService::resolve_discoverable_skill_source_dir(root.path(), skill).unwrap()
        };
        assert_eq!(resolve(&skill), child);
        skill.name = "Catalog Skill".into();
        assert_eq!(resolve(&skill), root.path());
        skill.name = "catalog".into();
        assert_eq!(resolve(&skill), root.path());
        fs::write(child.join("SKILL.md"), "---\nname: catalog\n---\n").unwrap();
        assert_eq!(resolve(&skill), child);
        fs::write(child.join("SKILL.md"), "---\nname: child\n---\n").unwrap();
        skill.directory = "skills/nested".into();
        let nested = root.path().join(&skill.directory);
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("SKILL.md"), "---\nname: nested\n---\n").unwrap();
        assert_eq!(resolve(&skill), nested);
    }

    #[test]
    fn root_source_identification_does_not_misclassify_a_child_root() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("SKILL.md"), "parent").unwrap();
        fs::create_dir(root.path().join("catalog")).unwrap();
        fs::write(root.path().join("catalog/SKILL.md"), "child").unwrap();
        let mut skill = DiscoverableSkill {
            key: "example/catalog:catalog".into(),
            name: "child".into(),
            description: String::new(),
            directory: "catalog".into(),
            readme_url: Some(format!(
                "https://github.com/example/child/blob/{CHILD_SHA}/SKILL.md"
            )),
            repo_host: GITHUB_HOST.into(),
            repo_owner: "example".into(),
            repo_name: "catalog".into(),
            repo_branch: "feature/nested".into(),
        };
        assert_eq!(
            SkillService::resolve_discoverable_skill_source_dir(root.path(), &skill),
            Some(root.path().join("catalog"))
        );
        skill.readme_url =
            Some("https://github.com/example/catalog/blob/feature/nested/SKILL.md".into());
        assert_eq!(
            SkillService::resolve_discoverable_skill_source_dir(root.path(), &skill),
            Some(root.path().to_path_buf())
        );
    }

    #[tokio::test]
    async fn parent_symlink_destinations_cannot_overlap_a_pinned_mount() {
        let home = tempfile::tempdir().unwrap();
        let (store, _) = crate::services::skill_repo_tokens::tests::memory_store(home.path());
        let mut service = SkillService::new().with_repo_tokens(store);
        let tree_url = format!(
            "https://api.github.com/repos/example/catalog/git/trees/{PARENT_SHA}?recursive=1"
        );
        let tree = serde_json::to_vec(&serde_json::json!({"truncated": false, "tree": [
            {"path":"tools/child", "mode":"160000", "type":"commit", "sha": CHILD_SHA}
        ]}))
        .unwrap();
        let modules = "[submodule \"child\"]\npath = tools/child\nurl = ../child.git\n";
        for path in [
            "catalog/tools",
            "catalog/tools/child",
            "catalog/tools/child/script",
        ] {
            let parent = archive_with_links(
                &[("catalog/.gitmodules", modules)],
                &[],
                &[(path, ".gitmodules")],
            );
            service.submodule_http_fixture = Some(Arc::new(HashMap::from([
                (
                    SkillService::build_git_info_refs_url(&repo()).unwrap(),
                    advertised_main(PARENT_SHA),
                ),
                (
                    format!("https://github.com/example/catalog/archive/{PARENT_SHA}.zip"),
                    parent,
                ),
                (tree_url.clone(), tree.clone()),
            ])));
            let error = service
                .download_repo_bounded(&repo())
                .await
                .err()
                .expect("overlapping symlink destination");
            let error: serde_json::Value = serde_json::from_str(&error.to_string()).unwrap();
            assert_eq!(error["code"], "SUBMODULE_CONFIG_INVALID", "{path}: {error}");
            assert_eq!(error["context"], serde_json::json!({}), "{path}: {error}");
        }
    }

    #[test]
    fn submodule_error_mapping_preserves_actionable_details_and_hides_raw_errors() {
        let host = "modules.example.com";
        let error = SkillService::resolve_submodule_repo(
            &repo(),
            "https://modules.example.com/team/child.git",
            &HashSet::new(),
        )
        .unwrap_err();
        let error = SkillService::submodule_load_error(submodule_config_error(error));
        let error: serde_json::Value = serde_json::from_str(&error.to_string()).unwrap();
        assert_eq!(error["code"], "SUBMODULE_HOST_UNCONFIGURED");
        assert_eq!(error["context"], serde_json::json!({"host": host}));

        let child = SkillRepo {
            owner: "child-owner".into(),
            name: "child-repo".into(),
            ..repo()
        };
        let stalled = SkillService::download_stalled_error(&child);
        let error = localized_submodule_error("SUBMODULE_TREE_UNAVAILABLE", stalled);
        let error = SkillService::with_repo_context(error, &repo());
        let error: serde_json::Value = serde_json::from_str(&error.to_string()).unwrap();
        assert_eq!(error["code"], "DOWNLOAD_STALLED");
        assert_eq!(error["suggestion"], "checkNetwork");
        assert_eq!(
            error["context"],
            serde_json::json!({"owner": "child-owner", "name": "child-repo", "timeout": "60"})
        );

        let error = SkillService::submodule_load_error(anyhow!("internal diagnostic"));
        let error: serde_json::Value = serde_json::from_str(&error.to_string()).unwrap();
        assert_eq!(error["code"], "SUBMODULE_LOAD_FAILED");
        assert_eq!(error["context"], serde_json::json!({}));
    }

    #[tokio::test]
    async fn submodule_depth_limit_counts_gitlinks_in_the_pinned_tree() {
        let catalog = repo();
        let mut responses = HashMap::from([(
            SkillService::build_git_info_refs_url(&catalog).unwrap(),
            advertised_main(PARENT_SHA),
        )]);
        let tree_url = |name: &str| {
            format!(
                "https://api.github.com/repos/example/{name}/git/trees/{PARENT_SHA}?recursive=1"
            )
        };
        let child_tree = serde_json::to_vec(&serde_json::json!({"truncated": false, "tree": [
            {"path": "child", "mode": "160000", "type": "commit", "sha": PARENT_SHA}
        ]}))
        .unwrap();
        let mut name = catalog.name.clone();
        for depth in 0..=MAX_SUBMODULE_DEPTH {
            let next = format!("level-{}", depth + 1);
            let modules = format!("[submodule \"child\"]\npath = child\nurl = ../{next}.git\n");
            responses.insert(
                format!("https://github.com/example/{name}/archive/{PARENT_SHA}.zip"),
                archive(&[("repo/.gitmodules", &modules)], &[]),
            );
            if depth < MAX_SUBMODULE_DEPTH {
                responses.insert(tree_url(&name), child_tree.clone());
                name = next;
            }
        }
        let leaf_tree_url = tree_url(&name);
        responses.insert(
            leaf_tree_url.clone(),
            br#"{"truncated":false,"tree":[{"path":".gitmodules","mode":"100644","type":"blob"}]}"#
                .to_vec(),
        );
        let credentials_dir = tempfile::tempdir().unwrap();
        let (store, _) =
            crate::services::skill_repo_tokens::tests::memory_store(credentials_dir.path());
        let mut service = SkillService::new().with_repo_tokens(store);
        service.submodule_http_fixture = Some(Arc::new(responses));
        let (_, _, sources) = service.download_repo_bounded(&catalog).await.unwrap();
        assert_eq!(sources.mounts.len(), MAX_SUBMODULE_DEPTH);

        Arc::get_mut(service.submodule_http_fixture.as_mut().unwrap())
            .unwrap()
            .insert(leaf_tree_url, child_tree);
        let error = service
            .download_repo_bounded(&catalog)
            .await
            .err()
            .expect("extra gitlink");
        let error: serde_json::Value = serde_json::from_str(&error.to_string()).unwrap();
        assert_eq!(error["code"], "SUBMODULE_LIMIT_EXCEEDED");
    }

    #[tokio::test]
    async fn checkout_uses_the_pinned_archive_with_or_without_smart_http() {
        let parent = archive(&[("catalog/.gitmodules", "")], &[]);
        let pinned_url = format!("https://github.com/example/catalog/archive/{PARENT_SHA}.zip");
        let mut responses = HashMap::new();
        responses.insert(pinned_url, parent);
        responses.insert(
            SkillService::build_git_info_refs_url(&repo()).unwrap(),
            advertised_main(PARENT_SHA),
        );
        responses.insert(
            format!(
                "https://api.github.com/repos/example/catalog/git/trees/{PARENT_SHA}?recursive=1"
            ),
            serde_json::json!({"truncated":false,"tree":[]})
                .to_string()
                .into_bytes(),
        );
        let credentials_dir = tempfile::tempdir().unwrap();
        let (store, _) =
            crate::services::skill_repo_tokens::tests::memory_store(credentials_dir.path());
        let mut service = SkillService::new().with_repo_tokens(store);
        service.submodule_http_fixture = Some(Arc::new(responses));
        let (snapshot, _, _) = service.download_repo_bounded(&repo()).await.unwrap();
        assert!(snapshot.path().join(".gitmodules").is_file());
        // A host without Smart HTTP may serve a different snapshot by the time we read its tree.
        let responses = Arc::get_mut(service.submodule_http_fixture.as_mut().unwrap()).unwrap();
        responses.remove(&SkillService::build_git_info_refs_url(&repo()).unwrap());
        responses.insert(
            "https://github.com/example/catalog/archive/refs/heads/main.zip".into(),
            archive(
                &[
                    ("catalog/.gitmodules", ""),
                    ("catalog/branch-only.txt", "stale"),
                ],
                &[],
            ),
        );
        responses.insert(
            "https://api.github.com/repos/example/catalog/branches/main".into(),
            serde_json::to_vec(&serde_json::json!({"commit":{"sha":PARENT_SHA}})).unwrap(),
        );
        let (snapshot, _, _) = service.download_repo_bounded(&repo()).await.unwrap();
        assert!(snapshot.path().join(".gitmodules").is_file());
        assert!(!snapshot.path().join("branch-only.txt").exists());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn repeated_mounts_update_their_own_pinned_content() {
        let test_home = crate::test_support::TestHome::new();
        let modules = concat!(
            "[submodule \"v1\"]\n path = skills/v1\n url = ../child.git\n",
            "[submodule \"v2\"]\n path = skills/v2\n url = ../child.git\n",
            "[submodule \"other\"]\n path = vendor/v2\n url = ../child.git\n",
        );
        let parent = archive(
            &[("catalog/.gitmodules", modules)],
            &["catalog/skills/v1/", "catalog/skills/v2/"],
        );
        let mut responses = HashMap::new();
        responses.insert(
            "https://github.com/example/catalog/archive/refs/heads/main.zip".into(),
            parent.clone(),
        );
        responses.insert(
            format!("https://github.com/example/catalog/archive/{PARENT_SHA}.zip"),
            parent,
        );
        responses.insert(
            SkillService::build_git_info_refs_url(&repo()).unwrap(),
            advertised_main(PARENT_SHA),
        );
        responses.insert(
            format!(
                "https://api.github.com/repos/example/catalog/git/trees/{PARENT_SHA}?recursive=1"
            ),
            serde_json::json!({"truncated":false,"tree":[
                {"path":"skills/v1","mode":"160000","type":"commit","sha":CHILD_SHA},
                {"path":"vendor/v2","mode":"160000","type":"commit","sha":CHILD_SHA},
                {"path":"skills/v2","mode":"160000","type":"commit","sha":HELPER_SHA}
            ]})
            .to_string()
            .into_bytes(),
        );
        for (revision, content) in [(CHILD_SHA, "version one"), (HELPER_SHA, "version two")] {
            responses.insert(
                format!("https://github.com/example/child/archive/{revision}.zip"),
                archive(
                    &[
                        ("child/SKILL.md", "---\nname: child\n---\n"),
                        ("child/version.txt", content),
                    ],
                    &[],
                ),
            );
        }

        let credentials_dir = tempfile::tempdir().unwrap();
        let (store, _) =
            crate::services::skill_repo_tokens::tests::memory_store(credentials_dir.path());
        let mut service = SkillService::new().with_repo_tokens(store);
        service.submodule_http_fixture = Some(Arc::new(responses));
        let discovery = service.discover_repo(&repo()).await;
        assert!(discovery.failures.is_empty(), "{:?}", discovery.failures);
        assert_eq!(discovery.skills.len(), 2);

        let db = Arc::new(Database::memory().unwrap());
        let mut installed = Vec::new();
        for (directory, expected) in [("skills/v1", "version one"), ("skills/v2", "version two")] {
            let skill = discovery
                .skills
                .iter()
                .find(|skill| skill.directory == directory)
                .unwrap();
            let item = service.install(&db, skill, &AppType::Claude).await.unwrap();
            let installed_dir = SkillService::get_installed_skill_dir(&item.directory).unwrap();
            assert!(installed_dir.starts_with(test_home.path()));
            assert_eq!(
                fs::read_to_string(installed_dir.join("version.txt")).unwrap(),
                expected
            );
            installed.push((item, installed_dir, expected));
        }

        let report = service.check_updates_report(&db).await.unwrap();
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert!(report.updates.is_empty(), "{:?}", report.updates);
        for (item, installed_dir, expected) in &installed {
            service.update_skill(&db, &item.id).await.unwrap();
            assert_eq!(
                fs::read_to_string(installed_dir.join("version.txt")).unwrap(),
                *expected
            );
        }

        let next_parent = "3333333333333333333333333333333333333333";
        let responses = Arc::get_mut(service.submodule_http_fixture.as_mut().unwrap()).unwrap();
        responses.insert(
            SkillService::build_git_info_refs_url(&repo()).unwrap(),
            advertised_main(next_parent),
        );
        responses.insert(
            format!("https://github.com/example/catalog/archive/{next_parent}.zip"),
            archive(&[("catalog/.gitmodules", modules)], &[]),
        );
        responses.insert(format!("https://api.github.com/repos/example/catalog/git/trees/{next_parent}?recursive=1"),
            serde_json::json!({"truncated":false,"tree":[{"path":"skills/v2","type":"commit","sha":HELPER_SHA}]}).to_string().into_bytes());

        let (v1, v1_dir, _) = &installed[0];
        let (v2, _, _) = &installed[1];
        let report = service.check_updates_report(&db).await.unwrap();
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        assert!(report.updates.is_empty(), "{:?}", report.updates);
        let error = service.update_skill(&db, &v1.id).await.unwrap_err();
        assert!(error.to_string().contains("SKILL_DIR_NOT_FOUND"), "{error}");
        assert_eq!(
            fs::read_to_string(v1_dir.join("version.txt")).unwrap(),
            "version one"
        );
        assert_eq!(
            service.update_skill(&db, &v2.id).await.unwrap().readme_url,
            v2.readme_url
        );

        // With no sibling claiming v2, the sole remaining source can be a relocated v1.
        SkillService::uninstall(&db, &v2.id).unwrap();
        let report = service.check_updates_report(&db).await.unwrap();
        assert_eq!(report.updates.len(), 1);
        assert_eq!(report.updates[0].id, v1.id);
        service.update_skill(&db, &v1.id).await.unwrap();
        assert_eq!(
            fs::read_to_string(v1_dir.join("version.txt")).unwrap(),
            "version two"
        );
    }

    #[test]
    fn submodule_urls_preserve_relative_repository_and_host_boundaries() {
        let parent = repo();
        let allowed = HashSet::new();
        for raw in [
            "../child.git",
            "../child.git/",
            "https://github.com/example/child.git",
            "https://github.com/example/child.git///",
            "git@github.com:example/child.git",
            "ssh://git@github.com/example/child.git",
        ] {
            let child = SkillService::resolve_submodule_repo(&parent, raw, &allowed)
                .unwrap_or_else(|error| panic!("{raw}: {error}"));
            assert_eq!(
                (
                    child.host.as_str(),
                    child.owner.as_str(),
                    child.name.as_str()
                ),
                ("github.com", "example", "child")
            );
        }
        for raw in [
            "file:///etc/passwd",
            "http://github.com/example/child",
            "https://user:pass@github.com/example/child",
            "https://unknown.example/example/child",
            "../../evil?x=y",
        ] {
            assert!(
                SkillService::resolve_submodule_repo(&parent, raw, &allowed).is_err(),
                "{raw}"
            );
        }
    }

    #[test]
    fn submodule_scp_urls_preserve_same_host_https_port() {
        let parent = SkillRepo {
            host: "git.example.test:8443".into(),
            owner: "team".into(),
            ..repo()
        };
        for raw in [
            "git@git.example.test:team/child.git",
            "ssh://git@git.example.test/team/child.git",
        ] {
            let child = SkillService::resolve_submodule_repo(&parent, raw, &HashSet::new())
                .unwrap_or_else(|error| panic!("{raw}: {error}"));
            assert_eq!(child.host, parent.host);
            assert_eq!(
                (child.owner.as_str(), child.name.as_str()),
                ("team", "child")
            );
        }

        let external = "git@other.example.test:team/child.git";
        assert!(SkillService::resolve_submodule_repo(&parent, external, &HashSet::new()).is_err());
        let allowed = HashSet::from(["other.example.test".to_string()]);
        let child = SkillService::resolve_submodule_repo(&parent, external, &allowed).unwrap();
        assert_eq!(child.host, "other.example.test");
    }

    #[test]
    fn submodule_planning_rejects_unsafe_paths_and_unpinned_links() {
        let parent = repo();
        for path in [
            "../escape",
            "/absolute",
            "skills\\escape",
            "skills/.git/child",
        ] {
            assert!(SkillService::safe_submodule_path(path).is_err(), "{path}");
        }
        let config = SkillService::parse_submodule_config(
            b"[submodule \"x\"]\n path = skills/x\n url = ../x.git\n",
        )
        .unwrap();
        let bad = vec![ModuleLink {
            path: "skills/x".into(),
            revision: "main".into(),
        }];
        assert!(
            SkillService::plan_submodules(&parent, config.clone(), bad, &HashSet::new()).is_err()
        );
        let missing = vec![ModuleLink {
            path: "skills/y".into(),
            revision: CHILD_SHA.into(),
        }];
        assert!(SkillService::plan_submodules(&parent, config, missing, &HashSet::new()).is_err());
    }

    #[test]
    fn submodule_config_combines_repeated_sections_using_git_rules() {
        let config = SkillService::parse_submodule_config(
            b"[submodule \"first\"]\n path = skills/x\n[submodule \"first\"]\n url = ../x.git\n",
        )
        .unwrap();
        assert_eq!(config.len(), 1);
        assert_eq!(config[0].path, "skills/x");
        assert_eq!(config[0].url, "../x.git");
    }

    #[test]
    fn incomplete_sections_only_fail_when_the_tree_needs_them() {
        let config = SkillService::parse_submodule_config(
            br#"
[submodule "no-path"]
    url = ../orphan.git
[submodule "no-url"]
    path = missing
[submodule "unused-1"]
    path = unused
    url = ../one.git
[submodule "unused-2"]
    path = unused
    url = ../two.git
[SuBmOdUlE "child"]
    PATH = "skills/first child" ; comment
    url = ../chi\
ld.git # comment
"#,
        )
        .unwrap();
        assert_eq!(config.len(), 3);
        let plan = |path: &str| {
            SkillService::plan_submodules(
                &repo(),
                config.clone(),
                vec![ModuleLink {
                    path: path.into(),
                    revision: CHILD_SHA.into(),
                }],
                &HashSet::new(),
            )
        };
        assert_eq!(plan("skills/first child").unwrap()[0].1.name, "child");
        assert!(plan("missing").is_err());
        assert!(plan("unused").is_err());
    }

    #[test]
    fn submodule_doc_urls_point_to_the_child_commit() {
        let root = PathBuf::from("skill-root");
        let mut child = repo();
        child.host = "git.example.test".into();
        child.owner = "team".into();
        child.name = "child".into();
        let mut sources = SubmoduleSources {
            mounts: vec![SubmoduleMount {
                root: root.clone(),
                repo: child,
                revision: CHILD_SHA.into(),
                platform: RepoPlatform::Gitea,
            }],
            ..Default::default()
        };
        assert_eq!(
            SkillService::submodule_doc_url(&root.join("nested name"), &sources).unwrap(),
            format!(
                "https://git.example.test/team/child/src/commit/{CHILD_SHA}/nested%20name/SKILL.md"
            )
        );
        sources.mounts[0].platform = RepoPlatform::GitLab;
        sources.mounts[0].repo.owner = "team/sub".into();
        assert_eq!(
            SkillService::submodule_doc_url(&root, &sources).unwrap(),
            format!("https://git.example.test/team/sub/child/-/blob/{CHILD_SHA}/SKILL.md")
        );
    }

    #[test]
    fn only_github_repository_coordinates_ignore_case() {
        let service = SkillService::new();
        let url = format!("https://github.com/Acme/Tool/blob/{CHILD_SHA}/Docs/SKILL.md");
        assert_eq!(
            service.document_source(&url, &repo()).unwrap().repository,
            "https://github.com/acme/tool"
        );
        assert_eq!(
            service.extract_doc_path_from_url(&url).as_deref(),
            Some("Docs/SKILL.md")
        );
        let gitlab = format!("https://gitlab.com/Acme/Tool/-/blob/{CHILD_SHA}/Docs/SKILL.md");
        assert_eq!(
            service
                .document_source(&gitlab, &repo())
                .unwrap()
                .repository,
            "https://gitlab.com/Acme/Tool"
        );
    }

    #[test]
    fn update_matching_distinguishes_submodules_with_the_same_document_path() {
        let example = |name: &str| DiscoverableSkill {
            key: name.into(),
            name: name.into(),
            description: String::new(),
            directory: format!("skills/{name}"),
            readme_url: Some(format!(
                "https://github.com/example/{name}/blob/{CHILD_SHA}/SKILL.md"
            )),
            repo_host: GITHUB_HOST.into(),
            repo_owner: "example".into(),
            repo_name: "catalog".into(),
            repo_branch: "main".into(),
        };
        let skills = [example("other"), example("wanted")];
        let old_url = format!("https://github.com/example/wanted/blob/{PARENT_SHA}/SKILL.md");
        let found = SkillService::new()
            .find_remote_skill_for_install(&skills, "old-name", "old-name", Some(&old_url))
            .unwrap();
        assert_eq!(found.name, "wanted");
    }

    #[test]
    fn update_matching_disambiguates_repeated_mounts_or_refuses_ambiguity() {
        let example = |directory: &str, revision: &str| DiscoverableSkill {
            key: directory.into(),
            name: "child".into(),
            description: String::new(),
            directory: directory.into(),
            readme_url: Some(format!(
                "https://github.com/example/child/blob/{revision}/SKILL.md"
            )),
            repo_host: GITHUB_HOST.into(),
            repo_owner: "example".into(),
            repo_name: "catalog".into(),
            repo_branch: "main".into(),
        };
        let stored = format!("https://github.com/example/child/blob/{CHILD_SHA}/SKILL.md");
        let skills = [
            example("skills/v1", CHILD_SHA),
            example("skills/v2", HELPER_SHA),
        ];
        for (install_name, expected) in [("v1", "skills/v1"), ("v2", "skills/v2")] {
            assert_eq!(
                SkillService::new()
                    .find_remote_skill_for_install(
                        &skills,
                        install_name,
                        install_name,
                        Some(&stored)
                    )
                    .map(|skill| skill.directory.as_str()),
                Some(expected)
            );
        }
        assert!(SkillService::new()
            .find_remote_skill_for_install(&skills, "renamed", "renamed", Some(&stored))
            .is_none());

        let ambiguous = [
            example("first/v1", CHILD_SHA),
            example("second/v1", HELPER_SHA),
        ];
        assert!(SkillService::new()
            .find_remote_skill_for_install(&ambiguous, "v1", "v1", Some(&stored))
            .is_none());
        assert!(SkillService::new()
            .find_remote_skill_for_install(&ambiguous, "v1", "v1", None)
            .is_none());
        let aliases = [
            example("first/v1", HELPER_SHA),
            example("second/v1", HELPER_SHA),
        ];
        assert!(SkillService::new()
            .find_remote_skill_for_install(&aliases, "v1", "v1", Some(&stored))
            .is_some());
        let removed = format!("https://github.com/example/removed/blob/{CHILD_SHA}/SKILL.md");
        assert!(SkillService::new()
            .find_remote_skill_for_install(&skills, "v1", "v1", Some(&removed))
            .is_none());
        assert_eq!(
            SkillService::new()
                .find_remote_skill_for_install(&skills[..1], "renamed", "renamed", Some(&stored))
                .map(|skill| skill.directory.as_str()),
            Some("skills/v1")
        );
    }

    #[tokio::test]
    async fn forgejo_and_gitlab_tree_responses_keep_recorded_commits() {
        let home = tempfile::tempdir().unwrap();
        let (store, _) = crate::services::skill_repo_tokens::tests::memory_store(home.path());
        let mut service = SkillService::new().with_repo_tokens(store);
        let mut responses = HashMap::new();
        responses.insert(
            "https://git.example.test/api/v1/repos/team/catalog/branches/main".into(),
            serde_json::json!({"commit":{"id":PARENT_SHA}})
                .to_string()
                .into_bytes(),
        );
        responses.insert(format!("https://git.example.test/api/v1/repos/team/catalog/git/trees/{PARENT_SHA}?recursive=1&per_page=1000&page=1"), serde_json::json!({"total_count":2,"truncated":true,"tree":[{"path":"skills/child","type":"commit","sha":CHILD_SHA}]}).to_string().into_bytes());
        responses.insert(format!("https://git.example.test/api/v1/repos/team/catalog/git/trees/{PARENT_SHA}?recursive=1&per_page=1000&page=2"), serde_json::json!({"total_count":2,"truncated":true,"tree":[{"path":"README.md","type":"blob"}]}).to_string().into_bytes());
        responses.insert("https://git.example.test/api/v4/projects/team%2Fsub%2Fcatalog/repository/branches/main".into(), serde_json::json!({"commit":{"id":PARENT_SHA}}).to_string().into_bytes());
        responses.insert(format!("https://git.example.test/api/v4/projects/team%2Fsub%2Fcatalog/repository/tree?recursive=true&ref={PARENT_SHA}&per_page=100&page=1"), serde_json::json!([{"path":"skills/child","type":"commit","id":CHILD_SHA}]).to_string().into_bytes());
        service.submodule_http_fixture = Some(Arc::new(responses));
        for (platform, owner) in [
            (RepoPlatform::Gitea, "team"),
            (RepoPlatform::GitLab, "team/sub"),
        ] {
            let repo = SkillRepo {
                host: "git.example.test".into(),
                owner: owner.into(),
                name: "catalog".into(),
                branch: "main".into(),
                enabled: true,
            };
            assert_eq!(
                service
                    .repo_branch_revision(&repo, platform, "main", None)
                    .await
                    .unwrap(),
                PARENT_SHA
            );
            let links = service
                .repo_gitlinks(&repo, platform, PARENT_SHA, None)
                .await
                .unwrap();
            assert_eq!(links.len(), 1);
            assert_eq!(links[0].path, "skills/child");
            assert_eq!(links[0].revision, CHILD_SHA);
        }
    }

    #[test]
    fn submodule_downloads_share_a_single_budget() {
        let budget = SubmoduleBudget::default();
        budget
            .charge_download(MAX_ARCHIVE_DOWNLOAD_BYTES - 1)
            .unwrap();
        budget.charge_download(1).unwrap();
        assert!(budget.charge_download(1).is_err());
    }

    #[tokio::test]
    async fn branch_fallback_and_pinned_archives_share_download_budget() {
        let branch = archive(&[("catalog/.gitmodules", "")], &[]);
        let modules = "[submodule \"child\"]\n path = child\n url = ../child.git\n";
        let pinned = archive(&[("catalog/.gitmodules", modules)], &[]);
        let child = archive(&[("child/SKILL.md", "child")], &[]);
        let total = (branch.len() + pinned.len() + child.len()) as u64;
        let home = tempfile::tempdir().unwrap();
        let (store, _) = crate::services::skill_repo_tokens::tests::memory_store(home.path());
        let mut service = SkillService::new().with_repo_tokens(store);
        service.submodule_http_fixture = Some(Arc::new(HashMap::from([
            (
                "https://github.com/example/catalog/archive/refs/heads/main.zip".into(),
                branch,
            ),
            (
                "https://api.github.com/repos/example/catalog/branches/main".into(),
                serde_json::to_vec(&serde_json::json!({"commit":{"sha":PARENT_SHA}})).unwrap(),
            ),
            (
                format!("https://github.com/example/catalog/archive/{PARENT_SHA}.zip"),
                pinned,
            ),
            (
                format!(
                    "https://api.github.com/repos/example/catalog/git/trees/{PARENT_SHA}?recursive=1"
                ),
                serde_json::to_vec(&serde_json::json!({"truncated": false, "tree": [
                    {"path": "child", "mode": "160000", "type": "commit", "sha": CHILD_SHA}
                ]}))
                .unwrap(),
            ),
            (
                format!("https://github.com/example/child/archive/{CHILD_SHA}.zip"),
                child,
            ),
        ])));

        let repo = repo();
        let platform = RepoPlatform::GitHub;
        for excess in [0, 1] {
            let (archive, _, revision, _) = service
                .download_resolved_archive(&repo, platform, None, None)
                .await
                .unwrap();
            // Simulate a nearly full budget without allocating a large ZIP.
            archive
                .budget
                .charge_download(MAX_ARCHIVE_DOWNLOAD_BYTES - total + excess)
                .unwrap();
            let result = service
                .unpack_with_submodules(&repo, platform, None, archive, revision.as_deref())
                .await;
            if excess == 0 {
                let (snapshot, _) = result.unwrap();
                assert!(snapshot.path().join("child/SKILL.md").is_file());
            } else {
                let error = result.err().expect("one byte over the download limit");
                let error: serde_json::Value = serde_json::from_str(&error.to_string()).unwrap();
                assert_eq!(error["code"], "ARCHIVE_DOWNLOAD_TOO_LARGE");
            }
        }
    }
}
