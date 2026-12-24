# 03 命令、自动任务与界面

状态为已实现，待后端集成验证。规格见 ../spec.md。

负责 services/mod.rs、lib.rs、commands、auto_sync.rs、webdav_auto_sync.rs、settings.rs 必要状态、前端 API/types/组件及八种语言翻译和相关测试。调用 02 指定 v3 公共接口。共享后台服务不依赖 commands，复用/下沉实际配置刷新避免复制。S3 保持行为。普通同步和显式覆盖清晰区分。不要改 01/02 所有权文件。验证 Rust 环境可由独立工作树使用已有工具链，遇编译问题先沟通。

已新增 `webdav_synchronize` 和前端立即同步、逐项冲突选择、内容 token 传回、删除方向提示和八种语言。原上传下载作为覆盖操作接入 v3。WebDAV 自动任务采用启动、恢复前台、60 秒轮询和现有去抖，S3 无新增轮询。应用后服务层复用导入投影并刷新 Providers、Prompt、MCP、Skills、价格和本机缓存。清连接保留未决恢复记录由本地状态模块执行。

已执行 `pnpm typecheck` 和相关组件/命令注册测试，43 项通过，其中新增 2 项从失败到通过。Rust 改动已经 1.94 standalone rustfmt 解析，新增轮询行为用例仍需集成编译和执行。用户说明位于 `docs/webdav-merge-sync-zh.md`，真实 WebDAV 与实际双设备尚未检查。
