// 责任: 历史域的数据形状与文案判据（查询条件 / 列表项 / 预览 / 耗时 / 行数 / 来源 / 驱动 / 参与源）。
//
// 边界：
//   - 本模块**零依赖**（只用 `exec_channel` 判通道），不做时区换算、不读盘、不碰 UI；
//     "N 分钟前 / 09-17 06:00" 这类相对时间需要本地时区，归宿主（`crates/app`）算；
//   - 形状在这里只定义一次（契约层），宿主实现 `HistoryPort`、UI 只渲染，各自不得自造一份。

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::channel::ExecChannel;

/// 预览最长多少字符（列表是单行的，再长就截断）
pub const PREVIEW_CHARS: usize = 72;

/// 历史面板一页取多少条（「加载更多」按这个步长翻页）
///
/// 带 `EXEC_HISTORY_` 前缀：仓里 `PAGE_SIZE`（导航分页 / 审计页 / 日志对话框）与
/// `HISTORY_PAGE_SIZE`（洞察列历史 10 条，`insight/src/model/history.rs`）都已各有所指，
/// 裸名在 `ui_guard` 同名常量守门里撞成分叉。
pub const EXEC_HISTORY_PAGE_SIZE: usize = 200;

/// 历史内容版本号：宿主每次写入 / 删除 / 清空成功后 `bump()`，面板轮询它决定要不要重读
///
/// 放契约层而不是某个宿主：历史文件是全局一份，多个宿主（桌面主窗、浮动查询窗）写的是同一个
/// 文件——版本号必须是**全局一个**，否则 A 窗写进去的记录 B 窗永远看不见。
static REVISION: AtomicU64 = AtomicU64::new(0);

/// 当前版本（只读，O(1)；面板每秒读一次，不会读盘）
pub fn revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}

/// 记号一次内容变更（**写成功之后**调，失败不要调——失败时列表没有变化，重载只是白读盘）
pub fn bump() {
    REVISION.fetch_add(1, Ordering::Relaxed);
}

/// 历史查询条件（面板筛选的完整输入；`None` = 不过滤）
///
/// 字段是"原始键"而不是展示文案：`db_type` 存 `mysql`，展示是 `MYSQL`；
/// 拿格式化后的文本去匹配会一条都查不出来。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HistoryQuery {
    /// 关键词（匹配 SQL 文本）
    pub keyword: Option<String>,
    /// 库类型（`sqlite` / `mysql` / …）
    pub db_type: Option<String>,
    /// 驱动实现（`mysql_native` / 插件提供的 `mysql`…）
    pub driver_id: Option<String>,
    /// 成败（`None` = 全部；`Some(true)` = 只看成功；`Some(false)` = 只看失败）
    pub success: Option<bool>,
    /// 只看收藏（服务端筛选，不是面板端过滤：收藏行可能不在已载页里）
    pub favorites_only: bool,
}

impl HistoryQuery {
    /// 空条件 = 全部
    pub fn is_empty(&self) -> bool {
        self.keyword.is_none()
            && self.db_type.is_none()
            && self.driver_id.is_none()
            && self.success.is_none()
            && !self.favorites_only
    }

    /// 关键词两侧空白去掉；全空白按"没填"处理（不是"搜空白串"）
    pub fn with_keyword(mut self, keyword: impl AsRef<str>) -> Self {
        let trimmed = keyword.as_ref().trim();
        self.keyword = (!trimmed.is_empty()).then(|| trimmed.to_string());
        self
    }
}

/// 列表里的一条（界面只读这个）
///
/// 文案字段在这里就定型（宿主算好），UI 不再拼字符串：同一个"返回 1,204 行"的字面
/// 若由两处各拼一次，改口径必然漏一处。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryItem {
    /// 记录 id（删除时用它）
    pub id: String,
    /// 原文（重放时整条送进编辑器）
    pub sql: String,
    /// 单行预览（空白折叠 + 截断）
    pub preview: String,
    /// 时间文案（相对时间；久远的给日期）
    pub time_text: String,
    /// 耗时文案
    pub duration_text: String,
    /// 行数文案（`返回 N 行` / `影响 N 行`；都没有就是 `None`）
    pub rows_text: Option<String>,
    /// 来源文案（库类型 + 通道后缀）
    pub source_text: Option<String>,
    /// 驱动文案（`驱动 mysql_native`；老记录没有这一项就不显示）
    pub driver_text: Option<String>,
    /// 参与源文案（`源 mysql_src, pg_warehouse`；不是联邦档就没有这一项）
    pub sources_text: Option<String>,
    /// 血缘文案（`原查询` / `下发筛选` / `本地分析`…；老记录没有这一项）
    pub lineage_text: Option<String>,
    /// 库类型原始值（**筛选输入**：`source_text` 是格式化文本，不能拿它匹配）
    pub db_type: Option<String>,
    /// 跑这条语句的驱动实现（老记录为 `None`）
    pub driver_id: Option<String>,
    /// 失败原因（成功为 `None`）
    pub error: Option<String>,
    /// 当时绑定的连接（重放时带过去；`None` = 跟随当前连接）
    pub conn_id: Option<String>,
    /// 收藏（星标态；收藏的行不参与容量裁剪，见存储层 `trim_to`）
    pub is_favorite: bool,
}

impl HistoryItem {
    pub fn failed(&self) -> bool {
        self.error.is_some()
    }

    /// 第二行元信息：时间 · 耗时 ·（行数）·（来源）·（驱动）·（参与源）·（血缘）·（失败原因）
    ///
    /// 哪几段出现、按什么顺序拼，只在这里定一次——渲染层只负责把它画成一行。
    /// 失败原因收在末尾（与旧 `history_meta` 同序）：预览行只变红不给原因，列表里
    /// 不该再摆第二处正文，所以"为什么失败"只有这一段承载。
    pub fn meta(&self) -> String {
        let mut parts = vec![self.time_text.clone(), self.duration_text.clone()];
        for text in [
            &self.rows_text,
            &self.source_text,
            &self.driver_text,
            &self.sources_text,
            &self.lineage_text,
        ]
        .into_iter()
        .flatten()
        {
            parts.push(text.clone());
        }
        if let Some(error) = &self.error {
            parts.push(error.clone());
        }
        parts.join(" · ")
    }
}

impl fmt::Display for HistoryItem {
    /// 失败项把原因带在末尾（日志与错误文案都用这个口径）
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.preview)?;
        if let Some(error) = &self.error {
            write!(f, "（失败：{error}）")?;
        }
        Ok(())
    }
}

/// 单行预览：换行与连续空白折叠成一个空格，超长按字符截断加省略号
pub fn preview_text(sql: &str) -> String {
    let mut folded = String::with_capacity(sql.len());
    let mut last_was_space = false;
    for ch in sql.chars() {
        if ch.is_whitespace() {
            if !last_was_space && !folded.is_empty() {
                folded.push(' ');
                last_was_space = true;
            }
            continue;
        }
        last_was_space = false;
        folded.push(ch);
    }
    let trimmed = folded.trim_end();
    if trimmed.chars().count() > PREVIEW_CHARS {
        let mut text: String = trimmed.chars().take(PREVIEW_CHARS).collect();
        text.push('…');
        text
    } else {
        trimmed.to_string()
    }
}

/// 耗时文案（与结果工具栏同一口径：不到一秒报毫秒）
pub fn duration_text(elapsed_ms: u64) -> String {
    if elapsed_ms < 1000 {
        format!("{elapsed_ms} ms")
    } else {
        format!("{:.1} s", elapsed_ms as f64 / 1000.0)
    }
}

/// 行数文案：查询报返回行数、写语句报影响行数（两者都缺就不显示这一项）
pub fn rows_text(rows_returned: Option<u64>, rows_affected: Option<u64>) -> Option<String> {
    if let Some(returned) = rows_returned {
        return Some(format!("返回 {} 行", thousands(returned as usize)));
    }
    rows_affected.map(|affected| format!("影响 {} 行", thousands(affected as usize)))
}

/// 来源文案：库类型（`mysql` / `sqlite` / …）+ **执行通道**（`·加速` / `·联邦`）
///
/// 两个维度分开：`MYSQL·加速` 说的是"数据是 MySQL 的、语句在本地加速档上跑的"。
/// 通道认不出就不缀（老记录没有这一项）；库类型没有就整段不显示。
pub fn source_text(db_type: Option<&str>, channel: Option<&str>) -> Option<String> {
    let db_type = db_type.map(str::trim).filter(|text| !text.is_empty())?;
    let mut text = db_type.to_uppercase();
    if let Some(mark) = channel_mark(channel) {
        text.push('·');
        text.push_str(mark);
    }
    Some(text)
}

/// 驱动文案（`驱动 mysql_native`）：库类型说「哪种数据库」，这段说「哪条驱动跑的那句」
pub fn driver_text(driver_id: Option<&str>) -> Option<String> {
    let driver_id = driver_id.map(str::trim).filter(|text| !text.is_empty())?;
    Some(format!("驱动 {driver_id}"))
}

/// 通道后缀（源库档不缀：那是默认档，缀上去只是噪音）
fn channel_mark(channel: Option<&str>) -> Option<&'static str> {
    match ExecChannel::from_code(channel?) {
        ExecChannel::Source => None,
        ExecChannel::Accelerated => Some("加速"),
        ExecChannel::Federated => Some("联邦"),
    }
}

/// 参与源文案（`源 mysql_src, pg_warehouse`）
///
/// 三个"不显示"的理由各自都是真话：不是联邦档 / 老记录没有这一项 / 记了但是空的。
pub fn sources_text(channel: Option<&str>, sources: Option<&str>) -> Option<String> {
    if ExecChannel::from_code(channel?) != ExecChannel::Federated {
        return None;
    }
    let aliases = sources?.trim();
    if aliases.is_empty() {
        return None;
    }
    Some(format!("源 {aliases}"))
}

/// 千分位（与结果区的数字写法一致）
pub fn thousands(value: usize) -> String {
    let digits = value.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(ch);
    }
    text
}
