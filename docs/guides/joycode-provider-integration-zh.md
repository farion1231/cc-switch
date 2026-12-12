# JoyCode 供应商接入方案

## 目标

在 CC Switch 的应用列表提供 JoyCode 入口，用户可以保存多家供应商，按需将供应商添加到 JoyCode、编辑或移除，并在 JoyCode 的会话中选择启用的模型。

## 实现

1. 注册前后端应用类型和累加式供应商能力，沿用现有卡片、数据库和应用显示设置。
2. 提供名称、地址、密钥、模型和协议的编辑入口，支持 Responses、OpenAI Chat 和 Anthropic。
3. 适配 JoyCode 的版本 1 模型注册表。使用稳定的供应商和模型标识，以原子写入更新所属记录，保留其他供应商和模型。文件缺失时创建，遇到无法读取的现有配置时返回错误。
4. 注册表位于 JoyCode 配置目录，默认路径为 `~/.joycode/model-providers.json`。模型选择继续由 JoyCode 负责。

## 品牌图标修正方案

JoyCode“关于”窗口的灰色 SVG 缩到侧栏尺寸后与浅灰选中背景接近。改用 JoyCode 启动页和应用清单共用的 `joycode-cli/web-ui/public/icon-128.png`，使用其中的白色品牌标识和深色圆角底。侧栏、页头和应用选择器统一引用 `joycode` 图标键。

验收时比对两份 PNG 的 SHA-256，检查小尺寸下标识与底色的对比，并在重新构建的本地应用中查看选中行和页头。

实测原图、仓库副本和生产构建资源的 SHA-256 一致。macOS 预览窗口截图确认侧栏选中行、页头和应用列表均显示白标深底图标。类型检查及 51 项相关测试通过。

## 验证

### 联通性检测与原生模型反向读取方案

1. 供应商卡片使用保存的完整请求地址，复用 CC Switch 的 HTTP 可达性探测。探测保留路径，不发送模型请求、API Key 或自定义认证头。
2. JoyCode 页自动读取当前目录的注册表，展示原生自定义模型、协议、所属供应商和启用状态。独立模型读取顶层 `models`；预设目录按 `enabled_models` 和 `catalog_models` 匹配。由 CC Switch 已发布的模型继续在原卡片管理。
3. 原生模型的展示和检测直接使用注册表，不向数据库复制密钥或生成第二张可写卡片。按模型解析请求路径，跟随 JoyCode 中的新增、变更和删除。
4. 用临时配置、本机 HTTP 服务和前端测试验证反向读取、启停状态、目录去重、检测地址与凭据隔离。使用独立预览窗口和 CC Switch 数据库读取本机 JoyCode 注册表，核对 DeepSeek 模型实际可见。

实测全量前端 5271 项及 Rust 相关回归 23 项通过，类型检查和 macOS 预览包构建通过。本机 HTTP 服务确认两种入口都保留完整路径且未发送认证头，返回 HTTP 401 时按既有语义判为可达。独立预览窗口在 JoyCode 卡片数量为零时读出 9 个原生模型，已启用的 `DeepSeek-V4.1-Flash-1017` 在实际界面中检测耗时 76 ms。此次检查未发送推理请求。

在隔离目录验证首次添加、多供应商并存、编辑、移除、错误回滚和协议映射。检查前后端能力表一致性、表单提交、类型检查，以及 JoyCode 自身解析器对生成配置的读取结果。

## 使用

在 CC Switch 侧栏选择 **JoyCode → 添加供应商**，填写供应商名称、协议、完整请求地址和 API Key，每行填写一个上游模型 ID。同一张卡片的模型共用请求地址和协议。以 Responses 接口为例，地址可以填 `https://api.example.com/v1/responses`。

将卡片添加到 JoyCode 后，新模型默认启用，可以直接在 JoyCode 会话的模型选择器中选用。编辑卡片时，已有模型在 JoyCode 中的启停状态、自定义名称和能力配置会保留。卡片的“移除”操作会撤下它发布的模型，供应商仍可从 CC Switch 重新添加。

目录按 CC Switch 中的 JoyCode 目录设置、进程环境变量 `JOYCODE_HOME`、默认目录 `~/.joycode` 的顺序解析。注册表采用 JoyCode 的版本 1 格式，通过临时文件原子替换，Unix 上的文件权限为 `0600`。

## 实测结果

- 前端全量 379 个测试文件共 5269 项通过，TypeScript 类型检查和生产构建通过。
- Rust 全目标编译检查通过。应用注册、配置目录、托盘、深链接、前后端一致性及供应商生命周期等相关回归共 184 项通过。
- 在临时目录和内存数据库中跑通仅存卡、发布、编辑、重复上游模型跨供应商并存、移除与删除。模型 ID 冲突和未知注册表版本均返回错误，测试核对了原文件及数据库回滚结果。
- JoyCode 桌面端源码中的注册表解析器接受三种协议的样例。使用实际文件监听器和 Responses 转发服务加载隔离配置，观察到模型数从 0 变为 2，再变为 0。本地模拟上游返回 HTTP 200，收到的请求路径、上游模型 ID 和测试凭据均与卡片一致。
- 本次协议转发联调覆盖本地模拟 Responses 服务，真实供应商对话以及 Chat、Anthropic 转发未做端到端验证。

## 回退

先从 JoyCode 页移除已添加的卡片，再切回主分支。若用户需要保留已经发布的模型，可以保留注册表中的记录。

## 桌面端安装与安装状态

JoyCode 桌面端没有可在终端执行的安装命令，macOS 发布物是内含 `JoyCode.app.zip` 的
`JoyCode Installer.app`，Windows 是 `Setup.exe`。应用页在 JoyCode 未安装时提供「安装」：

1. 从官方发布清单 `latest-darwin-aarch64.json` / `latest-darwin-x86_64.json` /
   `latest-windows-x86_64.json` 读取安装器地址、版本和 SHA-256。
2. 下载到系统下载目录，边下载边上报 `joycode-installer-progress`；完成后校验 SHA-256。
3. macOS 解压到 `~/Library/Caches/cc-switch/joycode-installer/<version>/` 并打开
   `JoyCode Installer.app`；Windows 打开 `Setup.exe`。真正写入 `/Applications` 仍由官方
   安装器完成，因为它还要处理旧版迁移、IDE 保留等只有安装器知道的事情。
4. Linux 没有固定安装位置，也不提供自动安装入口。

安装状态与「已接入」分开判断：

- `connected` 始终看 `~/.joycode/model-providers.json` 是否存在；这个目录同时被 JoyCode
  CLI/IDE 使用，卸载桌面端后文件仍会留下。
- `installed` 在 macOS/Windows 只看 `/Applications/JoyCode.app` 或
  `~/Applications/JoyCode.app` 是否存在；Linux 才退回配置文件判断。因此「配置还在、应用
  已卸载」会进入「未安装」分组，而不是一直显示为已安装。
