//! 构建脚本：Windows 下把应用图标嵌入 exe 资源。
//!
//! **图标**：GPUI 的 Windows 平台注册窗口类时从当前模块资源 **ID=1** 加载图标
//! （见 gpui-fast-windows 的 `load_icon`：`LoadImageW(module, PCWSTR(1), IMAGE_ICON, ...)`），
//! 因此把应用图标以 ID=1 嵌入 exe，即可让窗口图标与任务栏图标生效。
//!
//! **清单（manifest）不由本脚本提供**，来源是 `gpui-fast-windows 0.1.24` 的
//! `resources/gpui.rc` + `gpui.manifest.xml`（其 build.rs 在 `windows-manifest` 特性下
//! 用 `embed-resource` 编成资源 ID=1 打进依赖链）。内容：`asInvoker`、Win10 supportedOS、
//! `dpiAware true/pm`、`dpiAwareness PerMonitorV2`、`heapType SegmentHeap`、comctl32 v6。
//!
//! 历史与教训（2026-12-26）：
//! - 2026-12-06 切单引擎 `gpui-fast` 后，曾由本脚本 `set_manifest_file` 补一份清单
//!   （注释当时称"`gpui-kit` 的 `gpui-fast` feature 会给 gpui-fast 开
//!   `windows-manifest-provided-by-host`"）。升级到 `gpui-kit 1.1.0` 后该前提不成立了：
//!   `crates/kit/Cargo.toml` 里只有 `gpui-pre` feature 转发
//!   `gpui-fast-platform?/windows-manifest-provided-by-host`，**`gpui-fast` feature 没有**，
//!   于是 `gpui-fast-windows` 回到自嵌清单，与宿主那份同名同 id 的 `MANIFEST/1` 撞车，
//!   链接期报 `CVTRES: fatal error CVT1100` + `LNK1123`（`cargo build` 与 `cargo test` 都炸）。
//! - 结论：**宿主不要再嵌清单**。仓库里 `assets/windows/app.manifest` 与本脚本曾经嵌入的
//!   内容与上游 `gpui.manifest.xml` **逐字相同**，本脚本已不再引用它（该文件保留，只因
//!   `crates/mock/examples/mock_preview.rs` 的 `/MANIFESTINPUT` 示例路径指向它）。
//!   若将来改用 `windows-manifest-provided-by-host`（host 负责清单）再把它接回来。
//!
//! 资源 ID 由 `winresource` 的 `FILETYPE`（默认 1）决定。同一 exe 里**只能有一份**
//! `MANIFEST/1`，否则就是上面那个 `CVT1100`。

fn main() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let icon = root.join("assets/icons/icon.ico");

    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-changed=build.rs");
    // `winresource` 认 `RC_PATH` 指到具体的 `rc.exe`（它只按 VS/SDK 的安装位置自己找，
    // 和 `embed-resource` 的 `RC` / `RC_<target>` 不是一套）。环境变了要重跑脚本，
    // 否则设了 `RC_PATH` 也沿用上次「找不到 rc」的缓存结果。
    println!("cargo:rerun-if-env-changed=RC_PATH");

    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon(icon.to_str().expect("icon.ico 路径需为合法 UTF-8"));
        // 缺少 rc.exe（Windows SDK）时不阻断构建，仅告警提示。
        if let Err(e) = res.compile() {
            println!(
                "cargo:warning=嵌入图标失败（窗口/任务栏图标将回退系统默认）: {e}；\
                 rc.exe 不在 VS/SDK 默认位置时用 RC_PATH 指到它（如 \
                 C:\\Program Files (x86)\\Windows Kits\\10\\bin\\<版本>\\x64\\rc.exe）"
            );
        }
    }
}
