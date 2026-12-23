# 在 Codex 中使用 Kimi：新版直连与旧版路由

## v3.20.3 起：优先使用原生 Responses 直连

Kimi 开放平台和 Kimi For Coding 的官方 Codex 预设已切换为 **Responses**，无需为了协议转换开启本地路由。旧卡片保存的是创建时的快照，不会自动更新。

1. 升级到 CC Switch v3.20.3 或更新版本，在左侧栏的 Codex 页面按 API Key 来源选择最新的 **Kimi** 或 **Kimi For Coding** 预设。国际站（kimi.ai）的 Key 选 **Kimi Global** 或 **Kimi For Coding Global**（v3.20.4 起提供）。
2. 填入对应 API Key，保存并启用。旧卡片建议重新添加预设；若手动迁移，确认端点正确后将「上游格式」改为 **Responses**。
3. 重启 Codex，使配置和模型目录生效。原生 Responses 也可经标准代理转发，但不再需要 Responses→Chat 转换。

详见 [v3.20.3 更新说明](../release-notes/v3.20.3-zh.md)与[添加供应商](../user-manual/zh/2-providers/2.1-add.md)。**下文保留的是旧版 Chat 格式教程与截图，仅供已有 Chat 卡片排障参考，不代表新版预设的配置。**

> 适用版本：CC Switch 3.16.5 及附近版本。本文根据仓库内文档与代码整理，并用 Kimi 作为 OpenAI Chat Completions 兼容接口的示例。截图来自当前前端界面，使用去敏示例数据生成，避免泄露真实 API Key 或账户余额。

## 旧版 Chat 配置为什么需要本地路由

新版 Codex CLI 面向的是 OpenAI Responses API，而 Kimi 开放平台和 Kimi For Coding 实际暴露的都是 OpenAI Chat Completions 形态，也就是 `/chat/completions`。这两种协议的请求体、流式事件和返回结构不同，直接把 Kimi 的接口地址填进 Codex 配置里，常见结果就是请求 `/responses` 返回 404，或者流式响应无法被 Codex 正确解析。

本文最初编写时，Kimi For Coding 官方支持的第三方工具尚未覆盖 Codex，旧版 Chat 配置需要一层协议转换——这正是 CC Switch 本地路由做的事。新版 Responses 预设不再受此限制。

CC Switch 的做法是让 Codex 始终连本机路由，仍以 Responses API 发送请求；路由在内部识别当前供应商是否是 Chat 格式，再把请求改写成 Chat Completions 发给上游，最后把 Chat 响应转换回 Responses 形态返回给 Codex。

![Codex 供应商列表里的需要路由标记](../images/codex-kimi-routing/01-codex-providers-require-routing.png)

这条链路主要分成四步：

1. Codex 接管时，本地配置会被写成 `http://127.0.0.1:15721/v1`，并强制保持 `wire_api = "responses"`。
2. Provider 的 `meta.apiFormat = "openai_chat"` 会告诉路由：真实上游是 Chat Completions。
3. 路由把 `/responses` 或 `/v1/responses` 改写到 `/chat/completions`，并把 Responses 请求体转换成 Chat 请求体。
4. 上游返回后，路由再把 Chat 的 JSON 或 SSE 转回 Codex 能理解的 Responses JSON/SSE。

## 准备工作

你需要先准备好三样东西：

- 已安装并能启动的 CC Switch。
- 已安装 Codex CLI，并至少运行过一次，让 `~/.codex/config.toml` 目录结构存在。
- 一个 Kimi API Key。

Kimi 的 API Key 有两个来源，对应 CC Switch 里两个不同的内置预设：

- **Kimi 开放平台**（platform.kimi.com）：按 token 用量计费的 API Key，对应预设 `Kimi`，OpenAI 兼容 base URL 是 `https://api.moonshot.cn/v1`，默认模型 `kimi-k2.7-code`。
- **Kimi For Coding**（kimi.com/code）：Kimi 会员 Kimi Code 权益生成的专用 Key，对应预设 `Kimi For Coding`，base URL 是 `https://api.kimi.com/coding/v1`，模型统一为 `kimi-for-coding`。

两个预设都已经按官方信息配好接口地址和模型，请优先使用预设，不需要手动拼接口路径。

## 第一步：添加 Codex 供应商

打开 CC Switch，在左侧栏选择 `Codex`，点击右上角的加号添加供应商。

按你手里 Key 的类型，在内置预设里选择 `Kimi`（开放平台按量计费）或 `Kimi For Coding`（会员订阅），然后只需要做两件事：

- 填入对应的 Kimi API Key。
- 保存供应商。

![Kimi Codex 供应商表单中的上游格式设置](../images/codex-kimi-routing/02-kimi-codex-routing-form.png)

预设已经内置 Kimi 的请求地址、默认模型、模型菜单、thinking/reasoning 参数，并把 `高级选项` 里的 `上游格式` 预设为 `Chat Completions（需开启路由）`。你可以按需调整默认模型或模型显示名——例如开放平台预设默认是 `kimi-k2.7-code`，也可以按官方文档换成 `kimi-k2.7-code-highspeed`；协议转换交给路由层完成即可。

## 第二步：让 Codex 进入本地路由模式

在左侧栏的 `Codex` 应用页顶部切到 `路由` 标签（只是查看，不会改配置），点击 **`开始路由`** 并确认即可让 Codex 经由本地路由转发。本地路由服务尚未运行时会自动启动，默认监听地址是 `127.0.0.1:15721`；服务参数和启停可在 `设置 → 本地路由` 查看或调整。也可以在直连模式下直接切换到带 `需要路由` 标记的供应商，并在确认框里选择开启路由并使用它。

![本地路由页面中启用 Codex 接管](../images/codex-kimi-routing/03-local-route-codex-takeover.png)

进入路由模式后，CC Switch 只会改写 `~/.codex/config.toml` 将请求指向本机路由（不会覆盖 `~/.codex/auth.json` 中的官方登录）。真实 Kimi Key 仍保存在 CC Switch 的供应商配置里，由本地路由在转发时注入，不需要你把 Key 暴露给 Codex live 配置。

## 第三步：切换供应商并重启 Codex

在 `Codex` 页面确认已处于 `路由` 模式后，点击 Kimi 供应商卡片上的 **`路由到此`**（若服务未运行，页面会提示启动服务或回到直连）。

切换后建议重启当前 Codex 终端会话。原因是：

- Codex 进程可能已经读取过旧的 `config.toml`。
- `model_catalog_json` 生成后，`/model` 菜单通常需要新进程才能刷新。

进入 Codex 后，可以用 `/model` 查看当前模型是否来自 Kimi 预设，例如 `Kimi K2.7 Code` 或 `Kimi For Coding`。目前 Codex app 不支持多模型选择时，会默认使用配置里的第一个模型。随后发一个小问题，确认路由面板的请求数增长，或者在用量/请求日志里看到 Codex 请求即可。

## 其它 Chat 供应商怎么处理

SiliconFlow、ModelScope 等常见 Chat 格式供应商在 CC Switch 里已有预设，优先用预设即可。只有预设里没有的供应商，才需要选择自定义配置；这时按对方文档填 API Key、base URL 和模型，并把 `高级选项` 里的 `上游格式` 选为 `Chat Completions（需开启路由）`。

如果上游直接支持 OpenAI Responses API，把 `上游格式` 选为 `Responses` 即可；这时 CC Switch 按 Responses 直连，不做 Chat 转换。

## 常见问题

**Codex 报 404 或找不到 `/responses`**

通常是没有开启 Codex 接管，或者你手动把 Kimi 的 Chat base URL 直接写给了 Codex——Kimi 上游没有 `/responses` 端点，这样一定会 404。检查 `~/.codex/config.toml` 是否指向 `http://127.0.0.1:15721/v1`。

**Kimi 上游报 401 或 403**

先确认 Key 和预设是否匹配：开放平台的 Key 只能配 `Kimi` 预设，Kimi Code 会员权益的 Key 只能配 `Kimi For Coding` 预设，两套 Key 不能混用。

**Kimi 上游报 404**

如果用的是内置 Kimi 预设，先确认当前供应商确实来自预设，并且 Codex 路由已启用。只有在使用自定义供应商时，才需要额外检查 base URL：它应该是服务根地址，而不是带 `/chat/completions` 的完整接口路径。

**`/model` 看不到 Kimi 模型**

保存供应商后重启 Codex。CC Switch 会生成 `cc-switch-model-catalog.json` 并把路径写入 `model_catalog_json`，但正在运行的 Codex 进程不一定会热加载模型目录。
目前 Codex app 不支持多模型选择，默认使用配置的第一个模型。
如果命令行 `/model` 正常，但 Codex 桌面应用的模型选择器仍看不到自定义模型，这是 Codex 桌面应用上游自身的模型门控行为，详见 [Codex 桌面应用里看不到自定义模型？（常见问题）](./codex-desktop-custom-model-visibility-zh.md)。

**开了路由但请求仍走错供应商**

确认三处状态一致：在左侧栏的 `Codex` 页面顶部已处于 `路由` 模式；Kimi 卡片已设为当前路由目标；`设置 → 本地路由` 中的本地路由服务正在运行。

**可以用官方 OpenAI Codex 账号走本地路由吗**

可以。Codex 的 `OpenAI Official` 支持经本地路由使用（也可作为聚合模式的默认供应商）：在 `路由` 标签里对它点 `路由到此` 即可，转发官方请求时会使用 Codex 自身的 ChatGPT 登录，`设置 → 应用配置 → Codex` 里的「官方额度保护」也对经本地路由的官方请求生效。如果不需要路由或聚合，也可以随时点 `回到直连`。

## 参考链接

- [CC Switch 用户手册：添加供应商](../user-manual/zh/2-providers/2.1-add.md)
- [CC Switch 用户手册：本地路由服务](../user-manual/zh/4-proxy/4.1-service.md)
- [CC Switch 用户手册：应用路由](../user-manual/zh/4-proxy/4.2-routing.md)
- [Kimi 开放平台：在编程工具中使用 Kimi K2.7 Code 模型](https://platform.kimi.com/docs/guide/agent-support)
- [Kimi Code 文档：概览](https://www.kimi.com/code/docs/)
- [Kimi Code 文档：在第三方 Coding Agent 中使用](https://www.kimi.com/code/docs/third-party-tools/other-coding-agents.html)
