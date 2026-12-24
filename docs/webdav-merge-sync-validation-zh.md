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

后端验证覆盖三方合并、本地恢复事务、备份恢复、WebDAV 条件写入和删除后的实际配置清理。最终结果随后端统一检查补充，本文不将尚未执行的测试计为通过。目标 WebDAV 服务兼容性、真实网络中断和实际双设备同步尚未验证。
