# 按供应商隔离的本地路由

[English](./local-relay.md)

## 功能作用

侧栏的独立“本地路由”页面允许其他兼容 API 的 AI 客户端通过 CC Switch 使用已配置的供应商。它复用现有 Rust 代理监听器，不需要另开服务进程。

每个供应商独立配置上游接口、可用模型、本地密钥、客户端请求头预设及追加提示词。保存时仅更新 `meta.localRelay`，不修改供应商原有 API 设置、端点成员关系或客户端的 live 配置文件。

## 使用方法

1. 先在对应应用的供应商列表添加供应商，再打开侧栏的“本地路由”，选择所属应用和供应商。
2. 开启本地中转，填写需要使用的 Chat Completions、Responses、Anthropic Messages 上游 Base URL；支持根地址、带版本的网关地址或完整 API 端点。
3. 填写共享上游 API Key；某个协议使用不同密钥时，展开该协议的独立密钥设置。
4. 点击“发现模型”后勾选允许本地访问的模型，也可以手动添加模型 ID、发送测试请求。发现模型使用带认证的上游 `/models` 接口，列表中出现不代表一定有推理调用权限。
5. 按需选择客户端请求头兼容预设，填写需要追加的系统提示词。
6. 点击“保存路由配置”，或点击“启动本地中转”自动先保存再启动。把页面生成的 Base URL、**本地** API Key 和已选模型 ID 填到其他客户端，保持 CC Switch 运行。

切换供应商或所属应用会分别保留未保存草稿；离开页面时，沿用现有的未保存编辑确认。

![本地路由渲染预览，全部为测试数据](./images/local-relay.png)

## 接入接口

Cherry Studio 等客户端使用现有代理端口的标准接入地址：

```text
http://127.0.0.1:15721/v1
```

`15721` 是默认端口。实际连接请复制界面生成的地址，无需手动拼接标识。支持 IPv6 回环地址。

| 方法 | 相对端点 | 作用 |
| --- | --- | --- |
| GET | `/models` | 仅列出已选择的模型 |
| POST | `/chat/completions` | 转发 Chat Completions |
| POST | `/responses` | 转发 Responses |
| POST | `/messages` | 转发 Anthropic Messages |
| POST | `/messages/count_tokens` | 使用相同提示词追加规则，转发上游 token 计数请求 |

本地路由依据真实连接来源，仅接受本机回环客户端；共享监听器即使另有局域网用途，此路由也保持仅限本机。请求需要携带独立本地密钥（至少 16 个字符），支持 bearer 认证或 `x-api-key`。本地密钥不会转发到上游。

不在所选列表中的模型、仅在其他协议下发现的模型会被拒绝。JSON 和 SSE 响应以流方式传输，不整段缓冲；保留上游状态码、部分响应头和错误响应体。禁用自动重定向，客户端请求仅转发受支持的协议头。

## 客户端请求头预设

标准 API、Claude Code、Claude Desktop 和 ChatGPT 选项设置少量 HTTP 兼容请求头，如 `User-Agent`、`x-app`、`originator`。这些选项不实现相应客户端的认证和会话协议；上游仍须接受所提供的 API Key、协议及模型。

各协议直接转发到各自配置的地址，不自动转换 Chat Completions、Responses 与 Messages，也不增加上游账户权限。

## 固定追加的提示词

留空时保持原样；填写后，在上游请求中追加：

- Chat Completions：追加到最后一条已有的 `system` 或 `developer` 消息；没有时插入首条 `system` 消息。
- Responses：追加到 `instructions`。
- Anthropic Messages：追加到 `system`。

已有字符串与追加内容之间增加一个空行；已有内容块数组保持原有块及其元数据，只在末尾追加文本块。无法保留的指令字段类型返回错误，不丢弃原内容。

路由启用后，同一供应商的普通 CC Switch 代理请求也会在协议转换完成后应用追加内容。处理对象是每次新建的上游请求，不会改写已保存的客户端配置；未经过 CC Switch 的直连请求不受影响。

## 存储与验证

配置保存在供应商可选元数据 `meta.localRelay`，旧供应商无需迁移。密钥沿用现有供应商数据库的存储方式。独立保存命令只更新这一配置块，保留其他已知及未知元数据，并通过数据库更新钩子清除供应商读取缓存。

[英文说明](./local-relay.md#storage-and-testing)列出了类型、格式、国际化、前端构建、组件和 Rust 测试命令。后端测试使用 `CONTRIBUTING.md` 中说明的 `CC_SWITCH_TEST_HOME` 隔离目录。本地路由测试使用本机 HTTP 测试服务和内存数据库，不需要真实 API Key 或付费模型。Linux 与 macOS 的运行行为仍需在对应平台验证。

## Cherry Studio 标准地址

先保存路由配置并启动本地中转。在 Cherry Studio 的 OpenAI 兼容服务中填写页面复制的 Base URL、本地 API Key 和已选择的模型 ID。标准地址按本地密钥选择供应商，每个启用路由须使用不同密钥；重复密钥返回 HTTP 409。原有带应用和供应商标识的专属路径继续可用。Anthropic 服务可使用 http://127.0.0.1:15721，由 SDK 附加 /v1/messages；实际端口以界面为准。
