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

后端最终生产版本为 `20ac553ae2470bfc2614b111b8d01f697508a4c3`。完整测试启动 HEAD 为 `2aa91f9fc6f4d72a31295fca8388e80769e1050f`，两者差异仅为两份独立审查报告。收尾只修改文档，以下结果适用于交付的生产源码。

后端使用 Rust 1.95 和 `x86_64-pc-windows-msvc`，设置 `CARGO_NET_OFFLINE=true`、`CARGO_BUILD_JOBS=1`、`RUST_BACKTRACE=1`，每轮使用独立临时 `CC_SWITCH_TEST_HOME`。未修改 `HOME` 或系统内存设置。HTTP 夹具绑定 `127.0.0.1:0`，未连接真实 WebDAV 或用户配置。

| 检查                                               | 实际结果                                                | 范围与限制                                               |
| -------------------------------------------------- | ------------------------------------------------------- | -------------------------------------------------------- |
| `cargo fmt --check` 最终轮                         | 退出码 0                                                | 生产源码 `20ac553ae`                                     |
| `cargo clippy --all-targets -- -D warnings` 最终轮 | 退出码 0，无 warning                                    | 生产源码 `20ac553ae`，覆盖全部目标                       |
| 最终五项定向回归                                   | 5 项通过，0 项失败，退出码 0                            | 原四项失败及新增原始值恢复回归，使用下述相同主包构建配置 |
| 最终完整 Cargo 命令的 lib 目标                     | 6063 项通过，0 项失败，14 项 ignored，1 项 filtered out | 14 项为基线忽略，1 项为人工跳过，条件见下文              |
| 同一命令的 integration 目标                        | 254 项通过，0 项失败，0 项 ignored，0 项 filtered out   | 与 lib 使用相同生产源码和参数                            |
| 最终完整 Cargo 命令                                | 退出码 0，共 6317 项通过                                | 完整命令如下，未启用基线 ignored 用例                    |

最终完整命令在 `src-tauri` 目录运行，从 2026-12-24 17:43:54 至 17:57:53，时区为 `+08:00`。

```text
cargo test --jobs 1 --no-fail-fast --config profile.test.package.cc-switch.debug=0 --config profile.test.package.cc-switch.incremental=false --config profile.test.package.cc-switch.codegen-units=16 -- --test-threads=1 --skip proxy::server::tests::wildcard_listener_still_rejects_loopback_dns_rebinding
```

构建配置仅作用于本次主包测试构建，未修改项目配置。通过证据对应上述实际命令。未执行默认编译参数下的裸 `cargo test`。日志与 `.status.json` 位于本机忽略目录 `src-tauri/target/webdav-merge-validation/`，包括 `cargo-test-all-final`、`cargo-test-final-five-regressions`、`cargo-fmt-final-review-repaired` 和 `cargo-clippy-final-review-repaired`。

14 项基线 ignored 涉及真实 WSL2、真实 API key、系统 keychain、真实 S3、真实 session corpus、上游 Skill 下载及手动 benchmark 所需环境。唯一人工 skip 为 `proxy::server::tests::wildcard_listener_still_rejects_loopback_dns_rebinding`，因为其实际绑定 `0.0.0.0:0`，违反用户关于临时测试夹具仅使用回环地址的要求。其余通配地址相关用例仍按正常范围运行。

历史失败和修复保留如下。

| 阶段                                  | 当轮实际结果                                                                          | 修复与最终验证                                                                                                                                        |
| ------------------------------------- | ------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| 早期测试编译                          | Windows 虚拟内存不足或 `STATUS_STACK_BUFFER_OVERRUN`，未进入行为断言                  | 最终使用上述单任务、主包 debug 与 incremental 关闭、codegen units 16 配置成功构建并运行                                                               |
| 早期严格 Clippy                       | 5 项错误，退出码 101                                                                  | 已修正，最终全部目标退出码 0，无 warning                                                                                                              |
| 生产源码 `a4b9d26e0` 的 WebDAV 定向轮 | 86 项匹配测试中出现 12 项 v3 失败，最后一项运行时以 `0xc0000409` 退出，未产生完整总结 | Windows accepted socket 继承非阻塞模式，测试服务器把分包读取中的 `WouldBlock` 当成 EOF。`535da544a` 恢复 accepted socket 的阻塞读取，后续完整回归通过 |
| 早期 MCP 清理定向轮                   | 15 项通过，1 项失败                                                                   | 补足 `.claude`、`.gemini` 目录前置，增加清理前断言，最终完整回归通过                                                                                  |
| 生产源码 `f591078c0` 的相关轮         | 202 项通过，4 项失败，退出码 101                                                      | 四项失败及修复见下文                                                                                                                                  |
| 相同源码的完整 lib 轮                 | 6058 项通过，4 项失败，14 项 ignored，1 项 filtered out，退出码 101                   | 重现同样四项失败，没有新增失败。`20ac553ae` 修复后五项定向和最终完整 Cargo 轮均通过                                                                   |

四项失败包括完整 SQL 备份往返中的 BLOB 被共享 JSON 模型拒绝，以及 schema 32、未启用 Prompt 和上传中断三个夹具的前置或故障注入阶段不准确。`20ac553ae` 将完整恢复的删除清理改为按对象身份差集处理，保留原始 BLOB 与非 JSON 字段值，并新增对应回归。三个夹具分别显式建立 schema 32、未启用模板及仅针对 PUT 的上传失败，保留并加强原业务断言。最终重跑的五项均通过，完整 Cargo 轮也再次覆盖这些用例。

历史中一次诊断启动了不必要的 Cargo 重编，确认进程身份后仅终止本任务创建的进程，记录为人工终止，未计入通过。后端逐轮日志和状态均保留在上述忽略目录，完整记录已归档为 `backend-validation-final.md`，归档前后 SHA256 一致。

最终独立 Standards 和 Spec 复核均覆盖生产版本 `20ac553ae`，发现项已静态确认闭合。报告分别见 [工程规范审查](webdav-merge-sync-standards-review-zh.md) 和 [规格审查](webdav-merge-sync-spec-review-zh.md)。静态复核与运行结果分别记录。

工作树清理尚未完成。旧工作树的诊断脚本、退出码、日志及生成 schema 共 9 个文件已归档到 `src-tauri/target/webdav-merge-validation/worktree-archives/cleanup-20261224-171448/`，逐项 SHA256 校验通过，清理前状态与六条 WebDAV 分支引用保存在归档的 `manifest.json`。归档位于忽略目录，不随提交交付。

自动审批拒绝了批量清理脚本及随后针对 `webdav-frontend-baseline/node_modules` 的非递归 `Remove-Item -LiteralPath ... -Force` 请求，返回原因为 `blocked by policy`。两次请求均未执行，已停止删除尝试。五个旧工作树、两个指向主树 `node_modules` 的 junction、最终修复工作树和全部分支引用仍保留。用户的 `.archify/`、`.ua/` 保持原样。

目标 WebDAV 服务兼容性、真实网络中断和实际双设备同步尚未验证。
