// 责任: 可恢复文档快照（`SavedDoc`）——「关掉进程再打开，这份文档该以什么样子回来」的唯一
// 数据形状与判据。本模块只定数据与判断：不做 I/O（落盘归宿主），不做旧列映射（`EditorContext`
// 的字符串列 ↔ 本结构归 `crates/app` 的会话端口）。
//
// 收什么（文档事实）：路径 / 规格（形态 + 语言）/ 内容 / 光标 / 选区 / 连接绑定 / 执行通道 /
// schema 绑定 / 缩进宽度与制表符 / 工具栏布局（编码串，见 `crate::toolbar::ToolbarLayout`）。
// 不收什么：结果集的展示偏好（列序 / 列宽 / 隐藏 / 冻结 / 分栏高度 / 筛选存档）。那属于结果集
// 模块，随该模块整体调整时再接（用户 2026-11-29 口径：结果集细节暂不处理）。
//
// 偏移口径：`cursor` 与 `selection` 都是**字节偏移**（与内核 `text()` 同一坐标系）。会话里的
// 内容可能比当前短（外部改动 / 截断），恢复一律经 [`SavedDoc::fitted`] 钳制，不在调用点各钳一次。

use std::path::{Path, PathBuf};

use crate::channel::ExecChannel;
use crate::spec::DocSpec;
use crate::toolbar::ToolbarLayout;

/// 缩进宽度默认值（与内核 tab 宽度、旧会话口径同值）
pub const DEFAULT_TAB_SIZE: usize = 2;

/// 一份可恢复的文档快照
///
/// 只派 `PartialEq`（不含 `f32` 等不可比量），便于测试直接比整份。
#[derive(Debug, Clone, PartialEq)]
pub struct SavedDoc {
    /// 会话标识：有路径的文档用路径键（见 [`SavedDoc::key_of`]），重启后仍指同一文件
    pub key: String,
    /// 文档路径；`None` = 未命名（**不恢复**：重启后没有"某份没名字的文档"这回事）
    pub path: Option<PathBuf>,
    /// 文档规格（形态 + 语言）。旧库的 `mode` 字符串要映射成它，映射不在本模块
    pub spec: DocSpec,
    /// 执行通道（文档级属性：这份文档发到哪，重启不能默默回退源库）
    pub channel: ExecChannel,
    /// 连接绑定；`None` = 跟随当前连接。恢复侧要校验它是否还在连接列表里
    pub connection: Option<String>,
    /// 文档全文
    pub content: String,
    /// 光标（字节偏移）
    pub cursor: usize,
    /// 选区（字节区间，`start <= end`；`None` = 无选区）
    pub selection: Option<(usize, usize)>,
    /// schema 绑定；`None` = 连接默认 schema
    pub schema: Option<String>,
    /// 缩进宽度；`None` = 旧会话没存过（恢复时不覆盖当前）
    pub tab_size: Option<usize>,
    /// 缩进是否制表符；`None` = 旧会话没存过（恢复时不覆盖当前）
    pub hard_tabs: Option<bool>,
    /// 工具栏布局的编码串（[`ToolbarLayout::encode`] 的形态，与旧库同格式）；`None` = 旧会话
    /// 没存过（恢复时保持默认布局）。存编码串而不是结构体：落盘列是 TEXT，且旧会话能直接解码
    pub toolbar: Option<String>,
}

impl SavedDoc {
    /// 路径归一键
    ///
    /// Windows 上大小写不敏感（`D:\a.sql` 与 `d:\A.SQL` 是同一文件），故转小写；分隔符统一成
    /// `/` 便于比较。**不做 canonicalize**：那是 I/O，且文件可能还没落盘——调用方应传已规范化
    /// 的绝对路径。
    pub fn key_of(path: &Path) -> String {
        let text = path.to_string_lossy().replace('\\', "/");
        if cfg!(windows) {
            text.to_lowercase()
        } else {
            text
        }
    }

    /// 这份快照值得落库 / 值得恢复吗
    ///
    /// 判据对齐旧 `worth_saving`（**去掉结果集存档那一项**）：内容非空白 / 光标不在 0 / 有选区 /
    /// 绑了 schema / 缩进显式非默认（宽 ≠ 默认 或 制表符）/ 工具栏布局 ≠ 默认布局。未命名文档恒
    /// 为 `false`。
    ///
    /// 工具栏那一项按**编码串**比较：`None` = 旧会话没这列，不算"改过"；只有显式非默认才算
    /// （用户花时间排的布局重启后不该丢）。
    pub fn worth_saving(&self) -> bool {
        if self.path.is_none() {
            return false;
        }
        !self.content.trim().is_empty()
            || self.cursor > 0
            || self.selection.is_some()
            || self.schema.is_some()
            || self.tab_size.is_some_and(|size| size != DEFAULT_TAB_SIZE)
            || self.hard_tabs == Some(true)
            || self
                .toolbar
                .as_deref()
                .is_some_and(|code| code != ToolbarLayout::default_layout().encode())
    }

    /// 按**当前**文本长度钳制偏移（会话内容可能已被外部改短）
    ///
    /// 口径对齐旧 `restore_session`：光标与区间两端各自 `min(len)`，**不交换、不丢弃**——内核
    /// 的选区就是同一坐标系上的两个端点。
    pub fn fitted(&self, len: usize) -> Self {
        let mut next = self.clone();
        next.cursor = self.cursor.min(len);
        next.selection = self
            .selection
            .map(|(start, end)| (start.min(len), end.min(len)));
        next
    }

    /// 快照自带的键是否由它自己的路径算出（旧库里 key 与 path 必须同源）
    ///
    /// 用途：从存储读回时做一次自检——`key` 是路径键，若两者对不上，说明这一行是别的写者按
    /// 另一套规则落的，恢复时不该按这份 `key` 找文档。
    pub fn key_matches_path(&self) -> bool {
        match self.path.as_deref() {
            Some(path) => Self::key_of(path) == self.key,
            None => false,
        }
    }
}
