# Windows 验证：工具路径访问失败（#8362）

关联：<https://github.com/farion1231/cc-switch/issues/8362>

本次变更保留文件访问错误，防止把探测失败当作未安装并引导重复安装；同时补充 Windows 进程策略日志。没有修改 MSI 拉起方式，也没有禁用 RedirectionGuard。MSI 是否把策略传给新实例，仍需在 Windows 上验证。

## 记录启动上下文

使用包含本次变更的 Windows 构建，分别记录 MSI 自动拉起、完全退出后从资源管理器手动启动这两条路径。记录系统 build、应用版本和启动时间。

在 PowerShell 中查询原生主进程与 Junction：

```powershell
Get-CimInstance Win32_Process -Filter "Name='cc-switch.exe'" |
  Select-Object ProcessId, ParentProcessId, CreationDate, ExecutablePath
Get-Item -LiteralPath "$env:USERPROFILE\.grok" -Force |
  Select-Object FullName, LinkType, Target
```

应用启动日志新增：

```text
[tool-discovery] pid=... RedirectionGuard enforce=true/false audit=true/false
```

查询策略失败时会记录 Windows 错误，而不会把失败记作 `enforce=false`。这是主进程的策略，不是 WebView2 子进程的策略。

## 路径无法访问

复用原本能够触发问题的 MSI 更新流程。在故障实例退出前保留以下证据：

- `[tool-discovery]` 日志中的工具、PID、访问路径与 OS 错误，例如 448。
- 用 Process Monitor 记录 `cc-switch.exe` / `where.exe` 的进程创建与 `.grok` 路径访问。其他配置目录的 448 只是旁证，要确认 Grok 路径本身的结果。
- 若有 IPC 调试入口，分别记录 `get_tool_versions` 和 `list_tool_installations`，参数均为 `{ "tools": ["grok"] }`，包含请求开始、结束时间及完整返回值。

预期：

- 访问失败不能返回只有 `installs: []` 的无错误安装报告；`error` 应包含路径和原因。
- 版本探测无法确认文件状态时返回 `version: null`、具体 `error`、`installed_but_broken: false`。
- 应用行显示「检测失败」、具体错误和重试入口；不显示安装按钮或安装命令提示。
- 已有的安装状态缓存不能被这次未知结果改写为 false。
- 扫描不完整时，安装、升级、卸载的原生预检也应返回错误，不启动包管理器。

在另一条搜索路径上确实找到可运行工具时，版本探测仍可成功；请同时记录安装报告，避免把部分扫描失败误认为整个工具不可用。

## 恢复与不存在的对照

1. 完全退出故障实例，从资源管理器重新启动相同构建，比较 PID、策略日志及路径访问结果。若更新实例 enforce=true、手动实例 enforce=false，且对应 Junction 访问由失败变为成功，才支持策略继承假设。
2. 在隔离测试安装中临时移开工具入口，确认真实不存在仍显示「未安装」并允许安装；恢复入口后验证短延迟重试、超过 30 秒后的聚焦重查和单工具重试。
3. 保持「应用」页可见验证短延迟重试；它不是全局持续轮询。恢复后安装报告中的旧错误也应清除。切走再返回时，检查失败的路径应重新扫描，其他工具的有效报告应保留。
4. 验证 WSL：Windows 安装扫描错误不应覆盖 WSL 工具的版本结果或阻止 WSL 安装入口。

`cc-switch-cache:installed-apps` 只表达分组状态。true 可能来自安装路径或「已安装但无法运行」，不保证取得了版本号；请用完整 IPC 返回值判定探测是否恢复。

## 发布前确认

- 普通本机工具、真正未安装的工具、多处安装、WSL 工具的原有行为正常。
- 未出现短时间持续重试或无关工具重复扫描。
- 附上 Windows 验证结果后，再决定是否需要另行调整 MSI 的启动方式。
