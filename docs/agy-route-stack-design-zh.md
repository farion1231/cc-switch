# Antigravity 的路由模式和聚合模式（设计稿）

> 状态：四期都已写完并提交。基于 agy CLI 1.5.20 / 桌面版 2.36.0 的实测，以及本仓 Claude Code、Codex、Claude Desktop 的路由和 Stack 实现（`mode/controller.rs`、`mode/stack.rs`、`mode/contract.rs`、`proxy/handlers.rs`）。2026-11-29 跑过一轮实测，结果见文末「实测结果」，正文已按结果改过；还剩一项没测成。

## 一句话

agy 自己只讲两种上游协议（genai、OpenAI Chat），代理里这两条透传管线都现成，所以 agy 的路由基本是**“把网关地址指向本地路由，代理按路由那家转发”**，不需要格式转换。最大的收益是：**同协议的供应商之间切换不用改 agy 的文件，桌面版也不用重启**。聚合模式照 Codex 的 Stack 做，限制是 agy 一个网关只能用一种协议，所以只能聚合同协议的成员。顺带把上次没做成的“模型锁死推理强度”放进来：只在路由 / 聚合下可用，由代理按模型补强度字段。

## 和隔壁三家的差别

| | Claude Code / Codex | Claude Desktop | agy |
|---|---|---|---|
| 客户端讲的协议 | 固定一种（Messages / Responses） | 固定 Messages | **两种二选一**，写在 `gateway.wireProtocol`，整个网关一种 |
| 代理要不要转格式 | 按上游 `apiFormat` 转 | 同 Claude | **不转**：只路由给同协议的上游 |
| 什么时候读配置 | 每次启动 | 只在启动时 | CLI 每次启动；**桌面版只在启动时** |
| 官方登录能不能走路由 | Codex 能（带自己的登录） | 不能 | **不能**：按用户协议，官方订阅不能加入路由和聚合；agy 的官方登录也走 Google 内部接口，CC Switch 不冒充客户端（红线） |
| 运行中改推理强度 | 能 | 能 | 单个网关模型不能，`/effort` 报不可调；路由和聚合下靠推理强度变体切（见下）；直连只有 Gemini 4、`gemini-helium` 和 `gemini-3.8-flash` 能切，见「直连的思考档位」 |
| 退出 CC Switch | 分离 | 不分离 | **分离**（理由见下） |

## 路由模式

### 代理入口

在 `proxy/server.rs` 加一组带 `/agy` 前缀的路由，`AppType::Agy`：

- `POST /agy/v1beta/models/{model}:streamGenerateContent`（及 `:generateContent`、`:countTokens`）→ 复用 `handle_gemini` 的管线（模型在 URI 里，`with_model_from_uri`），只是 `AppType` 换成 Agy、去掉 `/agy` 前缀再拼上游地址。
- `POST /agy/v1/chat/completions` → 复用 `handle_chat_completions` 的管线，`AppType` 换成 Agy。
- `GET /agy/v1beta/models`、`GET /agy/v1/models` → 契约里没列模型时 agy 会来这里取列表（“Gateway discovery”），转给路由那家。

不复用 Gemini CLI 的 `/v1beta/*`：两个应用的路由、熔断、故障转移队列要各管各的（Grok Build 用 `/grokbuild` 前缀是同一个理由）。

### 写进 agy 的契约

`~/.gemini/config/config.json` 的关键字段改成：

```json
{
  "gateway": {
    "enabled": true,
    "url": "http://127.0.0.1:15721/agy",
    "apiKey": "PROXY_MANAGED",
    "wireProtocol": "<路由那家的协议>"
  },
  "models": { "defaultModelId": "...", "list": [ /* 路由那家的模型和 modelOptions */ ] }
}
```

- **不写** `customHeaders`、`caCertPath`：它们是“到上游”的设置，由代理在转发时加，写进客户端反而会让每次换路由都改契约。
- **genai 协议不写 `models`**，由代理在 `GET /agy/v1beta/models` 现场返回路由那家的模型表。实测 genai 的网关发现认 `displayName`、`inputTokenLimit`、`outputTokenLimit`，`thinking: true` 等同于 `supportsThinking`，和写在文件里没有区别。这样契约只剩代理地址和协议，**同协议换路由永远不碰文件**。CLI 每次启动都会重新取列表；桌面版只在启动时取一次，之后打开选择器、新建对话、放着不动都不再取，所以换路由后它的选择器停在旧列表，重启后才更新。
- **openai 协议必须写 `models`**：实测 openai 的网关发现除了 id 什么都不认（显示名就是 id，输出上限一律 65535），模型选项会丢。
- 契约摘要（`contract::agy`）：genai = 协议 + 代理地址；openai 再加模型表（含显示名、上下文、输出上限）。和 Grok Build 一样，摘要相同就不碰文件。
- 换路由：
  - 契约相同：只改 `proxy_route`，**CLI 和正在跑的桌面版下一个请求就换家**，不重启。实测 agy 每一轮都是一个新请求，没有黏在哪个连接上。这是 agy 现在的直连模式做不到的。
  - 不同（换了协议，或者 openai 下模型表变了）：在同一个操作里重写客户端文件，CLI 下次启动生效，桌面版提示重启（照 Claude Desktop 的提示）。
  - genai 下桌面版的选择器会停在旧列表：新路由那家没有的模型，桌面版照旧会发。代理照常转发，上游报“模型不存在”。切换时提示“桌面版要重启才能看到新列表”。

### 上游适配器

`proxy/providers/mod.rs` 现在对 `AppType::Agy` 返回 `None`。新增 `AgyAdapter`，按行的 `gateway.wireProtocol` 分两支：

- genai：地址、Key 的读法和 `GeminiAdapter` 一样（行的形状本来就是 `env.GEMINI_API_KEY` / `env.GOOGLE_GEMINI_BASE_URL`），发 `x-goog-api-key`。
- openai：`Authorization: Bearer <Key>`，地址去掉末尾 `/v1` 再拼 `/v1/chat/completions`。
- 两支都加行上的 `gateway.customHeaders`。

带 `caCertPath` 的卡（自签证书的企业网关）第一版**不能当路由**，表单上灰掉并说明“这张卡只能直连”：代理现在的 HTTP 客户端是共享的，没有按供应商加 CA 的口子。

### 故障转移

- `proxy_config` 的 CHECK 约束加 `'agy'`，开新 schema 版本（表要重建，照 `grokbuild` 加进来时的迁移）；能力表 `local_proxy`、`route_mode` 置 true，重新生成 `tests/config/appSpecs.json` 并同步 `APP_SPECS`。
- 队列只收**和当前契约同协议**的卡：协议不同的请求体根本不对。入队时校验，`provider_router.rs` 选队列时也跳过（防止契约改了以后队列里残留）。
- 故障转移换到的那家如果模型表和契约不同，照 Codex 的做法：请求照发（模型名由 `model_mapper` 映射），不改客户端文件。

实现（第二期）：

- schema v30：`proxy_config` 的 CHECK 加 `agy`，补一行（默认值同 Codex）。SQLite 改不了 CHECK，v13→v14（Grok Build）和 v29→v30 共用 `rebuild_proxy_config_with_app`，每次都按最新清单重建：新库也会把整条迁移链跑一遍，表里已经有后来才加的应用行。
- 能力表 `local_proxy` 置 true：路由设置、定价来源、故障转移开关和队列、卡片健康状态跟着都有了；启动 / 退出的处理顺序里 agy 排到 Claude Desktop 前面。
- 能进队列 = `agy_direct::can_route`（官方、没 Key、自定义 CA 的不行）。同协议：入队时和路由那家比（`require_failover_provider`），选家时按路由那家的协议跳过（`provider_router::same_wire_protocol`）。前端照样拦：协议不同的卡「加入队列」置灰；路由换了协议后留在队列里的，标「协议不同」。
- 开故障转移会先切到 P1：P1 的协议和当前契约不同就照常重写契约，之后队列按 P1 的协议选。故障转移成功后只记下新路由，不改客户端文件（同协议，genai 契约不含模型表；openai 下模型表照旧，请求照发）。
- 没做 `model_mapper` 映射：agy 的卡没有模型映射字段，模型名原样发给接手那家。

### 官方卡、打开终端、托盘

- 官方卡（Google 登录）按用户协议不能加入路由和聚合：不能当路由目标，也不能进队列和聚合成员（第一期在契约生成、切换路由、托盘、卡片四处拦）。直连指针停在官方卡时可以进路由模式，路由选一张第三方卡；路由期间不动 agy 的登录，所以退出路由回到官方卡时直接清掉网关即可，不用再换号。
- “打开终端”不受模式影响：Key 卡照旧用私有目录 + `--gemini_dir` 钉死这张卡直连，官方卡在网关在用时（现在路由模式下网关恒在用）照旧拒绝。
- 托盘：路由模式下点卡片改的是 `proxy_route`，和 Claude Code 一致。

### 退出 CC Switch 时分离

Claude Desktop 不分离，是因为它只在启动时读、分离写回的直连配置它也看不到。agy 不一样：CLI 每次启动都读。CC Switch 退出后：

- 分离：之后启动的 CLI 走直连，能用；正在跑的桌面版本来就会断（代理没了），重启后走直连。
- 不分离：CLI 和桌面版都连不上。

所以分离严格更好。启动时 `controller::startup` 照常接回。

### 用量

agy 现在靠会话日志导入用量（`services/session_usage_agy.rs`），记录 id 是 `agy:<会话>:<步骤>`，按 id 去重（id 已经出现在 `proxy_request_logs` 里就不导入）。代理也会记一份，两边的 id 对不上就会**重复计费**。实测：

- **genai 对得上**：请求体的 `labels` 里有 `cascade_id`（就是会话 ID）和 `last_step_index`，这一轮回复在会话日志里的步骤号恰好是 `last_step_index + 1`（续两轮验证过：3→4、6→7）。代理按这个规则拼出 `agy:<cascade_id>:<步骤>` 当作记录 id，会话导入就会自动跳过。带工具调用的轮次和子代理也一样：子代理的请求 `cascade_id` 是它自己的会话 ID（和 `root_cascade_id` 不同），会话日志在 `brain/<cascade_id>/` 下，步骤号同样是 `last_step_index + 1`。
- **openai 对不上**：请求里没有任何会话标识（`labels` 只在 genai 里有）。只能按时间判断：路由模式的进出记一条时间线，会话导入跳过“这段时间在路由模式、而且这个会话走的是网关”的步骤，以代理记录为准。

`labels` 是 agy 发给上游的私有字段，代理只读不改，照常原样转发。

实现（第二期）：

- genai：`handle_agy` 用 `proxy::providers::agy::session_usage_id` 从 `labels` 拼出 `agy:<cascade_id>:<last_step_index+1>`（只认生成请求），放进 `RequestContext::usage_request_id`，用量按这个 ID 记。两边谁先到都只剩一行、以代理为准：代理后到时替换会话导入的行（`logger` 把 `agy_session` 当成可替换的来源，和 `session_log` 一样）；代理先到时会话导入 `INSERT OR IGNORE` 跳过，重新导入时的更新也只改 `data_source='agy_session'` 的行。墓碑照常写，裁剪后也不会再导入。
- 没有 Token 的成功请求不记：记下这个 ID，会话导入就会跳过这一步，把会话里的用量丢掉。
- openai：**没做时间线**，成功请求照第一期不记，用量只靠会话导入（供应商记成 `_agy_session`，不知道是哪家）。时间线判断不了一个会话走没走代理：「打开终端」的 Key 卡在路由期间仍然直连，它的会话也在共享目录里。展示时已有的模糊去重（`effective_usage_log_filter`，10 分钟内 Token 逐项相等）也套不上：会话行的输入不含缓存、代理行含缓存，模型一边是网关 ID、一边是显示名换算的 ID。
- 口径：代理解析出的 genai / OpenAI 输入都含缓存，`agy` 加进 `sql_helpers::CACHE_INCLUSIVE_APP_TYPES`。会话导入的行逐行标 fresh，展示、回填、汇总都先看这一列，不受影响；导入算金额时不再按 app_type 选口径，直接按 fresh 算。
- 端到端核对（agy CLI 1.5.20，`--gemini_dir` 沙箱，上游换成本地桩、不花真 Token）：一次带工具调用、会派子代理的对话共 267 个生成请求（主会话 178 个、子代理 89 个），按请求拼出的 ID 和会话日志里同一步的 Token 数 267 个全部对上。

## 聚合模式

### 模型 id

照 Claude Code 的写法：`ccs-<key>--<上游模型>`，key 的分配、永不改指向、解不出来报错不回落，全部沿用 `mode/stack.rs`。

- **不用 Codex 的 `/` 分隔**：genai 协议的模型名在 URL 路径里（`/v1beta/models/<id>:streamGenerateContent`）。实测 agy 不转义，`/` 会原样变成多一段路径，用通配路由也能接，但和路径分段混在一起不清楚。实测 `--`、`@` 都原样出现在路径里。
- id 里保留上游模型的原名：agy 按 id 里有没有 `gemini` / `gpt` / `claude` 子串认模型族、自带上下文，`ccs-packy--gemini-4-argon` 仍然认得出来。认不出的模型照直连的规矩，必须在模型选项里填上下文。
- 显示名写 `<模型显示名>（<供应商名>）`（和 Codex 的聚合模型同一个 `stack::display_name`），上下文、输出上限取各成员自己的 `modelOptions`。

### 单协议限制

agy 一个网关只有一种 `wireProtocol`，所以：

- 聚合的协议 = 默认那家（路由供应商）的协议；
- 别的协议的成员**不发布**，成员列表里灰掉并写明“协议与默认供应商不同”；
- 把默认那家换成另一种协议时，原来能发布的成员会整批变灰，切换前在确认框里列出来。

跨协议要做 genai ↔ OpenAI Chat 的双向转换（含流式、工具调用、思考块），代理里没有现成的，量和现在任何一个 transform 相当。**建议不做**，等确有人要再说。

### 请求解析

- openai：`body.model` 解码，和 Codex 的 `resolve_stack_target` 一样改写成上游模型名。
- genai：模型在 URI 里，解码后改写转发的路径（`endpoint`），请求体不动。
- 聚合请求不读不写路由状态（熔断、故障转移、“正在使用”），沿用 `routing_state_enabled`。

### 增删成员

- genai：模型表由代理现场返回（同路由模式），增删成员不碰文件。CLI 下次启动就能看到；桌面版只在启动时取列表，要重启。
- openai：模型表写在文件里，增删成员要重写文件，CLI 下次启动生效，桌面版要重启。

不论哪种协议，桌面版都要重启才能看到成员变动，实测没有办法绕开。

### 实现（第三期）

- `AppType::spec().stack` 置 true；id 编解码在 `mode::stack` 的 `encode` / `decode` 加 agy 分支（`ccs-` 开头且含 `--`）。默认那家照 Codex 不带前缀发布（它的模型表就是路由模式那张），其余成员发布 `agy_models`：成员路由时的模型表（含推理强度变体），id 加前缀、显示名加供应商名。
- 成员资格：官方卡、只能直连的卡（没 Key、自定义 CA）、和默认那家协议不同的卡都加不进来（`controller::check_stack_member`、`set_stack_member_locked`）。已经在名单里的成员，默认那家换了协议后留在名单里、不发布（`stack::agy_unpublished_reason`：`cannotRoute`、`wireProtocol`、`noModels`），换回同协议的默认后恢复；客户端还带着旧 id 时报错不回落（`StackMiss::WireProtocol`）。没在模型里列出模型的成员没有可发布的，前端标「没有模型」。
- 契约：openai 把成员的模型接在路由那家的模型表后面写进 `config.json`（`AgyProjection::append_stack_models`），增删成员会改写文件；genai 契约不变，代理代答 `GET /v1beta/models` 时把成员的模型接在后面。路由那家没限定模型时向上游取列表，再接上成员的（`agy_upstream_model_list_with`）：和 agy 直连时一样先问 `/v1beta/models`，取不到再问 `/v1/models`，限时 10 秒（agy 总共只等 15 秒）；都取不到时只返回成员的模型，不让它们跟着消失（#10238）。
- 代理：`handle_agy` 先解聚合模型（`resolve_agy_stack_target`），genai 改路径里的模型段、openai 改请求体的 `model`，之后再处理推理强度变体，所以 `ccs-<成员>--<模型>@effort-<档位>` 两步都认。聚合请求只发往那个成员，不读不写路由状态，沿用 `RequestContext` 的 Stack 目标。genai 的用量 `model` 记上游模型名，`request_model` 留客户端选的 `ccs-` id。
- 会话导入：`ccs-<key>--<模型>` 的步骤 `model` 存上游名，供应商按 key 登记簿记成那个成员（key 永不改指向），openai 的聚合请求只靠导入，这样也看得出是哪家。
- 前端：聚合页「可添加」里协议不同的卡灰掉（`reason.noStackProtocol`），只能直连的卡按原因灰掉；已添加的协议不同成员标「协议不同」；切换确认框按协议分开列出会发布和不发布的成员，并提示要重启；进入聚合的提示同 Claude Desktop（重启后才看得到）。
- 端到端（2026-11-30，agy CLI 1.5.20，`--gemini_dir` 沙箱，上游四个本地桩，不花真 Token）：
  - genai：默认那家不列模型，`agy models` 列出上游的 `gemini-4-argon`，后面接着 `ccs-rc--gemini-3.5-flash` 和 `@high` 变体，显示名 `Gemini 3.5 Flash（rc）`、`Gemini 3.5 Flash (High)（rc）`；`config.json` 只有网关块，加成员没改它。选 `ccs-rc--gemini-3.5-flash@high` 的带工具调用对话，两个请求都发到 rc 的桩，路径里是 `gemini-3.5-flash`、带 `thinkingLevel: HIGH`；用量两行记在 rc 名下，`model` 是 `gemini-3.5-flash`、`request_model` 是 `ccs-` id。选 `gemini-4-argon` 的发到默认那家。
  - openai：默认换成 DeepSeek、加入 Kimi，`config.json` 的模型表是 `deepseek-flash`、`deepseek-flash@max`、`ccs-kimi--kimi-k3`；选 `ccs-kimi--kimi-k3` 发到 Kimi 的桩（`model: kimi-k3`），`deepseek-flash@max` 发到 DeepSeek（`reasoning_effort: max`）；旧的 genai 成员模型 agy 自己就拒了（不在模型表里）。

## 推理强度锁定（路由 / 聚合专属）

上次的结论：直连下没法锁，agy 不解析 id 后缀，网关模型运行中也不能调（Gemini 4、`gemini-helium` 和 `gemini-3.8-flash` 除外，见「直连的思考档位」）。经过代理就可以：

- 模型选项里加“推理强度”档位，选了就发布成变体，比如 `gemini-4-argon@effort-high`（聚合下是 `ccs-packy--gemini-4-argon@effort-high`），显示名 `Gemini 4 Argon (High)`。`@` 段是 CC Switch 保留的，不会和中转自己认的 `-high` 后缀真名冲突；也不用 `:`，genai 路径里 `:` 后面是方法名。2026-12-07 前发布的是 `@high`，agy CLI 的 `/effort` 不认，所以改成以 `-<档位>` 结尾；代理和用量导入仍认旧写法。下文 11 月的实测记录里是旧写法。
- 代理收到带 `@effort-<档位>` 的模型：去掉标记得到上游模型名，再按协议**覆盖**强度：
  - openai：`reasoning_effort = <档位>`。DeepSeek 实测认 low / medium / high / xhigh / max，所以变体可以用到 xhigh、max（agy 的 `--effort` 只能到 high）。
  - genai：`generationConfig.thinkingConfig.thinkingLevel = LOW|MEDIUM|HIGH|XHIGH`，同时删掉 agy 默认带的 `thinkingBudget`。实测 agy 对 gemini 默认发 `thinkingBudget: 4000`，模型标了思考时发 `1024`。两个字段同时发，PackyCode 直接回 400（“only set one of thinking budget and thinking level”），所以删掉 budget 是必须的。genai 不给 max（xhigh 自 #10355 起放开）。
- 和红线的关系：“正常路径不改请求”。这里只对用户主动选的变体模型生效，只动一个生成参数，输出确定（之后照常经 `json_canonical` 排序），不碰 `messages` / `contents`，不影响缓存前缀。没选变体的请求一个字节都不改。
- 变体的强度压过 agy 随请求带的思考参数。同一个模型选了两档以上，CLI 的 `/effort` 就能在变体之间切（实测 1.5.25，两种协议、聚合成员、第三方模型都行），启动时带 `--effort=high` 也行。2026-12-07 经真实代理加本地桩核过：CLI 同一会话里切 `/effort`、桌面版 2.38.0 在子菜单里切，上游收到的模型名都去掉了标记，强度跟着变。

实现（第四期）：

- 行的字段是 `gateway.modelOptions.<模型>.effortVariants`，值是档位数组。保存时只校验档位在 low / medium / high / xhigh / max 里，不按协议拦；genai 用不到的 max 发布时跳过，换协议不会让已存的卡存不进去。表单在模型的选项里叫「思考等级」，和 Codex 模型列表用同一个多选下拉（`shared/ReasoningLevelsPicker`），按当前协议列出档位；从拉取列表选模型或改完模型名时，和上下文、输出上限一起按 models.dev 的 effort 档位自动补（只补空着的，丢掉 agy 不认的 minimal / none）。
- 只在路由时发布：`AgyProjection::route_models` 是直连模型表，选了档位的模型换成它的变体（不再发布原模型，按强弱排；默认模型指向模型选项 `defaultEffort` 的那一档，没选按 medium、high、第一档取），没选档位的照发原模型，显示名是「主干 (High)」：主干是原显示名去掉末尾的档位（没填显示名用模型 ID），xhigh 写 `XHigh`。聚合成员是「主干（供应商） (High)」，档位总在最后。这样写是为了桌面版的分组，见「真机实测（2026-11-30）」。genai 由代理代答的模型表带上；openai 写进契约，所以改档位会改写 `config.json`。直连的 `models` 不带 `@` 变体。
- 代理在 `handle_agy` 一开始调 `proxy::providers::agy::rewrite_effort_variant`：只认档位名的 `@` 段（Vertex 的 `claude-sonnet-4@20250514` 不算），路径里的 `%40` 也认；genai 只有生成请求才写 `thinkingLevel`，`countTokens` 和取模型信息只去标记。改过才重新序列化请求体（重试按字节重放），没选变体的请求字节不变。

## 实测结果（2026-11-29，agy CLI 1.5.20 / 桌面版 2.36.0）

CLI 用沙箱（`--gemini_dir` 指向只拷贝不链接的目录，加假 `open` 和本地桩），没有往真实会话库写东西。桌面版没法换目录：临时把网关写进真实的 `config.json`，事先备份，测完逐字节还原。只打开了选择器，没发消息，没有留下会话。

| # | 问题 | 结果 |
|---|---|---|
| 1 | 网关地址带 `/agy` 前缀 | ✅ 两种协议都保留：`/agy/v1beta/models/<id>:streamGenerateContent?alt=sse`、`/agy/v1/chat/completions`、`/agy/v1beta/models?pageSize=1000`、`/agy/v1/models`；桌面版启动时也取 `/agy/v1beta/models` |
| 2 | 模型 id 里的特殊字符 | ✅ `--`、`@` 原样；`/` 也不转义，原样多出一段路径 |
| 3 | 运行中换上游 | ✅ 每轮都是新请求，代理换上游下一轮就生效；❗桌面版的模型列表只在启动时取一次 |
| 4 | 网关发现 | genai 认显示名、上下文、输出上限、`thinking`；openai 只认 id（输出一律 65535）。只有不写 `models` 时才会去取，CLI 每次启动都取 |
| 5 | 用量 id | genai 的 `labels.cascade_id` = 会话 ID，回复步骤 = `last_step_index + 1`，能对上；openai 没有任何标识 |
| 6 | `thinkingLevel` 和 `thinkingBudget` 同时发 | ❌ 2026-11-30 补测：PackyCode 回 400，只能二选一。变体只发 `thinkingLevel`、删掉 budget 是对的 |

另外看到的：两种协议都带一个 `X-Goog-Ext-525006001-Bin` 请求头（内容是 `antigravity.cli_gateway.env_prod.tier_paid`），代理照常转发，不要剥。

## 真机实测（2026-11-30，真 Key，debug 版 CC Switch）

真实 `~/.gemini`（事先备份、测完逐字节还原），CLI 和桌面版都留下了真实会话。

- **openai 聚合**：DeepSeek 默认，Kimi（`kimi-k3`）、OpenCode Go（`glm-5.3`）做成员。CLI 同一会话四轮依次换 DeepSeek Flash → Kimi → GLM → DeepSeek V4 Pro，桌面版一个对话里换 Kimi → GLM（带工具调用）→ DeepSeek Flash，历史都接得上，每轮发到对的上游、`model` 去掉前缀。OpenCode Go 直连缺 `x-opencode-session` 会回 400，经代理由转发层补上。桌面版开着时移除成员，再选它报「已从 CC Switch 移除」，不回落；桌面版界面只显示通用错误，原文在 debug info 里。用量：成员按 `ccs-` id 记在各自名下，默认那家的几行记在 `_agy_session`（见「用量」）。
- **思考档位确实生效（只看中转认不认）**：同一道推理题直连两家中转比 `thoughtsTokenCount`。PackyCode `gemini-4-argon`：LOW 0、MEDIUM 81、HIGH 729～784、`thinkingBudget: 4000` 106。rc 不理会：`gemini-4-hydrogen` 三档都在 450～500，3.x 系列一律 0。经 CC Switch（PackyCode 默认、rc 成员）CLI 两轮：`@low` 0 / 0，不带变体 0 / 155，`@high` 885 / 561。桌面版新对话选 Low 输出 15、High 1074；同一对话从 High 切 Low（会话记录里这一步是 `gemini-4-argon@low`）输出 263，带着上一轮的思考历史，LOW 不保证不想。
- **桌面版的强度分组**：显示名同为 `<主干> (<档位>)`、档位是 Low / Medium / High / XHigh / Max（不分大小写，XHigh 显示成 Extra）的模型收成一行，档位进「Thinking effort」子菜单，同一主干至少两个才收。不认 Default、Auto、Extra High、Very High、Minimal、None；不带档位的原模型单独一行。agy 自己给认得的模型起名（查内置表，不是规则：`gemini-4-argon` → `Gemini 4 Argon (Medium)`，`gemini-3.5-flash` → `Gemini 3.5 Flash`，其余原样），CC Switch 猜不到，所以变体主干取原显示名去掉档位：原模型显示名写成 `Gemini 4 Argon (Medium)` 时三档合成一行，不写时原模型单独一行。所以 2026-11-30 起选了档位的模型路由时只发变体：原模型在桌面版里多占一行，而网关模型在 agy 里本来调不了强度，它只代表「用上游默认」；代理仍接受不带档位的原模型请求。
- **用量的 `request_model`**：路由那家的 genai 变体请求原先记去掉标记的名字，看不出选了哪档，代理行又会替换会话导入那行（导入留着标记），已改成记客户端选的（`gemini-4-argon@high`），和聚合成员、会话导入一致。
- 看到但没改的：PackyCode 偶尔一分钟不回数据，agy 约 64 秒重试一次，放弃的那次没有用量；桌面版生成标题的请求没有 `labels`，按设计不记、导入里也没有。

## 直连的思考档位（2026-12-07，agy CLI 1.5.25 / 桌面版 2.36.0）

沙箱加本地桩实测（桌面版用独立的 HOME 和用户数据目录起，没碰真实配置）：

- `models.list[]` 没有档位字段，也没有「上游模型名」字段；和思考有关的只有 `supportsThinking`、`thinkingBudget`。单独一条模型 `/effort` 一律不可调。
- 同一模型的几档会归成一组：CLI 的 `/effort` 按 ID 结尾的 `-<档位>` 归组，不看显示名；桌面版的子菜单按显示名 `<主干> (<档位>)` 归组。
- 内置目录里的 `gemini-4-{argon,carbon,hydrogen,neon}-{low,medium,high}`：agy 发请求时去掉后缀、发真正的强度（genai `thinkingLevel`，openai `reasoning_effort`），填了自定义显示名、上下文也一样。CLI 逐档测过；桌面版两种协议都测过，Neon 逐档，Argon 测了 genai 的 Low / Medium 和 openai 的 Low / High，Hydrogen 测了 Low 和 xhigh，Carbon 只测了 Low。
- 真实中转（PackyCode，genai，agy CLI 直连，同一道题的思考 token）：Hydrogen low 3057～3481、medium 3366、high 8195～8428、xhigh 19304；Neon low 2980～3363、medium 6781、high 9258～12504、xhigh 19940；Carbon low 0～3044、medium 3624、high 19232。Argon 当时没有可用渠道，没测。`-xhigh` 只有 Hydrogen / Neon 认，而且只有 genai 发 `XHIGH`，openai 不带强度。
- `gemini-helium` 和 `gemini-3.8-flash`（2026-12-27，agy CLI 1.6.4，本地模拟网关逐档测过，桌面版只核对了内置目录）：两种协议的 low / medium / high 都会去掉后缀、带上强度。`-xhigh` 只有 genai 下的 Helium 能用。`gemini-4-helium` 这种写法 agy 不认，后缀会原样发出去。
- 其他模型（DeepSeek、Claude、GPT）的后缀原样发给上游，仍要靠路由。`gemini-3.5-flash-*`、`gemini-3.1-pro-*` 发出去的模型名或强度不对，不能按名字前缀放行。

实现：`models_block` 直连时按 `direct_effort_levels` 发布 `<模型>-<档位>`，没填显示名就不写（agy 用内置的名字）。名单外的模型、直连用不了的档位照写原模型。

预设（2026-12-07）：agy 用 Gemini CLI 的预设，原来不带模型表。实测 agy 自己向上游取到的 `gemini-4-argon` 这类模型 `/effort` 不可调（上游同时列出 `-low`、`-high` 才能在这几档之间切），所以给查得到 Gemini 4 的 34 家中转加了 `agyModels`（`src/config/geminiProviderPresets.ts`），选预设时由 `agyPresetSettings` 转成带档位的 `gateway.models`。型号按各家公开的定价接口、模型广场或文档核对，没有逐家用真 Key 测。同日又加了九家：七牛按 `api.modelink.ai/v1/models` 填 Hydrogen、Carbon、Argon；AICodeMirror、DMXAPI、PatewayAI、优云智算、hao.ai、SSSAiCode、StringAI、FennoAI 查不到公开列表，按多数中转都有的 Hydrogen、Neon、Carbon 填，没有核对过。七牛和 SSSAiCode 没有 `GET /v1beta/models`，不写表 agy 取不到模型。没加的：没有 Gemini 4 的、只有一个型号的（写了表会藏掉它的其他模型）、只走 OpenAI 协议的，以及型号带 `google/` 前缀的（agy 不认这种名字的档位）。

## 分期

1. **路由，无故障转移**：入口、`AgyAdapter`、契约、模式切换、分离、托盘、前端能力表。和 Claude Desktop 一样先不建 `proxy_config` 行，不碰 schema。
   - 状态（2026-11-29）：已提交（8fe510e2e）。代理这一份成功用量暂不记（会话导入已记，避免重复），失败请求照常记。官方卡、没 Key、自定义 CA 的卡不能当路由。真机端到端（agy CLI 1.5.20，`--gemini_dir` 沙箱，不改 HOME）通过：`agy models` 拿到代理代答的模型表；PackyCode（genai）、rc（genai）、DeepSeek（openai）经路由都回了 `pong`；PackyCode → rc 换路由 `config.json` 逐字节不变；换到 openai 改写了文件；回到直连写回 PackyCode 的地址和 Key，占位符清干净。
2. **故障转移 + 用量**：`proxy_config` 加 agy（schema 迁移）、同协议队列、用量去重。
   - 状态（2026-11-29）：已提交（6e43b45ca）。openai 的用量没做时间线，成功请求仍只靠会话导入（理由见「用量」）。端到端（agy CLI 1.5.20，`--gemini_dir` 沙箱，上游换成本地桩）核过 genai 带工具调用和子代理的对话：267 个生成请求拼出的 ID 和会话日志逐步对上。又经真机本地路由跑了选变体的对话（`gemini-3.5-flash@high`、`@low`、`gemini-3.6-flash@high` 和不带变体各一轮，各含一次工具调用）：代理 8 个请求记 8 行、模型去掉标记，导入全部跳过；删掉代理行只靠导入，Token 和金额与代理一致。agy 在会话日志里记的是带标记的 ID（`gemini-3.5-flash@high`），导入原先把它原样存进 `model`，按模型统计会分成两个，已改成 `model` 去标记、`request_model` 留标记（openai 成功请求只靠导入，必然走这条）。故障转移也经真机本地路由跑过（上游两个本地桩，队列第一家只回 503、第二家正常，各跑一轮带工具调用的对话）：每个请求先打第一家拿到 503、转到第二家成功，用量只记成功那一行、记在第二家名下，`config.json` 全程逐字节不变；写回路由后 `proxy_route` 换成第二家、直连指针和文件都不动，退出路由写回直连那家（第一家）的地址和 Key。开着故障转移时请求按队列顺序走、不看当前路由，所以写回之后第一家照样先试，失败到熔断阈值（默认 4 次）后才跳过它，和其它应用一样。路由写回要 app handle，测试里没有，这一步手动调 `record_failover_route` 代替，后台写回本身由 `mode_tests` 里的 Claude 用例覆盖。
3. **聚合**：id 编码、成员发布和灰显、URI 解析。
   - 状态（2026-11-30）：代码已写完，单测、集成测试和真机端到端通过，已提交。实现和测试结果见「聚合模式 · 实现（第三期）」。
4. **推理强度变体**：模型选项加档位、变体发布、代理覆盖强度字段。
   - 状态（2026-11-29）：先于第二、三期做完，已提交（5561726ab）。真机端到端（agy CLI 1.5.20，`--gemini_dir` 沙箱）通过：`agy models` 列出变体；PackyCode（genai）`gemini-4-argon@high`、`@low` 和 DeepSeek（openai）`deepseek-flash@max` 都回了 `pong`；抓包桩看到代理发出的是去掉标记的模型，genai 带 `thinkingLevel: HIGH`、没有 `thinkingBudget`，openai 带 `reasoning_effort: max`；没选变体的请求原样（genai 仍是 agy 自己的 `thinkingBudget: 1024`，openai 不带强度）；回到直连模型表不带变体。聚合（第三期）做的时候变体 ID 叠在成员前缀后面，即 `ccs-<成员>--<模型>@<档位>`。

## 要拍板的

- 跨协议转换：不做（2026-11-30 定），聚合只收同协议。路由和聚合主要是给第三方 Gemini 模型锁思考档位用，聚合混用第三方模型的人少。
- 退出 CC Switch 时分离：建议分离。
- 强度变体的标记字符用 `@`（实测 agy 原样发出）。
- 带 `caCertPath` 的卡第一版只能直连。
- openai 路由的成功请求：代理不记，只靠会话导入（不做时间线）。代价是这部分用量看不出是哪家供应商。
