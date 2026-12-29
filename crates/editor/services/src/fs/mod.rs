// 责任: 文本文件落盘与取盘——按保存格式编字节、安全替换目标（写临时文件成功才换）、
//       外部修改检测（mtime 比对）。
//
// 为什么不在这里做文档状态：文档、脏标记、撤销栈都在 `model`；本文件只回答"字节怎么进
// 出磁盘"。打开时若怀疑文件已被外部改过，由调用方（事件路径）决定提示哪一句。
//
// 为什么原生文件对话框不在这里：`rfd` 会把 `windows-sys` 0.61 的巨量 feature 拉进
// services 的编译面（本机实测 rustc 因内存不足 `error: could not compile windows-sys (lib)`）。
// 「弹哪个框」属于宿主交互，放 M5 `app/editor_adapter`；本层只收"已经选好的路径"。

pub mod encoding;

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

// 编码 / 换行的类型只在契约层定义一处（`editor-model`），本层不另立一套：
// 2026-12-26 之前这里有一份平行的 `TextEncoding` / `LineEnding` / `SaveFormat`，
// 与宿主 `app/editor_ports/files.rs` 用的 `Encoding` / `Newline` / `FileFormat` 各说各话，
// 同一份文件过两侧时会做两遍判定（其中一处还把 UTF-16 存成 UTF-8）。现在只 re-export。
pub use editor_model::doc::{Encoding, FileFormat, Newline};
pub use encoding::{
    Unmappable, decode_as, decode_bytes, detect_newline, encode, normalize_newlines,
};

/// 落盘/取盘失败（都带路径：错误提示要能指出是哪个文件）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsError {
    Io {
        path: PathBuf,
        message: String,
    },
    /// 目标路径没有文件名（`c:\` 之类），无法命名临时文件
    NoFileName {
        path: PathBuf,
    },
    /// 正文含目标编码无法表示的字符（保存前拦住，不写成 `?`）
    Unmappable {
        label: &'static str,
    },
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message } => write!(f, "{}：{message}", path.display()),
            Self::NoFileName { path } => {
                write!(f, "{}：这不是一个文件路径", path.display())
            }
            Self::Unmappable { label } => write!(f, "{label}：正文含该编码无法表示的字符，未保存"),
        }
    }
}

impl std::error::Error for FsError {}

/// 读盘结果：内核文本 + 判定出的保存格式（打开时要落到文档级状态）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedText {
    pub text: String,
    pub format: FileFormat,
}

/// 读文本（BOM / 非 UTF-8 按 `encoding::decode_bytes` 兜底含 chardetng 判定），并判定换行
pub fn read_text(path: &Path) -> Result<LoadedText, FsError> {
    let bytes = read_bytes(path)?;
    let (text, encoding) = decode_bytes(&bytes);
    let newline = detect_newline(&text);
    Ok(LoadedText {
        text,
        format: FileFormat::new(encoding, newline),
    })
}

/// 按指定编码强制读（`Reopen with Encoding`：解出乱码也是用户的明确选择）
pub fn read_text_with(path: &Path, encoding: Encoding) -> Result<LoadedText, FsError> {
    let bytes = read_bytes(path)?;
    let text = decode_as(&bytes, encoding);
    let newline = detect_newline(&text);
    Ok(LoadedText {
        text,
        format: FileFormat::new(encoding, newline),
    })
}

/// 读原始字节（给"确认是不是文本"这类判断用）
pub fn read_bytes(path: &Path) -> Result<Vec<u8>, FsError> {
    std::fs::read(path).map_err(|error| io_error(path, error))
}

/// 写文本：按格式编字节 → 写同目录临时文件并 sync → 安全替换
///
/// 安全策略：新内容先完整落到「同目录临时文件」，成功后才替换目标。因此写一半失败
/// （磁盘满 / 权限 / 断电）不会破坏原文件；临时文件同目录才能保证 `rename` 是同一文件系统。
pub fn write_text(path: &Path, content: &str, format: FileFormat) -> Result<(), FsError> {
    let bytes =
        encode(content, format).map_err(|error| FsError::Unmappable { label: error.label })?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| io_error(parent, error))?;
    }
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| FsError::NoFileName {
            path: path.to_path_buf(),
        })?;
    let tmp = path.with_file_name(format!(
        "{file_name}.tmp-{}-{}",
        std::process::id(),
        unique_suffix()
    ));
    {
        use std::io::Write as _;
        let mut file = std::fs::File::create(&tmp).map_err(|error| io_error(path, error))?;
        file.write_all(&bytes)
            .map_err(|error| io_error(path, error))?;
        // 刷到磁盘再替换：避免「改名成功但数据还在页缓存，随即断电」丢新内容
        file.sync_all().map_err(|error| io_error(path, error))?;
    }
    replace_file(&tmp, path, &file_name)
}

/// 跨平台安全替换
///
/// Unix：`rename` 直接覆盖是原子的。Windows：std 的 `rename` 不能覆盖已存在文件，走
/// 「原文件 → `.bak` 兜底 → 临时文件 → 目标」；任一步失败都把原内容还原，不静默丢数据。
fn replace_file(tmp: &Path, target: &Path, file_name: &str) -> Result<(), FsError> {
    match std::fs::rename(tmp, target) {
        Ok(()) => return Ok(()),
        Err(error) if !target.exists() => return Err(io_error(target, error)),
        Err(_) => {}
    }
    let bak = target.with_file_name(format!("{file_name}.bak"));
    std::fs::rename(target, &bak).map_err(|error| io_error(target, error))?;
    if let Err(rename_error) = std::fs::rename(tmp, target) {
        let _ = std::fs::rename(&bak, target);
        let _ = std::fs::remove_file(tmp);
        return Err(io_error(target, rename_error));
    }
    let _ = std::fs::remove_file(&bak);
    Ok(())
}

/// 文件 mtime（读不到 `None`：不存在 / 无权限）
pub fn modified_time(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
}

/// 磁盘副本是否在 `recorded` 之后被改过（保存前比对，避免静默覆盖别人的修改）
///
/// 文件消失也算"外部变了"：保存会把它重建，值得提示一句。mtime 粒度多为秒级，
/// 这里追求的是"不静默丢数据"，不是精确检测。
pub fn external_modified(path: &Path, recorded: SystemTime) -> bool {
    match modified_time(path) {
        Some(current) => current > recorded,
        None => true,
    }
}

/// 统一把 `io::Error` 包成带路径的 [`FsError::Io`]（路径用用户关心的目标文件）
fn io_error(path: &Path, error: std::io::Error) -> FsError {
    FsError::Io {
        path: path.to_path_buf(),
        message: error.to_string(),
    }
}

/// 临时文件后缀（秒级时间戳 + pid 已足够；不引 uuid 只为一串后缀）
fn unique_suffix() -> u128 {
    SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0)
}
