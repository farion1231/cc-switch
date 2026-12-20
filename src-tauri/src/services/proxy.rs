//! 代理服务业务逻辑层
//!
//! 提供代理服务器的启动、停止和配置管理

use crate::app_config::AppType;
use crate::config::{get_claude_settings_path, read_json_file};
use crate::database::Database;
use crate::provider::Provider;
use crate::proxy::failover_switch::HeadlessAppStateHandle;
use crate::proxy::server::ProxyServer;
use crate::proxy::switch_lock::SwitchLockManager;
use crate::proxy::types::*;
use crate::store::{AppState, WeakAppState};
use serde_json::{json, Value};
use std::sync::{Arc, OnceLock, Weak};
use tauri::Emitter;
use tokio::sync::RwLock;

use crate::live::project::claude::PROXY_TOKEN_PLACEHOLDER;

#[derive(Clone)]
pub struct ProxyService {
    db: Arc<Database>,
    server: Arc<RwLock<Option<ProxyServer>>>,
    /// AppHandle，用于传递给 ProxyServer 以支持故障转移时的 UI 更新
    app_handle: Arc<RwLock<Option<tauri::AppHandle>>>,
    /// AppState 弱引用：让故障转移路由写回在无桌面 AppHandle 时也能执行，且不形成强引用环
    app_state: Arc<OnceLock<WeakAppState>>,
    switch_locks: SwitchLockManager,
}

#[derive(Clone)]
pub(crate) struct WeakProxyService {
    db: Weak<Database>,
    server: Weak<RwLock<Option<ProxyServer>>>,
    app_handle: Weak<RwLock<Option<tauri::AppHandle>>>,
    app_state: Weak<OnceLock<WeakAppState>>,
    switch_locks: SwitchLockManager,
}

impl WeakProxyService {
    pub(crate) fn upgrade(&self) -> Option<ProxyService> {
        Some(ProxyService {
            db: self.db.upgrade()?,
            server: self.server.upgrade()?,
            app_handle: self.app_handle.upgrade()?,
            app_state: self.app_state.upgrade()?,
            switch_locks: self.switch_locks.clone(),
        })
    }
}

/// 客户端连接代理用的地址。`host` 是设置里的客户端地址，没设时是监听地址，后者可能是
/// `0.0.0.0` / `::`（监听所有网卡），客户端连不上这个地址，改用本机回环；IPv6 加方括号。
pub(crate) fn proxy_origin(host: &str, listen_port: u16) -> String {
    let host = match host {
        "0.0.0.0" => "127.0.0.1",
        "::" => "::1",
        other => other,
    };
    if host.contains(':') && !host.starts_with('[') {
        format!("http://[{host}]:{listen_port}")
    } else {
        format!("http://{host}:{listen_port}")
    }
}

impl ProxyService {
    pub fn new(db: Arc<Database>) -> Self {
        Self {
            db,
            server: Arc::new(RwLock::new(None)),
            app_handle: Arc::new(RwLock::new(None)),
            app_state: Arc::new(OnceLock::new()),
            switch_locks: SwitchLockManager::new(),
        }
    }

    pub(crate) fn bind_app_state(&self, state: &AppState) {
        let _ = self.app_state.set(WeakAppState::from_state(state));
    }

    fn headless_app_state_handle(&self) -> Option<HeadlessAppStateHandle> {
        let weak_state = self.app_state.get()?.clone();
        let weak_proxy = WeakProxyService {
            db: Arc::downgrade(&self.db),
            server: Arc::downgrade(&self.server),
            app_handle: Arc::downgrade(&self.app_handle),
            app_state: Arc::downgrade(&self.app_state),
            switch_locks: self.switch_locks.clone(),
        };
        Some(HeadlessAppStateHandle::new(weak_state, weak_proxy))
    }

    /// 设置 AppHandle（在应用初始化时调用）
    pub fn set_app_handle(&self, handle: tauri::AppHandle) {
        futures::executor::block_on(async {
            *self.app_handle.write().await = Some(handle);
        });
    }

    pub(crate) async fn lock_switch_for_app(
        &self,
        app_type: &str,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        self.switch_locks.lock_for_app(app_type).await
    }

    /// 启动代理服务器。成功、失败都让托盘比对一次（图标圆点、问题区、「退出」的后果跟着变）。
    pub async fn start(&self) -> Result<ProxyServerInfo, String> {
        let result = self.start_server().await;
        self.notify_tray().await;
        result
    }

    /// 停止代理服务器。同 [`Self::start`]，结束后让托盘比对一次。
    pub async fn stop(&self) -> Result<(), String> {
        let result = self.stop_server().await;
        self.notify_tray().await;
        result
    }

    /// 托盘在后台线程比对、变了才重建，这里不等它。
    async fn notify_tray(&self) {
        if let Some(handle) = self.app_handle.read().await.as_ref() {
            crate::tray::schedule_tray_status_check(handle);
        }
    }

    async fn start_server(&self) -> Result<ProxyServerInfo, String> {
        // 1. 启动时自动设置 proxy_enabled = true
        let mut global_config = self
            .db
            .get_global_proxy_config()
            .await
            .map_err(|e| format!("获取全局代理配置失败: {e}"))?;

        if !global_config.proxy_enabled {
            global_config.proxy_enabled = true;
            self.db
                .update_global_proxy_config(global_config.clone())
                .await
                .map_err(|e| format!("更新代理总开关失败: {e}"))?;
        }

        // 2. 获取配置
        let config = self
            .db
            .get_listen_config()
            .await
            .map_err(|e| format!("获取代理配置失败: {e}"))?;

        // 3. 若已在运行：确保持久化状态（如需要）并返回当前信息
        if let Some(server) = self.server.read().await.as_ref() {
            let status = server.get_status().await;
            return Ok(ProxyServerInfo {
                address: status.address,
                port: status.port,
                // 无法精确取回首次启动时间，返回当前时间用于 UI 展示即可
                started_at: chrono::Utc::now().to_rfc3339(),
            });
        }

        // 4. 创建并启动服务器
        let app_handle = self.app_handle.read().await.clone();
        let server = ProxyServer::new_with_failover_state(
            config.clone(),
            self.db.clone(),
            app_handle,
            self.headless_app_state_handle(),
        );
        let info = server
            .start()
            .await
            .map_err(|e| format!("启动代理服务器失败: {e}"))?;
        if let Err(e) = self
            .persist_ephemeral_listen_port_if_needed(&config, info.port)
            .await
        {
            let _ = server.stop().await;
            return Err(e);
        }

        // 5. 保存服务器实例
        *self.server.write().await = Some(server);

        log::info!("代理服务器已启动: {}:{}", info.address, info.port);
        Ok(info)
    }

    async fn persist_ephemeral_listen_port_if_needed(
        &self,
        config: &ProxyConfig,
        actual_port: u16,
    ) -> Result<(), String> {
        if config.listen_port != 0 {
            return Ok(());
        }

        // 端口是全局字段，不能通过旧接口回写各应用独立的重试和超时配置。
        let mut resolved_config = self
            .db
            .get_global_proxy_config()
            .await
            .map_err(|e| format!("获取全局代理配置失败: {e}"))?;
        resolved_config.listen_port = actual_port;
        self.db
            .update_global_proxy_config(resolved_config)
            .await
            .map_err(|e| format!("保存动态代理端口失败: {e}"))
    }

    /// 各应用是否处于代理模式（读设备本地的模式状态，不读会随云同步的
    /// `proxy_config.enabled`）。
    pub async fn get_takeover_status(&self) -> Result<ProxyTakeoverStatus, String> {
        let [claude, codex, gemini, grokbuild, claude_desktop, agy] =
            crate::mode::current::proxy_flags([
                AppType::Claude,
                AppType::Codex,
                AppType::Gemini,
                AppType::GrokBuild,
                AppType::ClaudeDesktop,
                AppType::Agy,
            ]);
        Ok(ProxyTakeoverStatus {
            claude,
            codex,
            gemini,
            grokbuild,
            claude_desktop,
            agy,
        })
    }

    /// 把代理的上游指向 `provider`（状态面板里的「使用中」）。
    pub(crate) async fn set_active_target(&self, app_type: &AppType, provider: &Provider) {
        if let Some(server) = self.server.read().await.as_ref() {
            server
                .set_active_target(app_type.as_str(), &provider.id, &provider.name)
                .await;
        }
    }

    /// 队列为空 / 没有生效路由时去掉状态面板里的旧目标，避免继续显示已删除的供应商。
    pub(crate) async fn clear_active_target(&self, app_type: &AppType) {
        if let Some(server) = self.server.read().await.as_ref() {
            server.clear_active_target(app_type.as_str()).await;
        }
    }

    pub(crate) async fn emit(&self, event: &str, payload: Value) {
        if let Some(handle) = self.app_handle.read().await.as_ref() {
            if let Err(error) = handle.emit(event, payload) {
                log::warn!("发送事件 {event} 失败: {error}");
            }
        }
    }

    async fn stop_server(&self) -> Result<(), String> {
        if let Some(server) = self.server.write().await.take() {
            server
                .stop()
                .await
                .map_err(|e| format!("停止代理服务器失败: {e}"))?;

            // 停止时设置 proxy_enabled = false
            let mut global_config = self
                .db
                .get_global_proxy_config()
                .await
                .map_err(|e| format!("获取全局代理配置失败: {e}"))?;

            if global_config.proxy_enabled {
                global_config.proxy_enabled = false;
                if let Err(e) = self.db.update_global_proxy_config(global_config).await {
                    log::warn!("更新代理总开关失败: {e}");
                }
            }

            log::info!("代理服务器已停止");
            Ok(())
        } else {
            Err("代理服务器未运行".to_string())
        }
    }

    /// 构造写入 Live 的代理地址（处理 0.0.0.0 / IPv6 等特殊情况）
    pub(crate) async fn build_proxy_urls(&self) -> Result<(String, String), String> {
        let config = self
            .db
            .get_listen_config()
            .await
            .map_err(|e| format!("获取代理配置失败: {e}"))?;

        let mut listen_port = config.listen_port;
        if let Some(server) = self.server.read().await.as_ref() {
            let status = server.get_status().await;
            if status.running {
                listen_port = status.port;
            }
        }
        if listen_port == 0 {
            return Err("代理监听端口为 0，但代理服务器尚未运行，无法生成接管地址".to_string());
        }

        let host = crate::settings::get_proxy_client_host().unwrap_or(config.listen_address);
        let proxy_url = proxy_origin(&host, listen_port);
        let proxy_codex_base_url = format!("{proxy_url}/v1");
        Ok((proxy_url, proxy_codex_base_url))
    }

    /// 客户端文件里有没有接管占位符 `PROXY_MANAGED`（旧版接管的遗留物，或新版接上代理
    /// 时写的契约）。Codex 的官方路由不带占位符，按指向本地代理的地址认。
    pub(crate) fn live_has_proxy_placeholder(&self, app_type: &AppType) -> bool {
        match app_type {
            AppType::Claude => match self.read_claude_live() {
                Ok(config) => Self::is_claude_live_taken_over(&config),
                Err(_) => false,
            },
            AppType::Codex => {
                match self.read_codex_live() {
                    Ok(config) => Self::is_codex_live_taken_over(&config)
                        || config
                            .get("config")
                            .and_then(|v| v.as_str())
                            .is_some_and(|text| {
                                crate::services::provider::codex_direct::routes_official_to_proxy(
                                    &self.db, text,
                                )
                            }),
                    Err(_) => false,
                }
            }
            AppType::Gemini => match self.read_gemini_live() {
                Ok(config) => Self::is_gemini_live_taken_over(&config),
                Err(_) => false,
            },
            AppType::GrokBuild => match self.read_grok_live() {
                Ok(config) => Self::is_grok_live_taken_over(&config),
                Err(_) => false,
            },
            AppType::Agy => Self::read_agy_live().is_some_and(|config| {
                config.pointer("/gateway/apiKey").and_then(Value::as_str)
                    == Some(PROXY_TOKEN_PLACEHOLDER)
            }),
            _ => false,
        }
    }

    /// 一份配置（客户端文件或供应商行）里有没有接管占位符：行里带着它的是旧版接管期间
    /// 被导入的残留，不能照写回 live，否则客户端会一直指着已经不在的本地代理。
    pub(crate) fn config_has_proxy_placeholder(app_type: &AppType, config: &Value) -> bool {
        match app_type {
            AppType::Claude => Self::is_claude_live_taken_over(config),
            AppType::Codex => Self::is_codex_live_taken_over(config),
            AppType::Gemini => Self::is_gemini_live_taken_over(config),
            AppType::GrokBuild => Self::is_grok_live_taken_over(config),
            // agy 的行和 Gemini CLI 同形（`env.GEMINI_API_KEY`）
            AppType::Agy => Self::is_gemini_live_taken_over(config),
            _ => false,
        }
    }

    fn is_claude_live_taken_over(config: &Value) -> bool {
        let env = match config.get("env").and_then(|v| v.as_object()) {
            Some(env) => env,
            None => return false,
        };

        for key in [
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_API_KEY",
            "OPENROUTER_API_KEY",
            "OPENAI_API_KEY",
        ] {
            if env.get(key).and_then(|v| v.as_str()) == Some(PROXY_TOKEN_PLACEHOLDER) {
                return true;
            }
        }

        false
    }

    fn codex_live_has_proxy_placeholder(config: &Value) -> bool {
        if config
            .get("auth")
            .and_then(|v| v.as_object())
            .and_then(|auth| auth.get("OPENAI_API_KEY"))
            .and_then(|v| v.as_str())
            == Some(PROXY_TOKEN_PLACEHOLDER)
        {
            return true;
        }

        config
            .get("config")
            .and_then(|v| v.as_str())
            .and_then(crate::codex_config::extract_codex_experimental_bearer_token)
            .as_deref()
            == Some(PROXY_TOKEN_PLACEHOLDER)
    }

    fn is_codex_live_taken_over(config: &Value) -> bool {
        Self::codex_live_has_proxy_placeholder(config)
            || config
                .get("config")
                .and_then(|v| v.as_str())
                .is_some_and(crate::codex_config::codex_config_has_official_proxy_route)
    }

    fn is_gemini_live_taken_over(config: &Value) -> bool {
        let env = match config.get("env").and_then(|v| v.as_object()) {
            Some(env) => env,
            None => return false,
        };
        env.get("GEMINI_API_KEY").and_then(|v| v.as_str()) == Some(PROXY_TOKEN_PLACEHOLDER)
    }

    fn is_grok_live_taken_over(config: &Value) -> bool {
        config
            .get("config")
            .and_then(Value::as_str)
            .is_some_and(|config_toml| {
                crate::grok_config::has_proxy_placeholder(config_toml, PROXY_TOKEN_PLACEHOLDER)
            })
    }

    // ==================== Live 配置读写辅助方法 ====================

    fn read_claude_live(&self) -> Result<Value, String> {
        let path = get_claude_settings_path();
        if !path.exists() {
            return Err("Claude 配置文件不存在".to_string());
        }

        let mut value: Value =
            read_json_file(&path).map_err(|e| format!("读取 Claude 配置失败: {e}"))?;

        if value.is_null() {
            value = json!({});
        }

        if !value.is_object() {
            let kind = match &value {
                Value::Null => "null",
                Value::Bool(_) => "boolean",
                Value::Number(_) => "number",
                Value::String(_) => "string",
                Value::Array(_) => "array",
                Value::Object(_) => "object",
            };
            return Err(format!(
                "Claude 配置文件格式错误：根节点必须是 JSON 对象（当前为 {kind}），路径: {}",
                path.display()
            ));
        }

        Ok(value)
    }

    fn read_codex_live(&self) -> Result<Value, String> {
        crate::codex_config::read_codex_live_settings()
            .map_err(|e| format!("读取 Codex Live 配置失败: {e}"))
    }

    fn read_gemini_live(&self) -> Result<Value, String> {
        use crate::gemini_config::{env_to_json, get_gemini_env_path, read_gemini_env};

        let env_path = get_gemini_env_path();
        if !env_path.exists() {
            return Err("Gemini .env 文件不存在".to_string());
        }

        let env_map = read_gemini_env().map_err(|e| format!("读取 Gemini env 失败: {e}"))?;
        Ok(env_to_json(&env_map))
    }

    /// `~/.gemini/config/config.json`；没有或读不出来都当作没有。
    fn read_agy_live() -> Option<Value> {
        let text = std::fs::read_to_string(crate::agy_config::gateway_config_path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn read_grok_live(&self) -> Result<Value, String> {
        crate::grok_config::read_grok_live_settings()
            .map_err(|e| format!("读取 Grok Build 配置失败: {e}"))
    }

    // ==================== 原有方法 ====================

    /// 获取服务器状态
    pub async fn get_status(&self) -> Result<ProxyStatus, String> {
        if let Some(server) = self.server.read().await.as_ref() {
            Ok(server.get_status().await)
        } else {
            // 服务器未运行时返回默认状态
            Ok(ProxyStatus {
                running: false,
                ..Default::default()
            })
        }
    }

    /// 设置页「保存并重启服务」：只写四个全局字段，各应用自己的重试次数和超时不碰。返回代理
    /// 是否因地址或端口变了而重启：重启后调用方要按新地址重写接上代理的客户端
    /// （`mode::controller::resync_route`）。
    pub async fn update_global_config(&self, config: &GlobalProxyConfig) -> Result<bool, String> {
        let previous = self
            .db
            .get_global_proxy_config()
            .await
            .map_err(|e| format!("获取全局代理配置失败: {e}"))?;

        self.db
            .update_global_proxy_config(config.clone())
            .await
            .map_err(|e| format!("保存全局代理配置失败: {e}"))?;

        let require_restart = config.listen_address != previous.listen_address
            || config.listen_port != previous.listen_port;
        self.apply_saved_config(require_restart, previous).await
    }

    /// 让运行中的服务用上刚写进库的配置：地址或端口变了就重启（返回 true），否则实时应用。
    /// 服务没在跑时什么都不做。新地址绑不上就把 `previous` 写回库、按旧地址重新拉起，让
    /// 「保存失败」就是什么都没变：服务停着不管的话，下一次保存会因为没在跑而假成功，
    /// 客户端也还指着旧地址。
    async fn apply_saved_config(
        &self,
        require_restart: bool,
        previous: GlobalProxyConfig,
    ) -> Result<bool, String> {
        let mut server_guard = self.server.write().await;
        if server_guard.is_none() {
            return Ok(false);
        }
        let new_config = self
            .db
            .get_listen_config()
            .await
            .map_err(|e| format!("获取代理配置失败: {e}"))?;

        if !require_restart {
            if let Some(server) = server_guard.as_ref() {
                server.apply_runtime_config(&new_config).await;
                log::info!("代理配置已实时应用，无需重启代理服务器");
            }
            return Ok(false);
        }

        if let Some(server) = server_guard.take() {
            server
                .stop()
                .await
                .map_err(|e| format!("重启前停止代理服务器失败: {e}"))?;
        }

        let error = match self.start_with(&new_config).await {
            Ok(server) => {
                *server_guard = Some(server);
                log::info!("代理配置已更新，服务器已自动重启应用最新配置");
                return Ok(true);
            }
            Err(error) => format!("重启代理服务器失败: {error}"),
        };

        log::warn!("{error}，恢复原配置并重新启动");
        match self.restore_and_start(previous).await {
            Ok(server) => {
                *server_guard = Some(server);
                Err(format!("{error}；已按原配置重新启动"))
            }
            Err(restore_error) => Err(format!("{error}；恢复原配置也失败: {restore_error}")),
        }
    }

    /// 按 `config` 起一个新服务，动态端口回写进库。
    async fn start_with(&self, config: &ProxyConfig) -> Result<ProxyServer, String> {
        let app_handle = self.app_handle.read().await.clone();
        let server = ProxyServer::new_with_failover_state(
            config.clone(),
            self.db.clone(),
            app_handle,
            self.headless_app_state_handle(),
        );
        let info = server.start().await.map_err(|e| e.to_string())?;
        if let Err(e) = self
            .persist_ephemeral_listen_port_if_needed(config, info.port)
            .await
        {
            let _ = server.stop().await;
            return Err(e);
        }
        Ok(server)
    }

    async fn restore_and_start(&self, previous: GlobalProxyConfig) -> Result<ProxyServer, String> {
        self.db
            .update_global_proxy_config(previous)
            .await
            .map_err(|e| format!("恢复原代理配置失败: {e}"))?;
        let config = self
            .db
            .get_listen_config()
            .await
            .map_err(|e| format!("获取代理配置失败: {e}"))?;
        self.start_with(&config).await
    }

    /// 检查服务器是否正在运行
    pub async fn is_running(&self) -> bool {
        self.server.read().await.is_some()
    }

    /// 同 [`Self::is_running`]，但不等锁：托盘菜单这种同步路径用。正在启动 / 停止、拿不到锁时
    /// 为 `None`（按「不知道」处理，不报问题）。
    pub fn running_now(&self) -> Option<bool> {
        self.server.try_read().ok().map(|server| server.is_some())
    }

    /// 热更新指定应用的熔断器配置
    pub async fn update_circuit_breaker_config_for_app(
        &self,
        app_type: &AppType,
        config: crate::proxy::CircuitBreakerConfig,
    ) -> Result<(), String> {
        if let Some(server) = self.server.read().await.as_ref() {
            server
                .update_circuit_breaker_config_for_app(app_type, config)
                .await;
            log::info!("已热更新 {app_type} 运行中的熔断器配置");
        } else {
            log::debug!("{app_type} 熔断器配置将在下次代理启动时生效");
        }
        Ok(())
    }

    /// 移出故障转移队列：DB 清掉它的健康状态，运行中的路由也丢掉它的熔断器，
    /// 再加回队列时路由和卡片显示的一样是健康的。
    pub async fn remove_from_failover_queue(
        &self,
        app_type: &AppType,
        provider_id: &str,
    ) -> Result<(), crate::error::AppError> {
        self.db.remove_from_failover_queue(app_type, provider_id)?;
        self.forget_circuit_breakers(app_type, Some(provider_id))
            .await;
        Ok(())
    }

    /// 清掉一个应用的健康状态，DB 和运行中路由的熔断器一起清。
    pub async fn clear_provider_health_for_app(
        &self,
        app_type: &AppType,
    ) -> Result<(), crate::error::AppError> {
        self.db.clear_provider_health_for_app(app_type).await?;
        self.forget_circuit_breakers(app_type, None).await;
        Ok(())
    }

    async fn forget_circuit_breakers(&self, app_type: &AppType, provider_id: Option<&str>) {
        if let Some(server) = self.server.read().await.as_ref() {
            server.forget_circuit_breakers(app_type, provider_id).await;
        }
    }

    #[cfg(test)]
    pub(crate) async fn provider_router(
        &self,
    ) -> Option<Arc<crate::proxy::provider_router::ProviderRouter>> {
        self.server
            .read()
            .await
            .as_ref()
            .map(|server| server.provider_router())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn seed_distinct_app_proxy_configs(db: &Database) -> Vec<Value> {
        let mut configs = Vec::new();
        for (app, retries) in [
            (AppType::Claude, 6),
            (AppType::Codex, 0),
            (AppType::Gemini, 2),
            (AppType::GrokBuild, 3),
        ] {
            let mut config = db.get_proxy_config_for_app(&app).await.unwrap();
            config.enabled = retries % 2 == 0;
            config.auto_failover_enabled = retries % 2 != 0;
            config.max_retries = retries;
            config.streaming_first_byte_timeout = 30 + retries;
            config.streaming_idle_timeout = 90 + retries;
            config.non_streaming_timeout = 300 + retries;
            config.circuit_failure_threshold = 5 + retries;
            configs.push(serde_json::to_value(&config).unwrap());
            db.update_proxy_config_for_app(config).await.unwrap();
        }
        configs
    }

    async fn assert_app_proxy_configs_unchanged(db: &Database, configs: &[Value]) {
        for expected in configs {
            let app: AppType = expected["appType"].as_str().unwrap().parse().unwrap();
            let actual = db.get_proxy_config_for_app(&app).await.unwrap();
            assert_eq!(serde_json::to_value(actual).unwrap(), *expected, "{app}");
        }
    }

    async fn routed(
        router: &crate::proxy::provider_router::ProviderRouter,
        app: &AppType,
    ) -> Vec<String> {
        match router.select_providers(app).await {
            Ok(providers) => providers.into_iter().map(|p| p.id).collect(),
            Err(_) => Vec::new(),
        }
    }

    async fn trip(
        router: &crate::proxy::provider_router::ProviderRouter,
        app: &AppType,
        id: &str,
        threshold: u32,
    ) {
        for _ in 0..threshold {
            router
                .record_result(id, app, false, false, None)
                .await
                .unwrap();
        }
    }

    /// 卡片读 DB 里的健康状态；DB 被清掉后，运行中的路由也必须当这家是健康的。
    #[tokio::test]
    #[serial_test::serial]
    async fn clearing_health_makes_a_tripped_provider_routable_again() {
        let _home = crate::test_support::TempUserHome::new();
        crate::settings::reload_settings().expect("reload settings");
        let db = Arc::new(Database::memory().unwrap());
        let app = AppType::Claude;
        for id in ["a", "b"] {
            db.save_provider(
                &app,
                &Provider::with_id(id.into(), id.into(), json!({}), None),
            )
            .unwrap();
            db.add_to_failover_queue(&app, id).unwrap();
        }
        let mut config = db.get_proxy_config_for_app(&app).await.unwrap();
        config.auto_failover_enabled = true;
        let threshold = config.circuit_failure_threshold;
        db.update_proxy_config_for_app(config).await.unwrap();
        let mut global = db.get_global_proxy_config().await.unwrap();
        global.listen_port = 0;
        db.update_global_proxy_config(global).await.unwrap();

        let service = ProxyService::new(db.clone());
        service.start().await.expect("start proxy");
        let router = service.provider_router().await.expect("running router");
        // 移出队列再加回来：卡片是健康的，路由也要能选到它。
        trip(&router, &app, "b", threshold).await;
        assert_eq!(routed(&router, &app).await, vec!["a"]);
        service.remove_from_failover_queue(&app, "b").await.unwrap();
        db.add_to_failover_queue(&app, "b").unwrap();
        assert_eq!(routed(&router, &app).await, vec!["a", "b"]);

        // 退出路由时整个应用的健康状态清零，熔断器也一起清。
        trip(&router, &app, "a", threshold).await;
        trip(&router, &app, "b", threshold).await;
        assert!(routed(&router, &app).await.is_empty());
        service.clear_provider_health_for_app(&app).await.unwrap();
        assert_eq!(routed(&router, &app).await, vec!["a", "b"]);

        service.stop().await.expect("stop proxy");
    }

    #[tokio::test]
    async fn ephemeral_port_preserves_app_proxy_configs() {
        let db = Arc::new(Database::memory().unwrap());
        let configs = seed_distinct_app_proxy_configs(&db).await;
        let service = ProxyService::new(db.clone());
        let mut config = db.get_listen_config().await.unwrap();
        config.listen_port = 0;
        let mut expected_global = db.get_global_proxy_config().await.unwrap();
        expected_global.listen_port = 23456;

        service
            .persist_ephemeral_listen_port_if_needed(&config, 23456)
            .await
            .unwrap();

        assert_app_proxy_configs_unchanged(&db, &configs).await;
        assert_eq!(
            serde_json::to_value(db.get_global_proxy_config().await.unwrap()).unwrap(),
            serde_json::to_value(expected_global).unwrap()
        );

        config.listen_port = 23456;
        service
            .persist_ephemeral_listen_port_if_needed(&config, 34567)
            .await
            .unwrap();
        assert_eq!(
            db.get_global_proxy_config().await.unwrap().listen_port,
            23456
        );
        assert_app_proxy_configs_unchanged(&db, &configs).await;
    }

    #[tokio::test]
    async fn update_global_config_preserves_app_proxy_configs() {
        let db = Arc::new(Database::memory().unwrap());
        let configs = seed_distinct_app_proxy_configs(&db).await;
        let service = ProxyService::new(db.clone());
        let mut global = db.get_global_proxy_config().await.unwrap();
        global.enable_logging = !global.enable_logging;
        global.listen_port = 23456;

        let restarted = service.update_global_config(&global).await.unwrap();

        assert!(!restarted, "服务没在跑，不该报重启");
        assert_app_proxy_configs_unchanged(&db, &configs).await;
        assert_eq!(
            serde_json::to_value(db.get_global_proxy_config().await.unwrap()).unwrap(),
            serde_json::to_value(global).unwrap()
        );
    }

    /// 新端口绑不上时「保存失败」要等于什么都没变：库里还是旧端口、服务还在旧端口上跑。
    /// 服务停着不管的话，下一次保存会因为「没在跑」直接假成功。
    #[tokio::test]
    async fn failed_restart_restores_previous_config_and_server() {
        let db = Arc::new(Database::memory().unwrap());
        let service = ProxyService::new(db.clone());
        let mut global = db.get_global_proxy_config().await.unwrap();
        global.listen_address = "127.0.0.1".to_string();
        global.listen_port = 0;
        db.update_global_proxy_config(global).await.unwrap();
        let running_port = service.start().await.unwrap().port;
        assert_ne!(running_port, 0);

        // 占住另一个端口，让重启时绑定失败
        let blocker = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let taken_port = blocker.local_addr().unwrap().port();
        let mut attempt = db.get_global_proxy_config().await.unwrap();
        attempt.listen_port = taken_port;

        let error = service
            .update_global_config(&attempt)
            .await
            .expect_err("binding a taken port must fail");
        assert!(error.contains("重启代理服务器失败"), "{error}");

        assert_eq!(
            db.get_global_proxy_config().await.unwrap().listen_port,
            running_port,
            "库里应回到原端口"
        );
        let status = service.get_status().await.unwrap();
        assert!(status.running, "服务应按原配置重新拉起");
        assert_eq!(status.port, running_port);

        // 再保存一次不再假成功：服务在跑，配置没变就实时应用
        let again = db.get_global_proxy_config().await.unwrap();
        assert!(!service.update_global_config(&again).await.unwrap());
        assert!(service.is_running().await);
        service.stop().await.unwrap();
        drop(blocker);
    }
}
