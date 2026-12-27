# Step Code 接入

Step Code 是独立应用，应用 ID 为 `stepcode`，面向阶跃星辰终端编程代理 CLI（命令 `step`），默认配置根目录为 `~/.stepcode`，默认代理目录为 `~/.stepcode/agent`。

## 使用方式

1. 在「应用」页安装或升级 Step Code。CC Switch 使用官方安装脚本（macOS／Linux／WSL：`https://static-openapi.stepfun.com/stepcode/install.sh`；Windows：`https://static-openapi.stepfun.com/stepcode/install.ps1`），安装独立二进制 `step`，不通过 npm 分发。
2. 在侧栏选择 **Step Code**。已有原生自定义供应商会自动同步显示在列表中。
3. 点击右上角 `+` 添加供应商。预设目录基于 Pi 供应商目录并补充 OpenAI API（`openai-responses`），仅保留 Step Code 支持的三种接口格式：`openai-completions`、`openai-responses` 与 `anthropic-messages`。
4. Step Code 的内置供应商保留标识 `step`，添加自定义供应商时不能使用 `step`（不区分大小写）；阶跃星辰官方 API Key 预设使用独立的供应商标识（如 `cc-switch-step-fun`、`cc-switch-step-fun-en`）。
5. 与 Pi、Oh My Pi 一样，Step Code 采用共存模式：卡片分「已添加」「可添加」两组，点击「启用」写入 `~/.stepcode/models.json` 的 `providers.<key>`，点击「移除」从原生配置移除但保留 CC Switch 档案。多个供应商可同时启用，实际对话时可在 Step Code 内切换模型，也可通过卡片「更多 → 设为默认」写入 `~/.stepcode/config.toml` 的 `defaultProvider` / `defaultModel`。

## 配置与能力

| 能力 | 原生位置／行为 |
| --- | --- |
| 供应商和模型 | `~/.stepcode/models.json` 的 `providers` 对象（JSON 格式） |
| 支持的接口格式 | `openai-completions`、`openai-responses`、`anthropic-messages` |
| MCP | `~/.stepcode/config.toml` 的 `[mcp_servers]`，通过统一 MCP 页面管理与导入；支持 stdio、HTTP 和 SSE（写成 `transport = "sse"`） |
| Skills | `~/.stepcode/agent/skills/`，通过统一 Skills 页面管理与导入。Step Code 还会读取 `~/.claude/skills` 和 `~/.agents/skills`，可在 `config.toml` 顶部写 `skills = ["!**/.claude/skills/**", "!**/.agents/skills/**"]` 排除 |
| 全局提示词 | `~/.stepcode/agent/AGENTS.md`，通过统一提示词页面管理 |
| 会话 | `~/.stepcode/agent/sessions/`，支持会话浏览、搜索、阅读、恢复与删除 |
| 用量统计 | 从 Step Code 本地会话日志导入请求数、输入／输出 Token、缓存 Token 与定价表估算费用（汇总为 `Step Code (Session)`）；同时支持在卡片上配置余额／Coding Plan 用量查询 |

在「设置 → 应用配置」中可指定 Step Code 配置根目录，代理目录随之设置为该目录下的 `agent`。留空时沿用 Step Code 的 `STEP_CODING_AGENT_DIR` 与 `STEPCODE_CONFIG_DIR` 环境变量。托盘支持追加启用供应商，点击官方卡片会打开 Step Code 的供应商页。

在授权中心登录或导入 Step Plan 账号后，每个账号会自动显示为一张官方卡片。重新登录 Step Code 当前使用的同一地区、同一 UID 的账号时，CC Switch 会同步刷新两边的凭据，保留默认供应商和模型。添加其他账号不会切换当前登录。要切换账号，请在授权中心或官方卡片上操作；切换时会把默认模型设为该账号可用的最新 Step 模型，已选的 Step 模型仍可用则保留。移除账号只删除 CC Switch 的本地副本和对应卡片。

## 数据保留与校验规则

- 如果 `auth.json` 中已有同一供应商标识的 API Key 或 OAuth 凭据，编辑和重新启用供应商时无需把凭据复制到 `models.json`。
- Step Code 启动时会将 `step-3.5-flash` 等内置模型 ID 指向内置账号。自定义供应商的「设为默认」菜单会排除这些 ID。若没有其他可选模型，仍可启用供应商，但不会自动设为默认。
- 编辑供应商时，如果移除了当前默认模型，CC Switch 会选择该供应商剩余的第一个可用模型。没有可选模型，或移除、删除默认供应商时，会清除对应的默认设置。已有失效引用可在卡片的「更多 → 设为默认」中重新选择。
- 写入 `~/.stepcode/models.json` 与 `~/.stepcode/config.toml` 时保留其他未编辑字段及原生配置，文件超限（1 MiB）或格式损坏时会报错并拒绝覆盖；编辑 `models.json` 若检测到外部修改也会报错拒绝覆盖；文件写入与数据库提交之间失败时回滚。
- 供应商标识创建后不可重命名；尝试使用保留标识 `step` 或已存在的标识时在表单与后端均会被拒绝。
- Skills 重新同步、存储迁移或卸载未对 Step Code 启用的受管 Skill 时，保留用户自行放入 `~/.stepcode/agent/skills/` 的非受管目录。
- 会话同时支持 Anthropic 与 OpenAI 协议，用量面板将缓存写入覆盖度视为部分可用（与 Pi、Oh My Pi 一致）。
