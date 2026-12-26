//! 全局 HTTP 客户端模块
//!
//! 提供支持全局代理配置的 HTTP 客户端。
//! 所有需要发送 HTTP 请求的模块都应使用此模块提供的客户端。

use reqwest::Client;
use std::env;
use std::net::IpAddr;
use std::sync::{OnceLock, RwLock};
use std::time::Duration;

/// 全局代理 URL、绕过规则、主客户端和辅助客户端缓存共享同一把锁。
struct ProxyHttpState {
    proxy_url: Option<String>,
    no_proxy: NoProxyRules,
    client: Option<Client>,
    generation: u64,
    no_redirect: Option<Client>,
    https_only: Option<Client>,
}

static PROXY_STATE: RwLock<ProxyHttpState> = RwLock::new(ProxyHttpState {
    proxy_url: None,
    no_proxy: NoProxyRules::empty(),
    client: None,
    generation: 0,
    no_redirect: None,
    https_only: None,
});

#[derive(Clone, Debug, PartialEq, Eq)]
enum NoProxyRule {
    All,
    Local,
    ExactIp { ip: IpAddr, port: Option<u16> },
    Cidr { network: IpAddr, prefix: u8 },
    Domain { domain: String, port: Option<u16> },
    Wildcard { pattern: String, port: Option<u16> },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct NoProxyRules {
    rules: Vec<NoProxyRule>,
}

impl NoProxyRules {
    const fn empty() -> Self {
        Self { rules: Vec::new() }
    }

    fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    fn parse(raw: &str) -> Self {
        let rules = raw.split([',', ';']).filter_map(Self::parse_rule).collect();
        Self { rules }
    }

    fn parse_rule(raw_token: &str) -> Option<NoProxyRule> {
        let token = raw_token.trim();
        if token.is_empty() {
            return None;
        }
        if token == "*" {
            return Some(NoProxyRule::All);
        }
        if token.eq_ignore_ascii_case("<local>") {
            return Some(NoProxyRule::Local);
        }

        if let Some((ip_part, prefix_str)) = token.split_once('/') {
            let ip_raw = ip_part
                .trim()
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
                .unwrap_or(ip_part.trim());
            let ip = ip_raw.parse::<IpAddr>().ok()?;
            let prefix = prefix_str.trim().parse::<u8>().ok()?;
            return match ip {
                IpAddr::V4(v4) if prefix <= 32 => Some(NoProxyRule::Cidr {
                    network: IpAddr::V4(v4),
                    prefix,
                }),
                IpAddr::V6(v6) if prefix <= 128 => {
                    let (network, norm_prefix) = match v6.to_ipv4_mapped() {
                        Some(v4) if prefix >= 96 => (IpAddr::V4(v4), prefix - 96),
                        _ => (IpAddr::V6(v6), prefix),
                    };
                    Some(NoProxyRule::Cidr {
                        network,
                        prefix: norm_prefix,
                    })
                }
                _ => None,
            };
        }

        let (raw_host, port) = split_host_and_port(token)?;
        let clean_host = raw_host.trim().trim_end_matches('.').to_ascii_lowercase();
        if clean_host.is_empty() {
            return None;
        }
        if let Ok(ip) = clean_host.parse::<IpAddr>() {
            return Some(NoProxyRule::ExactIp {
                ip: normalize_ip(ip),
                port,
            });
        }
        if clean_host.contains('*') {
            return Some(NoProxyRule::Wildcard {
                pattern: clean_host,
                port,
            });
        }
        let domain = clean_host.trim_start_matches('.');
        if domain.is_empty() {
            return None;
        }
        Some(NoProxyRule::Domain {
            domain: domain.to_string(),
            port,
        })
    }

    fn matches_url_str(&self, url: &str) -> bool {
        if self.rules.is_empty() {
            return false;
        }
        let Ok(parsed) = url::Url::parse(url.trim()) else {
            return false;
        };
        self.matches_url(&parsed)
    }

    fn matches_url(&self, url: &url::Url) -> bool {
        if self.rules.is_empty() {
            return false;
        }
        let Some(raw_host) = url.host_str() else {
            return false;
        };
        let unbracketed = raw_host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(raw_host);
        let normalized_host = unbracketed.trim_end_matches('.').to_ascii_lowercase();
        if normalized_host.is_empty() {
            return false;
        }
        let target_ip = normalized_host.parse::<IpAddr>().ok().map(normalize_ip);
        let ip_string = target_ip.map(|ip| ip.to_string());
        let target_for_glob = ip_string.as_deref().unwrap_or(&normalized_host);
        let target_port = url.port_or_known_default();

        self.rules.iter().any(|rule| match rule {
            NoProxyRule::All => true,
            NoProxyRule::Local => {
                host_is_loopback(&normalized_host)
                    || (target_ip.is_none() && !normalized_host.contains('.'))
            }
            NoProxyRule::ExactIp { ip, port } => {
                rule_port_matches(*port, target_port)
                    && target_ip.is_some_and(|target| target == *ip)
            }
            NoProxyRule::Cidr { network, prefix } => {
                target_ip.is_some_and(|target| cidr_matches(*network, *prefix, target))
            }
            NoProxyRule::Domain { domain, port } => {
                rule_port_matches(*port, target_port)
                    && target_ip.is_none()
                    && (normalized_host == *domain
                        || (normalized_host.len() > domain.len()
                            && normalized_host.ends_with(domain.as_str())
                            && normalized_host.as_bytes()
                                [normalized_host.len() - domain.len() - 1]
                                == b'.'))
            }
            NoProxyRule::Wildcard { pattern, port } => {
                rule_port_matches(*port, target_port) && glob_match(pattern, target_for_glob)
            }
        })
    }
}

fn rule_port_matches(rule_port: Option<u16>, target_port: Option<u16>) -> bool {
    match rule_port {
        Some(expected) => target_port == Some(expected),
        None => true,
    }
}

fn normalize_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        v4 => v4,
    }
}

fn cidr_matches(network: IpAddr, prefix: u8, target: IpAddr) -> bool {
    match (network, target) {
        (IpAddr::V4(net), IpAddr::V4(addr)) => {
            if prefix == 0 {
                return true;
            }
            let mask = u32::MAX << (32 - prefix);
            (u32::from(net) & mask) == (u32::from(addr) & mask)
        }
        (IpAddr::V6(net), IpAddr::V6(addr)) => {
            if prefix == 0 {
                return true;
            }
            let mask = u128::MAX << (128 - prefix);
            (u128::from(net) & mask) == (u128::from(addr) & mask)
        }
        _ => false,
    }
}

fn split_host_and_port(token: &str) -> Option<(&str, Option<u16>)> {
    if let Some(after_bracket) = token.strip_prefix('[') {
        let end = after_bracket.find(']')?;
        let host = &after_bracket[..end];
        let rest = after_bracket[end + 1..].trim();
        if rest.is_empty() {
            return Some((host, None));
        }
        let port_str = rest.strip_prefix(':')?;
        let port = port_str.parse::<u16>().ok()?;
        return Some((host, Some(port)));
    }

    match token.bytes().filter(|&b| b == b':').count() {
        0 => Some((token, None)),
        1 => {
            let (host, port_str) = token.split_once(':')?;
            let port = port_str.parse::<u16>().ok()?;
            Some((host, Some(port)))
        }
        _ => Some((token, None)),
    }
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);

    while ti < t.len() {
        if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_p = Some(pi);
            pi += 1;
            star_t = ti;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }

    pi == p.len()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SystemProxies {
    http: Option<url::Url>,
    https: Option<url::Url>,
    all: Option<url::Url>,
}

impl SystemProxies {
    fn is_empty(&self) -> bool {
        self.http.is_none() && self.https.is_none() && self.all.is_none()
    }

    fn proxy_for_scheme(&self, scheme: &str) -> Option<&url::Url> {
        match scheme {
            "http" => self.http.as_ref().or(self.all.as_ref()),
            "https" => self.https.as_ref().or(self.all.as_ref()),
            _ => self.all.as_ref(),
        }
    }
}

fn first_non_empty_env(keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|key| env::var(key).ok())
        .map(|val| val.trim().to_string())
        .find(|val| !val.is_empty())
}

fn env_no_proxy_rules() -> NoProxyRules {
    first_non_empty_env(&["NO_PROXY", "no_proxy"])
        .map(|raw| NoProxyRules::parse(&raw))
        .unwrap_or_default()
}

fn parse_proxy_url_lenient(raw: &str, default_scheme: &str) -> Option<url::Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("{default_scheme}://{trimmed}")
    };
    let mut parsed = url::Url::parse(&candidate).ok()?;
    parsed.host_str()?;
    if parsed.scheme() == "socks" {
        let _ = parsed.set_scheme("socks5h");
    }
    if !matches!(parsed.scheme(), "http" | "https" | "socks5" | "socks5h") {
        return None;
    }
    Some(with_remote_dns(parsed))
}

fn resolve_env_system_proxies() -> (bool, SystemProxies) {
    let http_raw = first_non_empty_env(&["http_proxy", "HTTP_PROXY"]);
    let https_raw = first_non_empty_env(&["https_proxy", "HTTPS_PROXY"]);
    let all_raw = first_non_empty_env(&["all_proxy", "ALL_PROXY"]);

    let has_any = http_raw.is_some() || https_raw.is_some() || all_raw.is_some();
    if !has_any {
        return (false, SystemProxies::default());
    }

    let parse_or_reject = |raw: Option<String>| -> Option<Option<url::Url>> {
        match raw {
            None => Some(None),
            Some(v) => parse_proxy_url_lenient(&v, "http").map(Some),
        }
    };

    let (Some(http), Some(https), Some(all)) = (
        parse_or_reject(http_raw),
        parse_or_reject(https_raw),
        parse_or_reject(all_raw),
    ) else {
        return (true, SystemProxies::default());
    };

    (true, SystemProxies { http, https, all })
}

#[cfg(any(target_os = "windows", test))]
fn assign_proxy_slot(slot: &mut Option<url::Url>, target: &str, default_scheme: &str) {
    if slot.is_none() {
        *slot = parse_proxy_url_lenient(target, default_scheme)
            .filter(|u| !proxy_points_to_loopback(u.as_str()));
    }
}

#[cfg(any(target_os = "windows", test))]
fn parse_windows_proxy_server(raw: &str) -> Option<SystemProxies> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut proxies = SystemProxies::default();
    if trimmed.contains('=') {
        for entry in trimmed.split([';', ',']) {
            let entry = entry.trim();
            let Some((scheme_key, target)) = entry.split_once('=') else {
                continue;
            };
            let target = target.trim();
            if target.is_empty() {
                continue;
            }
            match scheme_key.trim().to_ascii_lowercase().as_str() {
                "http" => assign_proxy_slot(&mut proxies.http, target, "http"),
                "https" => assign_proxy_slot(&mut proxies.https, target, "http"),
                "socks" | "socks5" => assign_proxy_slot(&mut proxies.all, target, "socks5h"),
                _ => {}
            }
        }
    } else {
        assign_proxy_slot(&mut proxies.all, trimmed, "http");
    }

    if proxies.is_empty() {
        None
    } else {
        Some(proxies)
    }
}

#[cfg(target_os = "windows")]
fn read_windows_system_proxy() -> Option<(SystemProxies, NoProxyRules)> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = hkcu
        .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings")
        .ok()?;
    let enabled: u32 = key.get_value("ProxyEnable").unwrap_or(0);
    if enabled != 1 {
        return None;
    }
    let server: String = key.get_value("ProxyServer").ok()?;
    let proxies = parse_windows_proxy_server(&server)?;
    let override_rules = key
        .get_value::<String, _>("ProxyOverride")
        .ok()
        .map(|raw| NoProxyRules::parse(&raw))
        .unwrap_or_default();
    Some((proxies, override_rules))
}

fn current_no_proxy_rules(follow_system_proxy: bool) -> NoProxyRules {
    let env_rules = env_no_proxy_rules();
    if !env_rules.is_empty() || !follow_system_proxy {
        return env_rules;
    }

    #[cfg(target_os = "windows")]
    {
        let (has_env, _) = resolve_env_system_proxies();
        if !has_env {
            if let Some((_, override_rules)) = read_windows_system_proxy() {
                return override_rules;
            }
        }
    }

    NoProxyRules::empty()
}

fn resolve_system_proxies_when_bypass_needed(no_proxy: &NoProxyRules) -> Option<SystemProxies> {
    if no_proxy.is_empty() {
        return None;
    }

    let (has_env, env_proxies) = resolve_env_system_proxies();
    if has_env {
        return (!env_proxies.is_empty()).then_some(env_proxies);
    }

    #[cfg(target_os = "windows")]
    {
        if let Some((win_proxies, _)) = read_windows_system_proxy() {
            return Some(win_proxies);
        }
    }

    None
}

/// 不走任何代理的客户端：上游是本机地址（Ollama、LM Studio 等）时使用
static DIRECT_CLIENT: OnceLock<Client> = OnceLock::new();

/// 不走代理且不跟随重定向的本机直连客户端
static DIRECT_NO_REDIRECT_CLIENT: OnceLock<Client> = OnceLock::new();

/// CC Switch 代理服务器当前监听的端口
static CC_SWITCH_PROXY_PORT: OnceLock<RwLock<u16>> = OnceLock::new();

/// 当前活跃的 CC Switch 代理监听地址与端口（用于防止内部请求回打自身代理）
static ACTIVE_PROXY_LISTENERS: OnceLock<RwLock<Vec<(String, u16)>>> = OnceLock::new();

/// 活跃代理监听器的 RAII 注册句柄，释放时自动反注册
pub(crate) struct ActiveProxyListenerGuard {
    address: String,
    port: u16,
}

impl Drop for ActiveProxyListenerGuard {
    fn drop(&mut self) {
        if let Some(lock) = ACTIVE_PROXY_LISTENERS.get() {
            if let Ok(mut list) = lock.write() {
                if let Some(pos) = list
                    .iter()
                    .position(|(addr, port)| addr == &self.address && *port == self.port)
                {
                    list.swap_remove(pos);
                }
            }
        }
    }
}

/// 注册当前正在监听的 CC Switch 代理地址与端口
pub(crate) fn register_active_proxy_listener(
    address: impl Into<String>,
    port: u16,
) -> ActiveProxyListenerGuard {
    let address = address.into();
    let lock = ACTIVE_PROXY_LISTENERS.get_or_init(|| RwLock::new(Vec::new()));
    if let Ok(mut list) = lock.write() {
        list.push((address.clone(), port));
    }
    ActiveProxyListenerGuard { address, port }
}

/// 获取当前活跃的 CC Switch 代理监听地址列表
pub(crate) fn active_proxy_listeners() -> Vec<(String, u16)> {
    ACTIVE_PROXY_LISTENERS
        .get()
        .and_then(|lock| lock.read().ok())
        .map(|list| list.clone())
        .unwrap_or_default()
}

/// 设置 CC Switch 代理服务器的监听端口
///
/// 应在代理服务器启动时调用，以便系统代理检测能正确识别自己的端口
pub fn set_proxy_port(port: u16) {
    if let Some(lock) = CC_SWITCH_PROXY_PORT.get() {
        if let Ok(mut current_port) = lock.write() {
            *current_port = port;
            log::debug!("[GlobalProxy] Updated CC Switch proxy port to {port}");
        }
    } else {
        let _ = CC_SWITCH_PROXY_PORT.set(RwLock::new(port));
        log::debug!("[GlobalProxy] Initialized CC Switch proxy port to {port}");
    }
}

/// 获取 CC Switch 代理服务器的监听端口
pub(crate) fn get_proxy_port() -> u16 {
    CC_SWITCH_PROXY_PORT
        .get()
        .and_then(|lock| lock.read().ok())
        .map(|port| *port)
        .unwrap_or(15721) // 默认端口作为回退
}

/// 初始化全局 HTTP 客户端
///
/// 应在应用启动时调用一次。
///
/// # Arguments
/// * `proxy_url` - 代理 URL，如 `http://127.0.0.1:7890` 或 `socks5://127.0.0.1:1080`
///   传入 None 或空字符串表示跟随系统代理（强制直连请使用 `direct_client()`）
pub fn init(proxy_url: Option<&str>) -> Result<(), String> {
    apply_proxy(proxy_url)
}

/// 验证代理配置（不应用）
///
/// 只验证代理 URL 是否有效，不实际更新全局客户端。
/// 用于在持久化之前验证配置的有效性。
///
/// # Arguments
/// * `proxy_url` - 代理 URL，None 或空字符串表示跟随系统代理
///
/// # Returns
/// 验证成功返回 Ok(())，失败返回错误信息
pub fn validate_proxy(proxy_url: Option<&str>) -> Result<(), String> {
    let effective_url = proxy_url.filter(|s| !s.trim().is_empty());
    // 只调用 build_client 来验证，但不应用
    build_client(effective_url)?;
    Ok(())
}

/// 应用代理配置（假设已验证）
///
/// 直接应用代理配置到全局客户端，不做额外验证。
/// 应在 validate_proxy 成功后调用。
///
/// # Arguments
/// * `proxy_url` - 代理 URL，None 或空字符串表示跟随系统代理
pub fn apply_proxy(proxy_url: Option<&str>) -> Result<(), String> {
    let effective_url = proxy_url.filter(|s| !s.trim().is_empty());
    let no_proxy = current_no_proxy_rules(effective_url.is_none());
    let client = build_client_from_with_rules(base_builder(), effective_url, &no_proxy)?;
    let mut state = PROXY_STATE.write().map_err(|e| {
        log::error!("[GlobalProxy] [GP-001] Failed to acquire write lock: {e}");
        "Failed to update proxy: lock poisoned".to_string()
    })?;
    let next = ProxyHttpState {
        proxy_url: effective_url.map(str::to_owned),
        no_proxy,
        client: Some(client),
        generation: state.generation.wrapping_add(1),
        no_redirect: None,
        https_only: None,
    };
    let previous = std::mem::replace(&mut *state, next);
    drop(state);
    drop(previous);

    log::info!(
        "[GlobalProxy] Applied: {}",
        effective_url
            .map(mask_url)
            .unwrap_or_else(|| "direct connection".to_string())
    );

    Ok(())
}

/// 按当前系统代理状态新建的候选客户端，不改动全局客户端
///
/// reqwest 只在构建客户端时解析一次系统代理：系统代理在应用运行期间退出或更换端口，
/// 全局客户端不会感知，之后每个请求都往旧端口建连接、立刻被拒，直到重启应用。
/// 连接被拒的请求可以用这里的候选客户端重试一次，成功后再用
/// [`adopt_system_proxy_candidate`] 替换全局客户端。
///
/// 配置了显式代理时返回 `None`：显式代理由用户管理，新建只会得到同样的配置。
/// 返回值带新建时看到的全局代际。
pub(crate) fn system_proxy_candidate() -> Option<(Client, u64)> {
    let generation = {
        let state = PROXY_STATE.read().ok()?;
        if state.proxy_url.is_some() {
            return None;
        }
        state.generation
    };
    let no_proxy = current_no_proxy_rules(true);
    let client = build_client_from_with_rules(base_builder(), None, &no_proxy).ok()?;
    Some((client, generation))
}

/// 用重试成功的候选客户端替换全局客户端，辅助客户端随之失效、按需重建
///
/// 候选新建后全局代际已变（别的请求先替换了，或用户改了代理设置）就放弃：
/// 全局客户端已经更新，再替换只会白白丢掉它的连接池。
pub(crate) fn adopt_system_proxy_candidate(candidate: Client, generation: u64) {
    let no_proxy = current_no_proxy_rules(true);
    let Ok(mut state) = PROXY_STATE.write() else {
        log::warn!("[GlobalProxy] [GP-010] Failed to adopt system-proxy client: lock poisoned");
        return;
    };
    if state.generation != generation {
        return;
    }
    state.client = Some(candidate);
    state.no_proxy = no_proxy;
    state.generation = generation.wrapping_add(1);
    state.no_redirect = None;
    state.https_only = None;
    drop(state);
    log::info!("[GlobalProxy] [GP-011] System proxy changed, rebuilt client for the current one");
}

/// 全局客户端的代际，每次替换递增
#[cfg(test)]
pub(crate) fn generation() -> u64 {
    PROXY_STATE
        .read()
        .map(|state| state.generation)
        .unwrap_or(0)
}

fn fallback_client() -> Client {
    log::warn!("[GlobalProxy] [GP-004] Client not initialized, using fallback");
    build_client(None).unwrap_or_default()
}

/// 获取配置了代理的客户端。未设置代理时，客户端跟随系统代理。
pub fn get() -> Client {
    PROXY_STATE
        .read()
        .ok()
        .and_then(|state| state.client.clone())
        .unwrap_or_else(fallback_client)
}

/// 按目标地址判断是否应绕过代理（本机地址或命中当前生效的 `NO_PROXY` / 系统例外规则）
pub(crate) fn should_bypass_proxy(url: &str) -> bool {
    if is_loopback_url(url) {
        return true;
    }
    if let Ok(state) = PROXY_STATE.read() {
        if state.client.is_some() {
            return state.no_proxy.matches_url_str(url);
        }
    }
    current_no_proxy_rules(true).matches_url_str(url)
}

/// 按目标地址取客户端：本机或命中 `NO_PROXY` 时直连，其余同 [`get`]
///
/// reqwest 不会自动绕开本机地址：配了全局代理时 `Proxy::all` 对所有目标生效，
/// 跟随系统代理时也只认 `NO_PROXY` 环境变量（macOS 不读「不使用代理的主机」）。
/// 本机或例外列表命中地址因此会直接直连，不经代理中转。
pub fn get_for_url(url: &str) -> Client {
    if should_bypass_proxy(url) {
        direct_client()
    } else {
        get()
    }
}

/// 从同一份配置读取转发所需的代理 URL 和客户端。本机或命中 `NO_PROXY` 时使用直连客户端。
pub(crate) fn upstream_for_url(url: &str) -> (Option<String>, Client) {
    if is_loopback_url(url) {
        return (None, direct_client());
    }
    if let Ok(state) = PROXY_STATE.read() {
        if state.client.is_some() {
            if state.no_proxy.matches_url_str(url) {
                return (None, direct_client());
            }
            if let Some(client) = state.client.clone() {
                return (state.proxy_url.clone(), client);
            }
        }
    }
    if current_no_proxy_rules(true).matches_url_str(url) {
        return (None, direct_client());
    }
    (None, fallback_client())
}

fn direct_client() -> Client {
    DIRECT_CLIENT
        .get_or_init(|| {
            base_builder().no_proxy().build().unwrap_or_else(|e| {
                log::warn!("[GlobalProxy] Failed to build direct client: {e}");
                Client::new()
            })
        })
        .clone()
}

/// 地址的主机是不是本机：`localhost`、`*.localhost`、`127.0.0.0/8`、`::1`
pub fn is_loopback_url(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url.trim()) else {
        return false;
    };
    match parsed.host() {
        Some(url::Host::Domain(domain)) => host_is_loopback(domain),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        None => false,
    }
}

fn host_is_loopback(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    if host.eq_ignore_ascii_case("localhost") || host.to_ascii_lowercase().ends_with(".localhost") {
        return true;
    }
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

/// 获取当前代理 URL
///
/// 返回当前配置的代理 URL，None 表示未显式配置代理（默认跟随系统代理）。
pub fn get_current_proxy_url() -> Option<String> {
    PROXY_STATE
        .read()
        .ok()
        .and_then(|state| state.proxy_url.clone())
}

/// 两种客户端共用的参数
fn base_builder() -> reqwest::ClientBuilder {
    Client::builder()
        .timeout(Duration::from_secs(600))
        .connect_timeout(Duration::from_secs(30))
        .pool_max_idle_per_host(10)
        .tcp_keepalive(Duration::from_secs(60))
        // 禁用 reqwest 自动解压：防止 reqwest 覆盖客户端原始 accept-encoding header。
        // 响应解压由 response_processor 根据 content-encoding 手动处理。
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
}

#[derive(Clone, Copy)]
enum SecondarySlot {
    NoRedirect,
    HttpsOnly,
}

fn build_no_redirect_client(proxy_url: Option<&str>) -> Result<Client, String> {
    build_client_from(
        base_builder().redirect(reqwest::redirect::Policy::none()),
        proxy_url,
    )
}

fn build_https_only_client(proxy_url: Option<&str>) -> Result<Client, String> {
    build_client_from(base_builder().https_only(true), proxy_url)
}

fn get_or_init_secondary(slot: SecondarySlot) -> Result<Client, String> {
    loop {
        let (generation, proxy_url) = {
            let state = PROXY_STATE
                .read()
                .map_err(|_| "Failed to read HTTP client state: lock poisoned".to_string())?;
            let cached = match slot {
                SecondarySlot::NoRedirect => state.no_redirect.as_ref(),
                SecondarySlot::HttpsOnly => state.https_only.as_ref(),
            };
            if let Some(client) = cached {
                return Ok(client.clone());
            }
            (state.generation, state.proxy_url.clone())
        };

        let client = match slot {
            SecondarySlot::NoRedirect => build_no_redirect_client(proxy_url.as_deref())?,
            SecondarySlot::HttpsOnly => build_https_only_client(proxy_url.as_deref())?,
        };

        let mut state = PROXY_STATE
            .write()
            .map_err(|_| "Failed to update HTTP client state: lock poisoned".to_string())?;
        if state.generation != generation {
            // 构建期间代理配置已变更：丢弃旧实例并按新配置重试，避免暴露过期客户端或覆写新代际
            continue;
        }
        let target = match slot {
            SecondarySlot::NoRedirect => &mut state.no_redirect,
            SecondarySlot::HttpsOnly => &mut state.https_only,
        };
        return Ok(target.get_or_insert(client).clone());
    }
}

fn direct_no_redirect_client() -> Result<Client, String> {
    if let Some(client) = DIRECT_NO_REDIRECT_CLIENT.get() {
        return Ok(client.clone());
    }
    let client = base_builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))?;
    let _ = DIRECT_NO_REDIRECT_CLIENT.set(client.clone());
    Ok(DIRECT_NO_REDIRECT_CLIENT.get().cloned().unwrap_or(client))
}

/// 不跟随重定向的客户端，代理设置与全局客户端一致。带自定义凭据请求头（如 `x-dsh-auth-token`）
/// 的请求用它：reqwest 跨主机重定向时只剥掉标准认证头，自定义头会被带到新主机。
pub fn no_redirect() -> Result<Client, String> {
    get_or_init_secondary(SecondarySlot::NoRedirect)
}

/// 只走 https 的客户端（跳转到 http 直接报错），代理设置与全局客户端一致。
/// 带 `Authorization` 的请求用它：reqwest 只在换主机或换端口时去掉认证头，同主机
/// 同端口从 https 跳到 http（非默认端口时会发生）会把凭据明文发出去。
pub fn https_only() -> Result<Client, String> {
    get_or_init_secondary(SecondarySlot::HttpsOnly)
}

/// A one-off no-redirect client for an explicit proxy (`None` follows the system
/// proxy), leaving the saved global proxy untouched.
pub(crate) fn no_redirect_with_proxy(
    proxy_url: Option<&str>,
    timeout: Duration,
) -> Result<Client, String> {
    build_client_from(
        base_builder()
            .timeout(timeout)
            .connect_timeout(timeout.min(Duration::from_secs(5)))
            .redirect(reqwest::redirect::Policy::none()),
        proxy_url,
    )
}

/// 用调用方自己的参数建客户端，代理规则同 [`get_for_url`]：本机或命中 `NO_PROXY` 时直连，
/// 其余走设置里的全局代理，没配时跟随系统代理。
pub(crate) fn build_for_url(builder: reqwest::ClientBuilder, url: &str) -> Result<Client, String> {
    if should_bypass_proxy(url) {
        return builder
            .no_proxy()
            .build()
            .map_err(|e| format!("Failed to build HTTP client: {e}"));
    }
    build_client_from(builder, get_current_proxy_url().as_deref())
}

/// 不跟随重定向、按目标地址选代理的客户端：本机或命中 `NO_PROXY` 时直连，其余同 [`no_redirect`]。
pub fn no_redirect_for_url(url: &str) -> Result<Client, String> {
    if should_bypass_proxy(url) {
        direct_no_redirect_client()
    } else {
        no_redirect()
    }
}

/// 按指定代理地址和超时构建一次性客户端（设置页“测试连接”使用），
/// 代理校验与 `socks5` 远程解析语义和全局客户端保持一致。
pub(crate) fn temporary_client_with_proxy(
    proxy_url: &str,
    timeout: Duration,
) -> Result<Client, String> {
    build_client_from(
        base_builder().timeout(timeout).connect_timeout(timeout),
        Some(proxy_url),
    )
}

/// 构建 HTTP 客户端
fn build_client(proxy_url: Option<&str>) -> Result<Client, String> {
    build_client_from(base_builder(), proxy_url)
}

fn build_client_from(
    builder: reqwest::ClientBuilder,
    proxy_url: Option<&str>,
) -> Result<Client, String> {
    let no_proxy = current_no_proxy_rules(proxy_url.is_none());
    build_client_from_with_rules(builder, proxy_url, &no_proxy)
}

fn build_client_from_with_rules(
    mut builder: reqwest::ClientBuilder,
    proxy_url: Option<&str>,
    no_proxy: &NoProxyRules,
) -> Result<Client, String> {
    // 有代理地址则使用代理，否则跟随系统代理
    if let Some(url) = proxy_url {
        // 先验证 URL 格式和 scheme
        let parsed = url::Url::parse(url).map_err(|e| format!("Invalid proxy URL: {e}"))?;

        let scheme = parsed.scheme();
        if !["http", "https", "socks5", "socks5h"].contains(&scheme) {
            return Err(format!(
                "Invalid proxy scheme '{}' in URL '{}'. Supported: http, https, socks5, socks5h",
                scheme,
                mask_url(url)
            ));
        }

        // socks5 语义下 reqwest 在本地解析目标域名，只把 IP 字面量交给代理；
        // http(s):// 的 CONNECT 与 socks5h:// 都把域名交给代理。同一代理端口因 scheme
        // 不同会走出两种分流结果，因此统一按远程解析发出（保存的 URL 保持原样）。
        let effective = with_remote_dns(parsed);
        if no_proxy.is_empty() {
            let proxy = reqwest::Proxy::all(effective.as_str())
                .map_err(|e| format!("Invalid proxy URL '{}': {}", mask_url(url), e))?;
            builder = builder.proxy(proxy);
        } else {
            let rules = no_proxy.clone();
            let proxy_target = effective.as_str().to_string();
            let proxy = reqwest::Proxy::custom(move |target| {
                if rules.matches_url_str(target.as_str()) {
                    None
                } else {
                    Some(proxy_target.clone())
                }
            });
            builder = builder.proxy(proxy);
        }
        log::debug!(
            "[GlobalProxy] Proxy configured: {}",
            mask_url(effective.as_str())
        );
    } else {
        // 未设置全局代理时，跟随系统代理；
        // 若系统代理指向本机，禁用系统代理避免自环；
        // 若配置了 NO_PROXY / Windows 例外规则（含通配符或 <local>），使用统一的自定义匹配器
        if system_proxy_points_to_loopback() {
            builder = builder.no_proxy();
            log::warn!(
                "[GlobalProxy] System proxy points to localhost, bypassing to avoid recursion"
            );
        } else if let Some(system_proxies) = resolve_system_proxies_when_bypass_needed(no_proxy) {
            let rules = no_proxy.clone();
            let proxy = reqwest::Proxy::custom(move |target| {
                if rules.matches_url_str(target.as_str()) {
                    None
                } else {
                    system_proxies
                        .proxy_for_scheme(target.scheme())
                        .map(|u| u.as_str().to_string())
                }
            });
            builder = builder.proxy(proxy);
            log::debug!(
                "[GlobalProxy] Following system proxy with {} custom bypass rule(s)",
                no_proxy.rules.len()
            );
        } else {
            log::debug!("[GlobalProxy] Following system proxy (no explicit proxy configured)");
        }
    }

    builder
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))
}

/// 把 `socks5://` 改写为 `socks5h://`（目标域名交给代理解析），其余 scheme 原样返回。
///
/// 只影响交给 reqwest 的地址，不改变保存的原始代理配置。
fn with_remote_dns(mut proxy: url::Url) -> url::Url {
    if proxy.scheme() == "socks5" {
        let _ = proxy.set_scheme("socks5h");
    }
    proxy
}

fn system_proxy_points_to_loopback() -> bool {
    const KEYS: [&str; 6] = [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ];

    KEYS.iter()
        .filter_map(|key| env::var(key).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .any(|value| proxy_points_to_loopback(&value))
}

fn proxy_points_to_loopback(value: &str) -> bool {
    // 检查是否指向 CC Switch 自己的代理端口
    // 只有指向自己的代理才需要跳过，避免递归
    fn is_cc_switch_proxy_port(port: Option<u16>) -> bool {
        let cc_switch_port = get_proxy_port();
        port == Some(cc_switch_port)
    }

    if let Ok(parsed) = url::Url::parse(value) {
        if let Some(host) = parsed.host_str() {
            // 只有当主机是 loopback 且端口是 CC Switch 的端口时才返回 true
            return host_is_loopback(host) && is_cc_switch_proxy_port(parsed.port());
        }
        return false;
    }

    let with_scheme = format!("http://{value}");
    if let Ok(parsed) = url::Url::parse(&with_scheme) {
        if let Some(host) = parsed.host_str() {
            return host_is_loopback(host) && is_cc_switch_proxy_port(parsed.port());
        }
    }

    false
}

/// 隐藏 URL 中的敏感信息（用于日志）
pub fn mask_url(url: &str) -> String {
    if let Ok(parsed) = url::Url::parse(url) {
        // 隐藏用户名和密码，保留 scheme、host 和端口
        let host = parsed.host_str().unwrap_or("?");
        match parsed.port() {
            Some(port) => format!("{}://{}:{}", parsed.scheme(), host, port),
            None => format!("{}://{}", parsed.scheme(), host),
        }
    } else {
        // 无法定位凭据边界时，连 URL 前缀也不能写入日志。
        "<invalid URL>".to_string()
    }
}

/// 代理环境变量是进程级的：改它的测试要拿这把锁，并标记 `#[serial_test::serial]`
#[cfg(test)]
pub(crate) fn lock_proxy_env() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<std::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 代理相关测试的夹具
#[cfg(test)]
pub(crate) mod test_support {
    use super::{apply_proxy, get_current_proxy_url, lock_proxy_env};
    use crate::test_support::EnvVars;
    use std::sync::MutexGuard;

    const PROXY_KEYS: [&str; 6] = [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
    ];
    const BYPASS_KEYS: [&str; 2] = ["NO_PROXY", "no_proxy"];

    /// 用环境变量模拟系统代理的来去：reqwest 优先读环境变量里的代理，其次才是系统设置
    ///
    /// Drop 时还原环境变量和全局代理配置。
    pub(crate) struct SystemProxyEnv {
        _lock: MutexGuard<'static, ()>,
        vars: Option<EnvVars>,
        previous_proxy_url: Option<String>,
    }

    impl SystemProxyEnv {
        /// 进入「没有系统代理」的状态
        pub(crate) fn enter() -> Self {
            let env = Self {
                _lock: lock_proxy_env(),
                vars: Some(
                    PROXY_KEYS
                        .iter()
                        .chain(BYPASS_KEYS.iter())
                        .fold(EnvVars::new(), |vars, key| vars.remove(key)),
                ),
                previous_proxy_url: get_current_proxy_url(),
            };
            env.set(None);
            env
        }

        /// 切换「系统代理」：`None` 表示代理已退出
        ///
        /// 没有代理时把所有地址放进 NO_PROXY：测试机上可能真开着系统代理，这样请求一定直连。
        pub(crate) fn set(&self, proxy: Option<&str>) {
            self.clear_no_proxy();
            match proxy {
                Some(proxy) => std::env::set_var("HTTP_PROXY", proxy),
                None => std::env::set_var("NO_PROXY", "0.0.0.0/0,::/0"),
            }
        }

        /// 清空 `NO_PROXY` / `no_proxy`，用于测试显式代理或无例外列表场景
        pub(crate) fn clear_no_proxy(&self) {
            std::env::remove_var("NO_PROXY");
            std::env::remove_var("no_proxy");
        }

        /// 设置 `NO_PROXY` 并清掉小写 `no_proxy`
        #[cfg(test)]
        pub(crate) fn set_no_proxy(&self, value: &str) {
            std::env::remove_var("no_proxy");
            std::env::set_var("NO_PROXY", value);
        }
    }

    impl Drop for SystemProxyEnv {
        fn drop(&mut self) {
            // 先还原环境变量再重建全局客户端，别把测试里的代理状态带出去
            drop(self.vars.take());
            let _ = apply_proxy(self.previous_proxy_url.as_deref());
        }
    }

    /// 起一个只回 200 的一次性本机 HTTP 服务（最多 4 个连接），返回它的地址
    pub(crate) fn spawn_ok_server() -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(4) {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                );
            }
        });
        format!("http://{addr}")
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::spawn_ok_server;
    use super::*;
    use crate::proxy::error::{classify_reqwest_error, NetworkErrorKind};

    #[test]
    fn test_mask_url() {
        assert_eq!(mask_url("http://127.0.0.1:7890"), "http://127.0.0.1:7890");
        assert_eq!(
            mask_url("http://user:pass@127.0.0.1:7890"),
            "http://127.0.0.1:7890"
        );
        assert_eq!(
            mask_url("socks5://admin:secret@proxy.example.com:1080"),
            "socks5://proxy.example.com:1080"
        );
        // 无端口的 URL 不应显示 ":?"
        assert_eq!(
            mask_url("http://proxy.example.com"),
            "http://proxy.example.com"
        );
        assert_eq!(
            mask_url("https://user:pass@proxy.example.com"),
            "https://proxy.example.com"
        );
    }

    #[test]
    fn test_mask_url_hides_unparseable_input() {
        // 包括曾在截断时切到多字节字符中间的输入。
        for bad in [
            "这是一个无效的代理地址不能解析",
            "http://user:pass@",
            "socks5://user:pass@host:bad",
        ] {
            assert_eq!(mask_url(bad), "<invalid URL>");
        }
    }

    #[test]
    fn test_is_loopback_url() {
        for url in [
            "http://localhost:11434",
            "http://LOCALHOST",
            "http://localhost./v1",
            "http://127.0.0.1:1234/v1",
            "http://127.1.2.3",
            "http://[::1]:8000",
            "http://[::ffff:127.0.0.1]:8000",
            "http://foo.localhost",
            "https://Api.LocalHost:8443/v1",
        ] {
            assert!(is_loopback_url(url), "{url} should be loopback");
        }
        for url in [
            "http://192.168.1.10:11434",
            "http://10.0.0.2",
            "https://example.com",
            "https://localhost.evil.com",
            "https://evillocalhost",
            "http://[::2]",
            "localhost:11434",
            "",
        ] {
            assert!(!is_loopback_url(url), "{url} should not be loopback");
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_loopback_target_bypasses_unreachable_proxy() {
        let env = test_support::SystemProxyEnv::enter();
        env.clear_no_proxy();
        let url = spawn_ok_server();
        // 代理指向一个连不上的端口：经代理的客户端连本机服务也会失败（缺口本身）
        let proxied = build_client(Some("http://127.0.0.1:1")).unwrap();
        assert!(proxied
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .is_err());
        // 本机地址选到的直连客户端不受代理影响
        assert!(is_loopback_url(&url));
        let (proxy_url, client) = upstream_for_url(&url);
        assert!(proxy_url.is_none());
        let resp = client
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .expect("direct client should reach the local server");
        assert_eq!(resp.status().as_u16(), 200);
    }

    #[test]
    fn test_with_remote_dns_rewrites_socks5() {
        let url = url::Url::parse("socks5://127.0.0.1:1080").unwrap();
        assert_eq!(with_remote_dns(url).as_str(), "socks5h://127.0.0.1:1080");

        // 凭据等其他部分保持不变
        let url = url::Url::parse("socks5://user:pass@proxy.example.com:1080").unwrap();
        assert_eq!(
            with_remote_dns(url).as_str(),
            "socks5h://user:pass@proxy.example.com:1080"
        );
    }

    #[test]
    fn test_with_remote_dns_keeps_other_schemes() {
        for raw in [
            "socks5h://127.0.0.1:1080",
            "http://127.0.0.1:7890",
            "https://proxy.example.com:443",
        ] {
            let url = url::Url::parse(raw).unwrap();
            assert_eq!(with_remote_dns(url), url::Url::parse(raw).unwrap());
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn socks5_clients_send_target_hostname_to_proxy() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let env = test_support::SystemProxyEnv::enter();
        env.clear_no_proxy();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = format!("socks5://{}", listener.local_addr().unwrap());
        let timeout = Duration::from_secs(5);
        for client in [
            build_client(Some(&proxy)).unwrap(),
            temporary_client_with_proxy(&proxy, timeout).unwrap(),
        ] {
            // localhost 本地可解析；若退回本地 DNS，CONNECT 里会是 IP 而不是域名。
            let request = client.head("https://localhost/").timeout(timeout).send();
            let check_connect = async {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut greeting = [0; 3];
                stream.read_exact(&mut greeting).await.unwrap();
                assert_eq!(greeting, [5, 1, 0]);
                stream.write_all(&[5, 0]).await.unwrap();

                let mut header = [0; 4];
                stream.read_exact(&mut header).await.unwrap();
                assert_eq!(header, [5, 1, 0, 3], "expected a domain in SOCKS5 CONNECT");
                let mut host = vec![0; stream.read_u8().await.unwrap() as usize];
                stream.read_exact(&mut host).await.unwrap();
                assert_eq!(host, b"localhost");
            };
            // 只检查握手，不建立到目标的连接。
            tokio::select! {
                () = check_connect => {}
                result = request => panic!("request ended before SOCKS5 CONNECT: {result:?}"),
            }
        }
    }

    #[test]
    fn malformed_proxy_url_does_not_expose_credentials() {
        let url = "socks5://user:pass@127.0.0.1:invalid";
        let error = build_client(Some(url)).expect_err("invalid port should be rejected");
        assert!(error.contains("Invalid proxy URL"));
        assert!(!error.contains("user") && !error.contains("pass"));
    }

    #[test]
    fn test_build_client_direct() {
        let result = build_client(None);
        assert!(result.is_ok());
    }

    #[test]
    fn test_build_client_invalid_url() {
        // reqwest::Proxy::all 对某些无效 URL 不会立即报错
        // 使用明确无效的 scheme 来触发错误
        let result = build_client(Some("invalid-scheme://127.0.0.1:7890"));
        assert!(result.is_err(), "Should reject invalid proxy scheme");
    }

    #[test]
    #[serial_test::serial]
    fn test_proxy_points_to_loopback() {
        // 设置 CC Switch 代理端口为 15721（默认值）
        set_proxy_port(15721);

        // 只有指向 CC Switch 自己端口的 loopback 地址才返回 true
        assert!(proxy_points_to_loopback("http://127.0.0.1:15721"));
        assert!(proxy_points_to_loopback("socks5://localhost:15721"));
        assert!(proxy_points_to_loopback("127.0.0.1:15721"));

        // 其他 loopback 端口不应该被跳过（允许使用其他本地代理工具）
        assert!(!proxy_points_to_loopback("http://127.0.0.1:7890"));
        assert!(!proxy_points_to_loopback("socks5://localhost:1080"));

        // 非 loopback 地址不应该被跳过
        assert!(!proxy_points_to_loopback("http://192.168.1.10:7890"));
        assert!(!proxy_points_to_loopback("http://192.168.1.10:15721"));
    }

    #[test]
    #[serial_test::serial]
    fn test_system_proxy_points_to_loopback() {
        let _guard = lock_proxy_env();

        // 设置 CC Switch 代理端口
        set_proxy_port(15721);

        let keys = [
            "HTTP_PROXY",
            "http_proxy",
            "HTTPS_PROXY",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
        ];

        for key in &keys {
            std::env::remove_var(key);
        }

        // 指向 CC Switch 端口的代理应该被跳过
        std::env::set_var("HTTP_PROXY", "http://127.0.0.1:15721");
        assert!(system_proxy_points_to_loopback());

        // 指向其他端口的本地代理不应该被跳过
        std::env::set_var("HTTP_PROXY", "http://127.0.0.1:7890");
        assert!(!system_proxy_points_to_loopback());

        // 非 loopback 地址不应该被跳过
        std::env::set_var("HTTP_PROXY", "http://10.0.0.2:7890");
        assert!(!system_proxy_points_to_loopback());

        for key in &keys {
            std::env::remove_var(key);
        }
    }

    #[tokio::test]
    async fn test_no_redirect_for_url_reuses_keep_alive_connection() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_srv = accepts.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                accepts_srv.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    while let Ok(n) = stream.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                        let resp =
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok";
                        if stream.write_all(resp).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });

        let url = format!("http://{addr}/ping");
        for _ in 0..10 {
            let body = no_redirect_for_url(&url)
                .unwrap()
                .get(&url)
                .send()
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap();
            assert_eq!(body.as_ref(), b"ok");
        }
        server.abort();

        assert!(
            accepts.load(Ordering::SeqCst) <= 2,
            "cached no_redirect_for_url client should reuse keep-alive TCP connection"
        );
    }

    #[test]
    #[serial_test::serial]
    fn test_secondary_clients_lazy_init_and_invalidate_on_proxy_change() {
        // 先确保全局客户端处于直连态；辅助槽位应保持未构建
        apply_proxy(None).expect("reset proxy to direct");
        let gen_before = {
            let state = PROXY_STATE.read().unwrap();
            assert!(state.no_redirect.is_none());
            assert!(state.https_only.is_none());
            state.generation
        };

        // 首次调用按需构建对应槽位，不触碰另一个槽位
        let _ = no_redirect().expect("lazy build no_redirect");
        {
            let state = PROXY_STATE.read().unwrap();
            assert!(state.no_redirect.is_some());
            assert!(state.https_only.is_none());
        }

        let _ = https_only().expect("lazy build https_only");
        {
            let state = PROXY_STATE.read().unwrap();
            assert!(state.no_redirect.is_some());
            assert!(state.https_only.is_some());
        }

        // 无效代理 URL 不能破坏现有缓存与代理记录
        assert!(apply_proxy(Some("://bad-proxy")).is_err());
        {
            let state = PROXY_STATE.read().unwrap();
            assert_eq!(state.generation, gen_before);
            assert!(state.no_redirect.is_some());
            assert!(state.https_only.is_some());
        }

        // 切换有效代理后递增代际并清空辅助槽位，后续首次调用按新代理重建
        apply_proxy(Some("http://127.0.0.1:7890")).expect("apply valid proxy");
        {
            let state = PROXY_STATE.read().unwrap();
            assert_eq!(state.generation, gen_before.wrapping_add(1));
            assert_eq!(state.proxy_url.as_deref(), Some("http://127.0.0.1:7890"));
            assert!(state.no_redirect.is_none());
            assert!(state.https_only.is_none());
        }

        let _ = no_redirect().expect("rebuild no_redirect with new proxy");
        assert!(PROXY_STATE.read().unwrap().no_redirect.is_some());

        // 还原直连状态，避免影响同进程其他测试
        apply_proxy(None).expect("restore direct proxy");
    }

    /// 客户端在构建时读一次系统代理：之后代理退出，已构建的客户端还往代理端口连，新建的才直连
    #[tokio::test]
    #[serial_test::serial]
    async fn test_system_proxy_is_resolved_when_client_is_built() {
        let env = test_support::SystemProxyEnv::enter();
        let url = spawn_ok_server();

        env.set(Some("http://127.0.0.1:1"));
        let while_proxy_running = build_client(None).expect("build client while proxy is running");
        let error = while_proxy_running
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .expect_err("client built with the proxy keeps tunneling to it");
        assert_eq!(classify_reqwest_error(&error), NetworkErrorKind::Refused);

        env.set(None);
        let after_proxy_quit = build_client(None).expect("build client after proxy quits");
        let response = after_proxy_quit
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .expect("client built afterwards connects directly");
        assert_eq!(response.status().as_u16(), 200);
    }

    #[test]
    #[serial_test::serial]
    fn test_system_proxy_candidate_not_offered_for_explicit_proxy() {
        let _env = test_support::SystemProxyEnv::enter();
        apply_proxy(Some("http://127.0.0.1:1")).expect("apply explicit proxy");

        // 显式代理由用户管理：新建客户端只会得到同样的配置，没有候选可言
        assert!(system_proxy_candidate().is_none());
    }

    /// 候选客户端重试成功后替换全局客户端，之后所有调用方都不再经过期的代理
    #[tokio::test]
    #[serial_test::serial]
    async fn test_adopted_system_proxy_candidate_replaces_global_client() {
        let env = test_support::SystemProxyEnv::enter();
        let url = spawn_ok_server();

        env.set(Some("http://127.0.0.1:1"));
        apply_proxy(None).expect("build global client while proxy is running");
        env.set(None);
        assert!(
            get()
                .get(&url)
                .timeout(Duration::from_secs(5))
                .send()
                .await
                .is_err(),
            "global client still tunnels to the quit proxy"
        );

        let (candidate, seen) = system_proxy_candidate().expect("no explicit proxy");
        assert_eq!(
            candidate
                .get(&url)
                .timeout(Duration::from_secs(5))
                .send()
                .await
                .expect("candidate follows the current system proxy")
                .status()
                .as_u16(),
            200
        );

        // 新建之后全局代际已变（别的请求先替换了）：过期候选不覆盖新的全局客户端
        adopt_system_proxy_candidate(candidate.clone(), seen.wrapping_sub(1));
        assert_eq!(generation(), seen);
        assert!(get()
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .is_err());

        adopt_system_proxy_candidate(candidate, seen);
        assert_eq!(generation(), seen.wrapping_add(1));
        assert_eq!(
            get()
                .get(&url)
                .timeout(Duration::from_secs(5))
                .send()
                .await
                .expect("global client replaced by the candidate")
                .status()
                .as_u16(),
            200
        );
    }

    #[test]
    fn test_no_proxy_rules_matching() {
        assert!(!NoProxyRules::parse("").matches_url_str("https://api.openai.com/v1"));

        // Wildcard IPv4 prefix, glob domains, suffixes, CIDRs, exact IPs, ports, and <local>
        let rules = NoProxyRules::parse(
            "61.47.*, 10.*, 192.168.1.*, *.corp.local, .internal.dev, 172.16.0.0/12, fd00::/8, 192.0.2.10:8080, api.port-only.test:8443, api.https-default.test:443, [2001:db8::1]:9000, <local>",
        );

        for bypassed in [
            "http://61.47.1.2/v1",
            "https://61.47.255.254:8443/v1",
            "http://[::ffff:61.47.1.2]/v1",
            "http://10.0.0.1:8080/",
            "http://192.168.1.99/",
            "https://ai.corp.local/v1",
            "https://deep.ai.corp.local/",
            "https://internal.dev/v1",
            "https://svc.internal.dev/v1",
            "http://172.16.5.4/v1",
            "http://172.31.255.255/v1",
            "http://[fd12::1]:3000/",
            "http://192.0.2.10:8080/",
            "https://api.port-only.test:8443/v1",
            "https://api.https-default.test/v1",
            "http://[2001:db8::1]:9000/",
            "http://intranet/v1",
            "http://localhost:3000/",
            "http://127.0.0.1:11434/",
            "http://[::1]:11434/",
        ] {
            assert!(rules.matches_url_str(bypassed), "{bypassed} should bypass");
        }

        for proxied in [
            "http://61.470.1.2/v1",
            "http://100.0.0.1/v1",
            "http://192.168.2.1/v1",
            "https://evilcorp.local/v1",
            "https://corp.local/v1",
            "https://evilinternal.dev/v1",
            "http://172.32.0.1/v1",
            "http://192.0.2.10:9090/",
            "https://api.port-only.test/v1",
            "http://api.port-only.test/v1",
            "https://api.https-default.test:8443/v1",
            "http://[2001:db8::1]:9001/",
            "https://api.openai.com/v1",
            "http://8.8.8.8/v1",
            "http://0.0.0.0:1/v1",
        ] {
            assert!(
                !rules.matches_url_str(proxied),
                "{proxied} should NOT bypass"
            );
        }

        // Windows semicolon-delimited ProxyOverride style + catch-all rules
        let win_rules = NoProxyRules::parse("localhost;61.47.*;<local>");
        assert!(win_rules.matches_url_str("http://61.47.8.9/v1"));
        assert!(win_rules.matches_url_str("http://gateway-box/v1"));
        assert!(!win_rules.matches_url_str("https://api.anthropic.com/v1"));

        let all_rules = NoProxyRules::parse("*");
        assert!(all_rules.matches_url_str("https://api.anthropic.com/v1"));

        let zero_cidr = NoProxyRules::parse("0.0.0.0/0,::/0");
        assert!(zero_cidr.matches_url_str("http://203.0.113.5/"));
        assert!(zero_cidr.matches_url_str("http://[2001:db8::5]/"));
    }

    #[test]
    #[serial_test::serial]
    fn test_no_proxy_env_precedence_uses_lowercase_fallback() {
        let env = test_support::SystemProxyEnv::enter();
        env.clear_no_proxy();

        std::env::set_var("no_proxy", "10.*");
        assert!(env_no_proxy_rules().matches_url_str("http://10.1.2.3/"));

        #[cfg(unix)]
        {
            // Windows env vars are case-insensitive, so setting NO_PROXY overwrites no_proxy there.
            std::env::set_var("NO_PROXY", "  ");
            assert!(env_no_proxy_rules().matches_url_str("http://10.1.2.3/"));
        }

        std::env::set_var("NO_PROXY", "61.47.*");
        let rules = env_no_proxy_rules();
        assert!(rules.matches_url_str("http://61.47.1.2/"));
        assert!(!rules.matches_url_str("http://10.1.2.3/"));
    }

    #[test]
    fn test_parse_windows_proxy_server_formats() {
        let uniform = parse_windows_proxy_server("127.0.0.1:7890").expect("uniform host:port");
        assert_eq!(
            uniform.proxy_for_scheme("http").map(|u| u.as_str()),
            Some("http://127.0.0.1:7890/")
        );
        assert_eq!(
            uniform.proxy_for_scheme("https").map(|u| u.as_str()),
            Some("http://127.0.0.1:7890/")
        );

        let localhost_host_port =
            parse_windows_proxy_server("localhost:7890").expect("localhost host:port");
        assert_eq!(
            localhost_host_port
                .proxy_for_scheme("https")
                .map(|u| u.as_str()),
            Some("http://localhost:7890/")
        );

        let per_proto = parse_windows_proxy_server(
            "http=127.0.0.1:7890;https=127.0.0.1:7891;socks=127.0.0.1:1080",
        )
        .expect("per-protocol assignments");
        assert_eq!(
            per_proto.proxy_for_scheme("http").map(|u| u.as_str()),
            Some("http://127.0.0.1:7890/")
        );
        assert_eq!(
            per_proto.proxy_for_scheme("https").map(|u| u.as_str()),
            Some("http://127.0.0.1:7891/")
        );
        assert_eq!(
            per_proto.proxy_for_scheme("ws").map(|u| u.as_str()),
            Some("socks5h://127.0.0.1:1080")
        );

        assert!(parse_windows_proxy_server("").is_none());
        assert!(parse_windows_proxy_server("   ").is_none());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_explicit_proxy_honors_no_proxy_across_clients() {
        let env = test_support::SystemProxyEnv::enter();
        let url = spawn_ok_server();

        // Without NO_PROXY, explicit unreachable proxy rejects connecting to 127.0.0.1
        env.clear_no_proxy();
        let proxied = build_client(Some("http://127.0.0.1:1")).unwrap();
        assert!(proxied
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .is_err());

        // With wildcard NO_PROXY matching 127.0.*, explicit proxy clients connect directly
        env.set_no_proxy("127.0.*,61.47.*,*.corp.local,<local>");
        let direct_via_build = build_client(Some("http://127.0.0.1:1")).unwrap();
        let resp = direct_via_build
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .expect("build_client should bypass explicit proxy via wildcard NO_PROXY");
        assert_eq!(resp.status().as_u16(), 200);

        apply_proxy(Some("http://127.0.0.1:1")).expect("apply explicit proxy with NO_PROXY");
        let resp_get = get()
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .expect("global client should bypass explicit proxy via NO_PROXY");
        assert_eq!(resp_get.status().as_u16(), 200);

        let resp_no_redirect = no_redirect()
            .expect("no_redirect client")
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .expect("no_redirect client should bypass explicit proxy via NO_PROXY");
        assert_eq!(resp_no_redirect.status().as_u16(), 200);

        let resp_built = build_for_url(base_builder(), &url)
            .expect("build_for_url")
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .expect("build_for_url should bypass via NO_PROXY");
        assert_eq!(resp_built.status().as_u16(), 200);

        // Verify upstream_for_url drops proxy URL for hyper_client tunneling on non-loopback NO_PROXY targets
        for bypass_target in [
            "http://61.47.1.2/v1/messages",
            "https://ai.corp.local/v1/messages",
            "http://intranet/v1/messages",
        ] {
            let (proxy_url, _) = upstream_for_url(bypass_target);
            assert!(
                proxy_url.is_none(),
                "upstream_for_url({bypass_target}) should bypass explicit proxy"
            );
            assert!(should_bypass_proxy(bypass_target));
        }

        let (proxy_url, _) = upstream_for_url("https://api.openai.com/v1/messages");
        assert_eq!(proxy_url.as_deref(), Some("http://127.0.0.1:1"));
        assert!(!should_bypass_proxy("https://api.openai.com/v1/messages"));
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_system_proxy_honors_wildcard_no_proxy() {
        let env = test_support::SystemProxyEnv::enter();
        let url = spawn_ok_server();

        env.set(Some("http://127.0.0.1:1"));
        env.set_no_proxy("127.0.*,61.47.*,*.corp.local,<local>");

        let system_client = build_client(None).expect("build system-proxy client");
        let resp = system_client
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .expect("system proxy client should honor wildcard NO_PROXY");
        assert_eq!(resp.status().as_u16(), 200);

        apply_proxy(None).expect("apply system proxy with wildcard NO_PROXY");
        assert!(should_bypass_proxy("http://61.47.9.10/v1"));
        assert!(should_bypass_proxy("https://llm.corp.local/v1"));
        assert!(should_bypass_proxy("http://ollama-server/api"));
        assert!(!should_bypass_proxy("http://203.0.113.10/v1"));
    }

    #[cfg(unix)]
    #[tokio::test]
    #[serial_test::serial]
    async fn test_no_proxy_bypasses_explicit_proxy_on_non_loopback_routing_helpers() {
        let env = test_support::SystemProxyEnv::enter();
        let non_loopback = spawn_ok_server().replacen("127.0.0.1", "0.0.0.0", 1);
        assert!(!is_loopback_url(&non_loopback));

        env.set_no_proxy("0.0.*");
        apply_proxy(Some("http://127.0.0.1:1")).expect("apply explicit proxy");

        let (upstream_proxy, upstream_client) = upstream_for_url(&non_loopback);
        assert!(upstream_proxy.is_none());
        assert_eq!(
            upstream_client
                .get(&non_loopback)
                .timeout(Duration::from_secs(5))
                .send()
                .await
                .expect("upstream_for_url direct client should succeed")
                .status()
                .as_u16(),
            200
        );
        assert_eq!(
            get_for_url(&non_loopback)
                .get(&non_loopback)
                .timeout(Duration::from_secs(5))
                .send()
                .await
                .expect("get_for_url should bypass via NO_PROXY")
                .status()
                .as_u16(),
            200
        );
        assert_eq!(
            no_redirect_for_url(&non_loopback)
                .expect("no_redirect_for_url")
                .get(&non_loopback)
                .timeout(Duration::from_secs(5))
                .send()
                .await
                .expect("no_redirect_for_url should bypass via NO_PROXY")
                .status()
                .as_u16(),
            200
        );
        assert_eq!(
            build_for_url(base_builder(), &non_loopback)
                .expect("build_for_url")
                .get(&non_loopback)
                .timeout(Duration::from_secs(5))
                .send()
                .await
                .expect("build_for_url should bypass via NO_PROXY")
                .status()
                .as_u16(),
            200
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_explicit_proxy_no_proxy_is_snapshotted_on_apply() {
        let env = test_support::SystemProxyEnv::enter();
        env.clear_no_proxy();
        apply_proxy(Some("http://127.0.0.1:1")).expect("apply explicit proxy without NO_PROXY");

        env.set_no_proxy("61.47.*");
        let (stale_proxy, _) = upstream_for_url("http://61.47.1.2/v1");
        assert_eq!(stale_proxy.as_deref(), Some("http://127.0.0.1:1"));

        apply_proxy(Some("http://127.0.0.1:1")).expect("re-apply explicit proxy with NO_PROXY");
        let (updated_proxy, _) = upstream_for_url("http://61.47.1.2/v1");
        assert!(updated_proxy.is_none());
    }
}
