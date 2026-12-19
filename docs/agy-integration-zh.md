# Antigravity CLI（agy）接入 CC Switch

## 范围与现状

`agy` 是独立应用 ID，复用 CCS 的供应商、Skills、MCP、会话和用量页面。它与 Gemini CLI 的数据库标记、供应商选择和文件路径分别管理。此次在已有未完成实现上直接补齐；不迁移或覆盖 Gemini CLI 的配置。

| 功能       | 实现                                                           | 数据来源 / 写入目标                                       |
| ---------- | -------------------------------------------------------------- | --------------------------------------------------------- |
| 供应商切换 | 切换式：第三方卡写 Enterprise Gateway，官方卡清掉网关回到 Google 登录 | `~/.gemini/config/config.json` 顶层的 `gateway`、`models`、`caCertPath` |
| 模型选择   | 第三方卡填模型 ID（可点「获取模型列表」问接口）；官方卡填 `agy models` 的显示名 | 行的 `gateway.models` / `gateway.defaultModel`；官方卡 `config.model.name` |
| Token 信息 | 输入、输出、缓存读写；会话消息元数据和统一用量面板             | `brain/<id>/.system_generated/logs/transcript_full.jsonl` |
| MCP        | 导入、编辑、独立启用/禁用、删除、重新同步                      | `~/.gemini/config/mcp_config.json`                        |
| Skills     | 扫描导入、安装、启用/禁用、更新、迁移存储、卸载                | `~/.gemini/config/skills/<name>/`                         |
| 会话       | 列表、摘要、工作目录、消息预览、Token、恢复命令                | 只读 SQLite 索引和 JSONL 日志                             |

本机 CLI 自带文档明确全局定制目录为 `~/.gemini/config/`。公开迁移文档存在不同历史路径，因此本次以安装版本的内置文档和隔离 HOME 实测为准。参考：[官方 MCP 说明](https://www.agy.dev/docs/cli/mcp)、[官方迁移说明](https://www.antigravity.google/docs/cli/gcli-migration/)。MCP 与 Skills 的全局目录可能被同机其他 Antigravity 产品共享，CCS 页面显示实际写入路径。

## 供应商、凭据和模型

agy（CLI 和 Antigravity 桌面版）启动时读 `~/.gemini/config/config.json` 顶层的 Enterprise Gateway 设置：

```json
{
  "gateway": {
    "enabled": true,
    "url": "https://relay.example",
    "apiKey": "your-key",
    "wireProtocol": "genai",
    "customHeaders": { "x-goog-api-key": "your-key" }
  },
  "models": { "defaultModelId": "gemini-3.8-flash", "list": [{ "modelId": "gemini-3.8-flash" }] },
  "caCertPath": "/path/to/ca.pem"
}
```

网关和 Google 登录互斥：`gateway.enabled` 为真时 agy 只走网关，删掉这两个键就回到自己的登录。同一个文件里还有 `plugins`、`sidecars`、`userSettings` 等 agy 自己的设置，CCS 不碰。所以 agy 和 Gemini CLI 一样是**切换式**：

- **关键字段**是顶层 `gateway`、`models`（`live/floor.rs` 的 `AGY_FLOOR_TOP`），独有字段是 `caCertPath`。切换时清掉关键字段、写目标卡的，再撤掉上一张卡带进来、值没被改过的独有字段；其余字节原样保留。写入走 `AppWrite`（首写备份、写锁、意图日志）。
- **第三方卡**投影成网关（`live/project/agy.rs`）：地址去掉末尾的 `/v1beta` 或 `/v1`（agy 自己拼）；没填地址用 `https://generativelanguage.googleapis.com`；`genai` 协议自动加 `x-goog-api-key` 头（agy 一律发 `Authorization: Bearer`，只认这个头的中转靠它兜底）；`models` 只在卡上填了模型 ID 时写，没填由 agy 向网关的 `/v1beta/models` 或 `/v1/models` 自己取。
- **官方卡**什么都不投影：清掉网关，agy 回到 Google 登录。绑了授权中心账号的官方卡，切换前先把 agy 的登录换成那个号。live 文件不存在时切到官方卡不会替它建空文件。
- 行的形状沿用旧版（`env.GEMINI_API_KEY`、`env.GOOGLE_GEMINI_BASE_URL`），网关独有的选项放在行的 `gateway` 对象（`wireProtocol`、`models`、`defaultModel`、`modelOptions`、`customHeaders`、`caCertPath`）。
- **模型选项**：行里 `gateway.modelOptions` 按模型 ID 存 agy `models.list[]` 条目上的同名字段（单独一个键，旧版前端把它当未知键原样保留），表单里是每个模型行的展开项（显示名、上下文、输出上限）。实测 agy 1.5.20：
  - `supportsThinking: true`：agy 才认启动参数 `--effort`，只有 low / medium / high（xhigh、max 拒绝），不带时默认 low；openai 协议发 `reasoning_effort`，genai 协议发 `thinkingConfig.thinkingLevel`（默认档发 `thinkingBudget: 1024`）。**运行中改不了**：网关模型不论什么 ID（含 Gemini / GPT / Claude）、标不标都是 `/effort` 报 `Effort isn't adjustable`，`/model` 没有强度条，桌面版 2.36.0 的模型菜单也没有档位；`supportedThinkingLevels`、`thinkingLevels`、`thinkingLevel`、`thinkingBudget` 等字段和「显示名 (High)」写法都试过，无效。不标时 agy 不发强度，按供应商默认（DeepSeek 默认就思考、强度 high），所以标了反而默认压到 low。表单因此不提供这个开关：手写的 `supportsThinking` 和其他不认识的键一样原样保留，投影、导入、`agy_direct` 校验照旧支持；等 agy 让网关模型运行中可调再加回界面。
  - `displayName`：`agy models` 和选择器里显示的名字。
  - `supportsImages: true`：实测 agy 1.5.21（#10219），模型 ID 不含 `gemini` / `claude` / `gpt` 的模型不标时，`read_file` 读图报 `binary file type "image/jpeg" is not supported by the current model`。标了以后 genai 协议把图片作为 `functionResponse.parts[].inlineData` 发给上游；openai 协议只是不再报错，请求里没有图片字节，模型会误以为看过图，所以投影只在 genai 下写，行里的值照存（换回 genai 还在）。表单在模型行的展开项里给开关（openai 下置灰并说明），从列表选模型时按 models.dev 的输入模态往「支持」补。genai 网关发现（`GET /v1beta/models` 的响应）里的同名字段 agy 不读，所以路由、聚合的 genai 模式（契约不写 `models`）标了也不生效。条目里写 `supportedMimeTypes` 会让 agy 整份网关配置失效（报 `authentication required`），不要写。
  - `maxTokens` / `maxOutputTokens`：上下文总长和输出上限。agy 只按模型 ID 里的 `gemini` / `gpt` / `claude`（不分大小写、子串即可，`anthropic/claude-…`、`my-gpt-proxy` 都算）认出模型族、自带上下文；其余（实测 DeepSeek、Kimi、Qwen、GLM、Grok、o3、Llama、Mistral、MiniMax、豆包、Gemma 等）不写 `maxTokens` 时不论哪种协议，每次对话都报 `maxMessageTokens must be positive`、请求根本不发出，所以前端对这类模型要求必填上下文；只写上下文不写输出上限时输出只给 4096。只写输出上限同样报 `maxMessageTokens must be positive`；上下文不到输出的 2 倍也报（64000 / 32000 可以，48000 / 32000 不行），所以前端提交和 `agy_direct` 都按「上下文 ≥ 输出 × 2」拦，投影时没有上下文就不写输出上限。从列表选模型时按 models.dev 补，输出超过上下文一半的按一半补。
  - 没列模型、由 agy 自己向网关取列表时这些都标不了，只能先列出来。agy 不认的字段（如随手写的 `bogusField`）直接忽略。
- **请求头**：表单用通用的请求头编辑器编辑 `gateway.customHeaders`；genai 协议下自动补的 `x-goog-api-key` 导入时去掉、不显示，用户自己填了同名头时以用户的为准。
- 当前卡指针存在设备级的 `current_provider_agy`；在用的卡删不掉。live 里已有网关时，首启导入成一张第三方卡（`category: custom`）。深链接 `enabled=true` 导入后直接切过去。
- CLI 每次启动都读这个文件；**桌面版只在启动时读**，切换后要重启桌面版。已经运行的 agy 进程不会热切换。
- 托盘和 Gemini CLI 一样一行列供应商卡，点了直接切换；绑号的官方卡同时切 agy 登录，标题旁显示所绑账号，官方卡（绑号或跟随 agy 当前登录）没存过用量配置时默认查官方额度，在卡片的用量配置里关掉就不查（只有 agy 现在登着的号会真的起 agy 查，别的号显示最后一次查到的）。

「打开终端」：

- **官方卡**在用户自己的 `~/.gemini` 下执行 `agy --model=<显示名>`。现在启用的是第三方卡时直接拒绝（网关会盖过登录），提示先切到这张官方卡。
- **第三方卡**用私有目录 `~/.cc-switch/agy/<供应商 ID>/`，以 `agy --gemini_dir=<私有目录>` 启动：私有目录下的 `config/` 是真目录，`~/.gemini/config` 里除 `config.json` 外的每一项都链回去（目录用符号链接，Windows 失败时用目录联接；文件用符号链接或硬链接），MCP、Skills、插件照常共享；`config/config.json` 是共享那份加上这张卡的网关（权限 `0600`）。所以这个终端固定用这张卡，之后在 CCS 里切换不影响它。
- agy 的 `AGY_LLM_GATEWAY_*` 环境变量逐字段压过文件、请求头还会合并，启动脚本把 `AGY_LLM_GATEWAY_URL` / `_API_KEY` / `_WIRE_PROTOCOL` / `_MODELS` / `_HEADERS` / `_CA_CERT` 连同旧版用的 `GEMINI_API_KEY`、`GOOGLE_GEMINI_BASE_URL` 一起清掉，免得用户 rc 里 export 的值漏进来。Key 不出现在命令行参数里。
- 私有目录里的 `antigravity-cli/settings.json` 去掉旧版写的 `modelProvider` 和 `model`。会话也存在私有目录里，删除供应商不会删掉它。
- **不改 shell 启动文件，也不装包装脚本。** #8268 的测试版装过 `~/.gemini/antigravity-cli/bin/agy` 包装脚本、`env` 文件和 shell PATH 片段，新版启动时会清理带 CCS 标记的部分，没有标记的同名文件和用户的其他内容原样保留。
- 真实 `agy` 的定位顺序（`get_agy_models` 用）：PATH（跳过旧版带标记的包装脚本）、`~/.local/bin`、`/opt/homebrew/bin`、`/usr/local/bin`，最后用登录 shell 执行一次 `command -v agy`（限时 2 秒）。「打开终端」按终端里的 PATH 找 agy，不用这个解析。

## 数据持久化和兼容性

数据库版本从 20 升至 21，为 `mcp_servers`、`skills` 分别增加 `enabled_agy BOOLEAN NOT NULL DEFAULT 0`。新建数据库与升级迁移均覆盖；其他应用的开关和数据不变。旧的导入 JSON 没有 `agy` 字段时默认关闭。

MCP 支持 stdio 和 Streamable HTTP，兼容导入旧 `serverUrl`，拒绝 agy 不支持的 SSE。禁用写 `disabled: true`，保留本地选项；删除仍启用于 agy 的服务器会移除对应原生条目。数据库的关闭标记不记录托管历史，因此删除未启用于 agy 的服务器时保留原生配置，即使同名禁用条目的传输字段完全相同；如需删除保留的禁用条目，应在 agy 中操作。切换传输方式时清理旧传输字段，保留非传输选项和未托管服务器。数据库提交失败会恢复原文件；重新同步不会因为数据库中的默认关闭标记而删掉未托管条目。

Skills 复用既有 SSOT、下载、链接/复制和备份机制，新增独立持久开关。对同名原生目录先核对内容和归属；外部修改不静默覆盖。更新使用暂存副本，数据库失败时恢复旧文件；显式切换也支持回滚。迁移存储时重定向托管链接，卸载前验证选中的原生副本，保留未启用的外部同名目录。

## 会话和 Token 语义

会话同时扫描 CLI 的 `~/.gemini/antigravity-cli/brain` 与 Antigravity IDE 的 `~/.gemini/antigravity/brain`（布局相同，各自带同级 `conversation_summaries.db`）；缺失的目录会被忽略，同一会话 ID 只计一次。

会话列表以只读方式打开 SQLite，读取 `conversation_summaries` 的标题、预览、工作目录和时间。列表优先使用索引，避免每次刷新都解析所有正文；没有索引时回退解析 JSONL。只有二进制记录、没有可读日志的会话仍可展示摘要和恢复命令，不伪造正文。

JSONL 按 `step_index` 排序，同步骤重复写入取最后一条，容忍尾部未写完的数据。当前已实测 `USER_INPUT`、`PLANNER_RESPONSE`，其他步骤保留文本供预览。路径归属经过校验，目录中的链接不能将会话读取引向根目录外。

恢复命令为 `agy --conversation=<id>`。CCS 不删除 agy 会话，因为正文、二进制存储和摘要索引需由 agy 一起维护；界面和后端均明确要求在原应用中删除。

Token 用量只导入完成的模型响应。实测使用本地模拟 Gemini SSE 响应：输入总量 100、缓存 20、回答 5、思考 7，agy 导出的结果为：

- `input_tokens = 80`：已经排除缓存，数据库明确标为 fresh input。
- `cache_read_tokens = 20`：单列展示，不从 80 再扣一次。
- `output_tokens = 12`：已经包含思考，不再额外累加 7。

该合成样例保存在 `tests/fixtures/sessions/agy.jsonl`，不含真实对话或凭据。用量按会话 ID＋步骤 ID 去重，去重账本与明细一起事务提交；旧明细被保留策略清理后也不会重复导入。已完成步骤被改写时只更新仍然保留的明细。

用量模型优先取 JSONL 响应中的模型字段或该步骤之前的 `Model Selection` 事件。两者均缺失时（例如子代理会话），从同一 CLI、IDE 或私有目录下的 `conversations/<id>.db` 只读查询：通过 `steps.metadata` 的生成记录编号，读取对应 `gen_metadata` 中的模型名称：优先取带档位的完整 ID（如 `gemini-4-argon-high`，与 `Model Selection` 得到的 ID 一致，计价时剥掉档位；旧版若记的是显示名也按同样规则转换），没有时回退到基础模型名（如 `gemini-3.8-flash-n`）。Protobuf 仅解析关联和模型字段，不通过对话正文或 `flash`、`pro` 档位猜测模型。数据库忙或不可读时继续导入 Token，保留已经恢复的模型名称；后续同步可补全仍保留的 `unknown` 明细。

无法确定的模型仍记为 `unknown`。费用沿用现有模型价格表估算，不代表实际账单；查不到价格时为 0；Gemini Flash 的原生 `-tiered` 接口名（如 `gemini-3.8-flash-tiered`、`gemini-3.7-flash-tiered`）在没有独立自定义价格时精确回退到同名基础 `gemini-<版本>-flash` 价格估算（不会前缀匹配到 `-flash-lite` 等子型号），`-n` 等其他原生后缀仍沿用原有价格匹配规则。用量导入不从当前供应商反推历史模型，也不更改原生登录、订阅额度或计费。

## 验证

连通性检查对第三方 agy 供应商读取 `env.GOOGLE_GEMINI_BASE_URL`（沿用 Gemini 的提取规则），未设置时使用 `https://generativelanguage.googleapis.com`；官方登录供应商不提供检测目标。

新增测试覆盖迁移与新建数据库、独立开关、MCP 格式与失败回滚、Skills 原生文件保护及失败恢复、终端启动的 Key 传递（不进命令行、rc 里的同名变量不覆盖、临时文件读完即删）、Key 卡切换不写凭据也不碰 shell 文件、私有目录与共享 config 的软链、旧版包装脚本和 PATH 片段只删带标记内容、真实 agy 的多位置解析、连通性检查、配置事务中断恢复、会话路径验证、JSONL 重写/残缺尾部、原生 Token 语义和持久去重。

此外使用本机真实 agy，在临时 HOME 中验证 MCP add/disable 的原生格式、models 输出格式及本地模拟 SSE 请求。模拟端点运行在 `127.0.0.1`，凭据为固定测试值；不连接付费模型，也不修改实际登录状态。

可复查命令：

```sh
pnpm typecheck
pnpm test:unit
cargo test --manifest-path src-tauri/Cargo.toml --lib agy -- --test-threads=1
cargo test --manifest-path src-tauri/Cargo.toml --lib -- --test-threads=1
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
pnpm build:renderer
```

初版接入只覆盖直连模式。后续版本已加入本地路由、故障转移和聚合模式，设计与适用范围见[路由模式和聚合模式](agy-route-stack-design-zh.md)。

## 原生联网复核与回归

补充复核发现并修复两处表单问题：

- agy 只有 API Key、未覆盖端点时，模型查询应使用 `https://generativelanguage.googleapis.com`，不能要求用户额外填写默认地址。
- agy 的模型输入框需要按后端相同的优先级读取 `config.model.name`，并在编辑时同步写回；否则旧的 `config.model.name` 会覆盖刚修改的 `GEMINI_MODEL`。Gemini CLI 保持原有环境变量行为。

新增 `src-tauri/src/agy_smoke_tests.rs` 原生联网测试，默认 `ignore`，仅在明确授权调用 API 后手工运行。它要求 `CCS_AGY_SMOKE_CONFIG` 指向权限受限的临时供应商 JSON，`CCS_AGY_SMOKE_BIN` 指向真实 agy；测试本身不读取用户数据库。所有切换、文件、Skills 和会话写入均在临时 HOME 和临时工作目录中执行，结束后清理。

已使用真实 Gemini API 完成以下验证：

1. 配置投影及当前供应商指针生效；按「打开终端」的方式（私有 `--gemini_dir` 加子进程环境变量）启动的原生 agy 实际请求到配置的模型，CCS 写出的文件里都没有 Key。
2. Skill 经 CCS 导入、禁用、重新启用后，被原生 agy 加载并返回预设标记 `CCS_AGY_SKILL_OK`。
3. 原生 agy 识别 CCS 写出的 MCP 配置并完成本地测试服务的 `initialize` 与 `tools/list`；此测试验证连接和工具发现，不覆盖任意第三方 MCP 业务工具的执行。
4. CCS 会话预览包含实际回答，导入完成响应的用量明细，重复导入不新增记录。

无界面 `--print` 模式不会弹出权限确认。Skill 若需要 `read_file`，必须有对应读取许可，否则 CLI 可能退出为成功、JSON 的 response 却为空并带有 `denied_actions`。测试仅为临时 Skill 的实际路径及 SSOT 路径授予精确读取许可，保留正常运行时的用户权限决策。

模型 ID 必须精确匹配所用接口。实测 Gemini API 接受 `gemini-3.8-flash`，而 `gemini-3-8-flash` 返回 404；不应通过全局替换连字符“修复”任意供应商模型名。原生 `agy models` 的档位别名与 Google API 模型列表也并不完全相同，表单按登录模式选择对应来源。

## 深链接导入

统一入口是 `ccswitch://v1/import`，agy 使用独立的 `app=agy` / `apps=agy`：

- **供应商**：`resource=provider&app=agy`，支持 `name`、`apiKey`、`endpoint`、`model`、`config` 与 `apiFormat`（`gemini_native`、`openai_chat`；后者必须带地址）。不支持 Anthropic 协议。确认框关闭「导入后立即切换」时只保存数据库，不创建原生配置；开启时走正常供应商切换。带 Key 的供应商导入后经卡片「打开终端」使用。
- **内联配置**：`config` 是 Base64 编码 JSON，可用上文 CCS 的 `{env, config:{model:{name}}}` 结构，或扁平 `GEMINI_API_KEY`、`GOOGLE_GEMINI_BASE_URL`（兼容 `GEMINI_BASE_URL`）、`GEMINI_MODEL`。模型优先级为 URL 的 `model` > `gateway.defaultModel` / 第一个模型 > `config.model.name` > `GEMINI_MODEL`。另收 `gateway` 里的模型表（`models`、`defaultModel`，`modelOptions` 里的显示名、上下文、输出上限、思考等级、图片输入，见 `agy_model_table`）；Gemini 4 四个型号没写的选项自动补，数据和预设是同一份。协议只看 `apiFormat`，其他环境变量与原生选项不导入；预览中的密钥打码。远程 `configUrl` 仍不支持。
- **MCP**：`resource=mcp&apps=agy`；`apps=agy,codex` 可同时指定多个应用。`config` 为 Base64 编码的 `{"mcpServers":{...}}`。同 ID 已存在时保留数据库中的服务器定义，仅合并应用开关，再走统一 MCP 同步；agy 不支持的 SSE 会报告导入失败。
- **Prompt**：`resource=prompt&app=agy`，`content` 为 Base64 Markdown，确认后保存到 agy 提示词列表；启用时使用既有 Prompt 路径解析和写入逻辑。
- **Skills**：`resource=skill&repo=owner/name&branch=main` 只添加所有应用共享的技能仓库，不下载或安装技能，也不会因附带 `app=agy` 自动启用。随后在 Skills 页面选择技能并为 agy 启用。

供应商示例（所有凭据都是占位值；链接参数需 URL 编码）：

```text
ccswitch://v1/import?resource=provider&app=agy&name=Antigravity&endpoint=https%3A%2F%2Fgenerativelanguage.googleapis.com&apiKey=YOUR_KEY&model=YOUR_MODEL&apiFormat=gemini_native&enabled=false
```

深链接供应商沿用现有 API Key 导入规则，需要密钥和端点；不通过链接导入或接管 OAuth 登录。会话预览、Token 统计和会话恢复不是导入资源，没有新增对应 `resource` 类型。


### 官方卡与第三方卡

官方卡（分类为 `official`）和没填 Key 的卡都按官方登录处理：不写网关，模型填 `agy models` 输出第二列的显示名（例如 `Gemini 3.8 Flash (Low)`），只在「打开终端」时以 `--model` 传给 agy。第三方卡的地址可留空（Google 默认 API），`openai` 协议必须填地址；模型填上游认的模型 ID，不是 agy 清单里的显示名。
