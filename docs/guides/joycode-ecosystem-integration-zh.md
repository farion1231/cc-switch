# JoyCode 插件、Skill 与 MCP 接入方案

## 目标

在 CC Switch 的插件、Skills、MCP 三个页面加入 JoyCode，沿用现有应用选择、搜索、启停、导入和同步交互。读写目标与 JoyCode 桌面端当前版本一致，不复制凭据到 CC Switch 数据库。

## 实现

1. 打开前后端应用能力表中的 JoyCode MCP、Skills 和插件开关。数据库沿用上游 v31，历史迁移完成后按需给 `mcp_servers` 和 `skills` 添加 `enabled_joycode` 列，初始值为关闭。向上游提交时应向维护者说明这两列的用途，由维护者决定正式迁移版本。
2. MCP 复用 Codex 的 JSON/Toml 转换规则，写入 `$JOYCODE_HOME/config.toml` 的 `[mcp_servers.*]`。支持添加、修改、移除和从 JoyCode 导入，保留文件里的模型、插件及其他配置。
3. Skills 使用 JoyCode 的 `$JOYCODE_HOME/skills` 目录，沿用统一 Skill 仓库和符号链接同步。加入 JoyCode 列后可按技能启停。
4. 插件直接适配 JoyCode 的官方状态文件，已安装信息取自 `plugins/installed_plugins.json` 与插件清单，启用状态取自 `plugins/enabled_plugins.json`，市场目录取自 `plugins/known_marketplaces.json` 和内置 `cli-public-marketplace`。支持查看已安装和发现列表、启停、卸载，以及从本地市场目录安装；不提供 JoyCode 自身没有的远程市场管理入口。
5. 所有 JSON/TOML 原地更新都先读取最新文件，再通过现有原子写入发布。插件卸载只删除该插件自己的缓存目录和登记项，不移动其他插件或市场。

## 验证

使用隔离的 JoyCode 目录验证 MCP 往返和文件保留、Skill 链接同步、插件已安装列表、启停、卸载、本地安装及市场目录解析。补充前端能力表和页面测试，运行类型检查、相关后端测试及预览构建。实际桌面验收只读本机已安装插件和 Skill，写入测试全部使用临时目录。

## 回退

先退出所有 CC Switch 实例，将整个配置目录（默认 `~/.cc-switch`）复制到自己的私有备份目录。进入备份副本，运行 `sqlite3 -readonly cc-switch.db "PRAGMA user_version; PRAGMA quick_check;"`，确认版本号和 `ok`。

- **v31** 可以直接启动使用 v31 的上游版本。上游重新保存 MCP 或 Skill 时可能将该记录的 JoyCode 开关重置为默认值，已有备份可用于恢复。
- **本分支旧预览版写出的 v32** 只比 v31 多出上述两列。确认数据库来自这个预览版、两表均含 `enabled_joycode` 后，在备份副本目录中确认 `joycode-recovery.db` 文件名可用，再执行以下命令。SQLite 的 `.backup` 会将已提交的 WAL 内容一起写入恢复文件。

  ```sh
  sqlite3 -readonly cc-switch.db ".backup 'joycode-recovery.db'"
  sqlite3 joycode-recovery.db "PRAGMA user_version=31; PRAGMA quick_check; PRAGMA user_version;"
  ```

  结果须依次为 `ok` 和 `31`。将应用配置目录中的原 `cc-switch.db` 和同名的 `-wal`、`-shm` 文件（如有）一起移入另一个空目录，再将核验过的恢复文件复制到原 `cc-switch.db` 的位置并启动应用。
- **其他来源的 v32 或更高版本** 使用创建它的版本打开。需要返回 v31 时，从配置目录的 `backups/` 选择迁移前的快照，先在副本上核对 `user_version` 和 `quick_check`，再按上一步的文件替换方式恢复。快照只能恢复到备份时刻，近期变更仍保留在单独备份的原库里。

已同步的 MCP、Skill 链接和插件文件可继续在 JoyCode 原生界面管理。

## 实测结果

- 前端 380 个测试文件共 5277 项通过，TypeScript 类型检查和生产构建通过。
- Rust 全目标编译通过。MCP、Skill、插件、数据库迁移、应用能力及相关公共路径 445 项回归通过，MCP 集成测试 60 项通过。
- 插件隔离测试覆盖本地市场目录解析、安装、启停、更新和卸载，插件缓存目录只在确认位于 JoyCode 市场缓存下时删除。
- 本机 JoyCode 当前有 8 个 MCP 服务器、11 个用户 Skill、2 个已安装插件和 2 个已知市场。预览包已构建，桌面操作授权超时，未完成窗口内点击验收。
