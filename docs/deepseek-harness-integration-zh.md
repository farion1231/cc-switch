# DeepSeek Harness 接入

DeepSeek Harness（DSH）支持多个供应商共存。CC Switch 负责管理配置，在 DSH 中选择实际使用的供应商和模型。请求由 DSH 直接发送，不经过 CC Switch 本地路由。

应用 ID 和命令均为 `dsh`，npm 包为 `@deepseek-ai/dsh`。

## 安装、升级与卸载

在「应用」页找到 **DeepSeek Harness**，可以检查版本、安装、升级、诊断多处安装、预览并卸载指定位置的安装。

- 安装：`npm i -g @deepseek-ai/dsh@latest --engine-strict`。
- 升级：沿用现有工具管理机制，优先定位实际安装位置及包管理器；npm 升级保留 `--engine-strict`。
- npm 手动卸载：`npm uninstall -g @deepseek-ai/dsh`。自动卸载核对包名和实际 npm prefix，只移除所选安装。
- 配置、凭据、Skills 和会话数据保留。无法确认归属的安装沿用现有手动处理流程。

安装和升级保留 npm 的 `--engine-strict`，由 npm 校验发布包及依赖的运行时要求并报告兼容性错误。

安装后在终端运行 `dsh web` 打开官方 Web 界面。

## 供应商与模型

### 导入已有供应商

打开或刷新「DeepSeek Harness」供应商列表时，CC Switch 会读取各个 Profile 的 `cordis.patch.yml`，将 `llm-pi-ai` 插件中 `config.providers` 下的条目按供应商标识合并到本地档案。只有登录记录或密钥引用、没有供应商条目时，不会自动创建卡片。

例如，DSH 自带的 DeepSeek API 渠道（`deepseek-official`）可以直接使用 `DEEPSEEK_API_KEY`。仅为该渠道填写密钥时，供应商列表可能仍为空。它与目录中的 `deepseek` 条目及 DeepSeek 账号（OAuth）分别管理。

例如，已在 DSH 登录 Codex 的用户可以只在补丁中保留显示名称。

```yaml
- id: llm-pi-ai
  config:
    providers:
      openai-codex:
        displayName: 我的 Codex
```

导入后可以直接改名。只改名称时，CC Switch 不会补写 API 地址、密钥或模型列表。登录和续期仍由 DSH 处理，不会把 Codex 账号绑定到 CC Switch 授权中心。

| 操作                                  | 刷新或保存后的结果                                                                 |
| ------------------------------------- | ---------------------------------------------------------------------------------- |
| 在 DSH 新增供应商或修改名称、模型     | 刷新列表时导入新条目或更新同一标识的档案                                           |
| 在 DSH 移除某个供应商                 | 只要其他 Profile 仍有该条目，就显示为已添加。最后一份移除后，保留档案并标为未添加  |
| 在 CC Switch 添加或编辑已启用的供应商 | 写入所有目标 Profile。仅在一个 Profile 中存在的条目也可能因此出现在其他 Profile 中 |
| 在 CC Switch 移除供应商               | 从目标 Profile 移除，保留本地档案和凭据。可再次添加                                |
| 在 CC Switch 删除档案                 | 删除档案及对应的原生条目。凭据可能由其他配置共用，不随条目清除                     |

### 选择内置预设或自定义 API

在「添加供应商」中，按希望由谁管理接口和模型选择入口。同一品牌可以同时出现在不同分类中。

- **内置预设**使用 DSH 定义的固定标识。例如 OpenCode Go 使用 `opencode-go`，可以沿用 DSH 的接口、凭据和默认模型。添加前请确认本机 DSH 版本支持该标识。
- **自定义 API** 适合自行指定协议、端点和模型。原有厂商、第三方平台、云服务商和本地服务预设仍可用。支持 OpenAI Chat Completions（`openai-completions`）、OpenAI Responses（`openai-responses`）和 Anthropic Messages（`anthropic-messages`）。

导入时，已知内置标识如果同时显式配置了上述协议之一、`baseURL`、非空模型列表和 `apiKeyEnv`，仍使用原有 API 表单编辑。其他受支持的内置配置保留原生字段及继承关系。

### 查询余额和套餐用量

内置预设显式配置了 `baseURL` 和 `apiKeyEnv` 时，弹窗测试与后台刷新都会核对本机 DSH 配置，再按引用读取当前密钥。优先使用 `.credentials.yaml` 中的 `refs`，找不到时读取同名环境变量。弹窗只展示引用，查询不会把解析出的密钥写入供应商或用量脚本。仅有 Codex 登录记录时无法用它查询 API 余额。

自定义脚本继承 DSH 密钥时，请将 `{{apiKey}}` 放在认证请求头中，例如 `Authorization: Bearer {{apiKey}}`。脚本的查询地址可以使用同一站点的其他路径（如从 `/v1` 切到根路径）。CC Switch 会校验查询地址和最终请求的协议、主机名及端口与供应商 API 地址一致，再填入密钥，脚本本身无法读取密钥。需要访问其他站点时，请单独配置用量查询凭据。

### 配置模型

内置预设未指定 `models` 时，表单使用本地目录快照展示模型。直接保存会继续省略 `models`，实际列表由本机 DSH 决定。快照无法确认账号权限。

1. 点击「选择模型」，搜索并勾选要使用的模型，也可以手动添加模型 ID。
2. 展开模型行可编辑显示名称、上下文窗口、最大输出 Token、图片输入和思考档位。修改列表或参数后，保存会写入自定义模型列表。
3. 要重新跟随 DSH 的模型目录，清空列表后保存。**这会一并删除各模型的自定义设置。** 已显式保存的列表即使与快照相同，也不会因重新打开表单而自动恢复继承。

只有表单已填 API Key、未覆盖 API 地址且供应商支持查询时，才可通过「供应商 API」向预定义接口查询模型。查询不会从 DSH 凭据文件取密钥。使用自定义地址时，可从本地目录选择或手动添加。

### API 地址与凭据

「官网链接」用于打开网站。「高级设置」中的 API 地址对应 `baseURL`，留空沿用 DSH 的默认地址。**DSH 会将请求和所用凭据发往指定地址，请先确认该端点可信。**

内置预设的 API Key 留空时，保留已有的 `apiKeyEnv` 引用或沿用 DSH 的认证方式。留空不会撤销授权。填写新密钥时，CC Switch 将密钥写入原生 `.credentials.yaml` 的 `refs`，Profile 中只写 `apiKeyEnv` 引用。已有引用对应的密钥未变时保留原引用，更换密钥时使用该供应商的独立引用。

凭据文件只有登录记录、缺少 `refs` 或 `refs` 为 null 时，首次写入密钥会创建 `refs` 并保留 `records`。CC Switch 供应商档案仍沿用项目现有的本机保存和同步机制。

## Profile 读取与同步

读取时优先使用 Web，其次是 Desktop，再读取已有的 Headless 和 ACP。相同标识只展示一次。若同名副本的端点、模型或凭据引用等内容不同，编辑或移除时会提示冲突，请先在 DSH 中核对相应 Profile。重新添加时也不会覆盖已被占用的标识。

主动写入时，目标为 `web`、`desktop` 及已有补丁文件的 `headless`、`acp`。Web 或 Desktop 缺少补丁时会创建文件，DSH 首次启动会[保留补丁并补齐其他文件](https://github.com/deepseek-ai/deepseek-harness/blob/f3803c96974ad4a94195fb97e5c637e9c2a3afe3/packages/boot/app-boot/src/profile.ts#L223-L249)。`sdk` 和 `sdk-minimal` 不在同步范围内。添加供应商不会更改 DSH 默认模型。

### 首次导入与新增 Profile

启动 CC Switch 或打开 DSH 供应商页时，会检查哪些 Profile 需要初始化。初始化记录保存在数据目录下的 `.cc-switch-profile-sync.json`，与配置写入一起提交，失败时一起回滚。

- **首次从 DSH 导入**。当 CC Switch 尚无受管供应商及已启用的 DSH MCP 服务时，发现原生供应商后只记录已有 Profile，保留它们各自的供应商列表。没有可导入的配置时不创建记录。
- **从已有数据库初始化**。如果本机没有初始化记录，但数据库中已有标记为已添加的供应商，首次同步仍可能从数据库补入条目。旧数据库缺少记录时，无法仅凭数据库判断某个条目是否曾在 DSH 中被手动删除。
- **后续新增 Profile**。若其中没有受管供应商，只补入在其他目标 Profile 中仍有原生配置的受管供应商。已从所有 Profile 删除的条目不会因新增 Profile 而从旧档案恢复。尚无受管 MCP 的新 Profile 会补入已为 DSH 启用的服务器。

若数据目录根部的 `cordis.patch.yml` 为 `llm-pi-ai` 设置了 `config`，它会覆盖各 Profile 的供应商配置。CC Switch 会阻止添加和编辑。请先检查根目录补丁。仍可移除 Profile 中的条目或删除档案。

## 数据位置

| 能力                   | 原生位置与行为                                                                                             |
| ---------------------- | ---------------------------------------------------------------------------------------------------------- |
| 数据目录               | 优先使用 CC Switch 设置中的 DSH 配置目录，其次使用进程继承的 `DSH_HOME`，默认 `~/.dsh`                     |
| 供应商、模型           | `profiles/{web,desktop}/cordis.patch.yml`，以及已有的 `headless`、`acp` 补丁中的 `llm-pi-ai` 插件 override |
| API Key                | `.credentials.yaml` 的 `refs`；保留其他 refs 与 records                                                    |
| MCP                    | 同一组 profile 的 `insert` 列表中每个服务器一个 `@deepseek-ai/dsh-mcp-client` 插件条目                     |
| DeepSeek 账号（OAuth） | `.credentials.yaml` 的 `records["deepseek-account-platform/default"]`，Web 与 Desktop 共用                 |
| Skills                 | `skills/<目录>/SKILL.md`                                                                                   |
| 全局提示词             | `AGENTS.md`                                                                                                |
| 会话                   | `sessions/<项目>/<会话>/session.vN.jsonl` 或 `.jsonl.zstd`                                                 |

如果在终端设置了 `DSH_HOME`，从桌面启动的 CC Switch 可能没有继承该变量。找不到已有供应商时，请先核对两端实际使用的数据目录。

## DeepSeek Harness Desktop

使用同一数据目录时，Web 和 Desktop 共用凭据、会话、Skills 和 `AGENTS.md`，各自保留独立的 Profile。两者共用一个侧栏入口。「应用」页可以分别显示 CLI 和 Desktop 的安装状态。

## DeepSeek 账号（OAuth）

授权中心有 DeepSeek Harness 一组：可以用浏览器登录 DeepSeek 账号，流程与 DeepSeek Harness Web 相同（PKCE S256，`auth-api/v0/dsh/auth_init`、`auth_exchange`，本机 `127.0.0.1` 回调，取消时 `auth_cancel`），登录写进 Web 与 Desktop 共用的 `.credentials.yaml`，运行中的 DeepSeek Harness 会自动重新读取。也可以在 DeepSeek Harness 里登录，CC Switch 读取同一份记录，显示账号、充值余额和赠金余额，退出登录时两端同时退出（先删本地记录，再尽力通知平台）。查询账号和远程退出前都会核对凭据的 `issuer`；账号令牌只发往 `https://platform.deepseek.com`，请求不跟随重定向。其他 issuer 的凭据仍可在本地退出，不会向它发送请求。

## 会话与用量

Web 和 Desktop 共用 `$DSH_HOME/sessions`，会话里没有记录是哪一端创建的，因此会话页和用量页把两者合并为一个 DeepSeek Harness 来源。用量导入器（沿用 [PR #8771](https://github.com/farion1231/cc-switch/pull/8771)）读取 `assistant/message` 的 token 用量；走 DeepSeek 账号路由（`source.provider` 为 `deepseek-account`）的请求单独记为「DeepSeek 账号（OAuth）」，其余记为会话日志。

用量导入按字节游标增量读取：游标记下已处理到的文件位置，每次同步只读追加的那一段、只解压新增的 zstd 帧，不再整份重读重解压（长会话每次同步的代价与新增量成正比，而不是与会话总长度成正比）。未完成请求的 `step/start` 时间与游标一起保存到数据库，`assistant/message` 即使落在下轮同步或应用重启后，也能计算耗时和首字时间；旧版游标会重读一次以恢复上下文，并沿用去重账本。末尾写了一半的帧不会被跨过，游标停在最后一个完整帧，等下一轮补全；日志被重写或变短时从头重扫，去重账本保证不会重复入库。

会话页支持阅读正文、思考、工具调用、工具结果及模型与 token 元数据。阅读器保留原始对话和完整工具输出，跳过只修改模型历史的 `surfaceOp: { op: 'replace', ... }` 替换副本，因此自动压缩摘要和工具输出裁剪不会覆盖用户看到的记录。压缩日志按完整的独立 zstd 帧读取，尚未写完的最后一帧或 JSONL 行留待下次刷新；同一会话目录只选择最高版本的日志。恢复和删除在 DeepSeek Harness 原生界面完成。

## MCP 与 Skills

MCP 支持 stdio 和 Streamable HTTP，SSE 会提示改用 HTTP。新增使用 DSH 的 `insert` 补丁创建插件，读取、修改和移除支持同一插入列表中的多个插件；移除最后一个补丁时写回 `[]` 并保留文件头注释。修改保留原生超时、重连等扩展字段；更换传输类型时移除旧的启动或连接参数。编辑或删除时只比较实际存在的 MCP 副本，副本缺失不阻止操作，内容不一致时提示冲突。

Skills 复用现有应用同步、导入、更新和迁移机制，并沿用 Kimi 的副本归属保护：不会在普通重新同步或卸载未启用的技能时删除用户自行安装的同名目录。

## 配置保留与支持边界

修改保留其他顶层补丁的原始文本（含注释与 `!!js`），并保留目标插件中的其他供应商、配置项及未编辑的扩展字段。被修改的顶层补丁（含其 `insert` 列表）及凭据文档会重新序列化，其中的 YAML 注释和排版不保证保留。无法解析的 YAML、重复插件 ID、无法安全定位的 MCP 条目会报错并保留原文件。供应商本身含动态 YAML 时请在原生配置中编辑。

原生写入在一次修改中同时提交所有目标 profile 与凭据文件：每个文件各自持有 DSH 原生的 `<文件>.lock`，先算出全部新内容再写盘，任一文件或数据库提交失败时全部还原。改写后的 profile 写盘前重新解析一次，删除条目会让别处的别名失去锚点时拒绝写入。PR #8771 的合并注意事项见 [兼容性分析](deepseek-harness-pr8771-compatibility.md)。

残留的 `<文件>.lock`（上一个写入进程崩溃留下）不会被当成永久占用：锁里记录的 PID 已经不存在的直接接管，两个平台再用修改时间兜底；写入方还活着时仍然按冲突处理，不会两个进程同时改一个文件。

若某个 profile 目录是指向另一个 profile 的链接（符号链接、Windows junction，或大小写、8.3 短名等路径别名），两者指向同一个 `cordis.patch.yml`。CC Switch 按文件的真实位置识别目标，同一个文件只加一把锁、只写一次，不会因为同一份文件被列出两遍而报并发冲突；没有别名时各 profile 仍各自独立写入。完成记录 `$DSH_HOME/.cc-switch-profile-sync.json` 按实体文件记名，别名期间只记录被指向的那个 profile 名。

写入 Headless 时，如果 `apiKeyEnv` 指向 `.credentials.yaml` 中已有的密钥，且补丁没有显式配置 `credentials` 插件，CC Switch 会在该补丁中启用插件。若已显式禁用，CC Switch 会保留该选择。遇到 `MISSING_CREDENTIAL` 时，请检查插件状态或为 DSH 进程设置 `apiKeyEnv` 指向的环境变量。

## 维护内置目录

供应商标识和名称维护在 [dshCatalog.json](../src/config/dshCatalog.json)。[模型快照](../src/config/dshCatalogDefaults.ts) 来自 DSH 0.3.0-rc.4，包含 42 个供应商、1,699 条模型记录。CC Switch 启动时不会更新快照。

在仓库根目录使用可信的 DSH CLI 重新生成快照。省略路径时使用 PATH 中的 `dsh`。

```sh
pnpm generate:dsh-catalog /绝对路径/dsh
```

[生成脚本](../scripts/generate-dsh-catalog.mjs) 使用临时 `HOME` 和 `DSH_HOME` 启动 DSH Web，调用 `listModels` 和 `resolveModelInfo`。后者只列出可选档位，生成时还需从 DSH 内部适配器读取 `thinkingLevelMap`，保留例如 OpenAI 的 `off → "none"` 映射。此步骤仅用于生成快照。更新后请核对版本、官网链接和模型差异，复跑供应商测试。若插件接口或返回结构变化，请先检查脚本。

## 验证记录

### 内置供应商与导入回归（macOS arm64）

使用独立数据目录和模拟配置，连续三次启动 CC Switch。每轮核对数据库中供应商的名称、添加状态及 Web 和 Desktop 补丁原文。

1. 在 Web 配置 OpenAI Codex 和自定义 API，在 Desktop 配置 OpenCode Go。三个条目均被导入。
2. 在 Web 改名，在 Desktop 用 Anthropic 替换 OpenCode Go。重启后名称更新，OpenCode Go 档案保留为未添加。
3. 清空 Web 供应商并初始化 Headless。重启后 Headless 只补入 Anthropic。三轮中 Web 和 Desktop 补丁均未被改写。

对应的 [Rust 回归测试](../src-tauri/src/dsh_config.rs) 为 `native_import_respects_external_edits_and_removals_on_restart`。以上验证覆盖本地配置同步，未逐一验证第三方账号权限或线上计费。

### 历史接入验证

以下记录来自早期接入，不代表当前分支已在相同平台完成全量复测。

在 Windows 本机完成以下检查：

- `pnpm typecheck`、`pnpm format:check`、`pnpm build:renderer`、`cargo fmt --check`、`cargo clippy --lib -- -D warnings` 通过。
- `cargo test --lib dsh -- --test-threads=1`：21 项通过（其中 1 项为名称匹配到的既有 WebSocket 测试）；覆盖出厂 `[]` 模板首次添加供应商和 MCP、`insert` 条目的读写与移除、空 profile 往返、登录凭据缺少 `refs`、原生工具结果及错误状态，以及保留压缩前原始对话和完整工具输出。
- `cargo test --test integration dsh_commands::`：2 项通过，覆盖完整供应商操作、原生配置保留、MCP 写入失败时的文件与数据库一致性。
- `cargo test --test integration mcp_commands:: -- --test-threads=1`：36 项通过，默认 MCP 同步目标包含 `dsh`。
- 将实际 MCP 新增、修改和移除流程生成的补丁交给 DSH 发布包中的 `applyEntryPatches`：三阶段均无警告，新增后确实出现在插件列表中，修改和移除结果符合预期。
- DeepSeek 预设 6 项前端测试通过；使用 `@deepseek-ai/dsh-llm-pi-ai@0.2.1-rc.2` 发布包中的推理档位和兼容字段校验函数，验证全部 113 个预设、387 个模型通过。
- 前端全量首轮共 3269 项，3263 项通过、6 项失败。更新新增应用涉及的来源数量、隐藏应用 fixture、Skills 导入字段和图标文字定位断言后，涉及的 80 项用例分别复测全部通过；其中应用集成测试单独运行通过。
- Rust 全量库测试首轮 3944 项通过、11 项忽略，1 项既有测试 `proxy::error::tests::describe_reqwest_error_keeps_cause_and_drops_url` 在本机失败：它要求连接被拒绝，环境返回了 HTTP 502；单独重跑仍失败。该测试及其实现未被本次修改。
- 与 PR #8771 解决冲突后的隔离合并树：前端类型检查通过，用量面板和预设 6 项测试通过，PR 的用量导入 9 项测试通过。

在 macOS（Apple silicon）上用真实安装的 DSH 复验了与 profile 读写、用量导入相关的行为：

- `npm i -g --prefix <dir>` 安装 `@deepseek-ai/dsh@0.2.1-rc.2`，用 `dsh web/headless/acp` 真机生成 `web`、`headless`、`acp` 三个 profile，`desktop` 按 Electron 模板等价物铺好。
- 多 profile 读取与冲突保护：只在 `headless` 里存在的原生供应商会出现在列表里；添加同名 key、以及编辑/移除与优先 profile 不一致的副本时都报错并指名 profile，原生节点一个字节不变（`dsh --profile headless --dump-config` 确认 DSH 侧仍能应用该节点）。
- 用量导入：用本地 OpenAI 兼容 mock 端点跑出 25 回合真实会话（`session.v4.jsonl.zstd`，111 帧 / 200646 B / 解压后 605382 B），`inputTokens=334`、`outputTokens=56`、`cacheReadTokens=900`、`latency≈695ms`、`first_token≈290ms` 与写入端一致。
- 增量读取：同一份真实内容按 1×/4×/16× 复制帧后，首次全量 19/72/281 ms，此后每次追加一帧的同步为 198/431/514 µs，与日志总长无关（修复前每次都是 21/74/298 ms 的全量重扫）。

## 原生格式依据

2026-10-24 核对官方源码 `22ddee3792402c3e70ec5f86a63c3e3e895a2f60`：

- [模型配置](https://github.com/deepseek-ai/deepseek-harness/blob/22ddee3792402c3e70ec5f86a63c3e3e895a2f60/docs/user/guide/providers.md)。
- [pi-ai 适配器](https://github.com/deepseek-ai/deepseek-harness/blob/22ddee3792402c3e70ec5f86a63c3e3e895a2f60/packages/llm/llm-pi-ai/README.md)。
- [MCP](https://github.com/deepseek-ai/deepseek-harness/blob/22ddee3792402c3e70ec5f86a63c3e3e895a2f60/packages/mcp/mcp-client/README.md)。
- [Skills](https://github.com/deepseek-ai/deepseek-harness/blob/22ddee3792402c3e70ec5f86a63c3e3e895a2f60/packages/skill/skill-filesystem/README.md)。
- [全局指令](https://github.com/deepseek-ai/deepseek-harness/blob/22ddee3792402c3e70ec5f86a63c3e3e895a2f60/packages/context/agent-instructions/README.md)。
- [会话阅读与模型历史的区别](https://github.com/deepseek-ai/deepseek-harness/blob/22ddee3792402c3e70ec5f86a63c3e3e895a2f60/packages/core/session/src/surface.ts#L78-L93)。
- [凭据存储](https://github.com/deepseek-ai/deepseek-harness/blob/22ddee3792402c3e70ec5f86a63c3e3e895a2f60/packages/credentials/credentials-local/README.md)。
