# 01 共享数据与本地事务

状态为待实现。规格见 ../spec.md。

负责 database 下新增共享同步模块及必要 schema/backup 变更、services 下纯合并及本地事务模块、archive.rs 必要复用接口和相关测试。设计深模块，业务结构白名单，安全边界校验，本地事务恢复，备份导入元数据处理。不要改 services/mod.rs、lib.rs、commands、auto_sync、前端或 v3 远端模块。尽快将可调用接口写到规格并通知 02。
