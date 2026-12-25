# 01 共享数据与本地事务

状态为已完成，已集成并通过最终后端验证。规格见 [实施规格](../spec.md)，验证结果与限制见 [统一验证记录](../../../docs/webdav-merge-sync-validation-zh.md)。

负责 database 下新增共享同步模块及必要 schema/backup 变更、services 下纯合并及本地事务模块、archive.rs 必要复用接口和相关测试。设计深模块，业务结构白名单，安全边界校验，本地事务恢复，备份导入元数据处理。不要改 services/mod.rs、lib.rs、commands、auto_sync、前端或 v3 远端模块。尽快将可调用接口写到规格并通知 02。

## 已确定 Rust 合同

全部类型与函数位于 `services::webdav_merge`，均为 `pub(crate)`。

```rust
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct SyncDocument {
  schema_version: u32,
  entities: BTreeMap<String, BTreeMap<String, serde_json::Value>>,
  files: BTreeMap<String, SkillFileMeta>,
  tombstones: BTreeSet<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct SkillFileMeta { sha256: String, mode: u32 }
#[derive(Clone, Debug)]
struct SyncSnapshot { document: SyncDocument, skills_zip: Vec<u8> }
#[derive(Clone, Debug, Serialize, Deserialize)]
struct ResolutionRequest { token: String, choices: BTreeMap<String, String> }
#[derive(Clone, Debug, Serialize)]
struct SyncConflict { id: String, entity: String, field: Option<String>, kind: String }
struct MergeResult { document: SyncDocument, conflicts: Vec<SyncConflict>, token: String }
#[derive(Clone, Debug)]
struct PendingTransaction { id: String, captured: SyncDocument, target: SyncSnapshot, remote_committed: bool }
#[derive(Clone, Debug, Default)]
struct LocalSyncState { baseline: Option<SyncDocument>, head: Option<String>, pending: Option<PendingTransaction> }

fn capture_local(db: &Database) -> Result<SyncSnapshot, AppError>;
fn read_legacy_snapshot(db_sql: &[u8], skills_zip: &[u8]) -> Result<SyncSnapshot, AppError>;
fn validate_snapshot(snapshot: &SyncSnapshot) -> Result<(), AppError>;
fn merge_documents(base: Option<&SyncDocument>, local: &SyncDocument, remote: &SyncDocument, resolution: Option<&ResolutionRequest>) -> Result<MergeResult, AppError>;
fn assemble_snapshot(document: SyncDocument, local: &SyncSnapshot, remote: &SyncSnapshot) -> Result<SyncSnapshot, AppError>;
fn load_state(db: &Database, scope: &str) -> Result<LocalSyncState, AppError>;
fn prepare_transaction(db: &Database, scope: &str, id: &str, captured: &SyncDocument, target: &SyncSnapshot) -> Result<(), AppError>;
fn mark_remote_committed(db: &Database, scope: &str, id: &str) -> Result<(), AppError>;
fn discard_prepared(db: &Database, scope: &str, id: &str) -> Result<(), AppError>;
fn apply_transaction(db: &Database, scope: &str, id: &str, resolution: Option<&ResolutionRequest>) -> Result<MergeResult, AppError>;
fn clear_state(db: &Database, scope: &str) -> Result<(), AppError>;
```

`apply_transaction` 在返回非空 conflicts 时完全保留原状与 pending。成功时 skills 与数据库提交，baseline 记为 target.document，head 为 id，pending 同事务删除。其返回 document 是保留网络期间编辑后的实际本地状态，可能不同于 baseline，需要后续同步提交新增本地编辑。prepared pending 可以 `discard_prepared`，已 remote_committed 不能丢弃，必须 apply 恢复。恢复入口由远端票据读取 pending 并确认头部身份后 mark/apply。baseline 丢失但 head 存在表示恢复后重新接入，远端缺失不能按初次创建覆盖。

清理连接时若有 pending，clear_state 保留私有恢复行并成功，重设同 scope 后先恢复。配对 Skills 备份增强已集成。

## 交付与验证

核心提交为 `d16f89bb4`。后续增强在同分支提交，含同步前数据库备份配套 `.db.skills.zip`、配对恢复的持久日志、启动恢复、备份重命名与删除及保留大小统计、成功应用代数计数、端点冲突身份脱敏。无 sidecar 的旧备份维持数据库恢复行为并保留 Skills。

恢复日志复用本机 `webdav_sync_state`，已在同步 SQL 导出中排除，并在用户恢复后清除 baseline 与 pending、保留当前 head。Skills 两次 rename 间隙只根据持久目录日志恢复，合法空目录不会触发旧内容复活。

最终生产源码为 `20ac553ae`。纯合并、文件验证、本机字段保留、数据库失败回滚、网络中本地编辑、恢复状态、配对备份及中断恢复等 Windows 可运行用例已由最终完整 Cargo 轮覆盖。`cargo fmt --check` 和严格 Clippy 通过，完整 Cargo 命令退出码 0，共 6317 项通过，14 项基线 ignored，1 项按回环监听约束人工跳过。准确命令与适用范围见统一验证记录。

最终修复保留普通隐藏文件及本机排除目录，修正持久目录回滚，保留损坏 baseline 对应的 head 和 pending，并对损坏 pending 继续报错。完整备份恢复仅按四类对象身份差集计算删除清理，BLOB 与非 JSON 原始字段值保持完整。原失败及新增原始值回归共五项已实际重跑通过，相关历史完整保留在验证记录。
