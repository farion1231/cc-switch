# WebDAV 合并同步验证记录

记录日期为 2026-12-24。前端检查在集成分支 `codex/webdav-merge-sync` 执行，后续收尾仅修改后端和技术文档。所有测试使用本地夹具，未连接真实 WebDAV 或实际双设备。

| 检查                                             | 实际结果                                                | 范围与限制                                             |
| ------------------------------------------------ | ------------------------------------------------------- | ------------------------------------------------------ |
| `pnpm typecheck`                                 | 退出码 0                                                | 前端类型检查                                           |
| `pnpm format:check`                              | 退出码 0                                                | 项目规定的格式检查                                     |
| WebDAV 组件和命令注册定向测试                    | 50 项通过                                               | 同步、冲突选择、失败刷新、警告显示和命令注册           |
| `pnpm test:unit --maxWorkers=1 --minWorkers=1`   | 407 个文件通过，2 个文件失败，共 5855 项通过、29 项失败 | 失败文件经相同命令在固定基点复现，见下文               |
| `pnpm build:renderer`                            | 退出码 0                                                | 保留已有 chunk 大小和浏览器映射数据过期警告            |
| 原始 `pnpm knip`                                 | 退出码 1                                                | 报告保留的未跟踪目录 `.archify/` 与 `.ua/` 中 8 项脚本 |
| 仅在临时配置中排除 `.archify/`、`.ua/` 后的 Knip | 退出码 0                                                | 保持项目配置和这两个目录原样，临时配置不提交           |

两份失败文件使用以下相同命令复查。

```powershell
pnpm test:unit tests/components/AppsPage.installLabels.test.tsx tests/config/ciWorkflow.test.ts --maxWorkers=1 --minWorkers=1
```

| 运行位置                                                         | 实际结果                       |
| ---------------------------------------------------------------- | ------------------------------ |
| 集成工作树                                                       | 29 项失败，14 项通过，退出码 1 |
| 固定基点 `2773c2fee01245384f3eafdd8cf0339f2baf7248` 的隔离工作树 | 29 项失败，14 项通过，退出码 1 |

固定基点工作树复用现有 `node_modules`，未修改应用或 CI 测试逻辑。两边均为 `AppsPage.installLabels.test.tsx` 的 1 项按钮翻译匹配失败，以及 `ciWorkflow.test.ts` 的 28 项 Windows 临时 `outputs` 文件 `ENOENT`。失败内容一致，属于基点在当前环境已存在的问题。完整单元测试仍应按实际退出码记录为失败。

前端定向重跑日志保存在 `.scratch/webdav-merge/frontend-failure-recheck.log`，固定基点日志保存在 `.scratch/webdav-merge/frontend-failure-baseline.log`。这些本机日志不属于交付文件。

后端最终生产版本为 `f591078c08f0444a096c122ea4988e656d4684ab`，其后的独立复核提交仅修改报告。验证使用 Rust 1.95、离线 Cargo、单个构建任务及独立临时 `CC_SWITCH_TEST_HOME`，未修改 `HOME` 或系统内存设置。HTTP 夹具绑定 `127.0.0.1:0`。

| 检查                                                       | 实际结果               | 范围与限制                             |
| ---------------------------------------------------------- | ---------------------- | -------------------------------------- |
| `cargo fmt --check` 审查修复合入轮                         | 退出码 0               | 最终生产版本 `f591078c0`               |
| `cargo clippy --all-targets -- -D warnings` 审查修复合入轮 | 退出码 0，无 warning   | 最终生产版本 `f591078c0`，覆盖全部目标 |
| Rust 行为回归和全量后端测试                                | 正在运行，尚无最终结果 | 后续按实际结果补记                     |

早期 Rust 测试编译曾因 Windows 虚拟内存不足和 `STATUS_STACK_BUFFER_OVERRUN` 失败。成功生成早期测试程序后，WebDAV 定向轮仍出现失败并异常退出。诊断确认 Windows 的 accepted socket 继承非阻塞模式，测试服务器将分包读取中的 `WouldBlock` 当成 EOF。提交 `535da544a` 修正该夹具，最终版本已包含此修正。另一项 MCP 清理测试补足了应用目录前置并增加清理前断言。以上历史失败保留记录，最终行为通过状态以修复后的实际重跑为准。

最终独立 Standards 和 Spec 复核均覆盖生产版本 `f591078c0`，发现项已静态确认闭合。报告分别见 [工程规范审查](webdav-merge-sync-standards-review-zh.md) 和 [规格审查](webdav-merge-sync-spec-review-zh.md)。静态复核不替代行为测试。

工作树清理尚未完成。旧工作树的诊断脚本、退出码、日志及生成 schema 共 9 个文件已归档到 `src-tauri/target/webdav-merge-validation/worktree-archives/cleanup-20261224-171448/`，逐项 SHA256 校验通过，清理前状态与六条 WebDAV 分支引用保存在归档的 `manifest.json`。归档位于忽略目录，不随提交交付。

自动审批拒绝了批量清理脚本及随后针对 `webdav-frontend-baseline/node_modules` 的非递归 `Remove-Item -LiteralPath ... -Force` 请求，返回原因为 `blocked by policy`。两次请求均未执行，已停止删除尝试。五个旧工作树、两个指向主树 `node_modules` 的 junction、最终修复工作树和全部分支引用仍保留。用户的 `.archify/`、`.ua/` 保持原样。

目标 WebDAV 服务兼容性、真实网络中断和实际双设备同步尚未验证。
