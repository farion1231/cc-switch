# 03 命令、自动任务与界面

状态为待实现。规格见 ../spec.md。

负责 services/mod.rs、lib.rs、commands、auto_sync.rs、webdav_auto_sync.rs、settings.rs 必要状态、前端 API/types/组件及八种语言翻译和相关测试。调用 02 指定 v3 公共接口。共享后台服务不依赖 commands，复用/下沉实际配置刷新避免复制。S3 保持行为。普通同步和显式覆盖清晰区分。不要改 01/02 所有权文件。验证 Rust 环境可由独立工作树使用已有工具链，遇编译问题先沟通。
