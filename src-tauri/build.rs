fn main() {
    tauri_build::build();

    // Windows: Embed Common Controls v6 manifest for test binaries
    //
    // When running `cargo test`, the generated test executables don't include
    // the standard Tauri application manifest. Without Common Controls v6,
    // `tauri::test` calls fail with STATUS_ENTRYPOINT_NOT_FOUND.
    //
    // This workaround:
    // 1. Embeds the manifest into test binaries via /MANIFEST:EMBED
    // 2. Uses /MANIFEST:NO for the main binary to avoid duplicate resources
    //    (Tauri already handles manifest embedding for the app binary)
    #[cfg(all(target_os = "windows", target_env = "msvc"))]
    {
        let manifest_path = std::path::PathBuf::from(
            std::env::var("CARGO_MANIFEST_DIR").expect("missing CARGO_MANIFEST_DIR"),
        )
        .join("common-controls.manifest");
        let manifest_arg = format!("/MANIFESTINPUT:{}", manifest_path.display());

        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg={}", manifest_arg);
        // Avoid duplicate manifest resources in binary builds.
        println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
        println!("cargo:rerun-if-changed={}", manifest_path.display());
    }

    // Windows + GNU 工具链（x86_64-pc-windows-gnu / MSYS2 mingw）：
    // `/MANIFEST:EMBED`、`/MANIFESTINPUT:` 是 MSVC link.exe 的私有参数，
    // 原样传给 x86_64-w64-mingw32-gcc 会被 ld 当成输入文件，于是 `cargo test`
    // 链接阶段直接失败（cannot find /MANIFEST:EMBED）。
    // 这里用等价做法：先用 windres 把 manifest 编成 COFF 对象，
    // 再把对象当普通输入文件交给 ld —— 效果与 MSVC 的 /MANIFEST:EMBED 一致。
    #[cfg(all(target_os = "windows", target_env = "gnu"))]
    {
        let manifest_path = std::path::PathBuf::from(
            std::env::var("CARGO_MANIFEST_DIR").expect("missing CARGO_MANIFEST_DIR"),
        )
        .join("common-controls.manifest");

        // 清单改动时要重新嵌入，否则会继续用旧的 COFF 对象。
        println!("cargo:rerun-if-changed={}", manifest_path.display());

        if manifest_path.exists() {
            embed_manifest_with_windres(&manifest_path);
        } else {
            // 清单缺失不中断构建，但要说清后果：测试二进制没有 v6 清单，
            // tauri::test 会以 STATUS_ENTRYPOINT_NOT_FOUND 失败。
            println!(
                "cargo:warning=未找到 Common Controls 清单 {}，本次不会嵌入 v6 清单，\
                 tauri::test 可能报 STATUS_ENTRYPOINT_NOT_FOUND",
                manifest_path.display()
            );
        }
    }
}

/// GNU 工具链下把 manifest 编成 COFF 对象，再用 `cargo:rustc-link-arg` 交给 ld。
///
/// 等价于 MSVC 的 `/MANIFEST:EMBED` + `/MANIFESTINPUT:<manifest>`：
/// rc 里写 `1 24 "<manifest 路径>"`，其中 1 = `CREATEPROCESS_MANIFEST_RESOURCE_ID`，
/// 24 = `RT_MANIFEST`，资源名与 MSVC 嵌入的位置一致。
#[cfg(all(target_os = "windows", target_env = "gnu"))]
fn embed_manifest_with_windres(manifest_path: &std::path::Path) {
    use std::process::Command;

    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("missing OUT_DIR"));
    let rc_path = out_dir.join("common-controls.rc");
    let obj_path = out_dir.join("common-controls-manifest.o");

    // rc 语法里 `\` 是转义符，Windows 路径原样写进去会被当成转义序列，
    // windres 报 `unrecognized escape sequence` 并且打不开 manifest，
    // 所以写进 rc 之前统一换成正斜杠。
    let manifest_for_rc = manifest_path.display().to_string().replace('\\', "/");
    std::fs::write(&rc_path, format!("1 24 \"{}\"\n", manifest_for_rc))
        .unwrap_or_else(|err| panic!("写入 rc 文件 {} 失败：{}", rc_path.display(), err));

    // windres 通常不在 PATH 上：x86_64-pc-windows-gnu 走 MSYS2 时它在
    // C:\msys64\mingw64\bin\windres.exe，可用 WINDRES 环境变量显式指定。
    let windres = std::env::var("WINDRES").unwrap_or_else(|_| "windres".to_string());
    let output = match Command::new(&windres)
        .arg("-O")
        .arg("coff")
        .arg("-i")
        .arg(&rc_path)
        .arg("-o")
        .arg(&obj_path)
        .output()
    {
        Ok(output) => output,
        Err(err) => {
            // 不 panic：缺 windres 只影响「测试二进制有没有 v6 清单」，不该让
            // `cargo build` 整体失败（改这一行之前 GNU 目标根本走不到这段，别把
            // 一个此前不存在的失败面带进来）。
            println!(
                "cargo:warning=找不到 windres（尝试执行 `{windres}`）：{err}；本次不会嵌入 \
                 Common Controls 清单，tauri::test 可能报 STATUS_ENTRYPOINT_NOT_FOUND。\
                 把 MSYS2 的 mingw64/bin 加入 PATH，或设置 WINDRES=C:\\msys64\\mingw64\\bin\\windres.exe"
            );
            return;
        }
    };

    if !output.status.success() {
        println!(
            "cargo:warning=windres 编译清单失败：`{windres} -O coff -i {} -o {}`（{}）；\
             本次不会嵌入 Common Controls 清单，tauri::test 可能报 STATUS_ENTRYPOINT_NOT_FOUND。\
             stdout: {} stderr: {}",
            rc_path.display(),
            obj_path.display(),
            output.status,
            String::from_utf8_lossy(&output.stdout).trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
        return;
    }

    // 必须对所有 target 生效：lib 的单测二进制（`cargo test --lib`）不在这台构建里算
    // `[[test]]`，用 `rustc-link-arg-tests` 覆盖不到它（实测会以 STATUS_ENTRYPOINT_NOT_FOUND
    // 退出）。代价是 bin 会多一份同名清单，ld 打印
    // `.rsrc merge failure: multiple non-default manifests`——仅警告、不中断，且只在构建
    // bin 时出现，测试不受影响。
    println!("cargo:rustc-link-arg={}", obj_path.display());
}
