//! 构建脚本：Windows 下把应用图标与可执行文件清单（manifest）嵌入 exe 资源。
//!
//! **图标**：GPUI 的 Windows 平台注册窗口类时从当前模块资源 **ID=1** 加载图标
//! （见 gpui-pre-windows / gpui-fast-windows 的 `load_icon`：`LoadImageW(module, PCWSTR(1), IMAGE_ICON, ...)`），
//! 因此把应用图标以 ID=1 嵌入 exe，即可让窗口图标与任务栏图标生效。
//!
//! **清单（manifest）由本脚本提供。** 2026-12-06 起为单引擎 `gpui-fast`
//! （`Cargo.toml` 中 `gpui-kit` 用 `default-features = false` 关闭了 `gpui-pre`）：
//! - 原先清单由 `gpui-pre` 的 build.rs 用 `embed-resource` 编 `resources/windows/gpui.rc`
//!   提供（资源 ID=1），关闭 `gpui-pre` 后这条来源消失；
//! - `gpui-fast` 在 `windows-manifest-provided-by-host` 特性下**不自嵌**清单
//!   （`gpui-kit` 的 `gpui-fast` feature 就给它开的是这个），因此必须由宿主补上，
//!   否则 exe 没有清单：高 DPI 会模糊、comctl32 v6 不生效。
//! - 内容取自 `gpui-pre 0.3.15` 的 `resources/windows/gpui.manifest.xml`，逐字一致：
//!   `asInvoker`、Win10 supportedOS、`dpiAware true/pm`、`dpiAwareness PerMonitorV2`、
//!   `heapType SegmentHeap`、comctl32 v6。
//!
//! 资源 ID 由 `winresource` 的 `FILETYPE`（默认 1）决定，生成 `1 24 "app.manifest"`，
//! 与原先 `gpui.rc` 的 `1 RT_MANIFEST` 等价。**不要**再额外声明一份清单，
//! 否则链接期会报 `CVTRES: fatal error CVT1100: 资源重复，类型 MANIFEST，名称 1`。

fn main() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let icon = root.join("assets/icons/icon.ico");
    let manifest = root.join("assets/windows/app.manifest");

    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rerun-if-changed=build.rs");
    // `winresource` 认 `RC_PATH` 指到具体的 `rc.exe`（它只按 VS/SDK 的安装位置自己找，
    // 和 `embed-resource` 的 `RC` / `RC_<target>` 不是一套）。环境变了要重跑脚本，
    // 否则设了 `RC_PATH` 也沿用上次「找不到 rc」的缓存结果。
    println!("cargo:rerun-if-env-changed=RC_PATH");

    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon(icon.to_str().expect("icon.ico 路径需为合法 UTF-8"));
        res.set_manifest_file(manifest.to_str().expect("app.manifest 路径需为合法 UTF-8"));
        // 缺少 rc.exe（Windows SDK）时不阻断构建，仅告警提示。
        if let Err(e) = res.compile() {
            println!(
                "cargo:warning=嵌入图标/清单失败（任务栏图标与高 DPI 将回退系统默认）: {e}；\
                 rc.exe 不在 VS/SDK 默认位置时用 RC_PATH 指到它（如 \
                 C:\\Program Files (x86)\\Windows Kits\\10\\bin\\<版本>\\x64\\rc.exe）"
            );
        }
    }
}