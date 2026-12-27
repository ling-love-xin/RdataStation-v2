// 责任: 定义分析笔记的单元（CellSpec / Cell）与 `.rdsnote` 落盘形状（v2 直读、v1 兼容迁移）。
//
// 边界（设计 §3.3 / §3.4）：
//   - 这里只放**文档数据**：单元 id / 语言 / 执行源覆盖 / 正文。单元的**输出与运行状态**属于会话，
//     既不住在这里也不落盘（输出是 `result::RichOutput`，状态归 runtime 的 notebook runner）。
//   - 执行源属于**单元级覆盖**（`exec_override`，`None` = 继承会话）；文档级不存执行绑定。
//   - 落盘语言存**持久化键**（"sql" / "python" / "markdown" …），不是展示名；读盘时经注册表解析，
//     解析不到就报错，不做"猜一个最像的"。
//
// 兼容事实（`crates/editor/src/notebook/cell.rs` 实测）：
//   v1 单元用 `kind: "sql" | "text"`，v2 改为 `language` + `execution_source`；
//   v1 的 `sql` → `sql`，其余 → `markdown`（老代码的迁移口径，原样继承，不改写历史文件的语义）。

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::ids::{ConnRef, KernelRef, LangId};
use crate::session::ExecTarget;

/// `.rdsnote` 当前格式版本
pub const NOTEBOOK_VERSION: u32 = 2;

/// v1 的版本号（只读迁移用）
const LEGACY_VERSION: u64 = 1;

/// 默认会话 id（与老文件同口径）
pub const DEFAULT_SESSION_ID: &str = "default";

/// 单元规格：语言 + 执行源覆盖
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellSpec {
    lang: LangId,
    exec_override: Option<ExecTarget>,
}

impl CellSpec {
    /// 继承会话执行源（最常见：整份笔记跑在同一个连接 / 内核上）
    pub const fn new(lang: LangId) -> Self {
        Self {
            lang,
            exec_override: None,
        }
    }

    /// 本单元单独指定执行源（例如笔记整体跑 Python 内核，但某个单元跑 SQL 连接）
    pub fn with_override(mut self, target: ExecTarget) -> Self {
        self.exec_override = Some(target);
        self
    }

    pub fn lang(&self) -> LangId {
        self.lang
    }

    pub fn exec_override(&self) -> Option<&ExecTarget> {
        self.exec_override.as_ref()
    }

    pub fn is_inherited(&self) -> bool {
        self.exec_override.is_none()
    }
}

/// 一个单元（文档数据）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    id: String,
    spec: CellSpec,
    body: String,
}

impl Cell {
    /// `id` 由调用方在**新建时**生成并终身不变（不能用下标当身份，重排就错位）
    pub fn new(id: impl Into<String>, spec: CellSpec, body: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            spec,
            body: body.into(),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn spec(&self) -> &CellSpec {
        &self.spec
    }

    pub fn body(&self) -> &str {
        &self.body
    }

    /// 改正文；`id` 与执行源覆盖不变
    pub fn set_body(&mut self, body: impl Into<String>) {
        self.body = body.into();
    }

    pub fn set_spec(&mut self, spec: CellSpec) {
        self.spec = spec;
    }
}

/// 落盘用的执行源（只有可持久化的两种：连接 / 内核）
///
/// `Process` 是一次性的本地进程（解释器 + 参数），写进 `.rdsnote` 等于把某台机器的路径变成
/// 文档的一部分；因此写入期**如实拒绝**（`NoteError::ProcessNotPersistable`），不静默丢弃。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "lowercase")]
pub enum ExecSourceFile {
    Connection(String),
    Kernel(String),
}

/// 落盘的单元形状（不带输出与运行状态）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellFile {
    pub id: String,
    /// 语言持久化键（"sql" / "python" / "markdown" …）
    pub language: String,
    /// 单元级执行源覆盖；`None` = 继承会话（v1 文件无此字段，读盘补 `None`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_source: Option<ExecSourceFile>,
    pub body: String,
}

/// `.rdsnote` 里的会话段
///
/// 兼容保留：老文件带 `id` / `default_connection` / `env` / `default_kernel`。模型层只负责把
/// 这些字节搬到运行时，**不解释**它们（执行绑定属于会话，见设计 §3.2）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NoteSessionFile {
    pub id: String,
    pub default_connection: Option<String>,
    pub env: Option<String>,
    pub default_kernel: Option<String>,
}

impl Default for NoteSessionFile {
    fn default() -> Self {
        Self {
            id: DEFAULT_SESSION_ID.to_string(),
            default_connection: None,
            env: None,
            default_kernel: None,
        }
    }
}

/// `.rdsnote` 顶层形状
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotebookFile {
    pub version: u32,
    #[serde(default)]
    pub session: NoteSessionFile,
    #[serde(default)]
    pub cells: Vec<CellFile>,
}

/// 读盘 / 写入失败的原因（一律显式，不猜）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteError {
    /// JSON 本身不合法
    Json(String),
    /// 没有 `version` 字段（无法识别格式）
    MissingVersion,
    /// 版本号不在支持范围内（当前 1 迁移 / 2 直读）
    UnknownVersion(u64),
    /// 语言键在注册表里找不到
    UnknownLanguage(String),
    /// 该单元的执行源不可持久化（`Process`）
    ProcessNotPersistable(String),
}

impl fmt::Display for NoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NoteError::Json(detail) => write!(f, "解析 .rdsnote 失败：{detail}"),
            NoteError::MissingVersion => f.write_str("缺少 version 字段，无法识别 .rdsnote 格式"),
            NoteError::UnknownVersion(v) => write!(
                f,
                "不认识的 .rdsnote 版本 {v}（当前支持 1（迁移）与 {NOTEBOOK_VERSION}）"
            ),
            NoteError::UnknownLanguage(key) => {
                write!(f, "单元语言 {key:?} 未注册（不是可持久化的语言键）")
            }
            NoteError::ProcessNotPersistable(cell_id) => write!(
                f,
                "单元 {cell_id} 的执行源是本地进程，不能写进 .rdsnote（请改为连接或内核）"
            ),
        }
    }
}

impl std::error::Error for NoteError {}

impl CellFile {
    /// 单元 → 落盘形状；`Process` 覆盖如实报错
    pub fn from_cell(cell: &Cell) -> Result<Self, NoteError> {
        let execution_source = match cell.spec.exec_override() {
            None => None,
            Some(ExecTarget::Connection(c)) => {
                Some(ExecSourceFile::Connection(c.as_str().to_string()))
            }
            Some(ExecTarget::Kernel(k)) => Some(ExecSourceFile::Kernel(k.as_str().to_string())),
            Some(ExecTarget::Process(_)) => {
                return Err(NoteError::ProcessNotPersistable(cell.id.to_string()));
            }
        };
        Ok(Self {
            id: cell.id.clone(),
            language: cell.spec.lang().as_str().to_string(),
            execution_source,
            body: cell.body.clone(),
        })
    }

    /// 落盘形状 → 单元；语言经 `resolve` 到注册表，解析不到是错误
    pub fn into_cell(self, resolve: impl Fn(&str) -> Option<LangId>) -> Result<Cell, NoteError> {
        let lang = match resolve(self.language.as_str()) {
            Some(lang) => lang,
            None => return Err(NoteError::UnknownLanguage(self.language)),
        };
        let mut spec = CellSpec::new(lang);
        if let Some(source) = self.execution_source {
            spec = match source {
                ExecSourceFile::Connection(id) => {
                    spec.with_override(ExecTarget::Connection(ConnRef::new(id)))
                }
                ExecSourceFile::Kernel(id) => {
                    spec.with_override(ExecTarget::Kernel(KernelRef::new(id)))
                }
            };
        }
        Ok(Cell::new(self.id, spec, self.body))
    }
}

impl NotebookFile {
    /// 一份笔记（顶层版本号永远是当前版本）
    pub fn new(session: NoteSessionFile, cells: Vec<CellFile>) -> Self {
        Self {
            version: NOTEBOOK_VERSION,
            session,
            cells,
        }
    }

    /// 内存单元 → 落盘形态（保持顺序）
    pub fn from_cells(session: NoteSessionFile, cells: &[Cell]) -> Result<Self, NoteError> {
        let mut files = Vec::with_capacity(cells.len());
        for cell in cells {
            files.push(CellFile::from_cell(cell)?);
        }
        Ok(Self::new(session, files))
    }

    /// 落盘形态 → 内存单元（`resolve` 通常是 `lang::registry` 的查找函数）
    pub fn into_cells(
        &self,
        resolve: impl Fn(&str) -> Option<LangId>,
    ) -> Result<Vec<Cell>, NoteError> {
        self.cells
            .iter()
            .cloned()
            .map(|file| file.into_cell(&resolve))
            .collect()
    }

    pub fn to_json(&self) -> Result<String, NoteError> {
        serde_json::to_string_pretty(self).map_err(|e| NoteError::Json(e.to_string()))
    }
}

/// 解析 `.rdsnote` 文本：v1 迁移到 v2，其它版本如实拒绝
pub fn parse(text: &str) -> Result<NotebookFile, NoteError> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| NoteError::Json(e.to_string()))?;
    let version = value
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .ok_or(NoteError::MissingVersion)?;
    if version == LEGACY_VERSION {
        let v1: NotebookFileV1 =
            serde_json::from_value(value).map_err(|e| NoteError::Json(format!("v1: {e}")))?;
        let cells = v1
            .cells
            .into_iter()
            .map(|cell| CellFile {
                id: cell.id,
                language: if cell.kind == "sql" {
                    "sql"
                } else {
                    "markdown"
                }
                .to_string(),
                execution_source: None,
                body: cell.body,
            })
            .collect();
        return Ok(NotebookFile::new(v1.session, cells));
    }
    if version == u64::from(NOTEBOOK_VERSION) {
        return serde_json::from_value(value).map_err(|e| NoteError::Json(e.to_string()));
    }
    Err(NoteError::UnknownVersion(version))
}

/// v1 顶层形状（只读迁移用）
#[derive(Debug, Deserialize)]
struct NotebookFileV1 {
    #[serde(default)]
    session: NoteSessionFile,
    #[serde(default)]
    cells: Vec<CellFileV1>,
}

/// v1 单元形状：`kind` 取代 `language`，没有 `execution_source`
#[derive(Debug, Deserialize)]
struct CellFileV1 {
    id: String,
    kind: String,
    body: String,
}
