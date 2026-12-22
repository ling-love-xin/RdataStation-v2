// ==================== 出口方法 ====================

use super::*;

impl MockEngine {
    /// 将临时表保存到用户表配置本
    ///
    /// 文件名 = **用户输入的表名** + 扩展名（`{表名}.{ext}`），不加任何前后缀、不掺时间戳；
    /// 同名文件已存在时按 `{表名} (2).{ext}`、`{表名} (3).{ext}`… 递增，**绝不覆盖**既有文件。
    /// 返回**落盘文件路径**（供面板显示具体位置）。
    ///
    /// 表名仅做落盘所必需的兜底：Windows 非法字符（`< > : " / \ | ? *`）替换为 `_`，
    /// 尾部点与空格去掉；其余逐字保留。显示名为空时退回临时表名（去掉 `temp_mock_` 前缀）。
    pub fn save_to_scratchpad(
        temp_table_name: &str,
        display_name: &str,
        format: &MockExportFormat,
        scratchpad_dir: &str,
    ) -> MockResult<String> {
        let ext = match format {
            MockExportFormat::Csv => "csv",
            MockExportFormat::Parquet => "parquet",
            MockExportFormat::Xlsx => "xlsx",
            MockExportFormat::SqlInsert => "sql",
            // `Table` 是引擎内部用法（内存库内建表），文件出口不列出它；保留映射只为穷尽 match。
            MockExportFormat::Table => "duckdb",
        };
        let raw_name = display_name.trim();
        let stem = file_stem(raw_name, temp_table_name);
        let output_path = unique_path(scratchpad_dir, &stem, ext);

        // 文件里的表名取**用户写的表名**（SQL INSERT 的 `INSERT INTO` 用），不是净化后的文件名；
        // 显示名为空时不传，由 `export` 退回临时表名。
        let table_for_file = if raw_name.is_empty() {
            None
        } else {
            Some(raw_name)
        };
        Self::export(temp_table_name, format, Some(&output_path), table_for_file)?;
        Ok(output_path)
    }
}

/// 给「导出到默认目录」的落点加序号：`orders.csv` → `orders (2).csv`。
///
/// 导出与草稿箱同一口径：文件名就是**用户写的表名 + 扩展名**，无前后缀、无时间戳；
/// 撞名只在落盘这一层递增序号，**绝不覆盖**既有文件（表名由用户自己掌握，静默覆盖等于删别人的文件）。
/// 路径没有目录段（`orders.csv` 这种相对名）时按当前目录判定。
pub fn unique_export_path(path: &str) -> String {
    let p = std::path::Path::new(path);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ext = p
        .extension()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    if stem.is_empty() || ext.is_empty() {
        return path.to_string();
    }
    let dir = p
        .parent()
        .map(|d| d.to_string_lossy().to_string())
        .unwrap_or_default();
    if dir.is_empty() {
        unique_path(".", &stem, &ext)
    } else {
        unique_path(&dir, &stem, &ext)
    }
}

/// 落盘用的文件基名：显示名为空 → 临时表名去前缀；含 Windows 非法字符 → 换成 `_`。
fn file_stem(raw_name: &str, temp_table_name: &str) -> String {
    let fallback = || {
        let name = temp_table_name.trim_start_matches(TEMP_MOCK_PREFIX);
        if name.is_empty() {
            "未命名表".to_string()
        } else {
            name.to_string()
        }
    };
    if raw_name.is_empty() {
        return fallback();
    }
    let cleaned: String = raw_name
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    // Windows 不允许文件名以点或空格结尾
    let trimmed = cleaned.trim_end_matches(|c| c == '.' || c == ' ');
    if trimmed.is_empty() {
        fallback()
    } else {
        trimmed.to_string()
    }
}

/// 第一个不存在的候选路径：`{dir}/{stem}.{ext}` → `{dir}/{stem} (2).{ext}` → `(3)`…
fn unique_path(dir: &str, stem: &str, ext: &str) -> String {
    let first = format!("{dir}/{stem}.{ext}");
    if !std::path::Path::new(&first).exists() {
        return first;
    }
    let mut n: u32 = 2;
    loop {
        let candidate = format!("{dir}/{stem} ({n}).{ext}");
        if !std::path::Path::new(&candidate).exists() {
            return candidate;
        }
        n += 1;
    }
}
