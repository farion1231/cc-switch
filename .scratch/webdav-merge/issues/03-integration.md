# 03 命令、自动任务与界面

状态为已完成，已集成并通过本功能验证。规格见 [实施规格](../spec.md)，验证结果与限制见 [统一验证记录](../../../docs/webdav-merge-sync-validation-zh.md)。

负责 services/mod.rs、lib.rs、commands、auto_sync.rs、webdav_auto_sync.rs、settings.rs 必要状态、前端 API/types/组件及八种语言翻译和相关测试。调用 02 指定 v3 公共接口。共享后台服务不依赖 commands，复用/下沉实际配置刷新避免复制。S3 保持行为。普通同步和显式覆盖清晰区分。不要改 01/02 所有权文件。验证 Rust 环境可由独立工作树使用已有工具链，遇编译问题先沟通。

已新增 `webdav_synchronize` 和前端立即同步、逐项冲突选择、内容 token 传回、删除方向提示和八种语言。原上传下载作为覆盖操作接入 v3。WebDAV 自动任务采用启动、恢复前台、60 秒轮询和现有去抖，S3 无新增轮询。应用后服务层复用导入投影并刷新 Providers、Prompt、MCP、Skills、价格和本机缓存。清连接保留未决恢复记录由本地状态模块执行。

集成组件及命令注册测试共 50 项通过，覆盖错误返回后的刷新、覆盖操作遇到恢复冲突时复用逐项选择、投影警告显示，其中失败刷新 3 项从失败到通过。手动覆盖在共享锁内重读连接设置，等待期间清配置的回归已通过最终完整后端测试。本地恢复已经应用但随后联网失败时，调用方比较 `application_generation`，保持原错误并执行实际配置刷新，自动事件也携带 applied。

最终生产源码为 `20ac553ae`，`cargo fmt --check`、严格 Clippy 和完整 Cargo 命令均退出 0，共 6317 项通过，14 项基线 ignored，1 项按回环监听约束人工跳过。新增轮询、连接排队和恢复后刷新用例已由最终后端测试覆盖。早期未取得最终退出结果的 check 会话未计入通过。用户说明位于 [使用说明](../../../docs/webdav-merge-sync-zh.md)，包括 `.db.skills.zip` 配对恢复、旧数据库备份及原始字段值兼容边界。真实 WebDAV 与实际双设备尚未检查。

已接入持久删除清理消费者，覆盖 MCP、Prompt、Skills 及 switch/additive Providers。逐项清理成功后确认，失败保留队列和警告，启动阶段先重试且未完成时暂缓 native 导入。unchanged 同步仍重试遗留任务，现存或重新创建的同 ID 对象不被旧任务删除。MCP 复用原受管 ID 删除接口，Prompt 与 Skills 比较旧内容及完整树 hash 后清理。

启动和被动 list/import 已接原子自动保存 DAO，防止 WebDAV 删除后残留 native 配置或官方账号读取复活对象。显式导入、添加、登录和收录仍可恢复。OMO 随机 UUID 入口被抑制后不设置 current 或写文件。Qoder 的被动 custom/official list 与显式登录、收录、账号选择分开保存，AGY 被动补 native 登录卡尊重删除，必要的显式 fallback 保留。Grok 自动 native 导入不再调用显式 seed 恢复，启动由带删除保护的统一播种处理，显式导入仍可恢复。MCP 按 ID、Prompt 按应用执行持久删除保护，普通 Prompt 变更和清理共用操作锁。入口回归已通过最终完整后端测试。

前端 typecheck、format、50 项定向测试、renderer build 均通过。原始 Knip 仅因保留的 `.archify/`、`.ua/` 报 8 项，临时 ignore 这两目录后退出 0。全量单元测试 409 个文件中 407 通过、2 失败，5884 个用例中 5855 通过、29 失败。主树及隔离固定基点 `2773c2fee01245384f3eafdd8cf0339f2baf7248` 对相同两个文件的定向重跑均 29 failed、14 passed，已证明当前环境基线同样失败，未修改 App 或 CI 无关逻辑。完整前端测试和原始 Knip 的失败按实际退出码保留。后端与前端的准确命令、结果及工作树清理阻断均见统一验证记录。
