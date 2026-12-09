# 接入新 agent 的额度与用量

面向给 CC Switch 接入新应用（agent）的贡献者。只讲“用量页能看到它的用量”和“卡片、授权中心、托盘能看到它的额度”这两件事要改哪里；登录流程、供应商表单、配置读写各家不同，不在本文范围。

每张文件清单的最后一列写明这一项漏了会怎样：

- **编译器**：`cargo` 或 `pnpm typecheck` 过不了。
- **测试名**：能过编译，但这条测试会失败。
- **没人拦**：编译和测试都过，功能静默缺一块，只能靠人记得。这类项集中列在各节末尾。

## 先分清两件事

| | 用量 | 额度 |
| --- | --- | --- |
| 是什么 | 本机会话日志里记的 token 数，CC Switch 按价格表估算费用 | 服务方给的剩余额度（周期窗口、积分、余额） |
| 从哪来 | 会话日志导入器，写进本地数据库 | 实时查服务方接口，结果只放在进程内的额度仓库 |
| 在哪看 | 用量页 | 供应商卡片右侧、授权中心账号行、托盘 |

两者并排展示，不相减。一个应用可以只有其中一样。

## 额度的数据流

```text
供应商卡片 ───┐  额度命令（都带 trigger: auto | manual）：账号、客户端登录调 get_source_quota_view，按卡片查的（第三方余额 / 套餐 / 脚本）调 get_quota_view
授权中心账号行 ┼─────────────────────────────┐
用量弹窗「测试」┘                              ▼
托盘悬停 / 托盘面板 ── quota::refresh(Auto) ─► 刷新入口 refresh.rs ─► fetch.rs 按来源键分派 ─► 服务方
                                              │   ① 只手动查询额度：自动触发的官方接口请求不取数
                                              │   ② 时效：快照比 max_age 新就直接给它
                                              │
                                              ├─ 先写额度仓库 QuotaStore（按来源键存，记失败类别）
                                              ├─ 再发 usage-cache-updated 事件（带这个键的展示模型 view）─► useUsageCacheBridge ─► 界面的查询缓存
                                              └─ 再合并刷新托盘
```

- **来源键**（`src-tauri/src/services/quota/key.rs` 的 `QuotaSourceKey`）说明一份额度属于谁：`ClientLogin { app }` 是客户端自己的登录，`Account { service, account_id }` 是授权中心的账号，`Provider { app, provider_id }` 是第三方余额或自定义脚本。每个键下只存一种形状（`QuotaSourceKey::shape`）。账号的额度只存在账号键下：GitHub Copilot 的额度只有 `Account { service: Copilot, .. }` 一处，不借按供应商存的键、也不换成脚本结果的形状。
- **卡片身份**（`src-tauri/src/provider_identity.rs` 的 `identify`）回答“这张卡是谁的”：是不是官方卡（`official`）、界面按哪种卡画（`CardKind`）、用授权中心的哪个账号（`CardAccount`：哪个服务、账号 id、是卡上绑的还是跟默认账号 / 客户端登录、定不出时的原因）、有没有“配置用量查询”入口、没存过开关时默认查不查、用量配置弹窗给哪些模板（`CardUsage`）。只有这一处判断，Copilot 卡也只在这里认（`copilot_evidence`）。`kind` / `account` 说的是副标题写谁；Copilot 反代卡恒查 Copilot 额度是另算的（`copilot_proxy_account`）：类型已经改成别的、用量模板还留着 Copilot 的旧卡，副标题写它实际用的账号，额度仍是 GitHub 账号的。
- **来源解析**（`services/quota/source.rs` 的 `resolve`）在那份身份之上加用量开关、模板和间隔，决定一张卡的额度属于哪个键、界面按哪种方式展示（`QuotaDisplay`，绑定的账号在里面）、多久定时重查一次（`QuotaSource.auto_query_minutes`，每种卡都是具体数值，界面不另设默认）。身份说是哪个账号，来源就按哪个账号，不各算各的。额度属于授权中心的账号、但定不出是哪个号时（卡上没绑、授权中心里也没有账号）`QuotaSource.key` 为 `None`：不查、仓库里没有它的快照，托盘不写这一行；账号定得出之后（登录了、有了默认账号）下一次解析就是那个账号的键，没有要清的旧快照。Copilot 的卡都是这样——反代卡（恒查）、用量模板还留着 Copilot 或只按旧地址认出来的非反代卡（照普通卡有用量开关，开着才查，查哪个 GitHub 账号见 `CardIdentity::copilot_usage_account`）、Copilot CLI 官方卡。Codex OAuth、xAI OAuth 卡定不出账号时另有一条沿用脚本路径的回退（`script_fallback_key`）。
- **下发**：`get_provider_cards` 命令把供应商列表连同每张卡的身份、额度来源、弹窗“测试”查的来源（`quotaTestSource`）一次返回。前端的列表查询（`src/lib/query/queries.ts` 的 `providersQueryOptions`）把它们存成一条缓存，卡片用 `useProviderCardInfo`（`src/lib/query/quotaSource.ts`）读：卡片渲染时身份和列表总是同时可用。卡片副标题、用量配置入口、用量配置弹窗、托盘账号标签都读这份身份，不读卡上的 `meta` / `settingsConfig` / `category` 自己判断。
- **刷新入口**（`services/quota/refresh.rs` 的 `refresh(app, request, trigger)`）决定这一次要不要真的去查：“只手动查询额度”、来源的间隔、手动刷新绕过缓存都在这里。额度命令、托盘悬停、托盘面板都只调它、只给 `trigger`，没有谁自己带时效。额度仓库只有它写。所有额度命令都带必填的 `trigger: QuotaTrigger` 参数并调它，没有例外。按来源键分派到各服务取数函数的代码在旁边的 `services/quota/fetch.rs`。“只手动查询额度”拦的是查官方账号接口的请求：账号键、客户端登录键一定是；按供应商存的键看来源解析的结果（`QuotaSource::queries_official_api`），所以替一张卡刷新时用 `QuotaSource::request()` 拿请求，不要自己拿键拼。
- **间隔属于来源，后端一处定**（`services/quota/interval.rs`）：`trigger: auto` 的请求，仓库里这个来源的快照比它的间隔新就直接给仓库里的，不取数——卡片、授权中心的账号行、托盘悬停、托盘面板问得再勤，也不会比间隔更频繁地打上游；`manual` 不看间隔（没查到的结果 20 秒内复用等保护照旧）。间隔怎么来：
  - 一张卡的间隔（`QuotaSource.auto_query_minutes`）：卡上用量配置里存的 > 设置里的全局默认（`quotaAutoQueryMinutes`，授权中心里“额度自动查询间隔”，和“只手动查询额度”存在同一份设置文件里）> 这种卡的默认（5 分钟）。0 表示这张卡不定时来问（关了自动查询，或这种卡本来只在打开时查：没存间隔的第三方脚本卡、官方订阅模板、CodeBuddy）；全局默认只替换不为 0 的默认，不会让本来不定时查的卡开始定时查。
  - 一个来源（键）的间隔（`SourceIntervals`）：指向它的所有卡里最短的非零间隔；0 不参与合并；没有卡指向它、或指向它的卡都是 0 时用全局默认（没设就是 5 分钟）。每次刷新现算（读数据库里的卡片和设置），改了卡片 / 设置下一次请求就生效，不用重启。
  - 落盘的时间戳照常算数：账号键、按供应商存的键重启后还在间隔内的不重查；读回来的客户端登录键按“上次查到的”算，首次必重查。
  - 间隔是外面来的数（卡上存的、设置文件、导入）：`interval.rs` 的 `clamp_minutes` 一处收到 1 分钟到一天之间（0 原样）；前端调度另防一手（不是正的有限数当没有，不超过定时器的上限）。
  - 间隔表每次请求现算（读所有应用的卡片）；只读、被“只手动查询额度”拦下的请求不算（它们不取数）。没有做缓存：卡片的写入口太多，缓存失效不全会让间隔用错，现算只是几次本地读取。
  - 间隔改了之后（设置里的全局默认、某张卡的间隔）界面把缓存着的额度模型都重新问一次（`invalidateQuotaViews`）：还在新间隔内的只拿回仓库里那份和新间隔。
  - 和额度有关的间隔 / 新鲜度窗口常量只在 `interval.rs`（默认间隔、失败复用 20 秒、托盘悬停事件的合并）。前端没有间隔常量：模型里带着这个来源的间隔（`refreshMinutes`），`src/lib/query/quotaView.ts` 的 `quotaSchedule` 按“上一次尝试 + 间隔”排什么时候算旧、多久来问一次，各展示面共用这一个函数。
- **Antigravity 的失败按登录记**（`services/quota/fetch.rs` 的 `AgyLiveFailures`）：起 agy 的实时查询没查到（超时、请先登录、没返回额度）时，另记一份“替哪份登录、什么时候、什么结果”。客户端登录的键和当前登录那个号的账号键问的是同一次 `/usage`，20 秒内其中一个再被问到（含排在同一把锁后面的）直接拿这份结果，不再起一次 agy；仓库里这两个键下记着的失败也只在它还是替现在这份登录记的时候复用——登录完成、收录、切号、登出之后下一次就真的去查（`QuotaRequest::cached_failures_stale`）。登录换没换看 `AgyAccountManager::try_current_login` 给的账号和记号，没收录的登录也认得出。
- **失败类别**（`services/quota/failure.rs` 的 `QuotaFailureKind`）由取数处给出，仓库条目上记着（`QuotaEntry::failure`）。界面和托盘只读类别，不匹配报错文案。瞬时失败后上一次成功的结果还展示 `KEEP_LAST_GOOD_MS`（只在后端 `failure.rs`）：还展不展示由仓库算进展示模型（`stale` / `shownUntil`），前端没有自己的保留窗口。
- **展示模型**（`services/quota/view.rs` 的 `QuotaPresentation`）把仓库里的一条快照解释成“要画什么”，不带文案：每一行是什么（哪一组的哪一档、余额、Copilot 的哪一项、积分……）、数值（百分比 / 余额 / 只有已用 / 不限量 / 不含 / 过期，各是一种，不用特殊的浮点数表示）、重置时间、是不是快用完，加上套餐名、失败类别、查询时间、画的是不是上一次的结果。五种原始结果怎么读只在这里写一遍；托盘菜单、托盘面板拿它写成当前语言的文字，主窗口也拿它排版（见“展示模型”一节）。
- **落盘**（`services/quota/persist.rs`，仓库这头是 `QuotaStore::open`）：仓库整份存成应用配置目录下的 `quota-store.json`（跟着开发版 / 覆盖目录走，Unix 上 0600；不进数据库、不随云同步），格式是 `{ "version": 1, "entries": [...] }`，每条是来源键加条目的全部状态（原始结果、`lastSuccessAt` / `lastAttemptAt`、失败类别、瞬时失败那句报错和时间、另外留着的上一次数据）。启动时在任何人读仓库之前读回（`AppState::with_saved_quota`）：重启后新不新、上一次的结果再显示 `KEEP_LAST_GOOD_MS`、失败怎么显示都按记下的时间接着算，没有“刚启动”的分支；“只手动查询额度”下重启后直接显示上次的结果。读不出来的文件（损坏、版本不认识）整份不要，读不出来的单条跳过，只记日志，不挡启动。写入：仓库每次变更只立脏标记，后台线程等 400 毫秒合并之后原子写（临时文件加改名），取数路径上没有磁盘 IO、写的时候不拿仓库的锁；退出前补一次（`cleanup_before_exit`）。清快照（`forget_*`）同样让文件里的条目消失。载入时的清理：按供应商存的结果里卡已经不在的丢掉（`forget_missing_providers`，只看卡在不在）；超过 30 天没查过的条目不要；其余没人指向的键留给卡片下一次改动时的 `forget_unused` 和删账号时的 `forget_account`。读回来的客户端登录的额度（哪个应用的都一样）按“上次查到的”算（那个键下是“这个客户端现在登着的号”，没有记是哪个号；应用关着时登录可能在别处换了）：照常显示、不算新，首次刷新必重查。账号键、按供应商存的键记着自己是谁的，重启后还在间隔内就不重查。测试里 `QuotaStore::new()` / `AppState::new` 给的仓库只在内存里，不碰任何文件。
- **文件里没有凭据**：原始结果的类型里本来就没有令牌 / Key / 脚本代码；但上游的响应体会整段进报错（`API error (HTTP 401): {body}`），脚本自己给的套餐名、附注、单位也是自由文本。落盘前两层处理（`persist.rs`，内存里、界面上的那份不动）：
  - 报错原文（`persist::scrub`）：`Cookie:` / `Authorization:` 请求头到行尾、任何协议地址里的 `user:pass@` 和查询参数、名字里带 key / token / secret / password / cookie / session 的字段的值、`Bearer …`、JWT、常见前缀的 Key（`sk-`、`ghp_`、`AIza…`、`AKIA…`）、没头没尾的长串（24 位以上的十六进制 / 字母数字混合、32 位以上的 base64）都去掉，再截到 200 个字符。
  - 别的自由文本（`persist::scrub_text`：套餐名、附注、单位）：只去掉形似密钥的片段，不截断；常见套餐名、余额、日期、地址的主机名和路径、模型名不受影响（测试里列着）。
  - 给原始结果类型加字符串字段时在 `StoredRaw::of` 里选一种处理；`the_store_file_holds_no_credentials` 按字段名和样本把关。认不出的写法仍可能漏，所以报错另有截断这一层。
- **按供应商存的快照记着是照哪份配置查的**（`QuotaSource::revision`：卡上的用量配置（查询间隔除外）加这张卡的配置的 SHA-256 摘要前 12 字节，不含原文）：改了脚本、地址、Key 并保存后，`forget_unused`（所有改卡的命令写完都调）把对不上的快照清掉；没经它的入口（导入、恢复备份）由刷新入口在下一次问时认出来、清掉重查。所以改完配置不会在间隔内接着显示旧配置查到的额度。
- **上一次查到的**：Antigravity、WorkBuddy 只有当前登着的号能实时查，切走的号要一直显示切走前查到的。那份数据就在仓库里：这两种账号的条目被一次没查成的结果换掉时，原来那份另外留着（`QuotaEntry::last_known`）。命令、托盘、取数函数要“这个号上一次的额度”都问 `quota::last_known` / `QuotaStore::last_known`，只读仓库。早先版本把它另存在各自的账号表里（`last_quota` / `quota` 字段）；仓库文件还不存在时那些备份导入一次，之后没人读写（账号表下次保存时字段自然消失，旧版本读到没有这个字段的账号表只是没有上次的额度）。
- **前端登记表**（`src/components/quota/quotaRegistry.tsx` 的 `QUOTA_REGISTRY`）按 `QuotaDisplay.kind` 登记这种额度怎么画。查询是通用的两条（`src/lib/query/quotaView.ts`）：账号、客户端登录按来源键查（`useSourceQuotaView`，绑了同一个账号的卡片和授权中心的账号行是同一条缓存），第三方余额 / 套餐 / 自定义脚本按卡片查（`useCardQuotaView`，后端解析这张卡的来源）。条目只说明查什么、这种额度的行怎么排、文字怎么写（`presentationViews.tsx`、`creditsViews.ts`）。供应商卡片的额度区、授权中心的额度列、“全部刷新”、副标题里的套餐都从它取。
- **瞬时失败留下的缓存不算新**（`src/lib/query/quotaView.ts` 的 `quotaSchedule`）：刷新以报错告终时查询读回后端留着的那份（失败占位，或还在保留窗口里的上一次结果）并以成功结束，这份模型带着 `failure.kind === "transient"`——它的 `staleTime` 按 0 算，重新挂载 / 回到窗口时立刻再问一次后端（短时间内连着问由后端 20 秒的失败复用窗口挡着；“只手动查询额度”照旧不自动发）。
- **事件同步**（`src/hooks/useUsageCacheBridge.ts`）把后端写仓库后的通知按来源键写进界面的查询缓存：托盘查到的卡片立刻看得到，反过来卡片查到的结果写了仓库、托盘也跟着更新。事件里带着这个键现在的展示模型（`view`），不带原始结果；界面按 `quotaViewQueryKey` 把它写进这个键的缓存（账号的、客户端登录的、按供应商存的那张卡的）。

## 用量：应用表一行加一个导入器

| 文件 | 改什么 | 漏了会怎样 |
| --- | --- | --- |
| `src-tauri/src/app_config.rs` | `AppType::spec` 新应用那一行把 `session_usage` 写成 `true`。这张表没有 `_ =>` 分支 | 编译器（漏写整行）；写成 `false` 时 `session_importers_match_app_specs` |
| `src-tauri/src/services/session_usage_<应用>.rs` | 新建导入器，把会话日志解析成请求记录。照现有的写，例如 `session_usage_kimi.rs` | 下一行引用它，编译器 |
| `src-tauri/src/services/session_usage.rs` | `session_importer` 加一条 `AppType::X => ("_x_session", 导入函数)`。占位供应商名不能和别的应用重复 | `session_usage::tests::session_importers_match_app_specs` |
| `src/config/appSpecs.ts` | `APP_SPECS` 同一行把 `sessionUsage` 写成 `true` | `tests/config/appSpecs.test.ts` |
| `tests/config/appSpecs.json` | 重新生成：`CC_SWITCH_UPDATE_GOLDEN=1 cargo +1.95 test app_specs_match_shared_fixture` | `app_config` 的 `app_specs_match_shared_fixture` |

导入调度、统计里的来源标签、用量页的应用筛选、请求日志里的显示名都从这两张表派生，不用再改清单。

同一个应用还有第二处本地数据（CodeBuddy 的 IDE 插件和 CLI 分开存）时不另占一行应用：再写一个导入器（`session_usage_codebuddy_ide.rs`），在 `session_importer` 开头的 `extra` 里给这个应用加一条 `(步骤名, 导入函数)`。它的记录写同一个 `app_type` 和占位供应商名，只是 `data_source` 不同；步骤名只出现在同步失败的报错里。

## 额度：先判断走哪条路

| 情况 | 走哪条 | 要写展示代码吗 |
| --- | --- | --- |
| 额度是客户端自己登录的那个号的，数据能归一成 `SubscriptionQuota` | 捷径一 | 不用，前端一行不改 |
| 额度按授权中心的账号查，数据能归一成 `SubscriptionQuota` | 捷径二 | 不用，登记表加一条 |
| 数据装不进 `SubscriptionQuota`（积分加到期明细、几项额度各带次数） | 特殊形状 | 多写一个排版函数 |
| 第三方中转站的余额、套餐 | 不属于本文 | 用现有的用量脚本模板 |

`SubscriptionQuota`（`src-tauri/src/services/subscription.rs`，前端 `src/types/subscription.ts`）能装：若干周期窗口（`tiers`，每档有名字、已用百分比、重置时间）、套餐名、Credits 余额、存下的重置次数、额外用量。大多数订阅制服务都装得下，先试着归一。

### 取数函数的共同约定

三条路的取数函数都按这几条写：

- 没登录返回 `SubscriptionQuota::not_found(...)`，界面和托盘都不显示。
- 登录过期、令牌待刷新用对应的 `CredentialStatus`；上游非 2xx 用 `SubscriptionQuota::with_http_status`（5xx、429、408 归瞬时，其余归配置错误，见 `QuotaFailureKind::from_http_status`）。
- 没有结果可给、只能返回 `Err` 时，错误类型是 `QuotaFetchError`（`failure.rs`），也要带类别：只有传输层错误（连不上、超时、读响应体中断）用 `QuotaFetchError::transient`；没有账号、读不到登录用 `no_credentials`（托盘不显示）；上游拒了凭据用 `login_expired`；其余用 `config`。`String` 不会自动转成 `QuotaFetchError`，每个报错点都要用 `map_err` 明说类别（漏了编译不过）。刷新入口只把瞬时的报错原样以 `Err` 交给界面（界面保留上一次的结果）；其余类别的报错换成带类别的失败结果返回，和取到一份失败结果一样写仓库、发事件。
- 档名用现有的（`five_hour`、`seven_day`、`monthly` 等）就不用加文案。用了新档名要两处登记：后端 `services/quota/view.rs` 的 `TIER_GROUPS`（它属于托盘上的哪一组；卡片上要并进别的档就加进 `card_group_of`，窗口长短加进 `window_rank`），前端 `src/components/quota/subscriptionQuotaLines.ts` 的 `TIER_I18N_KEYS`（文案），并在 8 个语言文件里各加 `subscription.<档名>` 和 `subscription.short.<档名>`；再把档名加进 `frontend_parity_tests.rs` 的 `quota_enums::tiers()` 后重新生成 `backendConstants.json`。**后端没登记的档名不出行、前端没登记文案的档名写成原始档名，没人拦。**

### 捷径一：客户端自己的登录

官方卡没绑授权中心账号、跟着 CLI 当前登录的情况。来源键是 `ClientLogin { app }`，展示方式是现成的 `clientLogin`。

| 文件 | 改什么 | 漏了会怎样 |
| --- | --- | --- |
| `src-tauri/src/app_config.rs` | `AppType::spec` 里 `official_subscription: true` | 这一项不写就没有这个功能 |
| `src-tauri/src/services/subscription.rs` | `SubscriptionClient` 加一个成员，`SubscriptionClient::of` 加一条 `"<应用 id>" => Some(...)`，`get_subscription_quota` 的 `match` 加这个成员的取数（读这个客户端的凭据、调服务方接口、返回 `SubscriptionQuota`） | 没加成员：`subscription::tests::every_official_subscription_app_has_a_fetcher`；加了成员没写取数：编译器（`match` 没有 `_ =>`） |
| `src/config/appSpecs.ts` | `officialSubscription: true` | `tests/config/appSpecs.test.ts` |
| `tests/config/appSpecs.json` | 用上面的命令重新生成 | `app_specs_match_shared_fixture` |

身份和来源解析都不用改：`identify` 对官方卡给出 `official: true`、用量模板 `officialSubscription`，`resolve` 对开了官方订阅额度的官方卡返回 `ClientLogin`。卡片上的“配置用量查询”入口、用量配置弹窗里的“官方订阅额度”模板和“测试”（查客户端登录）都跟着身份走，前端不用改。托盘列出全部应用，切换式应用（`AppSpec.additive` 为 `false`）在用的那张卡的额度托盘直接可用。

没人拦、要自己记得的两处：

- **什么算官方卡。** `provider_identity.rs` 的 `is_official_card` 对新应用只认 `category == "official"`（最后的 `_ => false`）；按配置认（没有自定义地址 / API Key 就算官方）的只有 Claude、Codex、Gemini、Antigravity、Copilot CLI、Kimi。新应用的官方卡必须由预设或保存逻辑写上 `category: "official"`，否则身份里 `official` 是 `false`，`resolve` 走不到 `ClientLogin`，额度静默不显示、弹窗里也没有官方订阅模板。要给新应用加按配置认的规则，只改 `is_official_card` 一处（前端没有对应的判断），在同目录 `provider_identity/tests.rs` 的表里补用例，并在 `frontend_parity_tests.rs` 的 `quota_sources::cards()` 里补两张卡（是 / 不是各一张）后重新生成夹具。
- **过期提示里的 CLI 名。** 登录过期时界面提示“请运行 `<命令>` 重新登录”，命令名默认就是 appId（`quotaRegistry.tsx` 的 `cliCommand`）。CLI 的命令和 appId 不同的（Grok Build 的命令是 `grok`）要在 `cliCommand` 里加一条。

### 捷径二：授权中心的账号

一个应用有多个托管账号、每张卡绑其中一个的情况。来源键是 `Account { service, account_id }`，需要新的账号服务和展示种类。

后端：

| 文件 | 改什么 | 漏了会怎样 |
| --- | --- | --- |
| `src-tauri/src/services/quota/key.rs` | `QuotaAccountService` 加一个成员；`QuotaSourceKey::shape` 里归到 `QuotaShape::Subscription`；测试用的 `QuotaAccountService::ALL` 也加上 | 编译器（`shape`）；`key::tests::all_lists_every_service`（`ALL`） |
| 取数函数所在的服务文件 | 按账号 id 查，返回 `SubscriptionQuota`（见“取数函数的共同约定”） | 下一行引用它 |
| `src-tauri/src/services/quota/fetch.rs` | `fetch` 的 `match service` 加一条分派 | 编译器 |
| `src-tauri/src/services/quota/interval.rs` | 一般不用动：新来源照默认间隔（5 分钟）。只有这种卡不该定时查时，在 `source.rs` 的解析里给它 0 | `quota::tests::quota_intervals_are_decided_only_here` |
| `src-tauri/src/provider_identity.rs` | 这张卡是谁的在这里加：`CardKind` 加一个成员；`identify` 里加一条规则——什么样的卡属于这种、用哪个账号（`CardAccount::explicit` / `bound_or_default` / `follows_client_login`，读卡上绑定的账号只能用这里的 `bound`）、有没有用量配置入口（`configurable`）、没存过开关时默认查不查（`default_enabled`）、弹窗给哪些模板；副标题要写账号的种类加进 `CardKind::shows_account`。同目录 `tests.rs` 的表补上这种卡（官方 / 非官方、绑了 / 没绑、定不出账号各一条） | `CardKind` 成员：编译器（下面几处 `match` 没有 `_`）。**`identify` 的规则没人拦**：漏了这种卡就是 `Plain`，副标题写网址、额度落到通用分支 |
| `src-tauri/src/services/quota/source.rs` | `QuotaDisplay` 加一个成员（带 `account_id`）；`resolve_identified` 的 `match` 里给新的 `CardKind` 加一条：键从身份里的账号来（`account_key`），再定 `auto_query_minutes`（没有可配置间隔的用 `DEFAULT_AUTO_QUERY_MINUTES`，不定时重查给 0）和要不要看用量开关。这里不再读卡上的绑定、不认官方卡。同文件的测试表补上这种卡 | `QuotaDisplay` 成员：编译器（见下一行）。**没给新 `CardKind` 写分支没人拦**（`match` 末尾有通用的 `_`）：落到“官方卡 / 脚本”分支，不报错 |
| `src-tauri/src/frontend_parity_tests.rs` | `quota_enums` 里的 `account_services`、`displays`、`card_kinds` 各加一项；`quota_sources::cards()` 加这种卡。然后重新生成两份夹具：`CC_SWITCH_UPDATE_GOLDEN=1 cargo +1.95 test backend_constants_match_shared_fixture` 和 `CC_SWITCH_UPDATE_GOLDEN=1 cargo +1.95 test quota_sources_match_shared_fixture`，提交 `tests/config/backendConstants.json`、`tests/config/quotaSources.json` | 列表：编译器（`match` 没有 `_`）。夹具没重新生成：这两条测试。**`cards()` 里没加卡没人拦** |
| `src-tauri/src/commands/subscription.rs` | 不用加额度命令：界面按来源键调通用的 `get_source_quota_view`。它的 `match service` 里给新服务加一条（一般并进“不用另带参数”的那一组；查额度要顺带问套餐的加 `with_plan()`） | 编译器（`match` 没有 `_`） |
| `src-tauri/src/commands/auth.rs` | 授权中心认这个服务：`ensure_auth_provider` 加一条；`QUOTA_SERVICES` 表加一行（auth provider → `QuotaAccountService`），数组长度跟着改；同文件测试里的 `removed_through_auth_center` 加上这个成员。自己有删除命令、不经授权中心通用命令的服务（Kimi 那样）不进表，在自己的删除命令成功后调 `quota::forget_account`，`removed_through_auth_center` 里写 `false` | `removed_through_auth_center`：编译器。表和它对不上：`auth::tests::auth_providers_and_quota_account_services_map_one_to_one`。**自己的删除命令里忘了调 `forget_account` 没人拦**：删掉的账号在仓库里还留着快照 |

前端：

| 文件 | 改什么 | 漏了会怎样 |
| --- | --- | --- |
| `src/lib/api/subscription.ts` | `QUOTA_ACCOUNT_SERVICES` 数组、`QuotaDisplay` 类型和它下面的 `QUOTA_DISPLAY_KIND_TABLE` 各加一项（顺序照后端的）。不用加命令封装（用现成的 `getSourceQuotaView`） | `tests/config/backendConstants.test.ts`（取值） |
| `src/lib/api/providers.ts` | `CARD_KINDS` 加上新的卡片种类（顺序照后端的） | `tests/config/backendConstants.test.ts` |
| `src/components/providers/ProviderCard.tsx` | `renderSubtitle` 的 `switch (identity.kind)` 给新种类加一条：副标题写账号的，用 `accountSubtitle` 或在 `ProviderCardAccountLines.tsx` 加一个按账号 id 查名字的组件（账号 id 从 `identity.account` 来）；不写账号的并进 `plain` 那一组 | typecheck（`switch` 末尾有 `satisfies never`） |
| `src/lib/query/quotaView.ts` | `ACCOUNT_QUOTA_KEY_PREFIX` 给新服务加一条：它的账号额度在查询缓存里的键前缀（账号 id 紧跟其后）。不用写查询 hook：通用的 `useSourceQuotaView` 按来源键查 | typecheck（`satisfies Record<QuotaAccountService, …>`） |
| `src/lib/query/subscription.ts` | 这个服务归授权中心管（移除账号、登出走通用的 `auth_*` 命令）时，`invalidateManagedAuthQuotaCaches` 里加一条分支清它的键 | `tests/components/quotaRegistry.test.tsx` 的 `AUTH_PROVIDER_OF`（每个账号服务都要表态） |
| `src/components/quota/quotaRegistry.tsx` | `QUOTA_REGISTRY` 加一条，`ACCOUNT_QUOTA_KIND` 加一行映射。这种卡有用量配置入口时给条目加 `test`（照现有条目写：`sourceTest` 发卡片上的那条查询） | typecheck（两处都有 `satisfies`）；`tests/components/quotaRegistry.test.tsx`（账号行画不出来、缓存键不对、轮询间隔不对）。**漏了 `test` 没人拦**：弹窗里点“测试”报“无结果” |
| 授权中心这个应用的账号区 | 账号行的额度列写 `<AccountQuota service="..." accountId={...} login={...} />`，套餐用 `useAccountQuotaPlans("...", ids)` | **没人拦** |

登记表的一条长这样（Antigravity 之外最普通的写法，Codex OAuth 账号）：

```tsx
codexAccount: withAccount("codexAccount", {
  // 卡片上的查询：按后端解析出的账号（卡上绑的，或授权中心的默认账号）查它的展示模型；
  // 正在用的那张卡按后端给的间隔定时重查。定不出账号时不查、不显示
  useCardQuota: (args) => useAccountCardView("codex", args),
  // 排版函数用现成的：模型 → 额度行。有 CLI 命令可跑的服务给 expiredHintTool
  //（登录过期时提示用户运行的命令名）
  toView: subscriptionPresentationView,
  // 卡片副标题末尾跟套餐：读卡片额度那条查询的缓存
  cardPlanKey: accountPlanKey("codex"),
  // 用量配置弹窗的「测试」：发卡片上那条查询（带 manual），逐档报已用百分比
  test: ({ display, sourceKey }, ctx) =>
    sourceTest(
      cardAccountKey("codex", display.accountId, sourceKey),
      ctx,
      subscriptionTestOutcome,
    ),
  // 授权中心账号行：键前缀和 quotaViewQueryKey 给的一致，账号 id 紧跟其后
  account: {
    keyPrefix: ACCOUNT_QUOTA_KEY_PREFIX.codex,
    useQuota: (accountId) => useAccountRowView("codex", accountId),
  },
}),
```

可选的几项：

- `cardPlanKey`：卡片副标题末尾要跟套餐名时给出，返回卡片额度查询的缓存键（`accountPlanKey(服务)`）。套餐名不论哪种形状都在模型的 `planName` 里。
- `useAccountCardView` / `useAccountRowView` 的第三个参数：这个服务的查询要和默认的不一样时给（`retries: 0`：取数很慢、失败不自动再试；`alwaysStale`：缓存里哪种模型一律算旧；`intervalOnly`：只按间隔来问，回到窗口不另外重取；`lang`：套餐名分语言；`onResult`：结果里顺带着别的，Claude 账号的套餐）。
- `account.keySuffix`：键里账号 id 后面还带的部分（CodeBuddy 的套餐名分语言）。
- `account.useInactiveQuota`、`account.refreshable`：只有当前登录的账号才能实时查的服务用（见 Antigravity 那一条）。

没绑账号、跟授权中心默认账号走的卡查哪个号：后端解析出的来源键里就是那个默认账号（`QuotaSource.key`），登记表经 `cardAccountKey` 取它。所以这种卡和绑了同一个号的卡、授权中心的账号行读的是同一条缓存（按账号 id），没有另外一条 `"default"`。

关于间隔：不用管。卡片要不要自己定时来问看后端给的 `QuotaSource.auto_query_minutes`（0 就不定时），登记表经 `autoQueryOptions(args)` 原样交给 hook；什么时候算旧、下一次什么时候问由 `quotaSchedule` 按模型里的 `refreshMinutes` 排，真的查不查上游由后端按同一个间隔裁决。hook 和登记表里不写间隔、不写“多久算旧”（`tests/lib/quotaPolicyBoundary.test.ts` 守着）。授权中心的账号行不定时来问，打开页面时模型过了间隔才查。

不用碰：`AccountQuota.tsx`、`RefreshAllQuotaButton.tsx`、`useUsageCacheBridge.ts`（事件里带着这个键的展示模型，按 `quotaViewQueryKey` 写进缓存）、额度仓库、失败分类、任何展示组件。因为身份由后端下发，下面这些也不用碰：卡片上“配置用量查询”入口出不出现（`identity.usage.configurable`）、用量配置弹窗的默认开关和模板（`UsageScriptModal.tsx` 读 `identity.usage`）、弹窗“测试”查哪个账号（按 `quotaTestSource` 经登记表发卡片那条查询，账号从它的来源键取）、`src/utils/providerCapabilities.ts`（里面只剩路由、切换用的判断）。

捷径二里没人拦、要自己记得的位置：

- **身份规则本身。** `identify` 里漏了新卡种不报错（见后端表格第一行）：卡片照普通卡画、额度落到通用分支。加完规则先看 `provider_identity/tests.rs` 的表和重新生成的 `quotaSources.json` 里这张卡的 `identity` 对不对。
- **跟随默认账号的服务要加 `QuotaRuntime` 字段。** 没绑账号的卡跟着授权中心默认账号走时（Codex OAuth、xAI OAuth、Copilot 那样），`source.rs` 的 `QuotaRuntime` 加一个 `<服务>_default_account` 字段，`QuotaRuntime::load_from` 从磁盘上的账号表读它，`identify` 用 `CardAccount::bound_or_default` 把它定成这张卡的账号；`frontend_parity_tests.rs` 的 `runtimes()` / `runtime_json`、`source.rs` 和 `provider_identity/tests.rs` 里的 `signed_in()` / `signed_out()` 也要补（这几处漏了编译器会拦，因为结构体字面量缺字段）。前端的 `useQuotaSourceSync`（`src/lib/query/quotaSource.ts`）盯着 `managed-auth-status` 查询，默认账号变了会让供应商列表（连同身份和来源）重新解析，不用改。后端只有在界面读过状态之后才知道当前登着谁的服务（agy 那样，登录在钥匙串里）要加进同文件的 `LEARNED_ON_FIRST_READ`，否则启动后第一次读到登录时卡片不会跟着更新。
- **进托盘要加账号名表。** 托盘子菜单里写的账号名：是哪个号由卡片身份定（`provider_account_label` 读 `identify` 的结果，和卡片副标题同一份），名字来自 `src-tauri/src/tray.rs` 的 `TrayAccountLabels`（各服务磁盘上的账号表）。新服务的卡要在托盘里显示账号名：`TrayAccountLabels` 加一个字段、`load_from_disk` 里读它、`label` 的 `match` 里加一条（这个 `match` 没有 `_`，新增 `QuotaAccountService` 成员时编译器会拦）。跟客户端当前登录、后端只知道上一次读到的是谁的卡（没绑号的 Antigravity 官方卡）托盘不写账号，只有主窗口写。
- **`commands/auth.rs` 的 auth provider → 服务映射**见上面后端表格最后一行：经授权中心删号的服务漏了表会被测试拦住，自己删号的服务漏了 `forget_account` 没人拦。

### 特殊形状：数据装不进 SubscriptionQuota

参考 GitHub Copilot（`QuotaRaw::Copilot`，三项额度各带次数、共用一个重置日期）；CodeBuddy、WorkBuddy（积分加到期明细）是另外两个例子。Copilot 的做法是仓库里存 GitHub 回的原始用量（`services/quota/copilot.rs` 的 `CopilotQuota`），卡片、授权中心、托盘都经展示模型（`view.rs`）拿要画的行，不为每个消费者另存一份。

在捷径二的基础上多做这些：

| 文件 | 改什么 | 漏了会怎样 |
| --- | --- | --- |
| 放结果类型的文件（Copilot 是 `services/quota/copilot.rs`） | 定义结果类型，能表达“没查到”（Copilot：`usage: None` 加 `failure_kind`、`error`），派生 `Serialize`（`rename_all = "camelCase"`） | 下面各处引用它 |
| `src-tauri/src/services/quota/store.rs` | `QuotaRaw`、`QuotaShape` 各加一个成员；补 `QuotaRaw` 上每个 `match`：`success`、`shape`、`stamped`（把归好的失败类别写回结果）、`to_json`（随事件下发的 JSON）、`absent`（没查过时的空结果）、`failure`（取数报错时的失败占位）；加 `impl From<新类型> for QuotaRaw`；需要时加 `as_<形状>` / `into_<形状>` | 编译器（这些 `match` 都没有 `_ =>`） |
| `src-tauri/src/services/quota/failure.rs` | `classify` 加一条：这种结果怎么算失败、归哪一类。没标成功的结果一律不算成功 | 编译器 |
| `src-tauri/src/services/quota/key.rs` | `QuotaSourceKey::shape` 把这个账号服务归到新形状 | **没人拦**：归错形状时，取数报错的失败占位、没查过时的空结果是另一种形状，命令里 `into_<形状>()` 拿不到，界面收到一句 “unexpected … shape”。在 `store::tests::transport_error_on_an_empty_key_stores_a_failed_placeholder_of_its_shape` 的键表里加上这个服务就拦得住 |
| `src-tauri/src/services/quota/refresh.rs` | `shape_name` 加一条（事件里的 `kind`） | 编译器 |
| `src-tauri/src/services/quota/fetch.rs` | 取数函数返回新类型、报错带类别（Copilot 是 `fetch_copilot` 和 `copilot_usage_failure`） | 编译器 |
| `src-tauri/src/services/quota/view.rs` | 展示模型认这种形状：`lines_of` 的 `match raw` 加一条，把结果转成额度行（Copilot 是 `copilot_lines`，三项各一行）；`plan_name`、`queried_at`、`failure_message` 各补一条。现有的行主体 / 数值种类不够用时给 `QuotaLineSubject` / `QuotaLineValue` 加成员（见“展示模型”一节）。失败不用管：统一读条目上的失败类别 | 编译器（这几个 `match` 都没有 `_ =>`） |
| `src-tauri/src/tray.rs` | 托盘要画的：`localized_line` 给新的行主体加一条，写成文字（Copilot 只画 Credits 一行）；托盘不画的形状加进 `localized_view` 开头“托盘不画”的那一条（现在是 CodeBuddy、WorkBuddy） | **没人拦**：`localized_line` 末尾有 `_ => None`，漏了就是托盘不画这一行 |
| `src-tauri/src/services/quota/mod.rs` | 测试里的 `QUOTA_VALUES` 加上 `"<新类型>>"`，别的文件自己攒一个这种类型的 map 时才拦得住 | **没人拦** |
| `src-tauri/src/frontend_parity_tests.rs` | `quota_enums::shapes` 加一项；给展示模型加了行主体 / 数值 / 档位分组的成员时，`line_subjects`、`line_values`、`tier_groups` 也各加一项。重新生成 `backendConstants.json` | 编译器；夹具没重新生成：`backend_constants_match_shared_fixture` |
| `src-tauri/src/commands/subscription.rs` | 同捷径二：界面调通用的 `get_source_quota_view`，拿到的是展示模型，不用为新形状加命令。查到的、确定性地没查到的（带失败类别）都是 `Ok`，只有瞬时失败是 `Err`。定不出查哪个账号（来源没有键）时界面不发请求 | 同捷径二 |
| `src/lib/api/subscription.ts` | `QUOTA_SHAPES` 加一项；展示模型加了成员时，`QuotaLineSubject` / `QuotaLineValue` 的类型和它们下面的种类表、`QUOTA_TIER_GROUPS` 跟着加 | `tests/config/backendConstants.test.ts` |
| `src/hooks/useUsageCacheBridge.ts` | 事件负载的 `kind` 加一项。不用加同步分支：事件里带着这个键的展示模型，照 `quotaViewQueryKey` 写进缓存（没查到的模型也照写：后端只为确定性的失败发事件，界面跟着收掉旧数字、写出原因） | typecheck |
| `src/components/quota/presentationViews.tsx`（或像积分那样另起一个文件，`creditsViews.ts`） | 写一个排版函数 `(ctx, view) => QuotaView`：从模型里挑这种形状的行、排行、写文字。登记表条目的 `toView` 用它 | typecheck（登记表条目必须有 `toView`） |

排版函数的输出是 `QuotaView`（`src/components/quota/quotaView.ts`）：

- `rows`：若干 `{ label, line }`，`line` 是 `QuotaLine`（`quotaRules.ts`）。条的长度、颜色、数值、悬停说明、重置时间、可点开的明细都在 `QuotaLine` 里表达，不用写组件。
- `failed`：写“额度查询失败”加原因。
- `note`：查成功但没有额度时的一句灰字。
- `null`：不显示。

`ctx.surface` 说明画在哪：`card` 是卡片右侧（最多两行，没有档名一列，需要的话把标签并进 `line.text`），`account` 是授权中心账号行（档名单独一列）。同一份模型在两处的差别都写在排版函数里，例如 Copilot 在卡片上略去计划不含的项。

只有交互和通用额度区差得很远时才登记成自定义渲染（`custom(...)` 加 `renderCard`）。现在只有一条：Copilot CLI 官方卡定不出账号时要说明原因，这时 ↻ 让后端重读 CLI 登录、重新解析来源，而不是刷新额度（查哪个号、定不出时 CLI 登着谁，都在后端下发的 `QuotaDisplay::CopilotCli` 里）。

## 展示模型

`services/quota/view.rs` 是“原始结果 → 要画什么”唯一的一份。托盘菜单、托盘面板用它；主窗口（供应商卡片、展开的多套餐、授权中心的账号行、用量配置弹窗的“测试”）也用它；以后的原生展示面（桌面小组件、状态栏、命令行、本地 HTTP 接口）也用它，不用再写一遍档位分组、百分比和重置时间的提取。

### 主窗口迁到哪了

| 展示种类（`QuotaDisplay.kind`） | 主窗口从哪拿要画的东西 |
| --- | --- |
| `clientLogin`（客户端自己的登录） | 展示模型：`useSourceQuotaView` + `subscriptionPresentationView` |
| `codexAccount`、`xaiAccount`、`claudeAccount`、`agyAccount`、`kimi` | 展示模型：`useSourceQuotaView`（按账号键）+ `subscriptionPresentationView` |
| `copilot`、`copilotCli` | 展示模型：同上 + `copilotPresentationView`。Copilot CLI 官方卡定不出账号时自己画一句说明，定下来后按 `copilot` 画 |
| `codebuddy`、`workbuddy` | 展示模型：同上 + `creditsViews.ts` 的 `codebuddyPresentationView` / `workbuddyPresentationView` |
| `script`（第三方余额 / Coding Plan 套餐 / 自定义脚本，以及卡上存着的官方模板） | 展示模型：`useCardQuotaView`（`get_quota_view`，按卡片）+ `scriptPresentationView`。多套餐展开也是它（`ProviderQuotaFooter` 的 `expanded`） |

迁移清单：

- [x] `clientLogin`
- [x] 授权中心的账号：`codexAccount`、`xaiAccount`、`claudeAccount`、`agyAccount`、`kimi`、`copilot`、`copilotCli`、`codebuddy`、`workbuddy`——卡片（收起 / 展开）、授权中心账号行与“全部刷新”、副标题和账号第二行的套餐、用量配置弹窗的“测试”、事件同步
- [x] `script`：卡片右侧、`ProviderCard` 的多套餐展开、事件同步（事件只带 `view`）、用量配置弹窗“测试”成功后写进卡片缓存的那份（试跑 / 试查命令一并给 `view`）

迁移已经做完：主窗口不再读任何原始额度结果来画卡片 / 账号行，前端没有自己的 keep-last-good。`tests/lib/quotaRawShapeBoundary.test.ts` 里的名单只剩“不是画额度”的几处（用量配置弹窗把试跑 / 试查的结果写成一句摘要，以及和额度无关的两处），只许变短。以后接入新的结果形状照下面的步骤（当时迁移用的也是它）。

接一种新形状的步骤：

1. `src/lib/query/quotaView.ts` 的 `quotaViewQueryKey` 给这种来源键加一条缓存键（沿用它原来的查询键，别处按键做的失效不用改）。按供应商存的键（脚本）用 `get_quota_view`（按卡片解析来源），账号、客户端登录用 `get_source_quota_view`。
2. `presentationViews.tsx` 加这种形状的排版函数（模型 → `QuotaView`）：只挑行、排行、写文字。原来的转行函数里凡是“读原始结果”的判断都已经在模型里（缺了就给模型加字段，不在前端补）。
3. 登记表条目的 `useCardQuota` / `account.useQuota` 换成经 `useSourceQuotaView` 的查询，`toView` 换成上一步的函数，`test` 换成对同一份查询声明发 `fetchQuotaManually`。
4. **删旧的转行函数之前**先写对照：后端生成的每份样本（原始结果 + 模型）在每个版面、剩余 / 已用两种写法下，模型这条路画的和旧转行函数画的逐项相同。对上之后把模型这条路画的东西记下来（`tests/components/presentationViews.test.tsx`：先是整版快照，核对完换成了按排版规则写的断言），再删旧函数。
5. 删掉这种额度的命令封装（`src/lib/api/`）、查询 hook、转行函数、`useUsageCacheBridge` 里的分支，以及后端不再有前端调用方的命令（`lib.rs` 的注册、`quota/mod.rs` 的 `QUOTA_FETCH_COMMANDS`、`tests/lib/quotaPolicyBoundary.test.ts` 的名单一起删）。
6. 测试：渲染断言不变，mock 换成 `get_source_quota_view` / `get_quota_view`。模型夹具都取后端生成的：`tests/utils/quotaView.ts` 的 `quotaViewScenario`（有代表性的整份模型，`frontend_parity_tests.rs` 的 `view_scenarios()`）；测试里照旧写“服务方回了什么”的，用 `tests/utils/quotaRawCases.ts` 的 `quotaViewOfRaw` 按那份原始结果查后端替它算出的模型（`raw_cases()` 里的几张表，缺的会报错并给出要补的那一行）。只测转行函数的用例改成 `view.rs` 的测试，或喂模型夹具的渲染测试。
7. `quotaRawShapeBoundary.test.ts` 的名单里删掉不再读原始形状的文件。

```text
QuotaPresentation
├─ status         lines（有行可画）| failed（写“额度查询失败”加原因）| hidden（不显示）
├─ shape          原始结果的形状（诊断用）
├─ plans[]        脚本结果里的每一条（主窗口按套餐 / 按档逐条画，见下表）
├─ lines[]        QuotaViewLine
│   ├─ subject    tier{group,tier} | copilot{item} | plan{planName} | credits | creditExpiry
│   │             | creditsBalance | extraUsage
│   ├─ value      percent{usedPercent,leftPercent,used,remaining,total,unit} | balance{remaining,unit}
│   │             | used{used,limit,unit} | unlimited{used} | notIncluded{remaining,total} | expired
│   │             | expiring{amount,expiresAt}
│   ├─ resetsAt   这一行下次重置的时间（ISO 8601）
│   ├─ almostOut  还有剩余、但不到 20%（余额没有比例，不算）
│   ├─ usedUp     已用完（余额为零或欠费也算）
│   └─ groupWorst 档位行：是不是它那一组里用得最多的
├─ failure        {kind, message}：最近一次查询的失败；status 为 lines 时也可能有（见 stale）
├─ planName / resetCredits
├─ queriedAt      画的这份额度的查询时间；没查到时是那份失败结果自己记的（传输层报错没有结果，为空）
├─ lastSuccessAt / lastAttemptAt
├─ stale          画的是上一次查到的结果（瞬时失败后还在展示窗口内，或这个号现在查不了）
├─ shownUntil     上一次的结果展示到什么时刻为止（瞬时失败时）；界面缓存着模型，过了自己按失败画
├─ empty          查成功但没有可画的额度（status 为 hidden；Kimi 没订阅的号界面写一句说明）
├─ resetCreditExpiries  ChatGPT 订阅存下的每次重置的到期时间（界面按到期日分组）
├─ unavailable / currentLogin   WorkBuddy：这个号现在为什么查不了新的、是不是客户端登着的号
├─ resetDate      整份额度共用的重置日期（Copilot）
└─ reportedTiers  订阅额度里服务方给的每一档（不认识的档名也在）：弹窗“测试”逐档报一遍用
```

主窗口比托盘多用的几项（托盘不看，文字不受影响）：

| 字段 | 说的是什么 |
| --- | --- |
| 行上的 `position` | 这一行在原始结果里的先后。`lines` 按托盘的分组排；主窗口逐档列出，按它排回服务方给的顺序 |
| 档位主体的 `cardGroup`、行上的 `cardShown` | 卡片右侧位置紧：Antigravity 的 Gemini 三档、Claude/GPT 两档、Kimi 的两个月额度池各合成一行，只画用得最多的那档（并列留先出现的），标签写组名；Sonnet 每周卡片上不列。展开、授权中心逐档列出，不看它。和托盘的 `group` / `groupWorst` 是两套分组 |
| 档位主体的 `window` | 档位窗口的长短次序：卡片放不下每档一行时，第一行固定写窗口最短的那档 |
| 行上的 `compactOnly` | 只给托盘的行（Copilot 的 Credits 标着不限量 / 不含却带着总额时，托盘照旧写百分比，主窗口照旧不列） |
| 行上的 `approxUsd` | Codex Credits 余额约合多少美元（比例 `CODEX_USD_PER_CREDIT` 在后端） |
| `plans` | 脚本结果里的每一条（按原来的先后，托盘不出行的也在）：套餐名、总额 / 已用 / 余额（-1 表示不限量，另给标志）、单位、附带说明、失效原因，以及按套餐画时画成什么（过期 / 余额 / 已用）。主窗口的脚本额度按它逐条画，不看 `lines`（那是托盘的画法：按档名认出来的并成档位）。单位是 `%` 的条目另带 `tier`：按档画时的已用 / 剩余百分比、卡片上并进哪一组、画不画、窗口次序、重置时间——Coding Plan 模板（`QuotaDisplay::Script.tiered`）的结果每一条都带时按档画 |
| 没查到时的 `queriedAt`（脚本） | 脚本结果自己不记时间：没查成时是那份失败结果写进仓库的时刻（传输层报错没有结果，为空） |
| 积分主体的 `enterprise` | CodeBuddy 企业版账号（没有套餐名时标签写“企业版”） |
| `reportedTiers` | 用量配置弹窗的“测试”逐档报已用百分比：服务方给的每一档都报，不认识的档名也在（额度行只有认识的）。最近一次没查成时为空 |
| `resetDate`、`notIncluded` 上的数量 | Copilot 的“测试”摘要：套餐、Credits 剩余 / 总额、重置日期（三项都不限量、一行都没有时也报得出日期） |
| 没查到时的 `queriedAt` | 卡片、账号行在失败旁边写“xx 前查询”：只有后端真的拿到一份失败结果时才有；取数以传输层报错告终（没有结果）、Copilot 的失败结果不记时间 |

几条规则（都和卡片、托盘原来的一致）：

- 没登录 / 读不到凭据是 `hidden`；其余失败是 `failed`，带着类别和取数处给的报错原文（不翻译）。订阅额度只有凭据说明、没有报错原文时原文为空：主窗口写通用的“查询失败”，不拿凭据说明当报错。
- 瞬时失败后上一次成功的结果在 `KEEP_LAST_GOOD_MS` 内照常给行，标 `stale`；过了窗口、或从没成功过是 `failed`。
- 查成功但一行都画不出来（档名都不认识、当前计划不含）是 `hidden`。
- 档位行按组的顺序排（`TIER_GROUPS`），同组的每一档都给，用得最多的那一档标 `groupWorst`。位置紧的展示面每组只画这一档（托盘就是这样），逐档列出的展示面不用看它。要让某几档在托盘上各占一行，就让它们各自成组：Antigravity 的 Gemini 5 小时 / 每周、Claude 5 小时 / 每周、Argon 每周是五个组，周限不会被同模型的 5 小时档挤掉。
- 模型里没有文案：档名、“剩余 / 已用”、金额怎么写、重置时间怎么写都是展示面自己的事。托盘的写法在 `tray.rs` 的 `localized_view` / `localized_line` 和 `TrayTexts`；托盘面板每行前面的短档名（`5h`、`7d`、`Gemini 5h`）在同文件的 `tier_short_label`，加了档位分组要在 `tier_label` 和它两处各补一条（`match` 没有 `_`，编译器会拦）。

怎么拿：

- 进程内（Rust）：`quota::view_for_key(store, key)` 按来源键读，只读仓库，不取数、不清快照；替一张卡读时键由 `quota::resolve` 给出（先解析、再按键读），绑了账号的卡读不到自己的键时不拿别的键顶替（#7267）。要新数据先调 `quota::refresh`（托盘悬停那样），再读。
- 经 Tauri 命令，按卡片：`get_quota_view(appType, providerId, trigger, readOnly?)`（前端封装 `subscriptionApi.getQuotaView`），返回 `{ source, view }`——这张卡解析到的来源摘要和展示模型；这张卡不查额度时返回 `null`，仓库里还没有它的快照时 `view` 为 `null`。它先经统一刷新入口替这张卡刷新一次，和别的额度命令守同样的规矩（`auto` 时“只手动查询额度”拦官方账号接口、复用窗口内不重查；确定性失败以 `Ok` 返回、`view.status` 为 `failed` / `hidden`，只有瞬时的传输层失败是 `Err`）。刷新和读用的是同一个键（`quota::refresh_view`：来源只解析一次，按平台归一后先刷新再读）。`readOnly: true` 时不刷新，只读仓库里现有的快照：“复制额度诊断信息”用它列出每张卡现在的展示模型，不因此多发请求。前端的 `useCardQuotaView(appId, providerId)` 就是它：不被前端的“只手动查询额度”拦（第三方余额 / 脚本不受约束，卡上存着官方模板时由后端拦），按后端下发的间隔定时重查。
- 经 Tauri 命令，按来源键：`get_source_quota_view(key, trigger, readOnly?, lang?)`（前端封装 `subscriptionApi.getSourceQuotaView`），返回 `{ view, plan }`。`key` 是授权中心的账号（`{ kind: "account", service, accountId }`）或客户端登录（`{ kind: "clientLogin", app }`）；按供应商存的键不走这里（查不查官方接口要看卡片解析出的来源）。同样先经统一刷新入口（`quota::refresh_key_view`）。`readOnly: true` 时不取数，只读这个来源现在的快照。Antigravity 非当前登录的账号在授权中心只读上一次查到的，走 `agy_account_last_quota`（`quota::last_known_view`：按仓库里这个号最后一次查到的数据画，不受“只手动查询额度”限制）。`lang` 是 CodeBuddy 套餐名的语言；`plan` 是 Claude 账号这次顺带读到的套餐。
- 前端：`src/lib/query/quotaView.ts` 的 `useSourceQuotaView(key, options)`（经 `useQuotaQuery`；`key` 为 null——定不出账号——时不查）和 `sourceQuotaViewQuery(key)`（同一份查询声明，弹窗“测试”用 `fetchQuotaManually` 发，带 `strict`：取数报错原样抛出）。缓存里放的就是 `QuotaPresentation`（`null`：被“只手动查询额度”拦下、还没查过）。命令以 `Err` 告终（只有瞬时的传输层失败）时，取数函数再试几次（`retries`），仍不行就用 `readOnly` 读后端仓库里现有的那份——上一次的结果还展不展示（`stale` / `shownUntil`）由模型说，界面不另记一份“上次成功的快照”。瞬时失败落在留着的结果上时，仓库另记着那次失败的报错原文（`QuotaEntry::transient_message`），过了展示窗口按失败显示时模型带着它；仓库里什么都没有时把报错抛给查询（界面写“额度查询失败”加报错原文）。
- 用量配置弹窗的“测试”试的是表单里还没保存的值，结果不进仓库：`testUsageScript`、`get_balance`、`get_coding_plan_quota` 返回原始结果（弹窗写成一句摘要）之外一并给它画成什么（`view`，`quota::preview_view`），测试成功后弹窗把 `view` 写进这张卡的额度缓存。
- 托盘刷新不问套餐名：事件同步写模型时，新模型没带套餐名、缓存里那份有，就留着缓存里的（`useUsageCacheBridge.ts` 的 `syncView`）。

新展示面接入时只做两件事：调一个命令（或在 Rust 里调 `quota::refresh(app, request, trigger)` 再 `view_for_key`）拿到 `QuotaPresentation`，订 `usage-cache-updated` 事件跟着更新；然后按自己的版面把每一行写成文字（参照 `tray.rs` 的 `localized_line`、主窗口的 `presentationViews.tsx` / `creditsViews.ts`：按 `subject` 取档名，按 `value` 的种类决定写百分比、金额还是一句话）。间隔不用管：想什么时候问就什么时候问（`auto`），后端按来源的间隔决定取不取数；前端的展示面直接用 `useSourceQuotaView` / `useCardQuotaView`，调度已经在里面。不要读 `QuotaRaw`、不要自己拼来源键、不要自己判断失败类别、不要自己定间隔或新鲜度窗口。

前端不再做的事（`tests/lib/quotaRawShapeBoundary.test.ts` 守着）：不读 `SubscriptionQuota`、脚本结果、Copilot 的原始用量、CodeBuddy / WorkBuddy 的积分结果之类的原始结果来画额度，不认档名属于哪一组、哪些档在卡片上合并或不列，不由已用百分比算剩余和取整，不按凭据状态归失败类别，不自己记上一次成功的结果和它的展示窗口，不换算 Credits 的美元数。前端仍然做的：按版面挑行、排行（卡片最多两行、放不下时怎么并），把档名、数值、倒计时、日期写成当前语言的文字，登录过期时提示运行哪个 CLI 命令，按现在的时间去掉已经过期的重置次数和积分、判断模型过没过 `shownUntil`（缓存着的模型不会自己变），把同一天到期的积分并成一条。

## 托盘

托盘列出全部应用（`src-tauri/src/tray.rs` 的 `TRAY_APPS` 就是 `AppType::ALL`，新应用自动进托盘；应用页里隐藏的不列）。两类应用在托盘上不一样：

- 切换式应用（`AppSpec.additive` 为 `false`）有“在用的那张卡”：应用行写它的额度，悬停时替它刷新（`refresh_all_usage_in_tray`）。
- 累加式应用没有“在用的那张卡”（`has_current_provider`）：应用行只写已添加几家，子菜单点一家是添加（只加不减），悬停不替它查额度。启动卡、官方登录卡不是一份模型配置，点了只跳到应用页——哪些卡算这种在 `provider_identity.rs` 的 `opens_app_page`，托盘不自己比 category。托盘面板的子行照常按卡读仓库里的额度。

额度这一侧：归一成 `SubscriptionQuota` 的、脚本结果直接可用（展示模型已经把它们转成档位行和余额行，托盘的 `localized_line` 认这些行）；特殊形状见上面“特殊形状”一表里 `view.rs` 和 `tray.rs` 那两行。没查到时写什么不按形状分：`localized_view` 读展示模型里的失败类别（没登录不说话，登录过期、令牌待刷新各有一句，其余写“额度查询失败”）。需要新文案的硬编码在 `tray.rs` 的 `TrayTexts`，每种语言都要写。托盘不解释原始结果的形状：`tray.rs` 里不出现 `QuotaRaw`。账号名见捷径二末尾的 `TrayAccountLabels`；托盘不自己判断卡是谁的（读绑定账号、认官方卡、认 Copilot 卡都在 `provider_identity.rs`）。

托盘面板弹出时只替不在用的卡补查两类来源：按供应商存的（余额、套餐、脚本）和 Copilot 账号（`QuotaSource::panel_refresh_minutes`）。别的账号额度由它们自己的卡片查，面板只读仓库。

## 语言文件

新增的用户可见文案要同步 `src/i18n/locales/` 下全部 8 个文件（`zh`、`zh-TW`、`en`、`ja`、`ko`、`de`、`ru`、`tr`）。JSX 里不直接写中文。

## 必须保持的行为

- 绑了账号的卡读不到自己的键时，不回退到客户端登录或脚本的键。
- CC Switch 自己可能换掉客户端登录的地方都清那个应用的客户端登录键（`forget_client_login`）：换卡（`ProviderService::switch`，Antigravity 另有归属记录、自己管）、授权中心里 Codex / Claude / xAI 账号登录成功、移除、登出。登录 / 重新授权成功时那个账号的快照也清掉（多半是还在 20 秒失败复用窗口里的“登录过期”），账号行下一次问就是新结果。
- 关闭额度查询、删除卡片、删除账号、登出后，对应快照要清掉。卡片这一侧由 `quota::forget_unused` 处理，账号这一侧见捷径二后端表格最后一行。
- 开了“只手动查询额度”时不自动查官方账号额度，已有结果照常显示；第三方余额和脚本不受影响。这由 `useQuotaQuery` 和刷新入口保证，hook 里不要自己读这个设置。供应商卡片按卡片查的额度（`useCardQuotaView`）前端不拦、只带 `trigger`，卡上存着官方模板时由后端拦下；没有快照可给时模型为 `null`，卡片显示“点刷新查询额度”。
- 用户隐藏的应用不发起额度查询。
- 未登录、读不到凭据时不显示额度；登录过期和令牌待刷新分别提示。
- 同一个账号的额度在卡片、授权中心、托盘读的是仓库里同一个键、同一种形状。不为某个消费者另存一份转好的结果。
- 各家的失败守同一条规则，没有例外（Copilot 也一样）：确定性的失败（登录过期、没有凭据、配置错误、现在查不了）以 `Ok` 加带类别的失败结果返回，写仓库、发事件、同步到卡片，卡片和托盘按类别写同一套文案；只有瞬时的失败是 `Err`，上一次成功的结果在 `KEEP_LAST_GOOD_MS` 内继续展示。登录过期后卡片立即收掉旧数字。
- Copilot 的额度只按 GitHub 账号的键存原始用量。定不出账号的卡没有键、不查（界面不发请求、不显示）；脚本查询路径（按供应商存、脚本形状）不取 Copilot 用量，也没有把它换成 `UsageResult` 的代码。
- 额度只落在仓库自己的文件里（`quota-store.json`），读写它的只有 `services/quota/persist.rs`；账号表、别的文件里不另存一份额度。文件里不放凭据。

## 几个应用各自的规矩

- Qoder CLI（累加式，国际版 / 国内版）：官方登录卡是官方卡、没有额度来源；自定义卡走脚本 / 余额那条路。地址和 Key 在它自己的 `settings.json` 里而不在卡上，所以配置指纹（`source.rs` 的 `config_revision`）把当前版本和这张卡在原生配置里的那一条一起算进去（`QuotaRuntime.qoder_native`）：改了原生配置里的地址 / Key、或切了版本，旧快照都对不上指纹。切版本的命令在重新投影之后另调一次 `forget_unused`，不等下一次查询。
- Antigravity：官方卡的卡片上每个模型只画一档，优先 5 小时档（`view.rs` 的 `card_preferred_tier`），没有 5 小时档才画用得最多的那档；卡片上的档名用短写（`presentationViews.tsx` 的 `COMPACT_CARD_GROUPS`，“Gemini 5 小时”）。走了网关（官方卡不是当前在用的那张）时不启动 agy：给仓库里上一次查到的；从没查到过就是 `unavailable` 的失败，订阅形状下这种失败又一行都画不出时是 `hidden`，卡片不写“查询失败”。
- DeepSeek Harness 的余额（`dshApi.accountStatus(remote)`）和 Kimi 的昵称（`kimiOAuthApi.status(identify)`）不是卡片额度，不经刷新入口；它们的联网那一半自己读“只手动查询额度”。`tests/lib/quotaPolicyBoundary.test.ts` 的 `STATUS_COMMANDS_WITH_A_NETWORK_SIDE` 把这两处读设置的地方连同原因列为例外，别处照旧不许读。

## 落盘的已知限制

- 应用配置目录被指到云同步目录（iCloud、Dropbox）时，`quota-store.json` 会跟着同步，别的设备启动时载入的是这台设备查到的额度（账号表等文件本来也一样）。读回来的客户端登录键首次必重查；账号键、按供应商存的键在间隔内会直接显示同步过来的那份。没有做本机标识：标识本身也得放在不同步的地方，而配置目录就是被整个指过去的。
- 降级到不落盘的旧版本后，Antigravity / WorkBuddy 已经切走的账号在重新查到之前没有“上次额度”（旧版本读账号表里的备份，新版本不再写）。
- 手动删掉 `quota-store.json` 后，下次启动会把账号表里还留着的旧备份（`last_quota` / `quota`）再导入一次——只在账号表自升级后没被重新保存过时才还有。
- 报错原文的清洗按写法匹配，认不出的凭据写法仍可能留在截断后的 200 个字符里。

## 护栏测试：各自拦什么、拦不住什么

| 测试 | 拦什么 | 拦不住什么 |
| --- | --- | --- |
| `AppType::spec` 没有 `_ =>` 分支（编译期） | 新应用漏写功能表的某一项 | 某一项写错了值 |
| `session_usage::tests::session_importers_match_app_specs` | 应用表说有用量却没登记导入器，或反过来；占位供应商名重复 | 导入器解析得对不对 |
| `app_config` 的 `app_specs_match_shared_fixture`、`tests/config/appSpecs.test.ts` | 前后端两张应用表不一致 | 两边一起写错 |
| `subscription::tests::every_official_subscription_app_has_a_fetcher` 加 `get_subscription_quota` 里没有 `_ =>` 的 `match` | 应用表说有官方订阅额度却没有取数分支（额度静默不显示），或反过来 | 取数分支本身对不对；`is_official_card` 认不认这个应用的官方卡 |
| `quota::tests::quota_snapshots_stay_in_quota_store` | 在额度模块之外自己攒一份额度缓存（按 `QUOTA_VALUES` 里的类型名认） | 新结果类型没加进 `QUOTA_VALUES` 时的私有缓存 |
| `quota::tests::quota_is_written_only_through_refresh` | 绕过刷新入口直接写额度仓库（含给临时仓库放“以前查到的”数据的 `restore`） | — |
| `quota::tests::copilot_quota_is_stored_only_under_copilot_account_keys` | Copilot 的额度又落到按供应商存的键上或换成了脚本形状：一张卡片表（各应用 × 类型 / 绑定 / 用量模板 / 地址 × 登没登录）里凡是用量查询查 Copilot 的卡，解析出的键（含「测试」的来源）只能是 Copilot 账号键或没有键；源码里向 GitHub 取 Copilot 用量（`fetch_usage_for_account(`、`fetch_usage(`、`CopilotQuota::fetched(`、`fetch_copilot(`）只在 `fetch.rs` 按账号键分派的那一条里，脚本查询路径（`query_usage_by_script`、`query_usage_for`）不碰 Copilot，`into_usage_result` 之类的转换不再出现 | 换个名字另写一个取 Copilot 用量的函数；卡片表里没有的卡 |
| `quota::tests::quota_intervals_are_decided_only_here` | 额度模块里 `interval.rs` 之外又定义带数值的时间常量或写死 `Duration::from_*`（列出来的几个非刷新用途的常量除外）；托盘代码里又出现自己的时效（`max_age`）；已删的按面 / 按服务窗口（`TRAY_HOVER_MAX_AGE`、`AGY_TRAY_MAX_AGE`…）回来 | 额度模块之外另写一个节流再去调刷新入口 |
| `tests/lib/quotaPolicyBoundary.test.ts` 的 `the frontend has no quota interval of its own` | 前端又出现写死的额度间隔 / “多久算旧”（`QUOTA_STALE…`、`staleAfterMs`、`staleness`…）；`quotaView.ts` 之外的文件直接用额度查询 hook（给得了自己的 `staleTime` / 轮询间隔）；调度函数之外给额度查询定时效；调度函数里出现写死的分钟数 | 不经这些 hook 另写一个定时器去调额度命令（另有“每次额度请求都从带策略的 hook 发出”的守卫） |
| `quota::tests::quota_store_file_is_written_only_here` | 落盘模块之外的任何源码（含测试）提到仓库文件的名字；又把额度存进账号表的旧写法回来（`persisted_quota(`、`load_persisted(`、`record_quota(`、`save_quota(`、`.last_quota`） | 不提文件名、用别的办法拼出路径去碰它；新起一个名字不同的额度备份字段 |
| `quota::store` 的落盘测试 | 写下去再读回来丢状态（五种形状、瞬时失败盖在成功上、确定性失败、传输层报错、另外留着的上一次数据）；坏文件 / 未知版本 / 坏条目挡住启动或连累别的条目；清掉的快照还留在文件里；重启后保留窗口从重启那一刻重新算；文件里出现凭据（报错原文带出的 Key、像是放凭据的字段名）；并发变更丢最后一次；文件权限不是 0600；只在内存里的仓库碰了磁盘；旧备份重复导入或导入时动了账号文件 | 真实应用启动 / 退出时的接线（要应用句柄）；`scrub` 认不出的凭据写法 |
| `quota::view` 的测试 | 每种形状转成的行（分组与 `groupWorst`、取整、快用完 / 已用完、余额、过期、Copilot 三项、积分与到期）、主窗口用的几项（原始顺序、卡片分组与 `cardShown`、窗口次序、只给托盘的行、Credits 的美元数、脚本每条的明细、展示截止时刻、WorkBuddy 查不了的原因）、失败与 keep-last-good 的状态、按卡片只读自己的键、下发的 JSON 形状 | 新形状没加用例时它的行 |
| `tests/components/presentationViews.test.tsx` | 主窗口经展示模型画出来的东西变了：后端生成的每份样本（订阅额度、脚本额度、Copilot、CodeBuddy、WorkBuddy）按排版规则逐条断言（每条规则至少一份样本；期望值摘自迁移时对着原来吃原始结果的转行函数逐项核对过的整版快照），另有三条对每份样本、每个版面、两种写法都成立的规则（剩余 / 已用只改措辞、失败不画成行、不显示就什么都不画）；几份样本用真的中英文语言包各画一遍；弹窗“测试”对每份样本说的那句话逐份写明；过了 `shownUntil` 按失败画 | 样本里没有的形状；规则断言没点到的那些项（比如某份样本某一行的悬停说明） |
| `tests/lib/quotaView.test.tsx` | 展示模型的查询不按来源键缓存、不带 `trigger`、瞬时失败后不读后端留着的那份 | — |
| `tests/lib/quotaRawShapeBoundary.test.ts` | `src/` 里名单之外的文件又读原始额度形状（类型名 `SubscriptionQuota` / `QuotaTier` / `CopilotQuota` / `UsageResult`…、字段 `utilization` / `credentialStatus` / `quota_snapshots` / `entitlement` / `has_quota` / `.tiers` / `.expiries`、解构出来的 `tiers`，以及把原始结果摊平带出来的 `UsageTestResult` / `CodingPlanTestResult`）；名单按“文件 + 许它出现的记号”记，名单里的文件多读了一种也过不了、已经不读了却没从名单里删也过不了；已经删掉的转行函数、按服务各写一份的查询 hook 又回来；前端又出现自己的 keep-last-good（`KEEP_LAST_GOOD` / `resolveDisplayUsage`…） | 换个名字的原始类型；`tiers` / `expiries` 当局部变量名再取值的写法；名单里的文件（弹窗的试跑 / 试查摘要）继续读已经列出的记号 |
| `quota::refresh` 的 `refresh_view_follows_the_refresh_policies_and_reads_the_refreshed_key`、`last_known_*` | `get_quota_view` 的核心不守刷新策略（“只手动查询额度”、确定性失败以 `Ok` 返回、瞬时失败是 `Err`、只读不取数）；Antigravity / WorkBuddy 的账号没查成之后丢了上一次查到的数据 | 命令本体（要应用句柄） |
| `tray::tests`（额度文字那一组） | 托盘把展示模型写成的文字逐字不变（各语言的档名、剩余 / 已用、余额、过期、失败原因、重置说明） | 托盘不画的行（Copilot 的补全和聊天、积分） |
| `quota::tests::quota_source_is_resolved_only_here` | 在别处按用量开关、模板、绑定账号自己判断额度来源（按几个函数名和写法认） | 换个写法的来源判断 |
| `provider_identity::tests::card_identity_is_decided_only_here` | 托盘（`tray.rs`、`tray_panel.rs`）、命令层（`commands/`）、额度模块（`services/quota/`）自己读卡上绑定的账号（`managed_account_id_for`、`.auth_binding`、`github_account_id`）、认 Copilot / OAuth / 官方登录卡（`is_github_copilot()`、`is_copilot_url(`、`ProviderKind::of(`、`is_codex_oauth()`、`is_xai_oauth()`、`is_codex_official_provider(`、`grok_direct::bound_account(`、`agy_direct::bound_account_id(`）；托盘和命令层另外不能比 category 认官方卡（`has_official_category()`、`== Some("official")`）。额度模块同样不能比 category（“账号定不出时沿用脚本路径”问 `CardIdentity::declared_official`）。有意留下的读取列在 `ALLOWED` 里并写明原因 | 这几个目录之外的文件（切换、代理转发照常读卡上的字段）；换个写法（比如自己解析 `settings_config` 里的地址）的身份判断 |
| `provider_identity` 的规则测试表 | 每种卡的身份（官方 / 非官方、各账号服务、卡上绑的 / 跟默认账号 / 跟客户端登录 / 定不出账号、Copilot 卡的三种认法、用量入口与默认开关）被改坏 | 没写进表的新卡种 |
| `quota::tests::registered_quota_commands_fetch_through_refresh` | 注册了名字带 quota / usage / balance 的命令却没表态；名单里的额度命令函数体不调刷新入口 | 名字不带这三个词、又直接取数的命令 |
| `quota::failure` 的测试 | 把 5xx 当成登录过期，或把没标成功的结果当成成功 | 取数处标错类别 |
| `quota::store` / `quota::refresh` 的测试 | 每种形状的读写、失败占位、keep-last-good；“只手动查询额度”下自动触发不取数；确定性失败覆盖旧数据、瞬时失败不覆盖 | 新形状没加用例时它的这些行为 |
| `quota::source` 的规则测试表、`every_card_kind_has_a_concrete_auto_query_interval` | 来源解析的规则被改坏；某种卡的定时重查间隔变了 | 没写进表的新卡种 |
| `commands::auth` 的 `auth_providers_and_quota_account_services_map_one_to_one` | 加了账号服务，却没说明它的账号删除、登出时在哪里清快照 | 写了 `false`（自己删号）却没调 `forget_account` |
| `frontend_parity_tests` 的 `backend_constants_match_shared_fixture`、`tests/config/backendConstants.test.ts` | 后端的展示方式、账号服务、失败类别、结果形状、卡片种类、账号的绑定方式和定不出的原因、用量模板集、展示模型的状态 / 档位分组 / 卡片分组 / Copilot 三项 / 行主体 / 行数值 / 脚本明细的种类 / 查不了的原因、展示模型各类型的字段名（夹具里的 `quotaViewSamples`：每种行主体、行数值各一份样本，带脚本明细，加 `get_quota_view`、`get_source_quota_view` 各一份完整结果）和前端手抄的不一致。同一份夹具里的 `quotaTiers`（每个档名在模型里是什么）、`quotaViewScenarios`（后端替几份原始结果算出的模型；原始结果就写在生成它的 `view_scenarios()` 里，夹具不带）、`quotaRawCases`（前端测试里写到的原始结果各自的模型）给前端测试当输入，改了转换规则要重新生成 | 字段的取值类型（只比字段名） |
| `frontend_parity_tests` 的 `quota_sources_match_shared_fixture` | 身份或来源解析的规则变了（夹具卡片算出的身份、额度来源、“测试”来源和提交的 `quotaSources.json` 不同）。前端卡片、弹窗测试从这份夹具取身份，没有“前端再算一遍”可比 | 夹具里没有的卡 |
| `quotaRegistry.tsx` 的 `satisfies`（typecheck） | 后端加了展示种类或账号服务，前端登记表没加 | — |
| `tests/components/quotaRegistry.test.tsx` | 登记表声明的缓存键和查询 hook 实际用的不一致；账号行画不出来；卡片没按后端给的间隔轮询、账号行在轮询 | 新种类没加进用例表时它的间隔 |
| `tests/components/ProviderCard.quotaSource.test.tsx` | `ProviderCard.tsx` 里重新出现来源判断或按服务引入额度组件；`ProviderCard.tsx`、`ProviderCardAccountLines.tsx`、`UsageScriptModal.tsx`、`CopilotCliQuotaFooter.tsx` 从卡上的字段推身份：读绑定账号（`authBinding`、`resolveManagedAccountId`、`githubAccountId`）、`providerType`、`category`，调本地的官方卡 / Copilot / Codex 判断函数，自己找默认账号（`default_account_id`） | 这四个文件之外的组件（表单、切换、终端入口照常读卡上的字段）；按 `settingsConfig` 里的字段另起一套判断（这几个文件要读它取模型名、地址和凭据，没法整体禁掉） |
| `tests/hooks/useUsageCacheBridge.test.tsx` | 事件里的展示模型没写进这个来源键的查询缓存；没查到的通知没写进卡片缓存；托盘没问套餐时把缓存里的套餐抹掉 | — |
| `tests/lib/quotaPolicyBoundary.test.ts` | 前端别处读“只手动查询额度”设置，或自己加复用窗口、强制刷新旁路；查询 hook 里不经 `useQuotaQuery` / `quotaQuerySpec` 直接调额度命令；查询声明写在 `lib/query/` 之外、官方账号额度的声明交给了只由后端把关的 hook、登记表之外的地方发一次性的手动查询；`src/lib/api/` 里新加的额度封装没进额度命令名单，或没把 `trigger` 传给后端；用户点了才发的调用没带 `manual` | 把一份查询声明的 `queryFn` 拆出来自己调 |
| `tests/lib/registeredCommands.test.ts` | 注册了没有前端调用方的命令，或前端调了没注册的命令 | — |
| `tests/config/localeParity.test.ts` | 语言文件的键不齐；JSX 里直接写了中文 | 档名没登记进 `TIER_I18N_KEYS` |

新增展示种类后记得在 `tests/components/quotaRegistry.test.tsx` 的用例表里补上它（种类和账号服务的清单取自 `backendConstants.json`，不用手写），并给 `source.rs` 的规则测试表加用例；新的结果形状还要在 `frontend_parity_tests.rs` 的 `view_scenarios()` 里加几份有代表性的样本，并在 `presentationViews.test.tsx` 里给它的排版规则各写一条断言（对每份样本都成立的那三条规则会自动带上它）。前端卡片、用量弹窗测试要画这种卡时，用 `tests/utils/quotaSource.ts` 的 `seedResolvedCard(queryClient, appId, provider, runtime)` 把 `quotaSources.json` 里后端算好的身份和来源放进列表缓存（要断言某一项用 `resolvedCard`），不要在测试里模仿后端的规则；夹具里缺这张卡就加进 `quota_sources::cards()`。没绑账号、跟默认账号的卡用 `"signedIn"` 这份状态，授权中心账号的 mock 用夹具里的默认账号 id（`cx-default`、`gh-default`、`xai-default`、`agy-active`）。列表类测试的 msw 默认处理（`get_provider_cards`）对夹具里有的卡下发同一份，其余照普通第三方卡。

## 提交前检查

CI 固定 Rust 1.95：

```bash
cd src-tauri
cargo +1.95 fmt --check
cargo +1.95 clippy --all-targets -- -D warnings
cargo +1.95 nextest run
cd ..
pnpm typecheck
pnpm format:check
pnpm exec vitest run
pnpm knip
```

排查“托盘和主窗口显示的额度不一样”“这张卡为什么不查额度”：设置 → 数据 → 应用诊断日志 → “复制额度诊断信息”，得到“只手动查询额度”开没开、额度仓库里每个键的形状、成败、现在还展不展示、时间戳和失败类别，以及界面上显示着的各应用下每张卡解析到的来源（键、展示种类、是不是官方接口；账号与供应商 id 已打码）和它现在的展示模型（画成什么、各行是什么、是不是上一次的结果、失败类别、查询时间；不含数值、套餐名和报错原文，只读仓库、不发请求）。“这张卡为什么写的是这个账号 / 没有用量配置入口”看 `get_provider_cards` 返回里这张卡的 `identity`。日志级别调到 debug 时，刷新入口每次的决定（被策略拦下、复用快照、取了数、报错及类别）各记一行 `[Quota]`。
