//! 会话检索 CLI 的入口；全部逻辑在 lib 的 `run_sessions_cli` 里。

fn main() {
    let stdout = std::io::stdout();
    let stderr = std::io::stderr();
    let code = cc_switch_lib::run_sessions_cli(
        std::env::args_os().skip(1),
        &mut stdout.lock(),
        &mut stderr.lock(),
    );
    std::process::exit(code);
}
