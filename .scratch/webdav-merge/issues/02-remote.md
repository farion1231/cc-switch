# 02 WebDAV v3 远端事务

状态为待实现。规格见 ../spec.md。

负责 services/webdav_sync_v3.rs、webdav.rs 条件写入及探测、webdav_sync.rs 只读 v2 暂存迁移和恢复支持及相关协议测试。不得修改 S3 共享常量。与 01 沟通本地事务接口，与 03 沟通公共 API。不要改 services/mod.rs、lib.rs、commands、auto_sync 或前端。
