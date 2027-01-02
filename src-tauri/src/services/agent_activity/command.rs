//! 判断一条 shell 命令是不是 git 提交、构建或测试。
//!
//! 只回答「是不是」，命令原文不离开这里。先按引号、连接符和 heredoc 把命令切成一段段
//! 简单命令，再看每段的程序名和子命令，所以提交说明、echo 或 heredoc 正文里提到的
//! `cargo test` 不算。

/// `bash -c "…"`、`npx …` 等包装最多拆这么多层。
const MAX_DEPTH: u8 = 4;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct CommandTraits {
    pub git_commit: bool,
    /// 构建、测试、类型检查。代码风格检查和格式化不算。
    pub build_test: bool,
}

pub(super) fn classify(command: &str) -> CommandTraits {
    let mut traits = CommandTraits::default();
    classify_script(command, 0, &mut traits);
    traits
}

fn classify_script(script: &str, depth: u8, traits: &mut CommandTraits) {
    if depth > MAX_DEPTH {
        return;
    }
    for words in split_commands(script) {
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        classify_words(&words, depth, traits);
    }
}

fn classify_words(words: &[&str], depth: u8, traits: &mut CommandTraits) {
    let words = strip_prefixes(words);
    let Some((program, args)) = words.split_first() else {
        return;
    };
    if depth > MAX_DEPTH
        || args
            .iter()
            .any(|arg| matches!(*arg, "--help" | "--version" | "--dry-run"))
    {
        return;
    }
    let program = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let program = program
        .strip_suffix(".exe")
        .or_else(|| program.strip_suffix(".cmd"))
        .or_else(|| program.strip_suffix(".bat"))
        .unwrap_or(program);
    let (sub, rest) = subcommand(args);

    match program {
        "git" => traits.git_commit |= sub == "commit",
        "bash" | "sh" | "zsh" | "dash" | "fish" => {
            if let Some(at) = args
                .iter()
                .position(|arg| arg.starts_with('-') && !arg.starts_with("--") && arg.contains('c'))
            {
                if let Some(script) = args.get(at + 1) {
                    classify_script(script, depth + 1, traits);
                }
            }
        }
        "npx" | "bunx" | "pnpx" | "uvx" => {
            let command = args.iter().position(|arg| !arg.starts_with('-'));
            classify_words(&args[command.unwrap_or(args.len())..], depth + 1, traits);
        }
        "uv" | "poetry" | "pipenv" | "pdm" | "hatch" | "rye" if sub == "run" => {
            classify_words(rest, depth + 1, traits)
        }
        "bundle" if sub == "exec" => classify_words(rest, depth + 1, traits),
        "npm" | "pnpm" | "yarn" | "bun" => match sub {
            "run" | "run-script" => {
                traits.build_test |= is_build_or_test_name(subcommand(rest).0);
            }
            "exec" | "dlx" | "x" => classify_words(rest, depth + 1, traits),
            _ if is_build_or_test_name(sub) => traits.build_test = true,
            // `pnpm vitest`、`yarn tsc`：直接运行依赖里的程序
            _ if program != "npm" && !sub.is_empty() => {
                classify_words(&args[args.len() - rest.len() - 1..], depth + 1, traits);
            }
            _ => {}
        },
        "python" | "python3" | "py" => {
            traits.build_test |= args.windows(2).any(|pair| {
                pair[0] == "-m" && matches!(pair[1], "pytest" | "unittest" | "build" | "tox")
            });
        }
        "node" => traits.build_test |= args.contains(&"--test"),
        _ => traits.build_test |= is_build_or_test(program, sub, args),
    }
}

fn is_build_or_test(program: &str, sub: &str, args: &[&str]) -> bool {
    let has_target = || {
        args.iter().any(|arg| {
            is_build_or_test_name(arg) || matches!(*arg, "check" | "all" | "package" | "verify")
        })
    };
    match program {
        "pytest" | "py.test" | "tox" | "nox" | "jest" | "vitest" | "mocha" | "ava" | "karma"
        | "rspec" | "phpunit" | "ctest" | "tsc" | "vue-tsc" | "ninja" | "webpack" | "rollup"
        | "xcodebuild" => true,
        "cargo" => matches!(
            sub,
            "build" | "b" | "test" | "t" | "check" | "c" | "nextest" | "bench"
        ),
        "go" => matches!(sub, "build" | "test" | "vet"),
        "swift" | "zig" | "flutter" | "vite" | "next" | "nuxt" | "tauri" | "astro" | "bazel"
        | "bazelisk" | "dotnet" | "playwright" | "deno" | "dart" | "mix" => {
            matches!(sub, "build" | "test" | "compile" | "check")
        }
        "cypress" => sub == "run",
        "cmake" => args.contains(&"--build"),
        // 不带目标的 make 就是默认构建
        "make" | "gmake" => sub.is_empty() || has_target(),
        "gradle" | "gradlew" | "mvn" | "mvnw" | "sbt" | "ant" | "just" | "task" | "rake"
        | "turbo" | "nx" => has_target(),
        _ => false,
    }
}

/// 脚本名或构建目标是否表示构建、测试、类型检查：`test:unit`、`build-renderer`、
/// `:app:assembleDebug`、`type-check`。
fn is_build_or_test_name(name: &str) -> bool {
    if name.starts_with('-') || name.contains('=') {
        return false;
    }
    let name = name.to_ascii_lowercase().replace("type-check", "typecheck");
    name.split([':', '-', '_', '.', '/']).any(|part| {
        matches!(
            part,
            "test" | "tests" | "build" | "compile" | "typecheck" | "tsc" | "e2e"
        ) || part.starts_with("assemble")
            || (part.starts_with("test") && part.ends_with("test"))
    })
}

/// 去掉开头不影响「运行了什么」的部分：环境变量赋值、shell 关键字、`sudo`、`timeout 60` 等。
fn strip_prefixes<'w, 's>(mut words: &'w [&'s str]) -> &'w [&'s str] {
    while let Some((first, rest)) = words.split_first() {
        let is_assignment = first.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        });
        match *first {
            _ if is_assignment => words = rest,
            "if" | "then" | "else" | "elif" | "while" | "until" | "do" | "!" | "{" => words = rest,
            "sudo" | "time" | "command" | "exec" | "nohup" | "env" | "nice" | "xcrun"
            | "caffeinate" | "timeout" | "gtimeout" => {
                let flags = rest.iter().take_while(|arg| arg.starts_with('-')).count();
                let duration = usize::from(first.ends_with("timeout"));
                words = &rest[(flags + duration).min(rest.len())..];
            }
            _ => break,
        }
    }
    words
}

/// 第一个不是选项的参数，以及它后面的参数。
fn subcommand<'w, 's>(args: &'w [&'s str]) -> (&'s str, &'w [&'s str]) {
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        if takes_value(arg) {
            i += 2;
        } else if arg.starts_with('-') || arg.starts_with('+') {
            i += 1;
        } else {
            return (arg, &args[i + 1..]);
        }
    }
    ("", &[])
}

/// 写在子命令前、值另占一个参数的选项。
fn takes_value(arg: &str) -> bool {
    matches!(
        arg,
        "-C" | "-c"
            | "-F"
            | "--filter"
            | "--dir"
            | "--cwd"
            | "--prefix"
            | "--config"
            | "--manifest-path"
            | "--package-path"
            | "--git-dir"
            | "--work-tree"
            | "--color"
    )
}

/// 把脚本切成一段段简单命令，每段是去掉引号后的词。
///
/// 只处理判断程序名需要的语法：引号、反斜杠、注释、heredoc、连接符和括号。
/// 双引号里的 `$(…)` 不展开。
fn split_commands(script: &str) -> Vec<Vec<String>> {
    #[derive(Default)]
    struct Splitter {
        commands: Vec<Vec<String>>,
        words: Vec<String>,
        word: Option<String>,
    }
    impl Splitter {
        fn push(&mut self, c: char) {
            self.word.get_or_insert_with(String::new).push(c);
        }
        fn end_word(&mut self) {
            self.words.extend(self.word.take());
        }
        fn end_command(&mut self) {
            self.end_word();
            if !self.words.is_empty() {
                self.commands.push(std::mem::take(&mut self.words));
            }
        }
    }

    let mut out = Splitter::default();
    let mut quote: Option<char> = None;
    let mut heredocs: Vec<&str> = Vec::new();
    let mut previous = '\n';
    let mut i = 0;
    while let Some(c) = script[i..].chars().next() {
        let next_i = i + c.len_utf8();
        let rest = &script[next_i..];
        let before = std::mem::replace(&mut previous, c);

        // heredoc 正文从下一行开始。`git commit -m "$(cat <<'EOF' …)"` 里的在双引号内，同样要跳过
        if c == '\n' && !heredocs.is_empty() {
            i = next_i;
            for delimiter in heredocs.drain(..) {
                i += heredoc_len(&script[i..], delimiter);
            }
            if quote.is_none() {
                out.end_command();
            }
            continue;
        }
        if c == '<' && quote != Some('\'') && rest.starts_with('<') {
            if rest.starts_with("<<") {
                // `<<<` 后面是普通的词
                i = next_i + 2;
                continue;
            }
            if let Some((delimiter, len)) = heredoc_delimiter(&rest[1..]) {
                heredocs.push(delimiter);
                i = next_i + 1 + len;
                continue;
            }
        }

        i = next_i;
        match (quote, c) {
            (Some(open), _) if c == open => quote = None,
            (Some('"') | None, '\\') => {
                if let Some(escaped) = rest.chars().next() {
                    i += escaped.len_utf8();
                    // 反斜杠加换行是续行
                    if escaped != '\n' {
                        out.push(escaped);
                    }
                    previous = ' ';
                }
            }
            (Some(_), _) => out.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                out.word.get_or_insert_with(String::new);
            }
            (None, '#') if out.word.is_none() => {
                i += rest.find('\n').unwrap_or(rest.len());
            }
            // `2>&1`、`&>file` 里的 & 不是连接符
            (None, '&') if before == '>' || rest.starts_with('>') => out.push(c),
            (None, '\n' | ';' | '&' | '|' | '(' | ')' | '`') => out.end_command(),
            (None, _) if c.is_whitespace() => out.end_word(),
            (None, _) => out.push(c),
        }
    }
    out.end_command();
    out.commands
}

/// `<<` 之后的分隔词及其占用的字节数。
fn heredoc_delimiter(text: &str) -> Option<(&str, usize)> {
    let trimmed = text
        .strip_prefix('-')
        .unwrap_or(text)
        .trim_start_matches(' ');
    let quote = trimmed.chars().next().filter(|c| matches!(c, '\'' | '"'));
    let body = &trimmed[quote.map_or(0, char::len_utf8)..];
    let end = body
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'))
        .unwrap_or(body.len());
    if end == 0 {
        return None;
    }
    let closing = usize::from(quote.is_some_and(|q| body[end..].starts_with(q)));
    let start = text.len() - body.len();
    Some((&body[..end], start + end + closing))
}

/// heredoc 正文连同结束行的字节数；找不到结束行时为 0，当作普通文本处理。
fn heredoc_len(text: &str, delimiter: &str) -> usize {
    let mut len = 0;
    for line in text.split_inclusive('\n') {
        len += line.len();
        if line.trim() == delimiter {
            return len;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::classify;

    #[test]
    fn git_commit_is_found_in_real_command_shapes() {
        for command in [
            "git commit -m 'fix: x'",
            "git add -A && git -C /repo -c user.name=x commit -F -",
            "cd /repo; GIT_EDITOR=true git commit --amend",
            "bash -lc \"git commit -m 'x'\"",
            "if true; then git commit -m x; fi",
        ] {
            assert!(classify(command).git_commit, "{command}");
        }
        for command in [
            "git log --grep commit",
            "git show commit",
            "echo 'git commit'",
            "git commit --dry-run",
            "git commit-tree HEAD",
            "# git commit -m x",
            "rg 'a && git commit' src",
        ] {
            assert!(!classify(command).git_commit, "{command}");
        }
    }

    #[test]
    fn build_and_test_commands_are_found_across_ecosystems() {
        for command in [
            "cargo +nightly --manifest-path a/Cargo.toml test --lib 2>&1 | tail -5",
            "CC=clang timeout 60 cargo build",
            "pnpm typecheck && pnpm format:check",
            "pnpm --filter web run test:unit",
            "pnpm vitest run a.test.ts",
            "npx --yes tsc --noEmit",
            "npm test",
            "uv run pytest -q",
            "python3 -m unittest",
            "./gradlew :app:assembleDebug",
            "make -j8",
            "make check",
            "go test ./...",
            "(cd web && /usr/local/bin/yarn build)",
            "cmake --build out",
        ] {
            assert!(classify(command).build_test, "{command}");
        }
        for command in [
            "cargo fmt --check",
            "cargo clippy --all-targets",
            "cargo run",
            "pnpm install",
            "pnpm lint",
            "pnpm run format:check",
            "make clean",
            "cat test.txt",
            "go build --help",
            "rg \"cargo test\" docs | head",
            "ls build && cd tests",
            "echo a & echo test",
        ] {
            assert!(!classify(command).build_test, "{command}");
        }
    }

    /// 提交说明和写进文件的文字提到 `cargo test`，不等于运行了测试。
    #[test]
    fn heredoc_text_is_not_a_command() {
        let commit = "git commit -m \"$(cat <<'EOF'\nfix: say \"hi\"\n\ncargo test\nEOF\n)\"";
        let traits = classify(commit);
        assert!(traits.git_commit);
        assert!(!traits.build_test);

        assert!(!classify("cat > a.md <<EOF\ncargo test\nEOF").build_test);
        assert!(classify("cat > a.md <<-EOF\nhello\nEOF\ncargo test").build_test);
    }

    #[test]
    fn odd_input_does_not_panic() {
        for command in [
            "",
            "'",
            "\"abc",
            "a \\",
            "cat <<",
            "cat <<'",
            "中文 && 测试",
            "yarn",
            "bash -c",
        ] {
            assert_eq!(classify(command), Default::default(), "{command}");
        }
    }
}
