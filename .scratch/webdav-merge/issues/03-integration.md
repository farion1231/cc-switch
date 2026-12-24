# 03 命令、自动任务与界面

状态为已实现，待后端集成验证。规格见 ../spec.md。

负责 services/mod.rs、lib.rs、commands、auto_sync.rs、webdav_auto_sync.rs、settings.rs 必要状态、前端 API/types/组件及八种语言翻译和相关测试。调用 02 指定 v3 公共接口。共享后台服务不依赖 commands，复用/下沉实际配置刷新避免复制。S3 保持行为。普通同步和显式覆盖清晰区分。不要改 01/02 所有权文件。验证 Rust 环境可由独立工作树使用已有工具链，遇编译问题先沟通。

已新增 `webdav_synchronize` 和前端立即同步、逐项冲突选择、内容 token 传回、删除方向提示和八种语言。原上传下载作为覆盖操作接入 v3。WebDAV 自动任务采用启动、恢复前台、60 秒轮询和现有去抖，S3 无新增轮询。应用后服务层复用导入投影并刷新 Providers、Prompt、MCP、Skills、价格和本机缓存。清连接保留未决恢复记录由本地状态模块执行。

已执行初版 `pnpm typecheck`。当前集成组件及命令注册测试共 50 项通过，覆盖错误返回后的刷新、覆盖操作遇到恢复冲突时复用逐项选择、投影警告显示，其中失败刷新 3 项从失败到通过。手动覆盖在共享锁内重读连接设置，等待期间清配置的回归仍待 Rust 测试执行。本地恢复已经应用但随后联网失败时，调用方比较 `application_generation`，保持原错误并执行实际配置刷新，自动事件也携带 applied。

Rust 改动已经 1.95 standalone rustfmt 解析，完整后端编译和新增轮询、连接排队用例仍需集成验证。曾运行的 `cargo check --tests` 会话在依赖编译后关闭，未取得最终退出结果，因此不计为通过。待审查修复合入后串行执行 CONTRIBUTING 全部门禁。用户说明位于 `docs/webdav-merge-sync-zh.md`，已补 `.db.skills.zip` 配对恢复和旧数据库备份兼容边界。真实 WebDAV 与实际双设备尚未检查。

已接入持久删除清理消费者，覆盖 MCP、Prompt、Skills 及 switch/additive Providers。逐项清理成功后确认，失败保留队列和警告，启动阶段先重试且未完成时暂缓 native 导入。unchanged 同步仍重试遗留任务，现存或重新创建的同 ID 对象不被旧任务删除。MCP 复用原受管 ID 删除接口，Prompt 与 Skills 比较旧内容及完整树 hash 后清理。

启动和被动 list/import 已接原子自动保存 DAO，防止 WebDAV 删除后残留 native 配置或官方账号读取复活对象。显式导入、添加、登录和收录仍可恢复。OMO 随机 UUID 入口被抑制后不设置 current 或写文件。Qoder 的被动 custom/official list 与显式登录、收录、账号选择分开保存，AGY 被动补 native 登录卡尊重删除，必要的显式 fallback 保留。Grok 自动 native 导入不再调用显式 seed 恢复，启动由带删除保护的统一播种处理，显式导入仍可恢复。新增 7 项真实入口回归，尚待统一后端验证执行。

前端 typecheck、format、50 项定向测试、renderer build 均通过。原始 Knip 仅因保留的 `.archify/`、`.ua/` 报 8 项，临时 ignore 这两目录后退出 0。全量单元测试 409 个文件中 407 通过、2 失败，5884 个用例中 5855 通过、29 失败。主树及隔离固定基点 `2773c2fee01245384f3eafdd8cf0339f2baf7248` 对相同两个文件的定向重跑均 29 failed、14 passed，已证明当前环境基线同样失败，未修改 App 或 CI 无关逻辑。独立记录位于 `docs/webdav-merge-sync-validation-zh.md`。重型前端已结束，构建槽正式交给后端统一验证。
