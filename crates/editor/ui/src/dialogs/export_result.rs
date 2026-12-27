// 责任: 导出结果对话框的内容模型——格式选项、路径校验与"确认后交给宿主的 (路径, 格式)"。
// 不打开保存框（`rfd` 归 M5 宿主）、不写文件（services 的 DuckDB 导出接口负责）。
//
// 边界：格式三选一取自现状导出实现（csv / parquet / xlsx）；路径按**扩展名**判合法——
// 缺扩展名自动补上，扩展名与所选格式不符直接拒（不静默改扩展名，避免用户以为存的是另一种格式）。

/// 导出格式（与现状 `DuckDbExportFormat` 的三个取值一一对应）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Format {
    #[default]
    Csv,
    Parquet,
    Xlsx,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::Csv, Format::Parquet, Format::Xlsx];

    pub const fn extension(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Parquet => "parquet",
            Format::Xlsx => "xlsx",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Format::Csv => "CSV",
            Format::Parquet => "Parquet",
            Format::Xlsx => "XLSX",
        }
    }
}

/// 校验问题
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invalid {
    /// 当前没有结果可导出
    NoResult,
    /// 路径为空
    EmptyPath,
    /// 扩展名与所选格式不符（带期望扩展名）
    ExtensionMismatch { expected: &'static str },
}

impl Invalid {
    pub fn label(&self) -> String {
        match self {
            Invalid::NoResult => "当前没有结果可导出".to_string(),
            Invalid::EmptyPath => "请填写保存路径".to_string(),
            Invalid::ExtensionMismatch { expected } => {
                format!("扩展名与所选格式不符（应为 .{expected}）")
            }
        }
    }
}

/// 对话框快照
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Export {
    has_result: bool,
    path: String,
    format: Format,
}

impl Export {
    pub fn new(has_result: bool) -> Self {
        Self {
            has_result,
            path: String::new(),
            format: Format::default(),
        }
    }

    pub fn format(&self) -> Format {
        self.format
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn set_format(&mut self, format: Format) {
        self.format = format;
    }

    pub fn set_path(&mut self, path: impl Into<String>) {
        self.path = path.into();
    }

    /// 校验并给出最终路径（缺扩展名补上；扩展名不符报错）
    pub fn validate(&self) -> Result<String, Invalid> {
        if !self.has_result {
            return Err(Invalid::NoResult);
        }
        let path = self.path.trim();
        if path.is_empty() {
            return Err(Invalid::EmptyPath);
        }
        let expected = self.format.extension();
        let actual_ext = std::path::Path::new(path)
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase());
        match actual_ext {
            None => Ok(format!("{path}.{expected}")),
            Some(ext) if ext == expected => Ok(path.to_string()),
            Some(_) => Err(Invalid::ExtensionMismatch { expected }),
        }
    }

    /// 确认（可点判据 + 返回值）；不合法返回 `Err`
    pub fn confirm(&self) -> Result<(String, Format), Invalid> {
        self.validate().map(|path| (path, self.format))
    }
}

/// 默认文件名（文档标题去掉旧扩展名 + 所选格式扩展名；标题为空时用 `result`）
pub fn default_file_name(title: &str, format: Format) -> String {
    let stem = std::path::Path::new(title.trim())
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("result");
    let stem = if stem.trim().is_empty() {
        "result"
    } else {
        stem
    };
    format!("{stem}.{}", format.extension())
}
