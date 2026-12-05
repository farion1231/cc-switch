//! 额度快照仓库：按来源键存放各家额度查询的最近一次结果（写穿式）。
//!
//! 各额度查询命令、托盘悬停、托盘面板都经统一刷新入口（[`refresh`]）取数，结果由它写入；
//! 系统托盘和主窗口读它。仓库整份落盘（应用配置目录下的一个文件，见 `persist`），启动时
//! 读回：重启后不用等下一次查询就有上次的结果，新不新、失败怎么显示按记下的时间接着算。
//! 额度只落在这一个文件里，读写它的只有落盘模块——
//! `tests::quota_store_file_is_written_only_here` 守着。
//!
//! 快照画成什么（档位、百分比、重置时间、余额、失败原因）只在 `view` 里解释一遍，给出与
//! 语言无关的 [`QuotaPresentation`]（[`view_for_key`]）；托盘和别的
//! 展示面只把它写成文字。
//!
//! 什么时候真的去查（「只手动查询额度」、复用窗口、强制刷新）只在刷新入口决定，仓库也只有
//! 它写：`tests::quota_is_written_only_through_refresh` 守着这条边界。
//!
//! 额度快照只放在这里：`tests::quota_snapshots_stay_in_quota_store` 会在别的文件自己
//! 攒一份额度缓存时让构建失败。
//!
//! 账号被删除 / 登出、卡片关掉或删掉额度查询、客户端换了登录的号之后，对应快照经
//! [`forget_account`]、[`forget_service_accounts`]、[`forget_unused`]、
//! [`forget_client_login`] 立即清除。
//!
//! “这张卡的额度属于谁”也只在这里解析（[`resolve`]）：托盘、脚本查询的写仓库处、供应商卡片
//! 用的是同一份结果，`tests::quota_source_is_resolved_only_here` 守着这条边界。

mod copilot;
mod failure;
mod fetch;
mod forget;
mod interval;
mod key;
mod persist;
mod refresh;
mod source;
mod store;
mod view;

#[cfg(test)]
pub(crate) use copilot::tests::usage as copilot_usage_fixture;
#[cfg(test)]
pub(crate) use copilot::CopilotQuota;
#[cfg(test)]
pub(crate) use failure::KEEP_LAST_GOOD_MS;
pub use failure::{classify, QuotaFailureKind, QuotaFetchError};
#[cfg(test)]
pub(crate) use fetch::workbuddy_quota_with;
pub use forget::{
    forget_account, forget_client_login, forget_missing_providers, forget_service_accounts,
    forget_unused,
};
pub use interval::{SourceIntervals, TRAY_HOVER_COALESCE};
pub use key::{QuotaAccountService, QuotaSourceKey};
pub use refresh::{
    last_known_view, preview_view, read, refresh, refresh_key_view, refresh_view, QuotaRequest,
    QuotaTrigger,
};
#[cfg(test)]
pub(crate) use source::QuotaDisplay;
pub use source::{
    resolve, resolve_as_enabled, resolve_identified, QuotaRuntime, QuotaSource, QuotaSourceSummary,
};
pub use store::{QuotaEntrySummary, QuotaRaw, QuotaShape, QuotaStore};
#[cfg(test)]
pub(crate) use tests::production_part;
#[cfg(test)]
pub(crate) use view::QuotaViewFailure;
pub use view::{
    is_almost_out, view_for_key, worst_left, CopilotItem, QuotaLineSubject, QuotaLineValue,
    QuotaPresentation, QuotaViewLine, QuotaViewStatus, TierGroup, WARN_BELOW_PERCENT,
};
#[cfg(test)]
pub(crate) use view::{
    presentation_of, presentation_of_transport_error, CardTierGroup, QuotaPlanDetail,
    QuotaPlanKind, QuotaPlanTier, QuotaReportedTier, QuotaUnavailableReason,
};

#[cfg(test)]
mod tests {
    const CFG_TEST: &str = "#[cfg(test)]";
    /// 花括号各只写这一处：本文件自己也要过这个扫描，字面量里的花括号得成对。
    const OPEN_BRACE: u8 = b'{';
    const CLOSE_BRACE: u8 = b'}';

    /// 生产代码：把每个 `#[cfg(test)]` 和紧跟着的那一项（`mod … { … }`、函数、`use …;`、
    /// 结构体字段、枚举成员）抹成空白，其余原样留着——文件中间有一段测试代码，后面的生产
    /// 代码照样要查。换行保留，行号对得上原文件。
    pub(crate) fn production_part(source: &str) -> String {
        let bytes = source.as_bytes();
        let mut out = String::with_capacity(source.len());
        let mut kept_from = 0;
        let mut search_from = 0;
        while let Some(found) = source[search_from..].find(CFG_TEST) {
            let start = search_from + found;
            // 这一项到哪里结束：先遇到 `;` 就到它，先遇到 `{` 就到配对的 `}`。挂在字段、
            // 成员、参数上的到这一项后面的 `,`；后面没有逗号（最后一项）时到外层的右括号
            // 为止，那个括号是外层的，留着。圆括号、方括号、尖括号里的逗号不算这一项的结束。
            let mut braces = 0usize;
            let mut nested = 0usize;
            let mut end = bytes.len();
            let item = start + CFG_TEST.len();
            for (offset, byte) in bytes[item..].iter().copied().enumerate() {
                let at = item + offset;
                let top = braces == 0 && nested == 0;
                if byte == OPEN_BRACE {
                    braces += 1;
                } else if byte == CLOSE_BRACE && braces > 0 {
                    braces -= 1;
                    if braces == 0 && nested == 0 {
                        end = at + 1;
                        break;
                    }
                } else if top && (byte == CLOSE_BRACE || byte == b')' || byte == b']') {
                    end = at;
                    break;
                } else if top && (byte == b';' || byte == b',') {
                    end = at + 1;
                    break;
                } else if braces == 0 && matches!(byte, b'(' | b'[' | b'<') {
                    nested += 1;
                } else if braces == 0 && nested > 0 && matches!(byte, b')' | b']' | b'>') {
                    // `->`、`=>` 里的 `>` 不是括号
                    if byte != b'>' || !matches!(bytes[at - 1], b'-' | b'=') {
                        nested -= 1;
                    }
                }
            }
            out.push_str(&source[kept_from..start]);
            out.extend(source[start..end].chars().filter(|c| *c == '\n'));
            kept_from = end;
            search_from = end;
        }
        out.push_str(&source[kept_from..]);
        out
    }

    #[test]
    fn production_part_drops_only_the_test_items() {
        let source = "fn a() {}\n\
            #[cfg(test)]\nmod tests {\n    fn t() { let _ = QuotaStore::new(); }\n}\n\
            fn b() {}\n\
            #[cfg(test)]\nuse helper::seed;\n\
            #[cfg(test)]\npub fn seed(&self) {\n    self.put(1);\n}\n\
            fn c() {}\n";
        let production = production_part(source);
        for kept in ["fn a() {}", "fn b() {}", "fn c() {}"] {
            assert!(production.contains(kept), "{kept}");
        }
        for dropped in ["QuotaStore::new", "helper::seed", "self.put", "cfg(test)"] {
            assert!(!production.contains(dropped), "{dropped}");
        }
        assert_eq!(
            production.lines().count(),
            source.lines().count(),
            "行号不变"
        );
        assert_eq!(
            production.lines().position(|line| line == "fn c() {}"),
            source.lines().position(|line| line == "fn c() {}")
        );
    }
}
