use crate::database::Database;
use crate::proxy::providers::codex_oauth_auth::CodexOAuthManager;
use crate::proxy::providers::xai_oauth_auth::XaiOAuthManager;
use crate::services::quota::QuotaStore;
use crate::services::ProxyService;
use std::sync::{Arc, Weak};

/// `AppState` 的弱引用视图，供后台服务（如故障转移路由回写）在无 `tauri::AppHandle`
/// 时安全还原 `AppState` 而不形成强引用环。
#[derive(Clone)]
pub(crate) struct WeakAppState {
    db: Weak<Database>,
    quota_store: Weak<QuotaStore>,
    codex_oauth_manager: Weak<CodexOAuthManager>,
    xai_oauth_manager: Weak<tokio::sync::RwLock<XaiOAuthManager>>,
}

impl WeakAppState {
    pub(crate) fn from_state(state: &AppState) -> Self {
        Self {
            db: Arc::downgrade(&state.db),
            quota_store: Arc::downgrade(&state.quota_store),
            codex_oauth_manager: Arc::downgrade(&state.codex_oauth_manager),
            xai_oauth_manager: Arc::downgrade(&state.xai_oauth_manager),
        }
    }

    pub(crate) fn upgrade(&self, proxy_service: ProxyService) -> Option<AppState> {
        Some(AppState {
            db: self.db.upgrade()?,
            proxy_service,
            quota_store: self.quota_store.upgrade()?,
            codex_oauth_manager: self.codex_oauth_manager.upgrade()?,
            xai_oauth_manager: self.xai_oauth_manager.upgrade()?,
        })
    }
}

/// 全局应用状态
#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Database>,
    pub proxy_service: ProxyService,
    /// 额度快照仓库：各额度查询命令写、托盘和主窗口读；运行中的应用里它是落盘的
    /// （[`Self::with_saved_quota`]）
    pub quota_store: Arc<QuotaStore>,
    // 内部已使用细粒度锁（accounts/access_tokens/refresh_locks），所有方法均为
    // `&self`，无需外层 RwLock；避免持有粗粒度锁跨网络刷新导致的连锁阻塞。
    pub codex_oauth_manager: Arc<CodexOAuthManager>,
    /// 授权中心的 xAI 账号；切 Grok 官方卡时换 Grok CLI 登录也用这一个实例
    pub xai_oauth_manager: Arc<tokio::sync::RwLock<XaiOAuthManager>>,
}

impl AppState {
    /// 创建新的应用状态。额度仓库只在内存里——测试不读写真实目录。
    pub fn new(db: Arc<Database>) -> Self {
        Self::with_quota_store(db, QuotaStore::new())
    }

    /// 仓库在绑定代理服务之前就定下来：代理服务留的是这份状态的弱引用
    /// （[`WeakAppState`]），之后再换仓库，它手里的那个就失效了。
    fn with_quota_store(db: Arc<Database>, quota_store: QuotaStore) -> Self {
        let codex_oauth_manager =
            Arc::new(CodexOAuthManager::new(crate::config::get_app_config_dir()));
        let xai_oauth_manager = Arc::new(tokio::sync::RwLock::new(XaiOAuthManager::new(
            crate::config::get_app_config_dir(),
        )));
        let proxy_service = ProxyService::new(db.clone());

        let state = Self {
            db,
            proxy_service,
            quota_store: Arc::new(quota_store),
            codex_oauth_manager,
            xai_oauth_manager,
        };
        state.proxy_service.bind_app_state(&state);
        state
    }

    /// 运行中的应用用的状态：额度仓库是落盘的，读回 `dir` 下上次存的，之后的变更写回去。
    ///
    /// 读回来的按供应商存的结果里，卡已经不在的丢掉；数据库读不出来的应用不动。
    pub fn with_saved_quota(db: Arc<Database>, dir: &std::path::Path) -> Self {
        let store = QuotaStore::open(dir);
        for app in crate::app_config::AppType::all() {
            if let Ok(providers) = db.get_all_providers(&app) {
                let existing = providers.keys().map(String::as_str).collect();
                crate::services::quota::forget_missing_providers(&store, &app, &existing);
            }
        }
        Self::with_quota_store(db, store)
    }
}
