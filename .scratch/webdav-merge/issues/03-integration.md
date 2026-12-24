# 03 命令、自动任务与界面

状态为已实现，待后端集成验证。规格见 ../spec.md。

负责 services/mod.rs、lib.rs、commands、auto_sync.rs、webdav_auto_sync.rs、settings.rs 必要状态、前端 API/types/组件及八种语言翻译和相关测试。调用 02 指定 v3 公共接口。共享后台服务不依赖 commands，复用/下沉实际配置刷新避免复制。S3 保持行为。普通同步和显式覆盖清晰区分。不要改 01/02 所有权文件。验证 Rust 环境可由独立工作树使用已有工具链，遇编译问题先沟通。

已新增 `webdav_synchronize` 和前端立即同步、逐项冲突选择、内容 token 传回、删除方向提示和八种语言。原上传下载作为覆盖操作接入 v3。WebDAV 自动任务采用启动、恢复前台、60 秒轮询和现有去抖，S3 无新增轮询。应用后服务层复用导入投影并刷新 Providers、Prompt、MCP、Skills、价格和本机缓存。清连接保留未决恢复记录由本地状态模块执行。

已执行初版 `pnpm typecheck`。当前集成组件及命令注册测试共 50 项通过，覆盖错误返回后的刷新、覆盖操作遇到恢复冲突时复用逐项选择、投影警告显示，其中失败刷新 3 项从失败到通过。手动覆盖在共享锁内重读连接设置，等待期间清配置的回归仍待 Rust 测试执行。本地恢复已经应用但随后联网失败时，调用方比较 `application_generation`，保持原错误并执行实际配置刷新，自动事件也携带 applied。

Rust 改动已经 1.95 standalone rustfmt 解析，完整后端编译和新增轮询、连接排队用例仍需集成验证。曾运行的 `cargo check --tests` 会话在依赖编译后关闭，未取得最终退出结果，因此不计为通过。待审查修复合入后串行执行 CONTRIBUTING 全部门禁。用户说明位于 `docs/webdav-merge-sync-zh.md`，已补 `.db.skills.zip` 配对恢复和旧数据库备份兼容边界。真实 WebDAV 与实际双设备尚未检查。
