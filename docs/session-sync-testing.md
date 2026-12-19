# 会话同步实测

## 2026-12-04 的测试环境

- A：macOS 15.8.1，arm64；B：另一台 Linux x86_64 主机上的 Debian 容器。
- 两端独立运行原生 CLI 和 CC Switch 后端测试程序，各自保存设备 ID、配置、会话文件和来源记录。
- Codex CLI 0.173.0，真实 `gpt-6.2-sol` 模型，经现有 Fluid Gateway 调用。
- 存储：Linux 主机上独立部署的 rclone 1.76.0 WebDAV 和 S3 服务，开启认证。镜像摘要：`sha256:7cbeec24a44f206067597c0368be4de90ae19a64d5113c7d1938bd737a81e466`。
- 连接经过 SSH 转发；这里的结果不能代表 AWS S3、OSS、COS 或某一家 WebDAV 网盘的兼容性与速度。

上传、列表、预览和恢复均调用生产服务函数。每次调用启动新进程，从磁盘重新加载配置及来源记录；没有绕过传输层直接复制会话归档。

## 连续续接

每组先在 A 创建会话，再按 A → B → A → B → A → B → A 续接六次。

真实任务是创建 `total(values)` 和 Python 单元测试，随后每次换设备增加一个边界测试并运行测试。首轮给模型一个随机标记，后续只要求回忆，不再次提供标记。脚本检查回复中的标记、当轮工具调用和测试程序退出状态。项目文件由测试程序另行传递，文件中不得出现标记；会话同步本身不传项目文件。

每轮还检查：云端逻辑会话 ID 不变、父版本指向上一轮、列表只有一个最新版本、重复上传不产生新版本、进程重启后重复恢复仍返回已有本地副本。最终项目的测试从 2 项增加到 8 项。

逐轮数据见 [原始测试记录](https://github.com/JasperRoc/cc-switch/tree/472cb67c0b2bf3db4c8ca0b65ace150ee4c85fcb/docs/session-sync-results/2026-12-04)。`round: 0` 为初始任务，1–6 为续接；耗时单位为毫秒。服务计时包含加密和 HTTP 请求，不包含 CLI 推理及进程启动；`nativeMs` 单独记录原生任务耗时。测试期间有其他编译任务，保留了较慢轮次。

| 最终一组 | 续接成功 | 上传中位数 | 列表中位数 | 恢复中位数 |
| --- | --- | --- | --- | --- |
| Codex / WebDAV | 6/6 | 2,641 ms | 1,685 ms | 894 ms |
| Codex / S3 | 6/6 | 2,553 ms | 1,689 ms | 879 ms |

两种存储各有两组完整六次续接，共 24 次真实任务续接。较早 WebDAV 一组在并行回归测试期间，列表最高为 8,907 ms、上传 6,590 ms、恢复 2,714 ms。样本只反映本次实验，不能据此推算长期成功率。

## 故障、并发和容量

WebDAV、S3 各执行十二项检查：

- 对象 PUT 失败、对象已保存但响应丢失，重启后重试。
- 索引 PUT 失败、索引已保存但响应丢失，重启后重试。
- 断网时列表和恢复报错，恢复网络后重试。
- 新设备使用错误密钥时不能发布索引，其他设备仍可读取。
- 下载正文遭篡改时拒绝恢复，重新下载正常对象后成功。
- Codex、Claude 两端从同一版本并发修改，两个分支均可查看并标记冲突。
- 1、8、32 MiB 构造会话的上传、列表、恢复；列表不请求正文。

故障由回环地址上的代理注入，后面仍是独立存储服务。容量样本用于测传输和资源占用，不是让模型处理 32 MiB 上下文。JSON 中的 `maxRssBytes` 是整个服务测试进程的峰值常驻内存，包含测试运行时。

自动上传另按实际 60 秒周期执行：先发布 Claude 主记录，再只新增子代理记录，第二周期发布新版本。结果见 `automatic.json`。

## 测试发现并修复的问题

1. 没有路径迁移时仍重新序列化工具参数，导致同一会话第二次上传产生不同哈希。身份转换现在保留原参数文本。
2. 自动上传只检查主文件，漏掉子代理独立变化。现在同时检查子代理文件的新增、修改和删除。
3. WebDAV 并发 MKCOL 偶发返回 423，即使目录已存在。现在用 PROPFIND 确认目录存在后继续；不存在仍报错。

## 2026-12-13 补测

- 在 [Windows Server 2025](https://github.com/JasperRoc/cc-switch/actions/runs/49116042221) 和 macOS 上分别运行原生 Codex 0.177.3。每个平台使用两个独立的 `CODEX_HOME` 和项目目录，模型由本机模拟接口提供。恢复后检查会话记录里的项目路径、CLI 实际打开的目录和目标供应商，再确认第二轮请求带有第一轮问答。这个用例在同一台机器上完成加密和恢复，不经过云存储。
- 在 macOS 上用原生 Claude Code 2.1.258 和本机模拟接口复查续接。另用本机模拟 WebDAV 跑两个 60 秒周期，第二轮只增加子代理记录，确认新增了一份加密归档和对应的索引。
- 在模拟 WebDAV 中同时放入可读、格式损坏、旧密钥和读取返回 503 的设备索引。刷新后显示可读会话并提示跳过 3 台设备。所有索引均不可读时返回错误，首次写入仍需通过密钥校验。

原生续接可在仓库根目录运行 `pnpm test:session:codex` 或 `pnpm test:session:claude` 复现。需要在 PATH 中提供相应的原生 CLI 和 Cargo。

## 仍未完成的验证

Claude Code 2.1.258（macOS）和 2.1.335（Linux）已通过六次原生 CLI 续接，但使用模拟模型接口，只验证历史读取和协议。真实 Claude 请求被现有供应商的 HTTP 403 和账号验证限制阻断，没有记作真实任务通过。

Windows 与其他系统之间的跨机续接、商业云存储、真实 Claude 多轮和子代理任务、原生上下文压缩后的连续续接、128 MiB 上限和长期使用尚未实测。这里验证了服务和 CLI，未模拟两端桌面窗口的点击操作。

## 复现

先在两端检出同一提交并构建测试二进制：

```sh
mkdir -p dist
mkdir -p /tmp/cc-switch-session-build
CC_SWITCH_TEST_HOME=/tmp/cc-switch-session-build cargo test \
  --manifest-path src-tauri/Cargo.toml --locked --lib session_sync --no-run
```

Cargo 会输出 `cc_switch_lib-<hash>` 的绝对路径，将其填入配置的 `driver`。配置保存在仓库外，限制为当前用户可读；不要提交凭据。两端需要 Node.js 22+、Codex 0.173.0、Python 3。原生任务只在独立测试工程和测试配置目录中运行。

配置示例：

```json
{
  "backend": "webdav",
  "model": "YOUR_MODEL",
  "handoffs": 6,
  "report": "/tmp/session-results.json",
  "devices": [
    {
      "root": "/tmp/session-device-a",
      "command": ["node", "/checkout/scripts/test-session-sync.mjs", "--worker"],
      "driver": "/checkout/src-tauri/target/debug/deps/cc_switch_lib-HASH",
      "storage": {
        "baseUrl": "https://YOUR_WEBDAV",
        "username": "YOUR_USER",
        "password": "YOUR_PASSWORD",
        "remoteRoot": "session-test",
        "profile": "UNIQUE_RUN_NAME",
        "encryptionKey": "SHARED_TEST_PASSPHRASE"
      },
      "codexConfig": "model_provider=\"test\"\n[model_providers.test]\nname=\"Test\"\nbase_url=\"YOUR_RESPONSES_ENDPOINT\"\nwire_api=\"responses\"\nexperimental_bearer_token=\"YOUR_TOKEN\"\n"
    },
    {
      "root": "/tmp/session-device-b",
      "command": ["ssh", "YOUR_HOST", "node /checkout/scripts/test-session-sync.mjs --worker"],
      "driver": "/checkout/src-tauri/target/debug/deps/cc_switch_lib-HASH",
      "storage": {},
      "codexConfig": ""
    }
  ]
}
```

为 B 填写相同存储位置和密钥及其本机可用的模型配置，两端目录和二进制路径各自独立。S3 使用 `endpoint`、`region`、`bucket`、`accessKeyId`、`secretAccessKey`、`remoteRoot`、`profile`、`encryptionKey` 替换 `storage`。

```sh
pnpm test:session:sync /private/path/config.json
```

故障测试用两个本地隔离设备即可。配置两者连接同一个回环代理地址，并增加 `control: "http://127.0.0.1:29384/__control"` 和独立的 `report` 路径：

```sh
pnpm test:session:proxy 29384 http://127.0.0.1:29381
# 另一终端；29381 上应已有真实 WebDAV/S3 服务。
pnpm test:session:failures /private/path/fault-config.json
```

自动上传检查：先用 worker 的 `init` 和 `fixture`（`provider: "claude"`）创建隔离样本，再向同一 worker 发送 `action: "auto"`、返回的 `session`、`root`、`driver` 和 `backend`。该检查最多等待 145 秒，不缩短生产轮询周期。
