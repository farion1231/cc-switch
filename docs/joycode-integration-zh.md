# JoyCode 接入

CC Switch 在应用列表中提供 JoyCode 入口，用来管理 JoyCode 桌面端使用的供应商和模型。这个说明覆盖当前已提供的供应商管理能力；MCP、Skills、提示词、会话与用量会在后续版本中补充。

## 数据位置

- 默认配置目录：`~/.joycode`
- 模型注册表：`~/.joycode/model-providers.json`
- 解析顺序：设置里的 JoyCode 配置目录 → 环境变量 `JOYCODE_HOME` → 默认目录 `~/.joycode`

修改配置目录后，CC Switch 会在新的目录里读写注册表。JoyCode 桌面端、CLI 和 IDE 共用这份配置；卸载桌面端后配置文件仍会保留，所以「配置还在」不等于「桌面端仍已安装」。

## 管理供应商

在侧栏选择 **JoyCode**，点击添加供应商，填写：

- **协议**：OpenAI Responses、OpenAI Chat Completions 或 Anthropic Messages
- **完整请求地址**：需要带路径的完整 HTTP(S) 地址，例如 `https://api.example.com/v1/responses`
- **API Key**
- **模型 ID**：每行填写一个上游模型 ID

同一张卡片的模型共用请求地址、协议和 API Key。保存后，卡片可以「添加到 JoyCode」把模型发布到注册表，也可以编辑或移除。编辑卡片时，已有模型在 JoyCode 中的启用状态、自定义名称和能力配置会保留；移除会撤下这张卡片发布的模型，卡片本身仍保留在 CC Switch。

CC Switch 写入注册表时会保留 JoyCode 原有的其他供应商和模型，以原子替换方式更新文件；无法解析现有注册表、模型 ID 冲突或注册表版本不受支持时会报错并回滚。卡片的模型 ID 和供应商 ID 发布后不再变化，JoyCode 会话里的模型引用保持稳定。

## 原生模型

打开 JoyCode 供应商页时，CC Switch 会读取当前配置目录的注册表，单独列出并非由 CC Switch 卡片的原生自定义模型和预设目录模型，显示所属供应商、协议与启用状态。原生模型只读展示，不复制进数据库；在 JoyCode 里新增、修改或删除后会跟随变化。

每张供应商卡片和每个原生模型都提供连通性检测：只对保存的完整请求地址做 HTTP 可达性探测，不发送模型请求、API Key 或自定义认证头，返回 401 等 HTTP 响应也视为可达。

## 桌面端安装状态

在 macOS 和 Windows 上，CC Switch 通过应用本体判断 JoyCode 桌面端是否已安装；Linux 没有可靠的安装位置检测，退回配置文件判断。未检测到桌面端时，应用页提供官方下载页入口（<https://joycode.jd.com/download/>），不会替用户下载或运行安装器。

## 回退

先在 JoyCode 页面移除已添加的卡片，再切回之前的版本。需要保留已经发布到 JoyCode 的模型时，可以保留注册表里的记录。
