//! 单次进程只接受标准输入中的检索脚本。索引和配置由 CC Switch 维护。

mod args;
mod config_dir;
mod excerpt;
mod output;
mod query;
mod search;
#[cfg(test)]
mod tests;

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::Path;

use output::CliError;

const HELP: &str = include_str!("../../../../docs/agent-skills/cc-switch-sessions/SKILL.md");

pub fn run_sessions_cli<I, S>(args: I, stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let args: Vec<_> = args.into_iter().map(Into::into).collect();
    run_with(
        &args,
        dirs::data_dir().as_deref(),
        io::stdin().lock(),
        stdout,
        stderr,
    )
}

fn run_with(
    args: &[OsString],
    data_dir: Option<&Path>,
    input: impl Read,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> i32 {
    let render = || -> Result<_, CliError> {
        let config = match args {
            [arg] if arg == "--help" => return Ok(HELP.to_owned()),
            [arg] if arg == "--version" => {
                return Ok(format!(
                    "cc-switch-sessions {}\n",
                    env!("CARGO_PKG_VERSION")
                ))
            }
            [] => None,
            [flag, path] if flag == "--config-dir" && Path::new(path).is_absolute() => {
                Some(Path::new(path))
            }
            _ => {
                return Err(CliError::usage(
                    "pipe a script to cc-switch-sessions without a subcommand (see --help)",
                ))
            }
        };
        config_dir::apply(config, data_dir);
        let result = query::run(input)?;
        let json = serde_json::to_string(&result)
            .map_err(|_| CliError::internal("cannot encode the query result"))?;
        Ok(json + "\n")
    };
    match render() {
        Ok(text) => match stdout.write_all(text.as_bytes()) {
            Ok(()) => 0,
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => 0,
            Err(_) => CliError::internal("cannot write the result").write(&mut io::sink(), stderr),
        },
        Err(error) => error.write(stdout, stderr),
    }
}
