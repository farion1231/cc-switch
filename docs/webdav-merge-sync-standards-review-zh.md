# WebDAV v3 工程规范审查及修复记录

审查基点为 `2773c2fee01245384f3eafdd8cf0339f2baf7248`。实施规格为 `.scratch/webdav-merge/spec.md`，设计说明为 [WebDAV 合并同步方案](webdav-merge-sync-proposal-zh.md)。两条审查轴分别保留，测试编写不代表测试通过。

## 工程规范审查

| 原发现 | 修复状态 | 验证状态 |
| --- | --- | --- |
| P1 Skills ZIP 忽略隐藏内容，整体替换会丢失本机文件，配对备份同样遗漏 | 已实现共享隐藏内容、本机排除路径保留及完整备份 | 运行证据见统一验证记录 |
| P2 明确允许明文覆盖仍被远端解密提前阻止，损坏产物也无法明确覆盖恢复 | 已实现明确覆盖读取策略及本机已知删除历史保留 | 运行证据见统一验证记录 |
| P2 endpoint 逻辑身份可能包含 URL 凭据，冲突与父引用错误泄露内容 | 已实现身份脱敏并补充父引用错误边界回归 | 运行证据见统一验证记录 |
| P2 排队的手动覆盖操作使用锁前旧连接设置 | 已实现锁内重读设置及恢复后刷新 | 运行证据见统一验证记录 |

## 实现约定

- v3 共享普通隐藏文件和隐藏目录，包括 `.env` 与 `.metadata`。`.git`、`.hg`、`.svn`、`.cache` 作为本机内容保留，正常应用不上传也不删除它们。本机配对备份和持久回滚镜像完整保留这些内容。v2 与 S3 继续使用原有打包规则。
- 覆盖上传先验证版本入口、manifest 及加密策略。可读远端保留其删除历史。明确覆盖无法读取的产物时，仅能保留本机已知基线的删除历史，未知远端删除记录会丢失。缺少密钥时仍需明确的明文覆盖确认。普通同步和下载拒绝降级，错误密钥、不支持的加密版本与无效加密元数据继续拒绝覆盖。
- 本机内容是否变化按 schema、实体与文件比较，删除历史仍完整参与远端版本、基线与目标比较，避免删除后的无变化重试重复备份或落地 Skills。

## 实际验证

首次 `cargo test --lib v3_first_sync_preserves_hidden_skills_files_and_local_history` 在依赖编译阶段因 Windows 页面文件不足失败，未进入测试。已改用 `--jobs 1` 重试，尚未获得行为结果。所有 Rust 验证使用临时 `CC_SWITCH_TEST_HOME`，本地 HTTP 夹具仅绑定 `127.0.0.1:0`，未连接真实 WebDAV 或访问用户配置。
# 当前验证限制

2026-12-24 隐藏文件回归已写入并提交。完整 `lib test` 仍在编译阶段遭遇 Windows 内存限制，未运行到行为断言。已分别尝试单任务编译、仅主包关闭 debug 与 incremental、仅主包 codegen units 设为 1，最后一次 rustc 以 `STATUS_STACK_BUFFER_OVERRUN` 退出。按当前协作决定，确定根因的最小实现先落地，随后统一执行源码检查与定向回归。未取得行为 red 或 green，当前通过证据仅为 rustfmt 和差异空白检查。

明确覆盖新增六项回归，覆盖缺密钥确认与基线删除历史、五类产物读取故障、各实体类型删除历史、加密拒绝边界、head 与 manifest 校验、已发布 prepared 事务恢复。离线收敛回归同时检查无变化重试的应用代次与备份列表。以上均已实现，行为结果由统一验证记录补记，不以测试编写或编译失败作为通过证据。

## 最终 Standards 轴独立审查

本轮于 2026-12-24 使用 fresh context 执行 `mattpocock-skills:code-review` 的 Standards 轴。Spec 轴由独立报告保留，本轮仅将 `.scratch/webdav-merge/spec.md` 用作背景。审查范围采用 `git diff --merge-base 2773c2fee01245384f3eafdd8cf0339f2baf7248`，同时列出 `git log 2773c2fee01245384f3eafdd8cf0339f2baf7248..HEAD --oneline` 及 `git ls-files --others --exclude-standard`。已确认基点有效，差异非空。

首轮完整生产代码覆盖至 `a4b9d26e03aeb4058dbc94e2a3aac5b9227c1ee3`，包括同步模型、WebDAV 条件提交、v2 暂存读取、数据库与 Skills 恢复、派生配置清理、自动导入入口及 React 同步与冲突入口。审查期间新增的 `provider/deleted_additive.rs` 已纳入，当前已提交。最终修复复核覆盖至 `f591078c08f0444a096c122ea4988e656d4684ab`，重新检查了两者之间的 Prompt 并发修复、db-v6 兼容出口、自动导入删除保护、损坏 baseline 恢复及 Windows HTTP 夹具修正。用户既有 `.archify/`、`.ua/`、诊断产物及 `.worktrees/` 不属于本轮范围。收尾重新读取 HEAD、`git diff HEAD -- src src-tauri tests` 和新增源码清单，确认生产版本及工作区范围，未发现额外生产代码或未跟踪源码。

规范依据来自 `CONTRIBUTING.md` 和 `C:/Users/25433/.codex/AGENTS.md`。可由 Prettier、TypeScript、Knip、rustfmt、Clippy 或既有一致性测试直接检查的项目未重复作为人工发现。统一检查的实际结果见 [验证记录](webdav-merge-sync-validation-zh.md)。本轮只读生产代码，未运行构建、Rust 测试、真实 WebDAV 或双设备验证，未访问用户配置。

### 文档标准及处理结果

| 依据 | 人工核查及结果 |
| --- | --- |
| `CONTRIBUTING.md:394` 的 SSOT 与 `:395` 的设备级设置约定 | 共享表使用显式列清单与设置白名单。供应商账号绑定及管理标记、MCP 工作目录、选择和启用列在落地时保留本机值。 |
| `CONTRIBUTING.md:396` 的两种写入模式与 `:397` 的原子写入约定 | 切换式供应商清理复用 `AppWrite` 和已有 patch。共存式供应商复用各应用已有提交入口。Skills 保留准备、重命名及回滚目录。普通 Prompt 的检查与清空已纳入共同操作锁，修复证据见下文。 |
| `CONTRIBUTING.md:398` 的并发安全约定 | 主库变更使用连接 Mutex，远端合并与恢复入口使用共同同步锁。Prompt 删除清理、用户启用、编辑、读取回填与同步投影已共用对应锁，静态调用链未见新增递归加锁或反向等待路径。 |
| `CONTRIBUTING.md:399` 的分层约定及命令规范 | 网络和同步事务主体留在 Services。命令层处理请求、锁和结果投影，新命令已注册并有 `src/lib/api/settings.ts` 封装。 |
| `CONTRIBUTING.md:471` 的数据库版本约定 | 本地任务已明确授权完成持久事务及备份恢复。31→32 是新增同步状态表所需的内部迁移。本任务不创建外部 PR，未将面向非协作者外部 PR 的身份限制视作本地实现阻断。旧库恢复通过暂存、迁移和清除旧 pending 数据后接入。 |
| `CONTRIBUTING.md:523`、`:525` 的八语言和 `t()` 约定 | 新界面按钮、说明、冲突选择与提示均通过 `t()`，八份语言文件均有对应修改。key 集合与格式由统一工具检查负责。 |
| 用户 `AGENTS.md` 的按影响范围验证约定 | 对本轮静态审查、已有验证证据和未执行项目分别记载。行为通过状态以统一验证记录为准。 |

### 最终发现及修复跟踪

本轮未发现可单独确认的文档硬规则违规。以下为工程判断发现的并发一致性缺陷，文档没有规定具体使用哪一种 Prompt 锁。

**S-F1，P2，普通 Prompt 的删除清理可能清空刚启用的正文。** 相关约定为 `CONTRIBUTING.md:397` 的原子写入和 `:398` 的并发安全。发现时的代码位于 `src-tauri/src/services/prompt.rs:81`，普通应用只有 Mcode 持有文件锁，其他应用的数据库重查、正文比较和清空之间没有与用户启用动作共用的锁。

```rust
let _guard = (*app == AppType::Mcode)
    .then(|| crate::sync_utils::lock_file_operation(&MCODE_PROMPT_LOCK));
let prompts = state.db.get_prompts(app)?;
// ...
match std::fs::read_to_string(&path) {
    Ok(content) if content == previous.content => write_text_file(&path, ""),
```

触发顺序为远端删除当前 Prompt，清理线程读到旧正文，用户通过 `enable_prompt` 或启用态 `upsert_prompt` 写入新正文，随后清理线程执行清空。`src-tauri/src/commands/prompt.rs:34` 和 `:54` 直接调用服务，未持有同步锁。发现时普通 `enable_prompt` 在写文件后保存新启用行，因此新行仍启用而正文可能为空。Pi 已通过 `PiAgentsFileGuard` 协调。单次原子替换不能串行化完整的检查及写入过程。

该发现已立即提交主任务。首轮建议让普通 Prompt 的变更、读取回填与同步投影共用操作锁，并在锁内完成数据库重查和文件检查写入。上述触发顺序和代码片段保留为修复前证据。最终修复后的静态复核结果见下文，本代理未运行并发用例。

### 最终修复静态复核

`c2e196af8` 实现最终审查修复，`f591078c08f0444a096c122ea4988e656d4684ab` 完成合并。S-F1 已按静态证据关闭。`src-tauri/src/services/prompt.rs:494` 新增普通 Prompt 共用的 `PROMPT_OPERATION_LOCK`，`:504` 的 `lock_prompt_operations` 为 Mcode 返回既有 `MCODE_PROMPT_LOCK`。Pi 继续使用 `PiAgentsFileGuard`。

`remove_deleted_projection` 在读取数据库、比较文件与清空之前持锁，普通 `enable_prompt` 和 `upsert_prompt` 在读取选择、保存和写入正文期间持同一把锁。因此清理与用户写入无法再按 S-F1 的顺序交错。`get_prompts` 在同步锁可用时才回填文件，锁内使用不重复加锁的 `read_prompt_file_content`。`delete_prompt` 锁内直接读取 DAO，投影入口持锁后调用 `sync_to_live_locked`，均避开公开入口重入锁。

| 调用链 | 静态核查结果 |
| --- | --- |
| `commands/prompt.rs:23`、`:34`、`:44`、`:54`、`:63`、`:69` | 命令直接进入服务，服务自行持有普通 Prompt、Mcode 或 Pi 对应锁。显式导入先读取文件，再由 `upsert_prompt` 持锁保存未启用条目，没有跨调用保留文件锁。 |
| `deeplink/prompt.rs:75`、`:79` 和 `services/profile.rs:462`、`:486`、`:498` | 服务调用按顺序返回，各 DAO 调用返回时已释放数据库连接锁。未见调用方持有数据库连接锁后进入 Prompt 服务，也未见跨两个服务调用保留 Prompt 锁。 |
| `commands/settings.rs:80`、`:97` | 设置保存完成后执行 Prompt 重投影。两个投影入口均在持锁后调用内部函数，避免嵌套进入再次加锁的公开函数。 |
| `services/sync_projection.rs:142`、`:173`、`:211` | 同步恢复先持同步锁，再逐项调用清理及投影。`get_prompts` 仅尝试取得同步锁，失败后只读数据库。持 Prompt 锁的生产路径不等待同步锁，未见相反锁顺序。 |
| `services/prompt.rs:533`、`:553` 和 `mcode_config.rs:36` | Mcode 编辑及启用在公开入口分流后直接持既有 Mcode 锁，清理、回填和投影也使用该锁。`write_and_commit` 执行文件快照及 DAO 回调，内部不重新取得 Prompt 锁。 |
| `services/prompt.rs:62`、`:415`、`:630`、`:648`、`:700`、`:732` | Pi 的清理、首次导入、读取、编辑、启用和删除均使用 `PiAgentsFileGuard`。首次导入将 guard 保留到 DAO 保存结束，没有同时持普通 Prompt 锁。 |
| `lib.rs:1202` 和 `services/prompt.rs:410` | 首次启动导入在对应文件锁内检查已有条目并读取文件，DAO 保存事务再次检查已有行及删除保护，未见通过旧文件重新导入已删除条目的缺口。 |

其余最终修复也已按工程规范复核。`database/backup.rs:236` 仅在同步出口的内存快照中删除 `webdav_sync_state` 并将 `user_version` 设为 `DB_COMPAT_SCHEMA_VERSION = 31`，正常数据库和全量备份仍保留 schema 32。`database/dao/mcp.rs:212` 与 `database/dao/prompts.rs:71` 在各自保存事务内重查删除保护，显式导入保持原入口。`services/webdav_merge.rs:1650` 对损坏 baseline 保留 head 并丢弃无效基线，对未知 pending 阶段或损坏 pending 继续报错，未见因恢复分支绕过待办事务校验的新增路径。

`535da544a` 为 Windows 测试服务器接受的 socket 恢复阻塞读取，避免继承 listener 非阻塞状态影响测试夹具。该修正没有改变生产 HTTP 行为。新增回归代码已经静态阅读，测试是否通过以 [统一验证记录](webdav-merge-sync-validation-zh.md) 为准。本代理未运行构建或行为测试，没有将测试存在本身记为通过证据。

### Smell baseline 判断

以下均为判断建议，仓库规则优先。本轮未将缺少具体影响的架构偏好计为问题。

| Smell | 判断结果 |
| --- | --- |
| Mysterious Name | 同步状态、提交阶段和清理入口的名称能对应行为，无新增实质发现。 |
| Duplicated Code | 供应商、MCP、Prompt、Skill 的删除处理复用各自已有业务入口。实体和文件合并的相似分支具有不同原子比较语义，未要求合并为通用抽象。 |
| Feature Envy | 对数据库表和本机投影的访问承担本次事务协调职责，无新增实质发现。 |
| Data Clumps | 文档、快照、待办事务和 Skills 目录归属已有对应类型，无新增实质发现。 |
| Primitive Obsession | JSON 字段与持久阶段字符串有验证及未知值拒绝边界，未发现由当前表示法导致的具体错误。 |
| Repeated Switches | 应用分派复用项目的 `AppType` 及工具专属操作，未发现同一规则的矛盾映射。 |
| Shotgun Surgery | 跨应用的删除保护由共同 DAO 保存策略协调，多个入口的修改属于该同一业务行为。 |
| Divergent Change | 同步模型、HTTP 提交和投影职责分别成模块，未发现无关主题混入。 |
| Speculative Generality | 未发现为本次范围外需求添加的扩展接口。 |
| Message Chains | 未发现调用者必须依赖多级内部对象结构的新增长导航。 |
| Middle Man | 公共同步入口和应用包装函数提供模式、锁或校验边界，未发现应直接删除的纯转发层。 |
| Refused Bequest | 新增代码没有通过继承或实现后忽略大部分契约的情况。 |

本轮对报告执行 `git diff --check`，检查通过，方案和统一验证记录的相对链接目标存在。初轮四项及历史验证限制保留上述记录。最终 Standards 轴共提出 1 项 P2 并发一致性发现，修复已静态确认闭合，没有遗留实质问题。最终增量未新增独立 smell 问题。静态复核结论不代表实际行为测试通过，最终运行结果以统一验证记录为准。

### 完整恢复修复追加复核

统一行为验证随后发现完整恢复遇到 BLOB 值的真实回归。本次于 2026-12-24 追加静态审查 `f591078c08f0444a096c122ea4988e656d4684ab..20ac553ae2470bfc2614b111b8d01f697508a4c3` 的全部生产与测试增量。唯一生产修改位于 `services/webdav_merge.rs`，另有完整恢复回归和三项测试夹具修正。仍沿用上述工程规范依据，仅给出 Standards 轴结论，保留前轮记录及验证限制。

`cleanup_identities_from_connection` 从 `providers`、`mcp_servers`、`prompts`、`skills` 四张清理表读取身份列，复用既有 `TABLES.key` 和 `row_key` 生成相同身份。SQL 表名及列名来自模块内固定定义。保留行无需经过共享 JSON 文档的正文解析，因此其中的 BLOB 或非 JSON 文本不再因清理比较而阻断完整恢复。普通 WebDAV 合并仍向 `collect_projection_cleanup` 传入已验证的实体映射，未扩展共享数据允许的值类型。

数据库准备、行读取、身份转换和清理对象读取继续通过 `?` 传播错误。真正被删除的行仍使用原有 `mcp_server_from_connection`、`installed_skill_from_connection`、`provider_from_connection` 和 `prompt_from_connection` 读取旧对象，保留应用、启用状态、`was_current` 及 Skills 来源哈希等原清理信息。该修复没有承诺接受无法由 typed DAO 读取的已删除旧行。`prepare_database_restore` 继续把本机已有清理意图与新差集合并写入暂存库，随后由原恢复流程替换主库，未发现吞掉清理错误、丢弃已有清理意图或跳过替换前准备的新路径。

| 测试增量 | 静态核查结果 |
| --- | --- |
| `full_restore_keeps_raw_values_and_queues_only_deleted_objects` | 分别写入 SQLite BLOB 和非 JSON 文本，通过完整 SQL 导出及导入恢复，按 SQLite 原始值类型比较恢复结果，同时断言已删除 Prompt 消失且仅生成该条目的清理意图。测试先释放连接锁再读取清理队列，未见递归锁等待。 |
| `sync_sql_keeps_schema_31_compatibility_without_downgrading_full_backups` | 显式把内存源库设为 schema 32 并断言该前置条件，避免内存夹具的默认版本使兼容性断言失去针对性。 |
| `startup_native_imports_respect_deleted_mcp_and_prompt_after_cleanup_ack` | 显式停用待删除 Prompt 并断言状态，使遗留未管理正文与清理完成后的启动导入保护场景一致。没有删除原有清理确认、数据库为空及正文保留断言。 |
| `interrupted_artifact_upload_keeps_the_published_snapshot_unchanged` | 故障注入增加 HTTP 方法条件，明确命中 `PUT`。新增断言确认实际失败请求属于本次 prepared 事务的 `skills.zip`，并确认事务尚未提交远端，随后撤销故障继续原恢复断言。 |

本次修改集中在完整恢复所需的身份比较及相关夹具，复用原有清理分派和 typed DAO，未新增实质 smell 或文档硬规则违规，也未发现新增工程判断缺陷。S-F1 的静态关闭结论保持。收尾检查生产 HEAD、工作区生产差异及未跟踪源码，未发现范围外生产增量。报告差异空白与相对链接检查通过。本代理没有运行构建或行为测试，新增源码的实际行为门禁由统一验证执行，结果仍以 [验证记录](webdav-merge-sync-validation-zh.md) 为准。
