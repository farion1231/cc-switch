//! 根据供应商官网地址发现并下载图标。
//!
//! 只在用户点击表单里的「获取网站图标」时调用。先抓取官网 HTML，按 `<link rel="icon">`
//! （含 shortcut icon、apple-touch-icon）和 `<link rel="manifest">` 声明的图标排序尝试；
//! 站点没有声明或声明的地址都不可用时，再回退到常见的 favicon 路径（`/favicon.ico` 等）。
//!
//! 所有请求都走 [`crate::icon_fetch`] 的不可信下载通道：仅 https、只连公网地址并钉住解析
//! 结果、手动跟随最多 3 跳重定向、不走系统代理、单次请求 5 秒超时与体积上限，图标再做
//! Content-Type / 文件头 / 宽高核对。整个发现过程另有总超时，避免候选很多时一直转圈。
//! 返回的是核对过类型的 data URI，前端仍按上传流程重新编码成 96×96 PNG 预览，用户确认后
//! 才写进表单的图标字段；找不到或失败时返回 i18n key，由前端提示。

use std::collections::HashSet;
use std::time::Duration;

use serde_json::Value;
use url::Url;

use crate::icon_fetch::{fetch_document, fetch_icon_data_uri, parse_icon_url};

const ACCEPT_HTML: &str = "text/html,application/xhtml+xml;q=0.9,*/*;q=0.1";
const ACCEPT_MANIFEST: &str = "application/manifest+json,application/json;q=0.9,*/*;q=0.1";
/// 官网 HTML / manifest 的体积上限，和图标一样流式读取，超过立即放弃
const MAX_DOCUMENT_BYTES: usize = 512 * 1024;
/// 整次发现（页面 + manifest + 候选图标 + favicon 回退）的总时长上限
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(15);
/// 声明图标最多尝试几个；前面的都不合格时交给 favicon 回退，避免一直请求
const MAX_DECLARED_CANDIDATES: usize = 6;
const MAX_MANIFESTS: usize = 2;
const FALLBACK_PATHS: [&str; 4] = [
    "/favicon.ico",
    "/favicon.png",
    "/apple-touch-icon.png",
    "/favicon.svg",
];

/// 返回给前端的错误码，前端映射到 `providerIcon.*` 文案
pub const ERR_INVALID_URL: &str = "providerIcon.invalidUrl";
pub const ERR_NOT_FOUND: &str = "providerIcon.notFound";

/// 按官网地址发现并下载图标；成功返回核对过类型的 data URI。
pub async fn fetch_site_icon(raw_url: &str) -> Result<String, String> {
    let Some(site) = parse_icon_url(raw_url) else {
        log::info!("Rejected site icon URL: {}", crate::url_for_log(raw_url));
        return Err(ERR_INVALID_URL.to_string());
    };
    match tokio::time::timeout(DISCOVERY_TIMEOUT, discover_and_fetch(&site)).await {
        Ok(Some(data_uri)) => Ok(data_uri),
        Ok(None) => Err(ERR_NOT_FOUND.to_string()),
        Err(_) => {
            log::info!(
                "Timed out fetching site icon for {}",
                crate::url_for_log(raw_url)
            );
            Err(ERR_NOT_FOUND.to_string())
        }
    }
}

async fn discover_and_fetch(site: &Url) -> Option<String> {
    let (declared, document_url) = declared_icon_urls(site).await;
    for candidate in declared {
        match fetch_icon_data_uri(candidate.as_str(), true).await {
            Ok(data_uri) => return Some(data_uri),
            Err(reason) => log::debug!(
                "Site icon candidate {} failed: {reason}",
                crate::url_for_log(candidate.as_str())
            ),
        }
    }
    for fallback in fallback_urls(&document_url) {
        match fetch_icon_data_uri(fallback.as_str(), true).await {
            Ok(data_uri) => return Some(data_uri),
            Err(reason) => log::debug!(
                "Site favicon fallback {} failed: {reason}",
                crate::url_for_log(fallback.as_str())
            ),
        }
    }
    log::info!(
        "No usable icon found for {}",
        crate::url_for_log(site.as_str())
    );
    None
}

/// 抓取官网页面（和声明的 manifest），返回按优先级排好的候选图标与页面最终地址
async fn declared_icon_urls(site: &Url) -> (Vec<Url>, Url) {
    let document = match fetch_document(site.as_str(), ACCEPT_HTML, MAX_DOCUMENT_BYTES).await {
        Ok(document) => document,
        Err(reason) => {
            log::debug!(
                "Site page {} could not be fetched: {reason}",
                crate::url_for_log(site.as_str())
            );
            return (Vec::new(), site.clone());
        }
    };
    let final_url = document.final_url.clone();
    if !is_html_content_type(document.content_type.as_deref()) {
        log::debug!(
            "Site page {} is not HTML",
            crate::url_for_log(final_url.as_str())
        );
        return (Vec::new(), final_url);
    }
    let html = String::from_utf8_lossy(&document.body);
    let (mut ranked, manifests) = html_candidates(&html, &final_url);
    for manifest_url in manifests.into_iter().take(MAX_MANIFESTS) {
        let manifest = match fetch_document(
            manifest_url.as_str(),
            ACCEPT_MANIFEST,
            MAX_DOCUMENT_BYTES,
        )
        .await
        {
            Ok(manifest) => manifest,
            Err(reason) => {
                log::debug!(
                    "Manifest {} could not be fetched: {reason}",
                    crate::url_for_log(manifest_url.as_str())
                );
                continue;
            }
        };
        let text = String::from_utf8_lossy(&manifest.body);
        ranked.extend(parse_manifest_icons(&text, &manifest.final_url));
    }
    (sort_and_dedupe_ranked(ranked), final_url)
}

fn fallback_urls(site: &Url) -> Vec<Url> {
    FALLBACK_PATHS
        .iter()
        .filter_map(|path| {
            let mut url = site.clone();
            url.set_path(path);
            url.set_query(None);
            url.set_fragment(None);
            parse_icon_url(url.as_str())
        })
        .collect()
}

fn is_html_content_type(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        let mime = value
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        mime == "text/html" || mime == "application/xhtml+xml"
    })
}

fn sort_and_dedupe_ranked(mut ranked: Vec<(u32, Url)>) -> Vec<Url> {
    // 稳定排序：同优先级的按声明顺序
    ranked.sort_by_key(|candidate| std::cmp::Reverse(candidate.0));
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (_, url) in ranked {
        if seen.insert(url.to_string()) {
            out.push(url);
            if out.len() >= MAX_DECLARED_CANDIDATES {
                break;
            }
        }
    }
    out
}

/// 候选地址必须仍是允许的 https 域名地址（相对地址按页面 / manifest 的最终地址解析）
fn resolve_url(base: &Url, raw: &str) -> Option<Url> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let joined = base.join(raw).ok()?;
    parse_icon_url(joined.as_str())
}

/// 图标的排序优先级：可缩放的（SVG / sizes="any"）最优先，其次按声明的最大边长从大到小；
/// 没写尺寸的按中等（64）处理，排在明确的大尺寸后面、小尺寸前面。
fn candidate_priority(type_hint: Option<&str>, sizes: Option<&str>) -> u32 {
    let scalable = type_hint.is_some_and(|value| value.to_ascii_lowercase().contains("svg"))
        || sizes.is_some_and(|value| {
            value
                .split_ascii_whitespace()
                .any(|token| token.eq_ignore_ascii_case("any"))
        });
    if scalable {
        return 1_000_000;
    }
    match sizes.map(parse_sizes_max_dimension).unwrap_or(0) {
        0 => 64,
        dimension => dimension,
    }
}

fn parse_sizes_max_dimension(sizes: &str) -> u32 {
    sizes
        .split_ascii_whitespace()
        .filter_map(|token| {
            let (width, height) = token.split_once(['x', 'X'])?;
            let width = width.parse::<u32>().ok()?;
            let height = height.parse::<u32>().ok()?;
            Some(width.max(height))
        })
        .max()
        .unwrap_or(0)
}

fn parse_manifest_icons(json: &str, manifest_url: &Url) -> Vec<(u32, Url)> {
    let Ok(value) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let Some(icons) = value.get("icons").and_then(Value::as_array) else {
        return Vec::new();
    };
    icons
        .iter()
        .filter_map(|icon| {
            let src = icon.get("src").and_then(Value::as_str)?;
            let purpose = icon.get("purpose").and_then(Value::as_str).unwrap_or("");
            // 单色 mask 图标不能代表站点原色图标
            if purpose
                .split_ascii_whitespace()
                .any(|token| token.eq_ignore_ascii_case("monochrome"))
            {
                return None;
            }
            let url = resolve_url(manifest_url, src)?;
            let type_hint = icon.get("type").and_then(Value::as_str);
            let sizes = icon.get("sizes").and_then(Value::as_str);
            Some((candidate_priority(type_hint, sizes), url))
        })
        .collect()
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ParsedHtml {
    base_href: Option<String>,
    icons: Vec<HtmlIconLink>,
    manifests: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct HtmlIconLink {
    href: String,
    type_hint: Option<String>,
    sizes: Option<String>,
}

type HtmlAttr = (String, Option<String>);

/// 从页面 HTML 里解析图标与 manifest 声明，并解析成绝对地址、按优先级排列。
fn html_candidates(html: &str, document_url: &Url) -> (Vec<(u32, Url)>, Vec<Url>) {
    let parsed = parse_html_links(html);
    let base = parsed
        .base_href
        .as_deref()
        .and_then(|href| resolve_url(document_url, href))
        .unwrap_or_else(|| document_url.clone());
    let icons = parsed
        .icons
        .iter()
        .filter_map(|link| {
            let url = resolve_url(&base, &link.href)?;
            Some((
                candidate_priority(link.type_hint.as_deref(), link.sizes.as_deref()),
                url,
            ))
        })
        .collect();
    let manifests = parsed
        .manifests
        .iter()
        .filter_map(|href| resolve_url(&base, href))
        .collect();
    (icons, manifests)
}

fn parse_html_links(html: &str) -> ParsedHtml {
    let bytes = html.as_bytes();
    let mut parsed = ParsedHtml::default();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(b"<!--") {
            i = match find_bytes(&bytes[i + 4..], b"-->") {
                Some(relative) => i + 4 + relative + 3,
                None => break,
            };
            continue;
        }
        let rest = &bytes[i + 1..];
        if starts_with_ignore_case(rest, b"script") && is_tag_boundary(rest.get(6).copied()) {
            i = skip_element(bytes, i + 7, b"</script");
            continue;
        }
        if starts_with_ignore_case(rest, b"style") && is_tag_boundary(rest.get(5).copied()) {
            i = skip_element(bytes, i + 6, b"</style");
            continue;
        }
        if starts_with_ignore_case(rest, b"link") && is_tag_boundary(rest.get(4).copied()) {
            let (attrs, next) = parse_attributes(bytes, i + 5);
            handle_link_attributes(&mut parsed, &attrs);
            i = next;
            continue;
        }
        if starts_with_ignore_case(rest, b"base") && is_tag_boundary(rest.get(4).copied()) {
            let (attrs, next) = parse_attributes(bytes, i + 5);
            if parsed.base_href.is_none() {
                if let Some(href) = attr_value(&attrs, "href").map(str::trim) {
                    if !href.is_empty() {
                        parsed.base_href = Some(href.to_string());
                    }
                }
            }
            i = next;
            continue;
        }
        // 其它标签整体跳过，避免把属性值里的 `<link` 当成标签
        if matches!(rest.first().copied(), Some(b) if b.is_ascii_alphabetic() || b == b'/' || b == b'!' || b == b'?')
        {
            i = skip_until_gt(bytes, i + 1);
        } else {
            i += 1;
        }
    }
    parsed
}

fn handle_link_attributes(parsed: &mut ParsedHtml, attrs: &[HtmlAttr]) {
    let Some(href) = attr_value(attrs, "href")
        .map(str::trim)
        .filter(|href| !href.is_empty())
    else {
        return;
    };
    let rel = attr_value(attrs, "rel").unwrap_or_default();
    let tokens: Vec<String> = rel
        .split_ascii_whitespace()
        .map(|token| token.to_ascii_lowercase())
        .collect();
    if tokens.iter().any(|token| {
        matches!(
            token.as_str(),
            "icon" | "apple-touch-icon" | "apple-touch-icon-precomposed"
        )
    }) {
        let type_hint = attr_value(attrs, "type")
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        if type_hint
            .as_deref()
            .is_some_and(|value| !value.to_ascii_lowercase().starts_with("image/"))
        {
            return;
        }
        parsed.icons.push(HtmlIconLink {
            href: href.to_string(),
            type_hint,
            sizes: attr_value(attrs, "sizes")
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
        });
        return;
    }
    if tokens.iter().any(|token| token == "manifest") {
        parsed.manifests.push(href.to_string());
    }
}

fn attr_value<'a>(attrs: &'a [HtmlAttr], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(key, _)| key == name)
        .and_then(|(_, value)| value.as_deref())
}

fn starts_with_ignore_case(haystack: &[u8], prefix: &[u8]) -> bool {
    haystack.len() >= prefix.len() && haystack[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn is_tag_boundary(next: Option<u8>) -> bool {
    match next {
        None => true,
        Some(byte) => byte.is_ascii_whitespace() || byte == b'>' || byte == b'/',
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn find_ignore_case(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle))
}

/// 跳过到当前标签的 `>` 之后；引号里的 `>` 不算结束
fn skip_until_gt(bytes: &[u8], mut i: usize) -> usize {
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let byte = bytes[i];
        match quote {
            Some(active) => {
                if byte == active {
                    quote = None;
                }
            }
            None => match byte {
                b'>' => return i + 1,
                b'"' | b'\'' => quote = Some(byte),
                _ => {}
            },
        }
        i += 1;
    }
    bytes.len()
}

fn skip_element(bytes: &[u8], from: usize, close_tag: &[u8]) -> usize {
    if from >= bytes.len() {
        return bytes.len();
    }
    match find_ignore_case(&bytes[from..], close_tag) {
        Some(relative) => skip_until_gt(bytes, from + relative + close_tag.len()),
        None => bytes.len(),
    }
}

/// 解析从 `i` 开始的标签属性，返回属性列表和 `>` 之后的位置
fn parse_attributes(bytes: &[u8], mut i: usize) -> (Vec<HtmlAttr>, usize) {
    let mut attrs = Vec::new();
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'>' {
            i += 1;
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && !matches!(bytes[i], b'=' | b'>' | b'/')
        {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let name = String::from_utf8_lossy(&bytes[name_start..i]).to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = None;
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() {
                let raw = if matches!(bytes[i], b'"' | b'\'') {
                    let quote = bytes[i];
                    i += 1;
                    let start = i;
                    while i < bytes.len() && bytes[i] != quote {
                        i += 1;
                    }
                    let raw = &bytes[start..i];
                    if i < bytes.len() {
                        i += 1;
                    }
                    raw
                } else {
                    let start = i;
                    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                        i += 1;
                    }
                    &bytes[start..i]
                };
                value = Some(decode_html_entities(&String::from_utf8_lossy(raw)));
            }
        }
        attrs.push((name, value));
    }
    (attrs, i)
}

fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(position) = rest.find('&') {
        out.push_str(&rest[..position]);
        let tail = &rest[position + 1..];
        let decoded = tail.find(';').and_then(|end| {
            let entity = &tail[..end];
            if entity.len() > 10 {
                return None;
            }
            decode_entity(entity).map(|ch| (ch, end))
        });
        match decoded {
            Some((ch, end)) => {
                out.push(ch);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

fn decode_entity(entity: &str) -> Option<char> {
    match entity {
        "amp" => return Some('&'),
        "lt" => return Some('<'),
        "gt" => return Some('>'),
        "quot" => return Some('"'),
        "apos" => return Some('\''),
        _ => {}
    }
    let number = entity.strip_prefix('#')?;
    if let Some(hex) = number.strip_prefix(['x', 'X']) {
        u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
    } else {
        number.parse::<u32>().ok().and_then(char::from_u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(value: &str) -> Url {
        Url::parse(value).unwrap()
    }

    #[test]
    fn rejects_unusable_site_urls_without_network() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        for invalid in [
            "",
            "http://example.com",
            "https://127.0.0.1",
            "https://localhost",
            "https://intranet",
            "https://example.com:8443",
            "https://user:pass@example.com",
            "file:///etc/passwd",
            "data:text/html,<html></html>",
        ] {
            assert_eq!(
                runtime.block_on(fetch_site_icon(invalid)),
                Err(ERR_INVALID_URL.to_string()),
                "{invalid}"
            );
        }
    }

    #[test]
    fn resolves_relative_candidates_only_to_allowed_https_urls() {
        let base = url("https://example.com/app/page");
        assert_eq!(
            resolve_url(&base, "icon.png").unwrap().as_str(),
            "https://example.com/app/icon.png"
        );
        assert_eq!(
            resolve_url(&base, "//cdn.example.com/i.png")
                .unwrap()
                .as_str(),
            "https://cdn.example.com/i.png"
        );
        assert_eq!(
            resolve_url(&base, "/root/i.svg?v=2").unwrap().as_str(),
            "https://example.com/root/i.svg?v=2"
        );
        for bad in [
            "http://example.com/i.png",
            "https://example.com:8443/i.png",
            "https://127.0.0.1/i.png",
            "https://localhost/i.png",
            "https://user:pass@example.com/i.png",
            "javascript:alert(1)",
            "data:image/png;base64,AAAA",
            "   ",
        ] {
            assert!(resolve_url(&base, bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn fallback_urls_use_site_origin_without_query_or_fragment() {
        let urls = fallback_urls(&url("https://example.com/deep/path?token=1#frag"));
        let strings: Vec<&str> = urls.iter().map(Url::as_str).collect();
        assert_eq!(
            strings,
            vec![
                "https://example.com/favicon.ico",
                "https://example.com/favicon.png",
                "https://example.com/apple-touch-icon.png",
                "https://example.com/favicon.svg",
            ]
        );
    }

    #[test]
    fn discovers_icon_links_and_manifest_and_ignores_commented_or_scripted_links() {
        let html = r##"<!doctype html>
<html><head>
<!-- <link rel="icon" href="/commented.png"> -->
<link rel="stylesheet" href="/app.css">
<link rel="icon" href="/favicon-32.png" sizes="32x32" type="image/png">
<link rel="shortcut icon" href="favicon.ico">
<link rel="apple-touch-icon" href="/apple.png" sizes="180x180">
<link rel="mask-icon" href="/mask.svg" color="#000">
<LINK REL='icon' HREF='/scalable.svg' TYPE='image/svg+xml'>
<link rel="alternate icon" type="application/json" href="/not-an-image.json">
<link rel="manifest" href="/site.webmanifest">
</head><body>
<script>var x = '<link rel="icon" href="/js.png">';</script>
<style>.x::before { content: "<link rel=icon href='/css.png'>"; }</style>
</body></html>"##;
        let document_url = url("https://example.com/app/page");
        let (ranked, manifests) = html_candidates(html, &document_url);
        let ordered: Vec<String> = sort_and_dedupe_ranked(ranked)
            .into_iter()
            .map(|url| url.to_string())
            .collect();
        assert_eq!(
            ordered,
            vec![
                "https://example.com/scalable.svg",
                "https://example.com/apple.png",
                "https://example.com/app/favicon.ico",
                "https://example.com/favicon-32.png",
            ]
        );
        assert_eq!(manifests, vec![url("https://example.com/site.webmanifest")]);
    }

    #[test]
    fn html_attribute_forms_entities_and_base_href_are_handled() {
        let html = "<base href='https://cdn.example.com/assets/'><link rel=\"icon\" href='/icons/a.png?s=16&amp;v=2' sizes=16x16>";
        let (ranked, _) = html_candidates(html, &url("https://example.com/page"));
        let ordered = sort_and_dedupe_ranked(ranked);
        assert_eq!(
            ordered[0].as_str(),
            "https://cdn.example.com/icons/a.png?s=16&v=2"
        );

        // 不合格的 base（把地址带到 http）被忽略，仍按页面地址解析
        let insecure_base =
            "<base href='http://cdn.example.com/'><link rel='icon' href='icon.png'>";
        let (ranked, _) = html_candidates(insecure_base, &url("https://example.com/page"));
        let ordered = sort_and_dedupe_ranked(ranked);
        assert_eq!(ordered[0].as_str(), "https://example.com/icon.png");
    }

    #[test]
    fn manifest_icons_resolve_and_prioritize_sizes() {
        let manifest = r#"{
            "icons": [
                {"src": "icons/48.png", "sizes": "48x48", "type": "image/png"},
                {"src": "/icons/192.png", "sizes": "192x192", "type": "image/png", "purpose": "any"},
                {"src": "/icons/mask.png", "sizes": "512x512", "type": "image/png", "purpose": "maskable"},
                {"src": "/icons/mono.png", "sizes": "512x512", "type": "image/png", "purpose": "monochrome"},
                {"src": "/icons/any.svg", "type": "image/svg+xml"},
                {"src": "http://insecure.example.com/icon.png", "sizes": "256x256"},
                {"sizes": "128x128"},
                {"src": "/icons/no-size.png"}
            ]
        }"#;
        let ranked = parse_manifest_icons(
            manifest,
            &url("https://example.com/manifests/site.webmanifest"),
        );
        let ordered: Vec<String> = sort_and_dedupe_ranked(ranked)
            .into_iter()
            .map(|url| url.to_string())
            .collect();
        assert_eq!(
            ordered,
            vec![
                "https://example.com/icons/any.svg",
                "https://example.com/icons/mask.png",
                "https://example.com/icons/192.png",
                "https://example.com/icons/no-size.png",
                "https://example.com/manifests/icons/48.png",
            ]
        );
    }

    #[test]
    fn malformed_manifest_yields_no_candidates() {
        assert!(parse_manifest_icons("{", &url("https://example.com/m.json")).is_empty());
        assert!(parse_manifest_icons("{}", &url("https://example.com/m.json")).is_empty());
        assert!(parse_manifest_icons(
            r#"{"icons": "not-an-array"}"#,
            &url("https://example.com/m.json")
        )
        .is_empty());
    }

    #[test]
    fn candidate_ranking_prefers_scalable_then_larger_explicit_sizes() {
        assert_eq!(candidate_priority(Some("image/svg+xml"), None), 1_000_000);
        assert_eq!(candidate_priority(None, Some("any")), 1_000_000);
        assert_eq!(
            candidate_priority(Some("image/png"), Some("16x16 180x180")),
            180
        );
        assert_eq!(candidate_priority(Some("image/png"), None), 64);
        assert_eq!(candidate_priority(Some("image/png"), Some("bogus")), 64);
        assert_eq!(candidate_priority(None, Some("32x32")), 32);
        // 同一地址只留一次
        let ranked = vec![
            (180, url("https://example.com/a.png")),
            (32, url("https://example.com/a.png")),
            (64, url("https://example.com/b.ico")),
        ];
        let ordered = sort_and_dedupe_ranked(ranked);
        assert_eq!(
            ordered.iter().map(Url::as_str).collect::<Vec<_>>(),
            vec!["https://example.com/a.png", "https://example.com/b.ico"]
        );
    }

    #[test]
    fn declared_candidates_are_capped() {
        let ranked: Vec<(u32, Url)> = (0..20)
            .map(|index| {
                (
                    100 - index,
                    url(&format!("https://example.com/{index}.png")),
                )
            })
            .collect();
        assert_eq!(
            sort_and_dedupe_ranked(ranked).len(),
            MAX_DECLARED_CANDIDATES
        );
    }

    #[test]
    fn html_content_type_check_is_strict() {
        assert!(is_html_content_type(Some("text/html; charset=utf-8")));
        assert!(is_html_content_type(Some("application/xhtml+xml")));
        assert!(!is_html_content_type(Some("application/json")));
        assert!(!is_html_content_type(Some("image/png")));
        assert!(!is_html_content_type(None));
    }
}
