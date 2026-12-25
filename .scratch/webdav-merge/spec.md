# WebDAV 双向合并同步实施规格

基点为 `2773c2fee01245384f3eafdd8cf0339f2baf7248`。集成分支为 `codex/webdav-merge-sync`。详细设计参考 `docs/webdav-merge-sync-proposal-zh.md`。用户授权直接实现，开发期间无需确认。常规设计与测试边界由实现者按本规格决定。

## 必须实现

- 共同基线、本地与远端三方合并。独立实体及独立元数据字段自动合并，关联配置整体比较。甲乙离线分别新增和删除后的结果为共同、甲新、乙新，顺序无关。
- Providers、endpoints、MCP、Prompts、Skills 元数据与文件、skill_repos、Profiles 及明确白名单设置均纳入共享。保留本机路径、端口、当前选择、启用状态、运行数据和连接凭据。采用现有业务身份，端点不用自增 ID。
- 首次接入不从缺失推断删除。持久 tombstone 避免旧设备复活删除。冲突暂停写入，保留双方，提供逐项本地或远端选择。决定绑定比较内容，变化后重新计算。API 及 UI 不泄露配置值或密钥。
- WebDAV v3 独立命名空间。完整不可变产物先上传，再以强 ETag 和 If-Match 或 If-None-Match 发布 head.json。实际验证服务拒绝过期条件和重复创建，不能盲信 ETag。412 有界重读合并。模糊提交通过提交身份恢复，上传一半不改变 head。
- 本地可恢复事务贯穿准备、远端提交、Skills 和数据库应用、基线推进。数据库与基线同一事务。网络中用户编辑必须重新协调，不能丢失。中断恢复幂等。复用既有安全解包、数据库备份及回滚。
- 备份恢复和 SQL 导入必须在同一同步锁内处理同步恢复元数据，避免恢复旧基线或执行旧 pending transaction。恢复后谨慎重新接入，保留备份点，失败不报告成功。
- v2 只读迁移到隔离暂存，保留 v2。S3 路径、协议和覆盖行为保持兼容。WebDAV 普通自动及手动同步统一使用 v3。覆盖上传和覆盖下载必须是明确的恢复操作且使用 v3 完整提交。
- 启动、现有去抖、60 秒轮询、恢复前台触发双向同步。轮询亦扫描 Skills 文件。自身应用抑制重复触发但不丢失用户变更。落地刷新实际配置与相关 UI 查询。
- 不加新依赖，不实现逐行文本合并、CRDT、历史自动清理及 tombstone 回收。

## 公共接口协作约定

- 对外服务放在 `services/webdav_sync_v3.rs`，公开 `synchronize(db, settings, resolution: Option<ResolutionRequest>) -> Result<Value, AppError>`，调用方持有共享同步锁。
- `ResolutionRequest` 序列化形式为 `{ token: string, choices: { [conflictId]: "local" | "remote" } }`。
- 成功返回 `{ status: "synced" | "unchanged", ... }`。冲突返回 `{ status: "conflicts", token: string, conflicts: [{ id: string, entity: string, field?: string, kind: string }] }`，不得返回配置正文。合法旧决定若已失效应返回新冲突，不能强制使用旧决定。
- 额外 `overwrite_upload(db, settings, allow_plaintext_overwrite)`、`overwrite_download(db, settings)`、`fetch_remote_info(settings)`、`check_connection(settings)` 提供同类接口。覆盖下载优先 v3、必要时明确 v2 恢复。
- 本地模型、合并及事务接口由票据 01 实现者设计，尽快写入本文件后通知票据 02 实现者。票据 02 负责将 API 接入远端提交状态机。
- 票据 03 负责服务模块注册、命令、后台任务、前端及翻译。票据 01/02 不改这些文件，避免冲突。共享代码变动须通知彼此。

## 最小验证集合

纯合并公开边界覆盖双端示例及反序、独立字段、原子配置、同字段、删除编辑、首次接入、tombstone、无变化。数据库与 Skills 边界覆盖本机字段、外键、失败回滚、崩溃恢复及备份恢复。HTTP 边界使用 127.0.0.1:0 验证 CAS 竞争、弱 ETag、忽略条件、半上传及响应丢失。组件验证同步、冲突选择和刷新。集成时执行 CONTRIBUTING.md 门禁，实际不可执行项必须明确记录原因。

## 工作票据

1. `issues/01-local.md` 负责共享文档、合并及本地事务和备份集成。
2. `issues/02-remote.md` 负责 WebDAV v3 和远端事务，依赖 01 接口，允许并行探索和运输层实现。
3. `issues/03-integration.md` 负责前后端入口及自动任务，依赖 02 公共接口，允许并行实现。
4. 集成后进行规范与规格双轴审查，修复并执行验证，合并到同一集成分支，保留本地提交，不推送。
