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

完整生产代码覆盖至 `a4b9d26e03aeb4058dbc94e2a3aac5b9227c1ee3`，包括同步模型、WebDAV 条件提交、v2 暂存读取、数据库与 Skills 恢复、派生配置清理、自动导入入口及 React 同步与冲突入口。审查期间新增的 `provider/deleted_additive.rs` 已纳入，当前已提交。用户既有 `.archify/`、`.ua/`、诊断产物及 `.worktrees/` 不属于本轮范围。收尾重新读取 HEAD、`git diff HEAD -- src src-tauri tests` 和新增源码清单，确认该提交为最终生产版本，工作区无额外生产代码或未跟踪源码。

规范依据来自 `CONTRIBUTING.md` 和 `C:/Users/25433/.codex/AGENTS.md`。可由 Prettier、TypeScript、Knip、rustfmt、Clippy 或既有一致性测试直接检查的项目未重复作为人工发现。统一检查的实际结果见 [验证记录](webdav-merge-sync-validation-zh.md)。本轮只读生产代码，未运行构建、Rust 测试、真实 WebDAV 或双设备验证，未访问用户配置。

### 文档标准及处理结果

| 依据 | 人工核查及结果 |
| --- | --- |
| `CONTRIBUTING.md:394` 的 SSOT 与 `:395` 的设备级设置约定 | 共享表使用显式列清单与设置白名单。供应商账号绑定及管理标记、MCP 工作目录、选择和启用列在落地时保留本机值。 |
| `CONTRIBUTING.md:396` 的两种写入模式与 `:397` 的原子写入约定 | 切换式供应商清理复用 `AppWrite` 和已有 patch。共存式供应商复用各应用已有提交入口。Skills 保留准备、重命名及回滚目录。普通 Prompt 的检查与清空存在下面的并发问题。 |
| `CONTRIBUTING.md:398` 的并发安全约定 | 主库变更使用连接 Mutex，远端合并与恢复入口使用共同同步锁。新发现的 Prompt 清理与用户启用之间仍需补齐一致的应用锁。 |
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

该发现已立即提交主任务。建议让普通 Prompt 的变更、读取回填与同步投影共用应用锁，并在锁内完成数据库重查和文件检查写入。当前证据来自代码路径，本轮未运行并发用例。修复及最终复核状态将在收尾补记。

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

本轮对报告执行 `git diff --check`，检查通过，方案和统一验证记录的相对链接目标存在。初轮四项保留上述修复记录。本轮新增 1 项 P2 并发一致性发现，修复尚待最终代码复核，未新增独立 smell 问题。
