// 责任: `FilePort` 的磁盘实现——读（编码与换行识别）/ 写（按格式转码，先落临时文件再替换）/ 大小 / 存在性。
//
// 读的口径（与旧 `support::encoding::decode_bytes` 一致）：BOM 优先（UTF-8 / UTF-16LE / UTF-16BE），
// 否则先按严格 UTF-8 试解，有错才按 GBK 解。识别到的编码与换行随正文一起返回（`LoadedText`），
// 由调用方写进 `Doc`——文件格式只在读盘这一刻能确定，事后看字节猜会把 GBK 与 UTF-8 的差别抹掉。
//
// 写的口径：按 `FileFormat` 落盘——先把换行归一成目标风格，再按目标编码转码。
// UTF-8 无 BOM / UTF-8 BOM / UTF-16 LE / UTF-16 BE 全量支持；GBK 遇到无法表示的字符直接报错，
// 不静默替换成 `?`（静默损坏比保存失败更糟）。
//
// 原子性：新内容先写同目录临时文件，成功后再替换目标。替换在 Windows 上若因目标存在失败，
// 退一步"删目标再改名"——窗口极短，且失败时临时文件仍在，不会出现"写了一半的正式文件"。

use std::fs;
use std::path::{Path, PathBuf};

use editor_model::contract::svc::{FilePort, LoadedText};
use editor_model::contract::ContractError;
use editor_model::doc::{Encoding, FileFormat, Newline};

/// 磁盘文件端口
#[derive(Debug, Default, Clone, Copy)]
pub struct DiskFiles;

impl FilePort for DiskFiles {
    fn read(&self, path: &str) -> Result<LoadedText, ContractError> {
        let bytes = fs::read(path).map_err(|error| ContractError::new(file_error(path, &error)))?;
        Ok(decode_with_format(&bytes))
    }

    fn write(&self, path: &str, text: &str, format: FileFormat) -> Result<(), ContractError> {
        let bytes = encode_for_disk(text, format)?;
        write_atomic(path, &bytes)
    }

    /// `Reopen with Encoding`：剥离 BOM 后强制按 `encoding` 解码（解出乱码也是用户的明确选择）
    fn read_with(&self, path: &str, encoding: Encoding) -> Result<LoadedText, ContractError> {
        let bytes = fs::read(path).map_err(|error| ContractError::new(file_error(path, &error)))?;
        let text = decode_forced(&bytes, encoding);
        let format = FileFormat::new(encoding, detect_newline(&text));
        Ok(LoadedText { text, format })
    }

    fn size(&self, path: &str) -> Result<u64, ContractError> {
        fs::metadata(path)
            .map(|meta| meta.len())
            .map_err(|error| ContractError::new(file_error(path, &error)))
    }

    fn exists(&self, path: &str) -> bool {
        Path::new(path).exists()
    }
}

fn file_error(path: &str, error: &std::io::Error) -> String {
    format!("{path}：{error}")
}

fn write_atomic(path: &str, bytes: &[u8]) -> Result<(), ContractError> {
    let target = Path::new(path);
    let parent = target
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .ok_or_else(|| ContractError::new(format!("无法保存：路径没有文件名（{path}）")))?;
    let temp = parent.join(format!(".{name}.rds-tmp-{}", std::process::id()));
    fs::write(&temp, bytes)
        .map_err(|error| ContractError::new(file_error(&temp.display().to_string(), &error)))?;
    if let Err(first) = fs::rename(&temp, target) {
        // Windows：目标已存在时 `rename` 不覆盖，删掉再改名（先落临时文件已保证内容完整）
        if fs::remove_file(target).is_err() {
            let _ = fs::remove_file(&temp);
            return Err(ContractError::new(file_error(path, &first)));
        }
        fs::rename(&temp, target).map_err(|error| {
            let _ = fs::remove_file(&temp);
            ContractError::new(file_error(path, &error))
        })?;
    }
    Ok(())
}

/// 字节 → 文本（BOM 优先，严格 UTF-8 其次，GBK 兜底）；不带格式，给只需要正文的调用方
pub fn decode(bytes: &[u8]) -> String {
    decode_with_format(bytes).text
}

/// 字节 → 正文 + 识别到的格式（编码按 BOM/严格 UTF-8/GBK 判定，换行取全文**第一个**换行符）
pub fn decode_with_format(bytes: &[u8]) -> LoadedText {
    let (text, encoding) = detect_and_decode(bytes);
    let format = FileFormat::new(encoding, detect_newline(&text));
    LoadedText { text, format }
}

fn detect_and_decode(bytes: &[u8]) -> (String, Encoding) {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return (
            encoding_rs::UTF_8.decode(&bytes[3..]).0.into_owned(),
            Encoding::Utf8Bom,
        );
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return (
            encoding_rs::UTF_16LE.decode(&bytes[2..]).0.into_owned(),
            Encoding::Utf16Le,
        );
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return (
            encoding_rs::UTF_16BE.decode(&bytes[2..]).0.into_owned(),
            Encoding::Utf16Be,
        );
    }
    let (text, _, had_errors) = encoding_rs::UTF_8.decode(bytes);
    if !had_errors {
        return (text.into_owned(), Encoding::Utf8);
    }
    (
        encoding_rs::GBK.decode(bytes).0.into_owned(),
        Encoding::Gbk,
    )
}

/// 全文第一个换行符决定换行风格（VSCode 同口径）；没有换行按 LF
pub fn detect_newline(text: &str) -> Newline {
    let bytes = text.as_bytes();
    match bytes.iter().position(|byte| *byte == b'\n') {
        Some(index) if index > 0 && bytes[index - 1] == b'\r' => Newline::Crlf,
        _ => Newline::Lf,
    }
}

/// 剥离已知 BOM（强制编码解码前先去掉，否则首字符会带 U+FEFF 残留）
fn strip_bom(bytes: &[u8]) -> &[u8] {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        &bytes[3..]
    } else if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        &bytes[2..]
    } else {
        bytes
    }
}

/// 按指定编码强制解码（`Reopen with Encoding` 专用）
fn decode_forced(bytes: &[u8], encoding: Encoding) -> String {
    let body = strip_bom(bytes);
    match encoding {
        Encoding::Utf8 | Encoding::Utf8Bom => encoding_rs::UTF_8.decode(body).0.into_owned(),
        Encoding::Gbk => encoding_rs::GBK.decode(body).0.into_owned(),
        Encoding::Utf16Le => encoding_rs::UTF_16LE.decode(body).0.into_owned(),
        Encoding::Utf16Be => encoding_rs::UTF_16BE.decode(body).0.into_owned(),
    }
}

/// 正文按目标格式转成磁盘字节：先归一换行，再按编码编码
pub fn encode_for_disk(text: &str, format: FileFormat) -> Result<Vec<u8>, ContractError> {
    let normalized = normalize_newlines(text, format.newline);
    match format.encoding {
        Encoding::Utf8 => Ok(normalized.into_bytes()),
        Encoding::Utf8Bom => {
            let mut bytes = Vec::with_capacity(normalized.len() + 3);
            bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            bytes.extend_from_slice(normalized.as_bytes());
            Ok(bytes)
        }
        Encoding::Gbk => encode_checked(
            encoding_rs::GBK,
            &normalized,
            "GBK",
            "正文含 GBK 无法表示的字符，未保存",
        ),
        Encoding::Utf16Le => encode_checked(
            encoding_rs::UTF_16LE,
            &normalized,
            "UTF-16 LE",
            "正文无法按 UTF-16 LE 编码，未保存",
        ),
        Encoding::Utf16Be => encode_checked(
            encoding_rs::UTF_16BE,
            &normalized,
            "UTF-16 BE",
            "正文无法按 UTF-16 BE 编码，未保存",
        ),
    }
}

fn encode_checked(
    encoder: &'static encoding_rs::Encoding,
    text: &str,
    label: &str,
    error: &str,
) -> Result<Vec<u8>, ContractError> {
    let (bytes, _, had_unmappable) = encoder.encode(text);
    if had_unmappable {
        return Err(ContractError::new(format!("{label}：{error}")));
    }
    Ok(bytes.into_owned())
}

/// 换行归一：先统一成 LF（顺带吃掉孤立的 CR），再按目标风格铺开
pub fn normalize_newlines(text: &str, newline: Newline) -> String {
    let unified = text.replace("\r\n", "\n").replace('\r', "\n");
    match newline {
        Newline::Lf => unified,
        Newline::Crlf => unified.replace('\n', "\r\n"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_bom_encodings() {
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend_from_slice("中\r\nA".encode_utf16().flat_map(|unit| {
            let bytes = unit.to_le_bytes();
            bytes.to_vec()
        }).collect::<Vec<u8>>().as_slice());
        let loaded = decode_with_format(&utf16);
        assert_eq!(loaded.format.encoding, Encoding::Utf16Le);
        assert_eq!(loaded.format.newline, Newline::Crlf);
        assert_eq!(loaded.text, "中\r\nA");
    }

    #[test]
    fn sniffs_gbk_when_utf8_fails() {
        let (bytes, _, _) = encoding_rs::GBK.encode("中文");
        let loaded = decode_with_format(&bytes);
        assert_eq!(loaded.format.encoding, Encoding::Gbk);
        assert_eq!(loaded.text, "中文");
    }

    #[test]
    fn first_newline_decides_eol() {
        assert_eq!(detect_newline("a\r\nb\nc"), Newline::Crlf);
        assert_eq!(detect_newline("a\nb\r\nc"), Newline::Lf);
        assert_eq!(detect_newline("no newline"), Newline::Lf);
    }

    #[test]
    fn encode_roundtrip_gbk_and_bom() {
        let format = FileFormat::new(Encoding::Gbk, Newline::Crlf);
        let bytes = encode_for_disk("中\n文", format).unwrap();
        let loaded = decode_with_format(&bytes);
        assert_eq!(loaded.text, "中\r\n文");
        assert_eq!(loaded.format, format);

        let format = FileFormat::new(Encoding::Utf8Bom, Newline::Lf);
        let bytes = encode_for_disk("中\n文", format).unwrap();
        assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        let loaded = decode_with_format(&bytes);
        assert_eq!(loaded.text, "中\n文");
        assert_eq!(loaded.format, format);
    }

    #[test]
    fn gbk_unmappable_is_an_error_not_a_silent_replacement() {
        let format = FileFormat::new(Encoding::Gbk, Newline::Lf);
        // 补充平面字符 GBK 无法表示
        let error = encode_for_disk("😀", format).unwrap_err();
        assert!(error.to_string().contains("GBK"));
    }
}
