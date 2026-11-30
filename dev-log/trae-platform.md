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
