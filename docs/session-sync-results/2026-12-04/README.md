# 2026-12-04

两台独立机器的六次续接，结果均为 6/6。Codex 使用真实模型；Claude 使用模拟模型。

| 数据 | 内容 |
| --- | --- |
| `codex-webdav.json` | 最终 WebDAV 六次续接，每轮检查当轮工具调用、随机标记和 Python 测试 |
| `codex-s3.json` | 最终 S3 六次续接，同样检查 |
| `codex-webdav-during-regression.json` | 较早的完整六次续接，保留并行回归测试时的较慢结果；工具数为累计值 |
| `codex-s3-first-run.json` | 较早的完整六次续接；工具数为累计值 |
| `claude-webdav-mock.json` | 原生 Claude 六次续接，仅模拟模型文本验证 |
| `failures-webdav.json` / `failures-s3.json` | 每种存储十二项故障、并发和容量检查 |
| `automatic.json` | 两个实际 60 秒自动上传周期，包括子代理单独变化 |

服务耗时包含加密和传输，单位 ms；内存单位 bytes，包含测试进程开销。独立部署的 rclone 服务不代表各家商业云服务。详细环境、步骤和未测范围见 [实测说明](../../session-sync-testing.md)。
