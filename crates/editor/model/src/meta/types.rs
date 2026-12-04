// 责任: 文档级元数据的类型形状——便携层（随文件走）与本机层（不随文件走）两套结构，
// 只定义数据形状、serde 形状与默认值，不含解析、不含 I/O、不碰 GPUI。
//
// 口径（为什么分两层而不是一份）：
// - 便携层（[`DocMeta`]）只放"跟着文件该走的东西"：语言 / 编码 / 换行 / 缩进 / 书签 / 绑定意图。
//   它随 sidecar 一起被复制、归档、进版本库，换成别人打开也有意义。
// - 本机层（[`LocalDocState`]）只放"换个环境就该重来"的东西：上次实际用的连接、光标 / 选区、
//   折叠、字号、结果集布局、上次执行模式与行号、schema。它进项目 `.RSmeta/doc-meta/`，
//   不随文件流动——否则会把 A 的库绑定和视图偏好带给 B（旧 `file_meta` 的 `last_connection`
//   就是把"记忆"写进"随文件走"的载体，这是本轮要纠正的第一个缺陷）。
// - 指纹（[`ConnFingerprint`]）只存 `endpoint_digest`，不存明文 host：sidecar 会进版本库 /
//   归档，内网地址是泄露面。摘要由宿主侧现算（model 不引入摘要依赖）。
// - 行号基：书签对外 1 基（旧 sidecar 同基、人读习惯），进内核 `GutterMarker` 前统一 -1；
//   折叠范围用 0 基（与 `fold::FoldSpan` / 内核同基），不在这里再引入第二套基。

use serde::{Deserialize, Serialize};

/// 便携层结构版本（升级时递增，并配合迁移；值与 `file-meta` 的 `schema_version` 无关——
/// 后者是 sidecar 外壳的版本，这里只描述 `editor.*` 命名空间里的载荷）
pub const CURRENT_SCHEMA_VERSION: u32 = 2;

fn default_schema_version() -> u32 {
    CURRENT_SCHEMA_VERSION
}

/// 连接身份（宿主从连接领域模型取出的只读快照；model 碰不到密码、连接串与明文 host）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnIdentity {
    pub id: String,
    /// 连接显示名（可能被用户改名，只用于展示，不参与匹配）
    pub label: String,
    /// 方言名（`postgres` / `mysql` / `duckdb` …）
    pub dialect: String,
    /// 端点摘要（宿主侧 `sha256(dialect|host|port|database)`，16 位以上十六进制串）
    pub endpoint_digest: String,
    /// 库名 / 文件库标识（无此概念的方言为 `None`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
}

/// 写入元数据的绑定指纹（比 [`ConnIdentity`] 少一个 id：指纹回答"是哪一台库"，id 回答"本机哪条连接"）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnFingerprint {
    pub dialect: String,
    pub endpoint_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    /// 写入时的连接显示名（给人看的线索：解析失败时面板上说明"上次是 pg-prod"）
    pub label: String,
}

/// 钉住：用户明确指定"这份文件只连这条"，解析失败也不自动换
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pinned {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<ConnFingerprint>,
}

/// 绑定意图：声明的目标（可跨机）+ 钉住（不猜）
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BindingIntent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared: Option<ConnFingerprint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<Pinned>,
}

/// 书签（1 基行号）
///
/// `anchor` 是行文本指纹（[`crate::meta::resolve::anchor_of`]）：打开时行号对不上就按锚点找回，
/// 找不到才判"已丢失"。空串 = 该行是空行 / 无锚点，退化为按行号直用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    /// 行号（1 基）
    pub line: usize,
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub anchor: String,
}

/// 便携层：跟着文件走的元数据
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocMeta {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// 语言覆盖（认扩展名之外时用；`None` = 按路径判）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// 运行期模式覆盖（`DocMeta.mode`，值取 `Mode::key()`：`text` / `sql` / `analysis`；
    /// `None` = 按扩展名 / 预设推断）
    ///
    /// 与 `language` 是两个轴：模式只决定外壳（单元卡 / 结果区形态），不影响着色与执行语义。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// 文档方言覆盖（A2：语言 `sql` 下的写法，值取 `SqlDialect::name()`：
    /// `postgres` / `mysql` / `athena` …；`None` = 按绑定连接方言，未绑则标准 SQL）
    ///
    /// 与 `language` / `mode` 是三个轴：语言决定"怎么读"，方言决定"按哪家的规则解析
    /// 与转译"，模式决定外壳。方言只是解析口径的覆盖，**不参与执行**——真正跑库时
    /// 仍按连接自己的方言拼语句（共识 §2.3 / §12.6）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialect: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_size: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hard_tabs: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bookmarks: Vec<Bookmark>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<BindingIntent>,
}

impl Default for DocMeta {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            language: None,
            mode: None,
            dialect: None,
            encoding: None,
            newline: None,
            tab_size: None,
            hard_tabs: None,
            bookmarks: Vec::new(),
            binding: None,
        }
    }
}

impl DocMeta {
    /// 这份文件有没有值得随文件走的元数据（空则不必建 sidecar）
    pub fn is_empty(&self) -> bool {
        self.language.is_none()
            && self.mode.is_none()
            && self.dialect.is_none()
            && self.encoding.is_none()
            && self.newline.is_none()
            && self.tab_size.is_none()
            && self.hard_tabs.is_none()
            && self.bookmarks.is_empty()
            && self.binding.is_none()
    }
}

/// 上次实际使用的连接（本机记忆：换机不该继承）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastUsed {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<ConnFingerprint>,
    /// 写入时的本地毫秒时间戳（由服务层填；model 不取系统时间）
    #[serde(default)]
    pub at_ms: u64,
}

/// 折叠范围（0 基、闭区间，与 `fold::FoldSpan` 同基）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoldSpan {
    pub start_line: usize,
    pub end_line: usize,
}

/// 光标位置（0 基，与内核同基；面板展示时 +1）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CursorSpot {
    pub line: usize,
    pub column: usize,
}

/// 选区（字节偏移半开区间，与内核 `selected_range` 同口径）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selection {
    pub start: usize,
    pub end: usize,
}

/// 本机视图偏好（折叠 / 字号）
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ViewNote {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folds: Vec<FoldSpan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f32>,
}

/// 结果区布局（列序 / 列宽 / 隐藏 / 冻结 / 分栏高度 / 筛选存档）
///
/// 字段语义沿用旧 A12 `SavedSession`（`crates/editor/src/notebook/session.rs:82-131`），
/// 但只进本机层：列宽是"这台机器的屏幕上的事"，不该随文件提交。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ResultLayout {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub column_order: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub column_widths: Vec<(String, f32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub column_hidden: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub column_frozen: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f32>,
    /// 筛选存档（面板侧的编码串，本层不解释，原样往返）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_filter: Option<String>,
}

impl ResultLayout {
    pub fn is_empty(&self) -> bool {
        self.column_order.is_empty()
            && self.column_widths.is_empty()
            && self.column_hidden.is_empty()
            && self.column_frozen.is_empty()
            && self.height.is_none()
            && self.saved_filter.is_none()
    }
}

/// 本机层：换机就重来的状态
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LocalDocState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used: Option<LastUsed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<CursorSpot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<Selection>,
    #[serde(default, skip_serializing_if = "ViewNote::is_empty")]
    pub view: ViewNote,
    /// 上次执行模式（`current` / `all` / `selection`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_line: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    #[serde(default, skip_serializing_if = "ResultLayout::is_empty")]
    pub result: ResultLayout,
}

impl ViewNote {
    pub fn is_empty(&self) -> bool {
        self.folds.is_empty() && self.font_size.is_none()
    }
}

impl LocalDocState {
    pub fn is_empty(&self) -> bool {
        self.last_used.is_none()
            && self.cursor.is_none()
            && self.selection.is_none()
            && self.view.is_empty()
            && self.execution_mode.is_none()
            && self.last_line.is_none()
            && self.schema.is_none()
            && self.result.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只有方言也必须建 sidecar：`is_empty` 漏一项就等于"用户选的写法重开就丢"
    #[test]
    fn a_dialect_alone_is_worth_a_sidecar() {
        let mut meta = DocMeta::default();
        assert!(meta.is_empty(), "全空才不建 sidecar");
        meta.dialect = Some("postgres".into());
        assert!(!meta.is_empty(), "只有方言时也要落盘");
    }

    /// 未设方言不写空字段（老文件不该因为新字段多出一行）；设了就原样往返
    #[test]
    fn dialect_is_omitted_when_absent_and_round_trips_when_set() {
        let plain = DocMeta::default();
        let Ok(json) = serde_json::to_string(&plain) else {
            panic!("空元数据必须可序列化");
        };
        assert!(!json.contains("dialect"), "未设方言时不得写空字段：{json}");

        let set = DocMeta {
            dialect: Some("athena".into()),
            ..Default::default()
        };
        let Ok(json) = serde_json::to_string(&set) else {
            panic!("带方言的元数据必须可序列化");
        };
        assert!(json.contains("\"dialect\":\"athena\""), "{json}");
        let Ok(back) = serde_json::from_str::<DocMeta>(&json) else {
            panic!("刚写出的 JSON 必须能读回");
        };
        assert_eq!(back.dialect.as_deref(), Some("athena"));
    }
}
