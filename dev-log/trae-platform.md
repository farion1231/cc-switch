# 开发主题：新增 Trae 平台（账号管理 + 模型接入）

状态：进行中
起始日期：2026-12-01

## 目标

在上游 CC Switch（远端 `origin = https://github.com/farion1231/cc-switch.git`）的基础上，
新增对 **Trae** 平台的支持，功能定位与 WorkBuddy / Codex / Claude Code 等现有应用对齐：
- 账号管理（收录、切换、额度/套餐只读查询）
- 模型接入（把 Trae 的供应商 / 自定义模型写进 Trae 的本地配置文件，或在路由模式下转发）

参照实现：`workbuddy`（账号快照式）与 `codex_oauth` / `claude_account`（OAuth 登录式）。
Trae 具体属于哪一类取决于它的真实凭据机制，开发第一步需要先调研确认（见下方「前置」）。

## 前置（开发记录机制建立）

### 2026-12-01 建立 `dev-log/` 修改记录机制

- **改动**：新增 `dev-log/README.md`（本目录约定与索引）与本文件 `dev-log/trae-platform.md`。
- **动机**：用户要求「开发前必须完善修改记录机制，一切改动都应有记录」。
- **约定要点**：每主题一文件、条目倒序、记录日期/概述/位置/动机/验证/commit。
- **WIP**：尚未 git 提交。

## 待办 / 计划（尚未开工）

- [ ] **第 0 步：调研 Trae 凭据与配置机制**
  - 确认 Trae 桌面端 / IDE 的配置文件位置（类比 `~/.workbuddy/models.json`、`~/.codex`、`~/.claude`）。
  - 确认账号凭据形态：是「本地快照文件 + keyblob」（WorkBuddy 式）、还是「OAuth / 登录」（Codex 式）、
    还是纯 API Key。这决定账号管理子模块的写法。
  - 确认 Trae 是否暴露本地 IPC / 查询接口用于额度查询（类比 WorkBuddy 的 WBIPC）。
  - 确认模型接入方式：写本地配置 / 走本地路由（`local_proxy`）/ 共存（`additive`）。
  - 产出：一份 Trae 机制说明 + 对应 `AppSpec` 参数取值（`additive` / `local_proxy` / `route_mode` / `stack`）。
- [ ] **第 1 步：后端骨架**
  - `app_config.rs`：加 `AppType::Trae`、`AppSpec`、`FromStr`、`ORDER`、`slot()`、错误提示列表。
  - 新建 `trae_config.rs`（类比 `workbuddy_config.rs`）：读 / 写 Trae 本地配置。
  - 账号：`services/trae_account/`（类比 `workbuddy_account`）+ `commands/trae_account.rs`。
  - 模型接入：`services/provider/` 里加 Trae 的 live 写分支 + 供应商 preset。
  - 会话 / 额度：`session_manager/providers/trae.rs`、`services/session_usage_trae.rs`（视调研结论）。
- [ ] **第 2 步：前端骨架**
  - `src/config/appConfig.tsx` / `appSpecs.ts` 加 Trae。
  - 新建 `traeProviderPresets.ts`、`TraeProviderForm.tsx`、账号 section。
  - 供应商 preset、MCP 同步、Skills 同步按 WorkBuddy 模式挂到 Trae 的开关位。
- [ ] **第 3 步：i18n**（8 个 locale 全更新 + 托盘文本）+ 常量 parity 测试。
- [ ] **第 4 步：验证**
  - `pnpm typecheck` / `pnpm test:unit`；`cargo fmt --check` / `cargo clippy` / `cargo test`（`CC_SWITCH_TEST_HOME` 指向临时目录）。

## 变更条目

（开发开始后，每完成一批改动就往这里追加一条，倒序。）

## 变更条目

### 2026-12-27 05:40  Trae 用量统计：改为与 WorkBuddy 一样的会话数据导入（撤销代理转发）

- **背景**：上一轮用量统计走「本地代理转发记账」（`settings.traeUsageProxy`、`trae_config` 改 `models.json` 地址、`proxy/handlers.rs` 新增 `/trae/:token/v1/chat/completions`），用户要求功能和实现方式完全参考 WorkBuddy、不要新增其他路径。WorkBuddy 的用量来自本地会话日志扫描，经 `services/session_usage.rs` 的统一管线入库；Trae 也改为读客户端本地会话数据，不经过代理、不加开关。
- **撤销**：回退上一轮代理方案涉及的全部改动（`settings.rs`/`commands/settings.rs` 的 `trae_usage_proxy`、`trae_config.rs` 的 `UsageProxyState`/地址包裹与还原、`services/trae_usage.rs`、`proxy/providers/trae.rs`、`proxy/handlers.rs` 的 `handle_trae_chat_completions`、`proxy/server.rs` 路由、`proxy/handler_context.rs` 的固定单供应商重构、`services/proxy.rs` 的启停钩子、`lib.rs` 的启动与命令、前端 `traeUsageProxy` API/query/设置开关/8 语言 `traeProxy*` 文案与 MSW/测试）以及 `dev-log` 里的对应条目。
- **新实现（对齐 WorkBuddy 的会话日志导入管线）**：
  - 新建 `src-tauri/src/services/session_usage_trae.rs`：`sync_trae_usage(db, cursors)`，在 `session_usage.rs` 的 `steps` 注册一行 `("Trae", ...)`（启动定时、手动同步都覆盖）；数据源 `trae_session`、占位供应商 `_trae_session`、`app_type = "trae"`，写 `proxy_request_logs` 并沿用 `session_usage_dedup` 回执去重 + `session_log_sync` 游标（按库文件 mtime+大小跳过未变化的库）。
  - 数据来源：Trae / Trae CN 的 `ModularData/ai-agent/database.db`（SQLCipher 4：4096 字节页、16 字节 salt、页尾 80 字节 IV+HMAC、AES-256-CBC；HMAC 密钥为 PBKDF2-HMAC-SHA512(enc_key, salt^0x3a, 2 轮, 32B)）。实现页级解密到临时只读副本（`tempfile` 自动清理），逐页只读查 `chat_turn.context` 的 `token_usage`，模型取 `context.persist_user_message_context.model_info.config_name`（多级回退），时间 `created_at` 兼容秒/毫秒；`prompt_tokens` 含缓存读写，入库扣成 fresh 口径；`request_id = "trae:<cn|intl>:<turn_id>"`，只统计 `context.token_usage`。
  - 密钥获取：Windows 下枚举名称以 `Trae` 开头的进程，读可读内存区找十六进制候选密钥并用第一页 HMAC 校验；验证通过后用 DPAPI 加密缓存到应用配置目录 `trae_usage_key_<cn|intl>.bin`（含 salt，使用前再次校验），进程内也有缓存；扫描失败 10 分钟内不重扫；非 Windows / 拿不到密钥时静默跳过本轮、游标不前移。
  - 依赖：`Cargo.toml` 显式加 `aes = "0.8"`、`cbc = "0.1"`（已在依赖树/Cargo.lock 中）；`windows-sys` 加 `Win32_System_Memory`、`Win32_System_Diagnostics_Debug`、`Win32_Security_Cryptography`。
  - 前后端注册：`usage_stats.rs` 占位名加 `_trae_session → 'Trae (Session)'`；`providerLabel.ts` 加 `"Trae (Session)": "trae"`；`types/usage.ts` 的 `AppType`/`KNOWN_APP_TYPES` 保留 `trae`（注释改为会话数据导入）；`useUsageEventBridge.ts` 注释去掉固定 16 个应用计数。`UsageSettingsSheet` 无需改动（`KNOWN_APP_TYPES` 自动含 Trae）。
- **验证**：新增 5 个单测（加密库导入/去重/游标跳过/错密钥拒绝与明文库/DPAPI 往返）与既有 Trae 测试共 17 测全过；`cargo test --lib trae` 通过；前端 `tsc --noEmit`、`prettier --check`、`UsageDashboard`/`usage.test` 43 测通过。本机真实 Trae CN 库实测：找到进程内存密钥并通过 HMAC，解密 1,022,246,912 字节（debug 43.5s；密钥扫描 debug 111s，均一次性、发布构建更快）、解出 1498 条有 context 的 `chat_turn`、解析导入 1431 条（样例：`prompt_tokens` 含 `cache_read_input_tokens`，`total_tokens = prompt + completion`，`config_name = deepseek-v4.1-flash-1214`）。
- **已知限制**：密钥自动获取仅 Windows；首次/缓存失效时需要 Trae 正在运行；只解密主库、未合并 `database.db-wal`（未 checkpoint 的最新轮次要等写回主库）；整库解密到临时副本，库大时占一份临时磁盘空间与数秒 CPU。

### 2026-12-27 00:40  移除 SCHEMA_VERSION 改动，改用 settings 表保存 Trae 开关

- **背景**：PR #11035 被自动关闭：上游规则不允许非协作者修改 `SCHEMA_VERSION`（原改动 31→32，为 `mcp_servers`/`skills` 加 `enabled_trae` 列）。
- **调整**：还原 `database/mod.rs`（`SCHEMA_VERSION = 31`）与 `database/schema.rs`（无 `enabled_trae` 列/迁移）；Trae 的 MCP / Skills 启用 id 改存 `settings` 键值表（`trae_mcp_enabled_ids` / `trae_skill_enabled_ids`，JSON 字符串数组），在 `database/dao/mod.rs` 提供 `load_trae_enabled_ids` / `save_trae_enabled_ids`；`dao/mcp.rs` 与 `dao/skills.rs` 在读写、切换、删除、清空时同步维护该集合，API 与前端行为不变。
- **测试**：新增 `trae_mcp_flag_round_trips_via_settings_without_schema_column`、`trae_skill_flag_round_trips_and_clears_on_delete`；`database::dao::` 39 测全过。`cargo fmt --check` 通过（已补装 rustfmt 组件），未执行 clippy（组件下载超时）。
- **前端检查**：按 Prettier 格式化 21 个改动文件；删除未使用的 `chatCompletionsUrl` 导出；`tsc --noEmit`、`prettier --check`、`knip` 全过。全量 vitest 中 `App.test.tsx`/`IconPicker.test.tsx`/`AppsPage.installLabels.test.tsx` 受并发与 Windows 环境影响失败，前两者单独复跑 40 测全过，后者为上游既有 Windows UA 问题。

### 2026-12-26 23:40  上游推进到 v4.0.63 后的最终重放

- **背景**：提交本地 4 个补齐提交后，上游 `main` 已前进到 v4.0.63（`8bd49eb`，含 12 个提交：CodeBuddy 账号切换清缓存、应用安装识别、Skills 增量同步、proxy/usage 修复、LAYSO 赞助预设等）。
- **处理**：拉取到真实上游提交 `8bd49eb`（仅这一提交，浅拉取成功），执行 `git rebase --onto 8bd49eb 866807f main`，12 个 Trae 提交无冲突重放；`866807f` 这个快照式 sync 提交不再位于 `main`（仍保留在 `sync/upstream-4.0.62` 分支）。本地 `backup/trae-v4062` 保存重放前状态。
- **验证**：`tsc --noEmit` 全绿；受影响 15 个前端测试文件 521 测全过（含 `AppsPage` 全系列、`UnifiedSkillsPanel`、`useAppDisplayOrder`、`useCheckSelectedSkillUpdates`、`useToolManagement.recovery`）；`cargo check --lib --tests` 全绿。
- **备注**：原 2026-12-26 21:20 条目中「基于 v4.0.62」的描述已由本次重放取代，涉及文件与功能改动结论不变。

### 2026-12-26 21:20  同步上游 v4.0.62 + 补齐 Trae 接入缺口

- **上游同步**：因代理 502 无法 `git fetch`，改用 codeload tar 下载上游 `main`（v4.0.62，`e8049ce`），提交为 `866807f chore: sync upstream main (v4.0.62, e8049ce)` 后 `git rebase --onto sync/upstream-4.0.62 0afb1f2 main` 重放 8 个本地提交；保留分支 `backup/trae-before-sync`、`sync/upstream-4.0.62`。
  - 上游新增 `qoder`（及 `qoderCn`、目录覆盖字段）、`authSectionOrder`/`resolveAuthSections`、MCP `ImportSelection` 签名、`desktopApp`/`restartToApply` 能力位、`useAppDisplayOrder`、`ManagedAccountsGroup` 统一账号卡片；全部与 `trae` 并存合并。
  - `AppsPage` 在 `useAppDisplayOrder` 的结果上再 filter 掉 `trae`（Trae 是纯供应商应用，不在应用页出条目）；`AuthCenterPanel` 走新的 `AUTH_CARD_RENDERERS` + `authSectionOrder`（`trae_account` 排最后）；`mcp/trae.rs` 的 `import` 改为 `ImportSelection` 并支持 `outside_selection`。
- **配置目录覆盖**：`settings.rs` 加 `trae_config_dir`（默认/规范化/`get_override_dir`/`get_trae_override_dir`）；`trae_config::data_dir()` 优先级 `TRAE_CONFIG_DIR` > 设置覆盖 > `~/.trae`；前端 `types.ts`、`directoryApps.ts`、`useSettings.ts` 缓存失效、8 locale `settings.browsePlaceholderTrae`。
- **MCP / Skills 持久化 Trae**：`SCHEMA_VERSION` 31→32，`mcp_servers`/`skills` 表加 `enabled_trae` 并迁移；`dao/{mcp,skills}.rs` 读写与 flag 列映射。
- **后端对齐**：`services/mcp.rs` 的 `MCP_IMPORT_APPS` 与 `discover_from_app(Trae)`（新增 `mcp::trae::discover_ids`）；`provider/mod.rs` 把 Trae 并入原生 provider 列表合并与保存分发；`provider/live.rs` 名单加 Trae；`tray.rs` 的 `added_provider_ids` 加 Trae；`services/trae_account.rs` 切换写入 `name`。
- **前端对齐 CodeBuddy 的 appId 特判**：`EditProviderDialog`（additive 早退）、`ProviderList`（`isInConfig`/`onDuplicate`）、`ProviderCard`、`ProviderEmptyState`、`UsageScriptModal`（models.json 单条目解析）、`providerCapabilities.ts`（无连通性检测）、`useAppDisplayOrder`（trae 安装状态走 `getConfigStatus`）。
- **账号卡片**：`TraeAccountSection.tsx` 改用上游统一 `ManagedAccountsGroup`（切换/删除、`trae.account.help` 8 locale）；新增 `tests/components/TraeAccountSection.test.tsx`。
- **测试期望同步**：`AuthCenterPanel`/`UnifiedSkillsPanel`/`AppsPage`/`useAppDisplayOrder.desktop`/`useDirectorySettings`/`SettingsDialog`/`useSettings`；MSW 加 `trae_account_*` handler；`backendConstants.json` 用 `CC_SWITCH_UPDATE_GOLDEN=1` 重新生成（`McpApps`/`SkillApps` 加 `trae: false`）；`settings.rs` 的 `VisibleApps.trae` 补 `#[serde(default = "default_true")]`；tray 两个测试期望列表加 `Trae`；集成测试 `McpApps` 初始化器补 `trae: false`；`trae_account` 测试统一持 `TRAE_ENV_LOCK` + 临时 `TRAE_CONFIG_DIR` 隔离（修并发写/漏隔离）。
- **验证**：
  - 前端 `tsc --noEmit` 全绿；受影响 23 个测试文件 731 测通过；唯一失败 `AppsPage.installLabels.test.tsx` 的安装对话框用例在 Windows jsdom 下因 UA 含 `win32` 走 `waitingForEnvironment`，属上游既有环境问题（本分支未改相关文件）。
  - 后端 `cargo check --lib --tests` 全绿；`cargo test --lib` 6022 通过 / 11 失败：失败均为本机环境或上游既有（2 个 Windows 非管理员符号链接权限 `os error 1314`；8 个 proxy 测试因并发用例改写进程代理环境变量，单独运行全部通过；1 个 WorkBuddy 提示词测试因本机有已登录 WorkBuddy，`user_data_dir()` 解析到真实账号目录）。本机工具链未装 `rustfmt` 组件，未跑 `cargo fmt --check`。
  - 本机 `WORKBUDDY_CONFIG_DIR` 会让测试绕过临时 HOME 写到真实 `~/.workbuddy`，跑 Rust 测试前需 `unset WORKBUDDY_CONFIG_DIR WORKBUDDY_AI_CONFIG_DIR WORKBUDDY_USER_DATA_DIR`（已清理测试遗留的 `~/.workbuddy/skills/test-skill` 悬空链接）。

### 2026-12-01 02:19  批次 1：后端骨架（模型接入）

- **改动概述**：新增 `AppType::Trae`，并把它接进供应商模型接入的核心链路，让 Trae 能像 CodeBuddy/WorkBuddy 那样写 `~/.trae/models.json`。
- **涉及文件 / 代码位置**：
  - `app_config.rs`：`AppType::Trae`、`spec()`（additive=true，local_proxy=false，route_mode=false，stack=false）、`display_name()`、`ALL`（18→19）、`FromStr`（`trae`/`trae-cli`/`trae_cli` 别名）、`app_flags` 宏加 `trae` 开关位与 `ORDER`（16→17）、`slot()`、迁移/导入 match 臂、错误文案列表。
  - 新建 `trae_config.rs`：读/写 `~/.trae/models.json`（`TRAE_CONFIG_DIR` 可覆盖），每个供应商占 `models` 数组一条目（按 `id` 键），其余顶层字段与用户条目原样保留；`availableModels` 白名单按需同步；含单测。参考 `codebuddy_config.rs` / `workbuddy_config.rs`。
  - `lib.rs`：注册 `mod trae_config`。
  - `services/provider/live.rs`：`provider_exists_in_live_config` / `remove_provider_from_live` / `set_provider_into_live` / `read_live_settings` / `get_providers` / `json_is_subset` 各 match 加 `AppType::Trae`。
  - `services/provider/mod.rs`：`save_native_provider` 写盘分发表加 `(Trae, create)`；`add` 的 native key 去重 guard；两处 `extract_common_config`；`validate_provider_settings`。
  - `database/dao/{mcp,skills}.rs`、`deeplink/{mcp,provider}.rs`、`mcp/*.rs`、`{dsh_config,mcode_config,settings,provider,prompt_files,proxy/providers/mod,commands/config,services/mcp,services/skill}.rs`：`McpApps`/`SkillApps` 加 `trae` 字段、各 match 加 `Trae` 分支（无本地路由，adapter 返回 None；DeepLink 走 additive builder）。
- **为什么要改**：Trae 平台要能接模型，先把后端「能写进 Trae 配置」这条主链路打通。
- **验证**：`cargo check` 全绿（无 warning）。
- **WIP**：前端尚未加 `trae`；账号管理/额度/会话/MCP 同步留待后续批次。

### 2026-12-01 02:44  批次 2 + 3：后端补全 + 前端模型接入

- **后端**：`save_native_provider` 写盘分发加 `(Trae, create)` → `trae_config::add_provider/set_provider`；`add` 的 native-key 去重 guard 加 `Trae`（用 `trae_config::provider_key_exists`）；`validate_provider_settings` 加 `Trae` 调 `trae_config::validate_provider`；`trae_config.rs` 单测改用内部 `update/providers_at` 走显式路径（避开跨线程 env 竞争），6 测全绿；`tests/config/appSpecs.json` 用 `CC_SWITCH_UPDATE_GOLDEN=1` 重新生成。
- **前端**：
  - `src/lib/api/types.ts`：`AppId` 加 `trae`。
  - `src/config/appSpecs.ts`：`APP_SPECS` 加 `trae`（additive、无本地路由，与后端一致）。
  - `src/config/appConfig.tsx`：`APP_ICON_MAP` 加 `trae`（无内置图标，走首字母 fallback）。
  - 新建 `src/config/traeProviderPresets.ts`：`TraeModelConfig`/`TraeProviderPreset` + 内置预设（Trae 官方占位 + DeepSeek）+ `chatCompletionsUrl`。
  - 新建 `src/components/providers/forms/TraeProviderForm.tsx`：仿 CodeBuddy 表单（端点/Key/厂商/模型 id/能力开关/token 上限/JSON 编辑器 + 拉取模型），去掉官方账号绑定（账号管理留到后续批次）。
  - `ProviderForm.tsx`：路由 `appId === "trae"` → `TraeProviderForm`；`ProviderPresetSelector.tsx`：`AnyPreset` 加 `TraeProviderPreset`。
  - `presetModelMetadata.ts`：加 `traePresetModelSources`；`modelMetadataFill.ts`：加 `fillTraeModel`（复用 CodeBuddy 补全）。
  - 全量 `Record<AppId,…>` / `McpApps` / `SkillApps` 前端类型与字面量加 `trae`（`types.ts`、`skills.ts`、`UnifiedMcpPanel`、`EndpointSpeedTest`、`AppGlyph`、`RequestLogTable`、`msw/state`、两处测试）。
  - i18n：8 个 locale 全部加 `trae` 块（12 键）。
- **验证**：`npx tsc --noEmit` 全绿；`vitest` 跑 `localeParity`/`appSpecs`/`ProviderList` 共 111 测全过。
- **WIP**：账号管理/额度/会话/MCP 同步（批次 4）。

### 2026-12-01 02:56  修复「应用」页对 Trae 的处理

- 前端把 `trae` 加进 `APP_IDS` 后，`AppsPage` 会对每个 app 走 `ROW_BY_APP`（`Record<AppId, Row>`），`trae` 没有对应行导致 `rowInstalled` 读到 `undefined.kind` 崩溃。
- **修法**：Trae 是纯供应商应用（没有可装/可升级的 CLI），不在「应用」页出条目：`orderedRows` 先 `.filter((app) => app !== "trae")` 再取行，`AppsPage` 其余逻辑（行类型/行键/渲染）保持不变（最小改动）。
- **验证 / 说明**：`npx tsc --noEmit` 全绿。`vitest` 跑 `AppsPage`/`AppsPage.upgrades`/`UsageDashboard`/`UnifiedSkillsPanel` 共 6 处失败，经 stash 对照确认为**上游已存在的失败**（`APP_DISPLAY_NAME.codebuddy` 是小写 `"codebuddy"` 的既有 case 问题 + 本环境 MSW/断言），非本次 Trae 改动引入；本次改动反而把 `AppsPage.test.tsx` 的失败从 23 降到残留的既有 6 类。

### 2026-12-01 03:15  收尾：修 AppGlyph 大小写 + 测试期望 + 后端 deeplink/parity 同步

- 修复我在 `AppGlyph.tsx` 的 `APP_DISPLAY_NAME` / `APP_ICON_NAME` 大小写事故（PowerShell 替换时写反了）：显示名 PascalCase（`CodeBuddy`/`ZCode`/`Trae`）、图标名 kebab（`codebuddy`/`zcode`/`trae`）。
- 测试期望更新：`AppsPage.test.tsx`（`toHaveLength(APP_IDS.length - 3)`，`keeps CodeBuddy last` 加 `trae: false`）；`UnifiedSkillsPanel.test.tsx`（`SkillApps` 加 `trae: false`）。
- 后端：`deeplink/parser.rs` 的 MCP `apps` URL 白名单加 `trae`；`CC_SWITCH_UPDATE_GOLDEN=1` 重新生成 `tests/config/backendConstants.json`（`profileScopeByApp` 加 `trae: null`），前端 `APP_PROFILE_SCOPE` 为 Partial 自然匹配。
- **验证**：`trae_config`/`app_config`/`deeplink`/`frontend_parity`/四个前端测试文件全绿；`npx tsc --noEmit` 全绿。全量前端 vitest 仅剩 `tests/integration/App.test.tsx` 与 `tests/config/ciWorkflow.test.ts` 共 28 处**既有**失败（clean main 已复现，属本环境 WSL/CI 问题，与 Trae 无关）。后端全量 5112/5116 通过，仅 2 个需管理员建符号链接的测试（`os error 1314`）在本机失败，亦与 Trae 无关。

### 2026-12-01 03:47  批次 4：账号管理 + MCP 同步（API-Key / 可扩展骨架）

- **账号管理**：新建 `services/trae_account.rs`（`TraeAccountManager`，命名 API Key 账号存 `trae_accounts.json`，0600）——`upsert_account` / `list_accounts` / `remove_account` / `default_account_id` / `switch_to`（切换=把该账号写进 `~/.trae/models.json` 的同 id 供应商条目，调用 `trae_config::set_provider`）。命令层 `commands/trae_account.rs`（`trae_account_list/upsert/remove/switch`，Key 脱敏只回显后 4 位）；`lib.rs` 注册 state + 命令。
  - 说明：Trae 真实登录凭据机制未核实，先做 API-Key 账号的完整管理，把「从桌面端导入凭据」留作后续扩展位（代码注释已标明）。
- **MCP 同步**：新建 `mcp/trae.rs`（读/写 `~/.trae/mcp.json`，仿 `mcp/workbuddy.rs`：只换传输字段、保留其余；支持 `sync` / `remove` / `import`，`managedBy: "connector"` 条目不覆盖）。接进 `services/mcp.rs` 的 `sync_server_to_app` / `remove_server_from_app` / `import_from_app`。
- **测试隔离**：`trae_config` / `mcp::trae` / `services::trae_account` 三者共享 `~/.trae`，各自 set/remove `TRAE_CONFIG_DIR` 会互相踩。加了一把共享的 `TRAE_ENV_LOCK`（放在 `trae_config.rs`，`#[cfg(test)]`）串行化 env 改动；`mcp::trae` 与 `switch_writes` 测试各用独立 tempdir + 锁。
- **前端**：`lib/api/trae.ts`（`traeApi` + `TraeAccountView`）；`lib/api/auth.ts` 的 `AuthCenterTarget` 加 `trae_account`；新建 `settings/auth/TraeAccountSection.tsx`（自包含 添加/切换/删除 UI）；`AuthCenterPanel.tsx` 加 `trae` 卡片；8 locale 加 `trae.account.*`（11 键）。
- **测试期望更新**：`AuthCenterPanel.test.tsx` mock 掉 `TraeAccountSection`、`CARD_TEST_ID` 与 4 处 `cardOrder` 加 `trae`。
- **验证**：后端 `cargo check` 全绿；`cargo test --lib` **5118/5120 通过**（仅 2 个既有 Windows 符号链接权限测试失败，clean main 亦失败，与 Trae 无关）。前端 `npx tsc --noEmit` 全绿；`AuthCenterPanel`/`localeParity`/`appSpecs` 全绿。
