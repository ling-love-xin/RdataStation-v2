// 责任: `FilePort` 的磁盘实现——读（编码与换行识别）/ 写（按格式转码，先落临时文件再替换）/ 大小 / 存在性。
//
// 转码与判定**不在这里**：`editor_services::fs` 是唯一实现（BOM → 严格 UTF-8 → chardetng
// 判定 → GBK 兜底；UTF-16 手写编码）。本文件只做三件事：把 trait 的 `&str` 路径接到
// `&Path`、把 `FsError` 翻成 `ContractError`、"存在性/大小"这类不进转码层的查询。
//
// 历史（2026-12-26）：本文件曾自带一套 `detect_and_decode` / `encode_for_disk`，与
// `editor_services::fs` 判定口径重复，并且 UTF-16 保存路径误用 `encoding_rs::UTF_16LE.encode()`
// （WHATWG 里 UTF-16 的输出编码是 UTF-8 → 实际写 UTF-8 字节却标称 UTF-16）。
// 现在只委托，重复实现已删。

use std::path::Path;

use editor_model::contract::svc::{FilePort, LoadedText};
use editor_model::contract::ContractError;
use editor_model::doc::FileFormat;

/// 磁盘文件端口
#[derive(Debug, Default, Clone, Copy)]
pub struct DiskFiles;

impl FilePort for DiskFiles {
    fn read(&self, path: &str) -> Result<LoadedText, ContractError> {
        let loaded = editor_services::fs::read_text(Path::new(path)).map_err(contract_error)?;
        Ok(LoadedText {
            text: loaded.text,
            format: loaded.format,
        })
    }

    fn write(&self, path: &str, text: &str, format: FileFormat) -> Result<(), ContractError> {
        editor_services::fs::write_text(Path::new(path), text, format).map_err(contract_error)
    }

    /// `Reopen with Encoding`：强制按 `encoding` 解码（解出乱码也是用户的明确选择）
    fn read_with(
        &self,
        path: &str,
        encoding: editor_model::doc::Encoding,
    ) -> Result<LoadedText, ContractError> {
        let loaded = editor_services::fs::read_text_with(Path::new(path), encoding)
            .map_err(contract_error)?;
        Ok(LoadedText {
            text: loaded.text,
            format: loaded.format,
        })
    }

    fn size(&self, path: &str) -> Result<u64, ContractError> {
        std::fs::metadata(path)
            .map(|meta| meta.len())
            .map_err(|error| ContractError::new(format!("{path}：{error}")))
    }

    fn exists(&self, path: &str) -> bool {
        Path::new(path).exists()
    }
}

/// `FsError` 已带路径与人读原因，直接透传（不再拼一层"文件错误"）
fn contract_error(error: editor_services::fs::FsError) -> ContractError {
    ContractError::new(error.to_string())
}

#[cfg(test)]
mod tests {
    //! 只测"端口接线"：转码矩阵的判据在 `editor-services` 的 `fs_encoding` / `fs_persist`。

    use super::*;

    #[test]
    fn read_reports_gbk_and_crlf() {
        let dir = std::env::temp_dir().join(format!("rds-files-port-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("gbk.sql");
        let (bytes, _, _) = encoding_rs::GBK.encode("select '中文';\r\nselect 2;");
        std::fs::write(&path, &bytes).unwrap();

        let loaded = DiskFiles
            .read(path.to_str().unwrap())
            .expect("读 GBK 文件");
        assert_eq!(loaded.format.encoding, editor_model::doc::Encoding::Gbk);
        assert_eq!(loaded.format.newline, editor_model::doc::Newline::Crlf);
        assert!(loaded.text.starts_with("select '中文'"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
