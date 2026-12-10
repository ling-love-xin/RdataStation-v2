//! 系统**文件**剪贴板（Windows `CF_HDROP`）：把一批路径写进系统剪贴板，或读回一批路径。
//!
//! ## 为什么自己写
//!
//! gpui 的剪贴板只有文本与图片（`ClipboardItem::new_string` / `new_image`），没有
//! 「文件列表」形态。而草稿箱要跟资源管理器互通（复制草稿 → 资源管理器里粘贴），
//! 只能走 Shell 的 `CF_HDROP` 格式。查证路径：`vendor/gpui-base` 只有
//! `ClipboardItem` 的文本/图片两种载荷，`vendor/gpui-component/src/clipboard.rs`
//! 是「点一下复制文本」的按钮组件，同属文本能力。
//!
//! ## 边界（有意不做的事）
//!
//! - **不做 delayed rendering**（`WM_RENDERFORMAT`）：本进程是 GUI 常驻进程，但延迟
//!   渲染要求在消息循环里应答 Shell 的请求，失败会让资源管理器卡住；直接把字节放进
//!   全局内存更稳，草稿清单通常只有几项、几十字节。
//! - **不写「剪切」效果**（`CFSTR_PREFERREDDROPEFFECT`）：草稿箱的剪切在**应用内**粘贴时
//!   已经真搬文件，若再把旧路径以 move 效果交给系统，资源管理器粘贴会二次搬运/失败。
//!   故调用方只对「复制」调用本模块（见 `scratchpad_view::actions::set_scratchpad_clipboard`）。
//! - 不碰文本/图片格式；写文件清单会 `EmptyClipboard`，这是 Shell 的既有语义
//!   （资源管理器复制文件时同样清空剪贴板）。
//!
//! ## 可测性
//!
//! 载荷的编解码是纯函数（`build_payload` / `parse_payload`），单测覆盖：
//! 头部偏移、UTF-16LE 双 NUL 结尾、空清单、截断载荷。真机读写由
//! `probe_round_trip_through_the_real_clipboard`（`#[ignore]`，手动跑）证明，
//! 外部可用 `Get-Clipboard -Format FileDropList` 交叉复核。

use std::path::PathBuf;

/// `DROPFILES` 结构大小：`DWORD pFiles` + `POINT pt`(8) + `BOOL fNC`(4) + `BOOL fWide`(4)。
const DROPFILES_HEADER: usize = 20;

/// 构造 `CF_HDROP` 载荷：`DROPFILES` 头 + UTF-16LE 路径（各自 NUL 结尾）+ 结尾一个 NUL。
///
/// 路径用 `to_string_lossy()`：`CF_HDROP` 没有「非法 UTF-16」的表达方式，
/// 丢字符也好过整批失败（调用方是「复制」这种可重试的轻动作）。
pub fn build_payload(paths: &[PathBuf]) -> Vec<u8> {
    let mut list: Vec<u8> = Vec::new();
    for path in paths {
        let text = path.to_string_lossy();
        if text.is_empty() {
            continue;
        }
        for unit in text.encode_utf16() {
            list.extend_from_slice(&unit.to_le_bytes());
        }
        list.extend_from_slice(&[0, 0]);
    }
    // 双 NUL 结尾：上面每项已带一个 NUL，清单为空时补两个。
    list.extend_from_slice(&[0, 0]);

    let mut payload = Vec::with_capacity(DROPFILES_HEADER + list.len());
    payload.extend_from_slice(&(DROPFILES_HEADER as u32).to_le_bytes()); // pFiles
    payload.extend_from_slice(&[0u8; 8]); // pt.x / pt.y
    payload.extend_from_slice(&0u32.to_le_bytes()); // fNC = FALSE
    payload.extend_from_slice(&1u32.to_le_bytes()); // fWide = TRUE
    payload.extend_from_slice(&list);
    payload
}

/// 解析 `CF_HDROP` 载荷（纯函数，便于单测与「不同来源的剪贴板」容错）。
///
/// 认两种编码：`fWide != 0` 走 UTF-16LE（Shell 现代常态），否则按 ANSI 字节切分
/// （老程序写进来的）。载荷截断、偏移越界一律返回空清单，不 panic。
pub fn parse_payload(bytes: &[u8]) -> Vec<PathBuf> {
    if bytes.len() < DROPFILES_HEADER {
        return Vec::new();
    }
    let offset = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let wide = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) != 0;
    if offset >= bytes.len() {
        return Vec::new();
    }
    let body = &bytes[offset..];

    let mut out: Vec<PathBuf> = Vec::new();
    if wide {
        let units: Vec<u16> = body
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        for chunk in units.split(|unit| *unit == 0) {
            if chunk.is_empty() {
                continue;
            }
            let text = String::from_utf16_lossy(chunk);
            if !text.is_empty() {
                out.push(PathBuf::from(text));
            }
        }
    } else {
        for chunk in body.split(|byte| *byte == 0) {
            if chunk.is_empty() {
                continue;
            }
            let text = String::from_utf8_lossy(chunk).to_string();
            if !text.is_empty() {
                out.push(PathBuf::from(text));
            }
        }
    }
    out
}

/// 把一批路径写进系统剪贴板（`CF_HDROP`）。返回是否写入成功。
///
/// 失败原因都是「不值得打扰用户」的：别的进程正持有剪贴板（`OpenClipboard` 失败）、
/// 内存分配失败。调用方的内部剪贴板仍然可用，故调用点不弹错、只当没有跨应用互通。
pub fn write_paths(paths: &[PathBuf]) -> bool {
    write_payload(&build_payload(paths))
}

/// 读回系统剪贴板里的文件清单（没有文件格式 → 空清单）。
pub fn read_paths() -> Vec<PathBuf> {
    parse_payload(&read_payload())
}

#[cfg(windows)]
fn write_payload(bytes: &[u8]) -> bool {
    win::write(bytes)
}

#[cfg(not(windows))]
fn write_payload(_bytes: &[u8]) -> bool {
    false
}

#[cfg(windows)]
fn read_payload() -> Vec<u8> {
    win::read()
}

#[cfg(not(windows))]
fn read_payload() -> Vec<u8> {
    Vec::new()
}

#[cfg(windows)]
mod win {
    use std::ptr;

    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
        SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };

    /// `CF_HDROP`（WinUser.h 里的 15）。windows-sys 0.61 没有导出 `CF_*` 常量族，
    /// 这里按 SDK 原值自定义；格式号是 Windows ABI 的一部分，不会变。
    const CF_HDROP: u32 = 15;

    /// 写 `CF_HDROP` 载荷。成功时**所有权移交给系统**（不能再 `GlobalFree`）。
    pub(super) fn write(bytes: &[u8]) -> bool {
        if bytes.is_empty() {
            return false;
        }
        unsafe {
            // 无自有窗口：`None` 表示「关联到当前任务」，Shell 允许。
            if OpenClipboard(ptr::null_mut()) == 0 {
                return false;
            }
            let mut ok = false;
            if EmptyClipboard() != 0 {
                let handle = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
                if !handle.is_null() {
                    let target = GlobalLock(handle);
                    if !target.is_null() {
                        ptr::copy_nonoverlapping(
                            bytes.as_ptr(),
                            target as *mut u8,
                            bytes.len(),
                        );
                        GlobalUnlock(handle);
                        if !SetClipboardData(CF_HDROP, handle).is_null() {
                            ok = true;
                        }
                    }
                    if !ok {
                        GlobalFree(handle);
                    }
                }
            }
            CloseClipboard();
            ok
        }
    }

    /// 读 `CF_HDROP` 载荷字节（拷贝出来，随后释放锁；剪贴板内存归系统，不可 `GlobalFree`）。
    pub(super) fn read() -> Vec<u8> {
        unsafe {
            if IsClipboardFormatAvailable(CF_HDROP) == 0 {
                return Vec::new();
            }
            if OpenClipboard(ptr::null_mut()) == 0 {
                return Vec::new();
            }
            let mut out: Vec<u8> = Vec::new();
            let handle = GetClipboardData(CF_HDROP);
            if !handle.is_null() {
                let source = GlobalLock(handle);
                if !source.is_null() {
                    let len = GlobalSize(handle);
                    if len > 0 {
                        out = std::slice::from_raw_parts(source as *const u8, len).to_vec();
                    }
                    GlobalUnlock(handle);
                }
            }
            CloseClipboard();
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(values: &[&str]) -> Vec<PathBuf> {
        values.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn payload_round_trips_paths() {
        let input = paths(&[r"C:\work\a.sql", r"C:\work\子目录\b.csv"]);
        let payload = build_payload(&input);
        assert_eq!(parse_payload(&payload), input);
    }

    #[test]
    fn payload_header_points_past_dropfiles_and_marks_wide() {
        let payload = build_payload(&paths(&[r"C:\a.txt"]));
        assert_eq!(
            u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]),
            DROPFILES_HEADER as u32,
            "pFiles 必须指向 DROPFILES 之后"
        );
        assert_eq!(
            u32::from_le_bytes([payload[16], payload[17], payload[18], payload[19]]),
            1,
            "fWide 必须置真（UTF-16LE）"
        );
        assert_eq!(&payload[payload.len() - 2..], &[0, 0], "清单以双 NUL 收尾");
    }

    #[test]
    fn empty_list_still_yields_transferable_payload() {
        let payload = build_payload(&[]);
        assert_eq!(payload.len(), DROPFILES_HEADER + 2);
        assert!(parse_payload(&payload).is_empty());
    }

    #[test]
    fn truncated_payload_is_empty_not_panic() {
        assert!(parse_payload(&[]).is_empty());
        assert!(parse_payload(&[0u8; 8]).is_empty());
        // 头 20 字节但 pFiles 声称越过末尾。
        let mut payload = build_payload(&paths(&[r"C:\a.txt"]));
        payload[0..4].copy_from_slice(&9_999u32.to_le_bytes());
        assert!(parse_payload(&payload).is_empty());
    }

    #[test]
    fn ansi_payload_is_parsed_when_f_wide_is_false() {
        let mut payload = vec![0u8; DROPFILES_HEADER];
        payload[0..4].copy_from_slice(&(DROPFILES_HEADER as u32).to_le_bytes());
        payload.extend_from_slice(b"C:\\a.txt\0C:\\b.txt\0\0");
        assert_eq!(parse_payload(&payload), paths(&[r"C:\a.txt", r"C:\b.txt"]));
    }

    /// 真机探针：写进真实剪贴板再读回（验证 `OpenClipboard`/`GlobalAlloc`/`SetClipboardData`
    /// 这条 FFI 路径真的成立）。默认忽略——它会**覆盖用户当前剪贴板**，只能手动跑：
    ///
    /// ```text
    /// cargo test -p rds-shared --lib file_clipboard -- --ignored --nocapture
    /// Get-Clipboard -Format FileDropList   # 交叉复核：应看到同一批路径
    /// ```
    #[test]
    #[ignore = "会覆盖真实系统剪贴板，需手动运行"]
    fn probe_round_trip_through_the_real_clipboard() {
        let dir = std::env::temp_dir().join("rds_file_clipboard_probe");
        std::fs::create_dir_all(&dir).expect("建探针目录");
        let a = dir.join("a.sql");
        let b = dir.join("b.csv");
        std::fs::write(&a, b"select 1;").expect("写探针文件");
        std::fs::write(&b, b"x,y").expect("写探针文件");

        assert!(write_paths(&[a.clone(), b.clone()]), "写入系统剪贴板失败");
        assert_eq!(read_paths(), vec![a, b], "读回与写入必须一致");
    }
}