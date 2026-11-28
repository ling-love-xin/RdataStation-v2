// 责任: `FilePort` 的磁盘实现——读（编码嗅探）/ 写（先落临时文件再替换）/ 大小 / 存在性。
//
// 读的口径（与旧 `support::encoding::decode_bytes` 一致）：BOM 优先（UTF-8 / UTF-16LE / UTF-16BE），
// 否则先按严格 UTF-8 试解，有错才按 GBK 解。返回值是**内核格式**：换行保持原样，换行检测不在这里做。
//
// 写的口径：契约只有 `write(path, text)`，没有编码参数，所以统一按 **UTF-8（无 BOM）** 落盘。
// 这意味"GBK 打开的文件保存后变 UTF-8"——与旧实现（按文档级 `SaveFormat` 回写原编码）不同，
// 是**已知缺口**：文档级编码要进 `DocSpec`/`Doc` 才能回写，属 A 类数据面；本端口先保证内容正确。
//
// 原子性：新内容先写同目录临时文件，成功后再替换目标。替换在 Windows 上若因目标存在失败，
// 退一步"删目标再改名"——窗口极短，且失败时临时文件仍在，不会出现"写了一半的正式文件"。

use std::fs;
use std::path::{Path, PathBuf};

use editor_model::contract::svc::FilePort;
use editor_model::contract::ContractError;

/// 磁盘文件端口
#[derive(Debug, Default, Clone, Copy)]
pub struct DiskFiles;

impl FilePort for DiskFiles {
    fn read(&self, path: &str) -> Result<String, ContractError> {
        let bytes = fs::read(path).map_err(|error| ContractError::new(file_error(path, &error)))?;
        Ok(decode(&bytes))
    }

    fn write(&self, path: &str, text: &str) -> Result<(), ContractError> {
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
        let temp = parent.join(format!(
            ".{name}.rds-tmp-{}",
            std::process::id()
        ));
        fs::write(&temp, text.as_bytes())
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

/// 字节 → 文本（BOM 优先，严格 UTF-8 其次，GBK 兜底）
pub fn decode(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return encoding_rs::UTF_8.decode(&bytes[3..]).0.into_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return encoding_rs::UTF_16LE.decode(&bytes[2..]).0.into_owned();
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return encoding_rs::UTF_16BE.decode(&bytes[2..]).0.into_owned();
    }
    let (text, _, had_errors) = encoding_rs::UTF_8.decode(bytes);
    if !had_errors {
        return text.into_owned();
    }
    encoding_rs::GBK.decode(bytes).0.into_owned()
}
