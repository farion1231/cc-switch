use futures::{stream, StreamExt};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

const CACHE_TTL: Duration = Duration::from_secs(3_600);
const RETRY_TTL: Duration = Duration::from_secs(120);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryMetrics {
    stars: Option<u64>,
    forks: Option<u64>,
    activity_at: Option<String>,
}

type CachedMetrics = (Instant, Option<RepositoryMetrics>);
static REPOSITORIES: LazyLock<Mutex<BTreeMap<String, CachedMetrics>>> =
    LazyLock::new(Mutex::default);

#[derive(Deserialize)]
struct GitHubRepository {
    stargazers_count: u64,
    forks_count: u64,
    pushed_at: Option<String>,
}

#[derive(Deserialize)]
struct GitLabProject {
    star_count: u64,
    forks_count: u64,
    last_activity_at: Option<String>,
}

fn repository_endpoint(key: &str) -> Option<url::Url> {
    let (host, path) = key.split_once('/')?;
    let segments: Vec<_> = path.split('/').collect();
    if key.len() > 300
        || segments.len() < 2
        || segments.iter().any(|segment| {
            segment.is_empty()
                || matches!(*segment, "." | "..")
                || !segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        })
    {
        return None;
    }
    match host {
        "github.com"
            if segments.len() == 2
                && segments[0]
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-') =>
        {
            url::Url::parse(&format!("https://api.github.com/repos/{path}")).ok()
        }
        "gitlab.com" => {
            let mut url = url::Url::parse("https://gitlab.com/api/v4/projects/").ok()?;
            url.path_segments_mut().ok()?.pop_if_empty().push(path);
            Some(url)
        }
        _ => None,
    }
}

async fn fetch_repository(endpoint: url::Url) -> Option<RepositoryMetrics> {
    let host = endpoint.host_str()?.to_owned();
    let response = crate::proxy::http_client::get_for_url(endpoint.as_str())
        .get(endpoint)
        .header(reqwest::header::USER_AGENT, "CC-Switch")
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;

    if host == "api.github.com" {
        let data = response.json::<GitHubRepository>().await.ok()?;
        return Some(RepositoryMetrics {
            stars: Some(data.stargazers_count),
            forks: Some(data.forks_count),
            activity_at: data.pushed_at,
        });
    }
    let data = response.json::<GitLabProject>().await.ok()?;
    Some(RepositoryMetrics {
        stars: Some(data.star_count),
        forks: Some(data.forks_count),
        activity_at: data.last_activity_at,
    })
}

#[tauri::command]
pub async fn get_catalog_repository_metrics(
    repositories: Vec<String>,
) -> BTreeMap<String, RepositoryMetrics> {
    let keys: BTreeSet<_> = repositories.into_iter().collect();
    stream::iter(keys.into_iter().take(200))
        .map(|key| async move {
            let endpoint = repository_endpoint(&key)?;
            if let Some((at, metrics)) = REPOSITORIES.lock().ok()?.get(&key).cloned() {
                let ttl = if metrics.is_some() {
                    CACHE_TTL
                } else {
                    RETRY_TTL
                };
                if at.elapsed() < ttl {
                    return metrics.map(|metrics| (key, metrics));
                }
            }
            let metrics = fetch_repository(endpoint).await;
            if let Ok(mut cache) = REPOSITORIES.lock() {
                cache.retain(|_, (at, _)| at.elapsed() < CACHE_TTL);
                cache.insert(key.clone(), (Instant::now(), metrics.clone()));
            }
            metrics.map(|metrics| (key, metrics))
        })
        .buffer_unordered(6)
        .filter_map(futures::future::ready)
        .collect()
        .await
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrendingSkill {
    source: String,
    skill_id: String,
    installs: Option<u64>,
}

fn parse_skills_trending(page: &str) -> Vec<TrendingSkill> {
    static LINKS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"href="/([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+)""#)
            .expect("valid skills.sh link pattern")
    });
    static COUNTS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"\\"source\\":\\"([^"\\]+)\\",\\"skillId\\":\\"([^"\\]+)\\",\\"name\\":\\"[^"\\]*\\",\\"installs\\":([0-9]+)"#)
            .expect("valid skills.sh count pattern")
    });
    let counts: BTreeMap<_, _> = COUNTS
        .captures_iter(page)
        .filter_map(|item| {
            Some((
                (item.get(1)?.as_str(), item.get(2)?.as_str()),
                item.get(3)?.as_str().parse::<u64>().ok()?,
            ))
        })
        .collect();
    let mut seen = BTreeSet::new();
    LINKS
        .captures_iter(page)
        .filter_map(|item| {
            let source = item.get(1)?.as_str();
            let skill_id = item.get(2)?.as_str();
            repository_endpoint(&format!("github.com/{source}"))?;
            if matches!(skill_id, "." | "..") || !seen.insert((source, skill_id)) {
                return None;
            }
            Some(TrendingSkill {
                source: source.to_owned(),
                skill_id: skill_id.to_owned(),
                installs: counts.get(&(source, skill_id)).copied(),
            })
        })
        .take(100)
        .collect()
}

#[tauri::command]
pub async fn get_catalog_trending_skills() -> Result<Vec<TrendingSkill>, String> {
    let url = "https://www.skills.sh/trending";
    let response = crate::proxy::http_client::get_for_url(url)
        .get(url)
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| error.to_string())?;
    let html = response.text().await.map_err(|error| error.to_string())?;
    let trends = parse_skills_trending(&html);
    if trends.is_empty() {
        return Err("skills.sh did not return a trending leaderboard".into());
    }
    Ok(trends)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_metrics_use_only_supported_public_hosts() {
        assert_eq!(
            repository_endpoint("github.com/owner/repo")
                .unwrap()
                .as_str(),
            "https://api.github.com/repos/owner/repo"
        );
        assert_eq!(
            repository_endpoint("gitlab.com/group/sub/project")
                .unwrap()
                .as_str(),
            "https://gitlab.com/api/v4/projects/group%2Fsub%2Fproject"
        );
        for invalid in [
            "example.com/owner/repo",
            "github.com/a/..",
            "github.com/a/b?key=x",
            "github.com/a/b/c",
        ] {
            assert!(repository_endpoint(invalid).is_none(), "{invalid}");
        }
    }

    #[test]
    fn skills_sh_trending_preserves_rank_and_deduplicates() {
        let page = r#"<a href="/b/team/second">Second</a><a href="/a/repo/first">First</a>
            <a href="/b/team/second">Again</a><a href="/_next/static/chunk.js">Asset</a>
            {\"source\":\"a/repo\",\"skillId\":\"first\",\"name\":\"first\",\"installs\":300}"#;
        let parsed = parse_skills_trending(page);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].skill_id, "second");
        assert_eq!(parsed[1].installs, Some(300));
    }
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NpmMetrics {
    monthly_downloads: Option<u64>,
    weekly_downloads: Option<u64>,
    updated_at: Option<String>,
}

#[derive(Deserialize)]
struct NpmDownloadSeries {
    downloads: Vec<NpmDownloadDay>,
}

#[derive(Deserialize)]
struct NpmDownloadDay {
    downloads: u64,
}

#[derive(Deserialize)]
struct NpmPackage {
    time: BTreeMap<String, String>,
}

fn npm_package_name(name: &str) -> bool {
    static PACKAGE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^(?:@[a-z0-9][a-z0-9._-]*/)?[a-z0-9][a-z0-9._-]*$")
            .expect("valid npm package pattern")
    });
    name.len() <= 214 && PACKAGE.is_match(name)
}

async fn public_json<T: serde::de::DeserializeOwned>(url: String) -> Option<T> {
    crate::proxy::http_client::get_for_url(&url)
        .get(url)
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()
}

#[tauri::command]
pub async fn get_catalog_npm_metrics(packages: Vec<String>) -> BTreeMap<String, NpmMetrics> {
    let packages: BTreeSet<_> = packages.into_iter().collect();
    stream::iter(
        packages
            .into_iter()
            .filter(|name| npm_package_name(name))
            .take(100),
    )
    .map(|name| async move {
        let encoded: String = url::form_urlencoded::byte_serialize(name.as_bytes()).collect();
        let (series, registry) = tokio::join!(
            public_json::<NpmDownloadSeries>(format!(
                "https://api.npmjs.org/downloads/range/last-month/{name}"
            )),
            public_json::<NpmPackage>(format!("https://registry.npmjs.org/{encoded}")),
        );
        let updated_at = registry.and_then(|mut package| package.time.remove("modified"));
        let monthly_downloads = series
            .as_ref()
            .map(|series| series.downloads.iter().map(|day| day.downloads).sum());
        let weekly_downloads = series.as_ref().map(|series| {
            series
                .downloads
                .iter()
                .rev()
                .take(7)
                .map(|day| day.downloads)
                .sum()
        });
        if monthly_downloads.is_none() && updated_at.is_none() {
            return None;
        }
        Some((
            name,
            NpmMetrics {
                monthly_downloads,
                weekly_downloads,
                updated_at,
            },
        ))
    })
    .buffer_unordered(6)
    .filter_map(futures::future::ready)
    .collect()
    .await
}
