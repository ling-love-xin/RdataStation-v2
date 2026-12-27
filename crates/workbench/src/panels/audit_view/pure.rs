//! 审计面板的可测内核：分桶 / 分页文案 / 时间与摘要格式 / 一页状态机。
//!
//! 无 I/O、无 GPUI —— 每条规则都能在单测里穷举；视图壳（`mod.rs`）只负责把
//! `AuditState` 的字段画出来，并在状态变过之后 `cx.notify()`。

use engine::services::audit_read::{AuditBucket, AuditEventView};

/// 每页条数（与引擎 `AuditQuery::new` 的默认一致；改动要两边对齐）
pub const PAGE_SIZE: u32 = 50;

/// 四个审计桶 + 合并视图（UI 侧的 tab；与引擎 `AuditBucket` 一一对应）
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BucketTab {
    /// 三条通道合并（排障默认：一条连接跨通道的因果要一次看全）
    #[default]
    All,
    /// 语句审计（`audit.sql`）
    Sql,
    /// 连接审计（`audit.conn`）
    Connection,
    /// 隧道审计（`tunnel_audit`）
    Tunnel,
    /// 插件动宿主能力（`plugin_*` 五条通道）
    Plugin,
}

impl BucketTab {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Sql,
        Self::Connection,
        Self::Tunnel,
        Self::Plugin,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Sql => "语句",
            Self::Connection => "连接",
            Self::Tunnel => "隧道",
            Self::Plugin => "插件",
        }
    }

    /// UI tab → 引擎桶（映射只在这一处，别处不写字面量）
    pub fn bucket(self) -> AuditBucket {
        match self {
            Self::All => AuditBucket::All,
            Self::Sql => AuditBucket::Sql,
            Self::Connection => AuditBucket::Connection,
            Self::Tunnel => AuditBucket::Tunnel,
            Self::Plugin => AuditBucket::Plugin,
        }
    }

    /// 引擎桶 → UI tab（`ALL` 保证双射）
    pub fn from_bucket(bucket: AuditBucket) -> Self {
        match bucket {
            AuditBucket::All => Self::All,
            AuditBucket::Sql => Self::Sql,
            AuditBucket::Connection => Self::Connection,
            AuditBucket::Tunnel => Self::Tunnel,
            AuditBucket::Plugin => Self::Plugin,
        }
    }
}

/// 把页码夹到 `[1, max(1, total_pages)]`：空结果（`total_pages == 0`）也落在第 1 页，
/// 不能让“下一页”把页码推到 0 或越过尾页（那一次请求会拿到空页且再也回不来）。
pub fn clamp_page(page: u32, total_pages: u32) -> u32 {
    page.max(1).min(total_pages.max(1))
}

/// 分页文案（右栏窄：一页一句，不堆多余的字）
pub fn page_label(total: u32, page: u32, total_pages: u32, page_size: u32) -> String {
    if total == 0 {
        return "暂无审计事件".to_string();
    }
    format!(
        "共 {} 条 · 第 {}/{} 页 · 每页 {}",
        total,
        clamp_page(page, total_pages),
        total_pages.max(1),
        page_size
    )
}

/// ISO 时间戳 → `MM-DD HH:MM:SS`（按字符串原样截取，不猜时区）
///
/// 形如 `2026-11-29T03:12:45.123+00:00`。认不出来的输入原样返回（宁可难看，不改写事实）。
pub fn time_only(timestamp: &str) -> String {
    let Some((date, rest)) = timestamp.split_once('T') else {
        return timestamp.to_string();
    };
    if date.len() < 10 || rest.len() < 8 {
        return timestamp.to_string();
    }
    format!("{} {}", &date[5..10], &rest[..8])
}

/// 一条事件的展示行：`时间  LEVEL  事件  主体  明细`
///
/// 明细截到 60 字符（右栏一行放不下整条 SQL）；空字段不占位。
pub fn event_line(event: &AuditEventView) -> String {
    let mut parts = vec![
        time_only(&event.timestamp),
        event.level.to_string(),
        event.event.clone(),
    ];
    if let Some(subject) = event.subject.as_deref().filter(|s| !s.trim().is_empty()) {
        parts.push(subject.to_string());
    }
    let detail = trim_chars(&event.detail, 60);
    if !detail.is_empty() {
        parts.push(detail);
    }
    parts.join("  ")
}

/// 一个 CSV 字段（RFC 4180）：只在**真的会破坏形状**的字符上包裹
/// （逗号 / 双引号 / CR / LF），内部引号双写。
///
/// 与 `shared::string::tsv_cell` 同一取舍：不无谓加引号——
/// 粘进 Excel 后每一格都带引号要人工再擦一遍。
pub fn csv_field(field: &str) -> String {
    if !field.contains([',', '"', '\n', '\r']) {
        return field.to_string();
    }
    format!("\"{}\"", field.replace('"', "\"\""))
}

/// 按**字符**截断（不切在多字节中间），超长加省略号
pub fn trim_chars(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max).collect();
    out.push('…');
    out
}

// ===== 一页状态机（纯数据 + 端口调用，可单测）=====

/// 时间窗（"最近多久"）：`All` = 不过滤。
///
/// 只表达**意图**，不产生时间戳：时钟在端口侧取（`AuditPort` 实现里把窗口换成
/// 与落库同格式的 UTC 串），纯状态机才能在单测里断言而不跟墙上时钟赛跑。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeWindow {
    All,
    Hour,
    Day,
    Week,
}

impl TimeWindow {
    pub const ALL: [Self; 4] = [Self::All, Self::Hour, Self::Day, Self::Week];

    /// 按钮文字（右栏窄，用最短可辨形式）
    pub fn label(&self) -> &'static str {
        match self {
            Self::All => "全部时间",
            Self::Hour => "1 小时",
            Self::Day => "24 小时",
            Self::Week => "7 天",
        }
    }

    /// 回看秒数（`None` = 不过滤）
    pub fn seconds(&self) -> Option<u64> {
        match self {
            Self::All => None,
            Self::Hour => Some(3_600),
            Self::Day => Some(86_400),
            Self::Week => Some(7 * 86_400),
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|window| window.label() == label)
    }
}

/// 等级下限（"只看问题"）：`All` = 不按等级过滤。
///
/// 为什么是下限而不是「告警/非告警」布尔：审计通道把拦截记 WARN、写失败记 ERROR，
/// "只看问题"要把两档都收进来，而且以后更重的级别也必须自动落在里面。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LevelFloor {
    #[default]
    All,
    Info,
    Warn,
    Error,
}

impl LevelFloor {
    pub const ALL: [Self; 4] = [Self::All, Self::Info, Self::Warn, Self::Error];

    /// 按钮文字（右栏窄：一行要放下 4 个；"≥"/"仅"把"是下限还是精确"说清）
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部等级",
            Self::Info => "≥ INFO",
            Self::Warn => "≥ WARN",
            Self::Error => "仅 ERROR",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|floor| floor.label() == label)
    }
}

/// 一次审计查询（端口入参；测试据此断言翻页/切桶/筛选真的改了下发参数）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditRequest {
    pub bucket: BucketTab,
    pub page: u32,
    pub page_size: u32,
    /// 已生效的过滤词（空白 = 无过滤；输入框里的未提交文字不在这里）
    pub keyword: Option<String>,
    /// 时间窗（`All` = 不下发 `since`）
    pub within: TimeWindow,
    /// 等级下限（`All` = 不按等级过滤）
    pub level: LevelFloor,
}

/// 面板里的一行
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditRowView {
    /// 一行摘要（明细截到 60 字符，详见 `detail`）
    pub text: String,
    /// 完整明细（不截断：展开后才看，语句审计这里就是整条 SQL）
    pub detail: String,
    /// 可定位的连接 id（`None` = 这条事件没记到连接，给不出「在导航中定位」）
    pub conn: Option<String>,
    /// 需要醒目提示（拦截 / 待确认 / 重连耗尽 / Warn 以上）
    pub alert: bool,
}

/// 一页的展示数据（`Default` = 空页，供首次/失败态用）
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AuditPageView {
    pub rows: Vec<AuditRowView>,
    pub total: u32,
    pub page: u32,
    pub total_pages: u32,
}

/// 读一页审计（端口：真实现走引擎 `load_audit`，测试注入内存实现）
pub trait AuditPort {
    fn load(&self, request: &AuditRequest) -> Result<AuditPageView, String>;

    /// 数据源版本（已成功落库的批次数）；`None` = 无从判断（审计库未初始化）。
    ///
    /// 日志是"每 100 条或每 1 秒"批量提交的，所以这一版**只看单调整数**，不查库。
    fn version(&self) -> Option<usize>;
}

/// 面板持有的那一页状态：切桶 / 翻页 / 刷新都只在 `audit.sql|conn|tunnel_audit` 上读，
/// **从不写**审计（写点在引擎）。
#[derive(Debug)]
pub struct AuditState {
    bucket: BucketTab,
    page: u32,
    page_size: u32,
    data: AuditPageView,
    /// 加载失败的真实原因（显示在列表位置，不是一句“无数据”）
    error: Option<String>,
    /// 上次成功读盘时的数据源版本（`None` = 读的时候还无从判断）
    loaded_version: Option<usize>,
    /// 版本变了、但用户正在翻旧页：新事件已落库，给提示不抢页面
    pending_new: bool,
    /// 输入框里的文字（**未提交**：逐字输入不查库）
    keyword_input: String,
    /// 已生效的过滤词（回车/点搜索才提交；已 trim，空串 = 无过滤）
    applied_keyword: String,
    /// 展开看明细的行下标（同时只展开一行；换页/换桶/重读后必须复位）
    expanded: Option<usize>,
    /// 时间窗（"最近多久"；`All` = 不过滤）
    window: TimeWindow,
    /// 等级下限（"只看问题"；`All` = 不过滤）
    level: LevelFloor,
}

impl Default for AuditState {
    fn default() -> Self {
        Self {
            bucket: BucketTab::default(),
            page: 1,
            page_size: PAGE_SIZE,
            data: AuditPageView::default(),
            error: None,
            loaded_version: None,
            pending_new: false,
            keyword_input: String::new(),
            applied_keyword: String::new(),
            expanded: None,
            window: TimeWindow::All,
            level: LevelFloor::All,
        }
    }
}

impl AuditState {
    /// 当前要下的请求（页码按上一页的 `total_pages` 夹取）
    pub fn request(&self) -> AuditRequest {
        AuditRequest {
            bucket: self.bucket,
            page: clamp_page(self.page, self.data.total_pages),
            page_size: self.page_size,
            keyword: Some(self.applied_keyword.clone()).filter(|k| !k.is_empty()),
            within: self.window,
            level: self.level,
        }
    }

    /// 按当前桶/页重读一页；返回 `true` 表示状态变了（调用方据此 `notify`）
    pub fn refresh(&mut self, port: &dyn AuditPort) -> bool {
        let request = self.request();
        // 版本要在**读之前**取：读与取版本之间落库的新批次，下一拍还会被发现
        let version = port.version();
        match port.load(&request) {
            Ok(page) => {
                self.error = None;
                // 页码以引擎回来的夹取值为准（与 `LogQuery` 的 clamp 同口径）
                self.page = page.page.max(1);
                self.data = page;
                self.loaded_version = version;
                self.pending_new = false;
                // 内容换了：旧下标指向的是另一条事件，展开状态必须复位
                self.expanded = None;
                true
            }
            Err(reason) => {
                self.error = Some(reason);
                // 失败不留上一页旧数据：否则“读失败”会看起来像“还有数据”
                self.data = AuditPageView::default();
                // 失败不记版本：下一拍仍会重试，不会把"没读成"当成"已是最新"
                self.pending_new = false;
                self.expanded = None;
                true
            }
        }
    }

    /// 轮询一拍：数据源版本变了才行动（`false` = 什么都没变，调用方不必重绘）
    ///
    /// 规则：在看第 1 页（或空页）就悄悄重读（新事件本来就在最前面）；
    /// 在翻旧页则**只置提示**——把用户正在看的第 3 页换成第 1 页是抢页面。
    pub fn poll(&mut self, port: &dyn AuditPort) -> bool {
        let version = port.version();
        if version == self.loaded_version {
            return false;
        }
        if self.page <= 1 {
            return self.refresh(port);
        }
        self.loaded_version = version;
        self.pending_new = true;
        true
    }

    /// 分页行文案（有过滤时先说明筛的是什么；翻旧页且已有新事件时带一句提示）
    pub fn pager_text(&self) -> String {
        let base = page_label(
            self.data.total,
            self.page,
            self.data.total_pages,
            self.page_size,
        );
        let mut text = if self.applied_keyword.is_empty() {
            base
        } else {
            format!("筛选「{}」· {base}", trim_chars(&self.applied_keyword, 20))
        };
        // 时间窗不是「全部」时也要写在文案里：否则用户看到"共 3 条"会以为库里只有 3 条
        if self.window.seconds().is_some() {
            text = format!("最近 {} · {text}", self.window.label());
        }
        // 同理：等级下限生效时也要说清，别让"共 2 条"读成"只发生过 2 件事"
        if self.level != LevelFloor::All {
            text = format!("{} · {text}", self.level.label());
        }
        if self.pending_new {
            text.push_str(" · 有新事件（刷新查看）");
        }
        text
    }

    /// 当前时间窗
    pub fn window(&self) -> TimeWindow {
        self.window
    }

    /// 换时间窗：同一个空转；换了回第 1 页再读（旧页码是旧结果集的分页）
    pub fn select_window(&mut self, window: TimeWindow, port: &dyn AuditPort) -> bool {
        if window == self.window {
            return false;
        }
        self.window = window;
        self.page = 1;
        self.refresh(port)
    }

    /// 当前等级下限
    pub fn level(&self) -> LevelFloor {
        self.level
    }

    /// 换等级下限：同一档空转；换了回第 1 页再读（旧页码是旧结果集的分页）
    pub fn select_level(&mut self, level: LevelFloor, port: &dyn AuditPort) -> bool {
        if level == self.level {
            return false;
        }
        self.level = level;
        self.page = 1;
        self.refresh(port)
    }

    /// 列表空位文案：有过滤时不能再说"没写过记录"（那会把"筛掉了"说成"不存在"）
    pub fn empty_text(&self) -> String {
        if !self.applied_keyword.is_empty() {
            return format!(
                "没有匹配「{}」的审计事件",
                trim_chars(&self.applied_keyword, 20)
            );
        }
        if self.level != LevelFloor::All {
            return format!("没有「{}」的审计事件", self.level.label());
        }
        if self.window != TimeWindow::All {
            return format!("最近 {} 没有审计事件", self.window.label());
        }
        "暂无审计事件——按当前口径没写过记录".to_string()
    }

    /// 输入框里的文字（未提交，不参与查询）
    pub fn keyword_input(&self) -> &str {
        &self.keyword_input
    }

    /// 已生效的过滤词（空 = 无过滤）
    pub fn applied_keyword(&self) -> &str {
        &self.applied_keyword
    }

    /// 记录输入框文字（**不查库**：逐字输入若每字一查 SQLite，翻页会卡在输入上）
    /// 返回 `true` = 与上一次不同的文字（调用方据此刷新"清空"按钮可见性）
    pub fn set_keyword_input(&mut self, text: &str) -> bool {
        if self.keyword_input == text {
            return false;
        }
        self.keyword_input = text.to_string();
        true
    }

    /// 提交过滤词（回车 / 点搜索）：与已生效的相同 = 空转，不重复读盘
    ///
    /// 换了词必须回第 1 页：旧页码是旧结果集的分页，套到新筛选上会得到空页。
    pub fn apply_keyword(&mut self, port: &dyn AuditPort) -> bool {
        let next = self.keyword_input.trim().to_string();
        if next == self.applied_keyword {
            return false;
        }
        self.applied_keyword = next;
        self.page = 1;
        self.refresh(port)
    }

    /// 清空过滤（输入框与生效词一起清）：本来就没过滤 = 空转
    pub fn clear_keyword(&mut self, port: &dyn AuditPort) -> bool {
        let had_filter = !self.applied_keyword.is_empty();
        self.keyword_input.clear();
        if !had_filter {
            return false;
        }
        self.applied_keyword.clear();
        self.page = 1;
        self.refresh(port)
    }

    /// 只看某个连接：把它的 id 当筛选词提交（与手输关键词同一个口径，不另造查询路径）。
    ///
    /// 为什么不新增 `conn` 查询参数：库侧关键词已覆盖 `fields`（`conn` 就在 fields 里，
    /// C6h 扩过），再加一条路径只会让「筛选」与「检索」两套语义分叉。
    /// 空白连接 / 已经就在筛这个连接 = 空转。
    pub fn filter_conn(&mut self, conn: &str, port: &dyn AuditPort) -> bool {
        let conn = conn.trim();
        if conn.is_empty() || conn == self.applied_keyword {
            return false;
        }
        self.keyword_input = conn.to_string();
        self.applied_keyword = conn.to_string();
        // 换筛选必须回第 1 页（旧页码是旧结果集的分页）
        self.page = 1;
        self.refresh(port)
    }

    /// 展开/收起某一行的明细（同时只展开一行：点第二行就换过去，再点同行走收起）
    ///
    /// 越界下标（已经翻页但点击落在旧行）空转：别把 `Some(9)` 留在只有 3 行的页上。
    pub fn toggle_row(&mut self, index: usize) -> bool {
        if index >= self.data.rows.len() {
            return false;
        }
        self.expanded = if self.expanded == Some(index) {
            None
        } else {
            Some(index)
        };
        true
    }

    /// 当前展开的行（`None` = 都不展开）
    pub fn expanded(&self) -> Option<usize> {
        self.expanded.filter(|i| *i < self.data.rows.len())
    }

    /// 本页导成 CSV（复制到剪贴板用；空页给空串，调用方据此提示"没有可复制的行"）
    ///
    /// 为什么带绝对行号：翻到第 3 页时"1、2、3"会被读成第 1 页的行号。
    /// 为什么用明细而不是截断摘要：审计留档要的是整条 SQL / 整段原因。
    pub fn page_csv(&self) -> String {
        if self.data.rows.is_empty() {
            return String::new();
        }
        let first = (self.page.max(1) - 1) * self.page_size;
        let mut out = String::from("序号,摘要,连接,明细\r\n");
        for (i, row) in self.data.rows.iter().enumerate() {
            let row_no = u64::from(first) + i as u64 + 1;
            out.push_str(&csv_field(&row_no.to_string()));
            out.push(',');
            out.push_str(&csv_field(&row.text));
            out.push(',');
            out.push_str(&csv_field(row.conn.as_deref().unwrap_or("")));
            out.push(',');
            out.push_str(&csv_field(&row.detail));
            out.push_str("\r\n");
        }
        out
    }

    /// 展开行的完整明细（语句审计这里是整条 SQL，不截断）
    pub fn expanded_detail(&self) -> Option<&str> {
        let index = self.expanded()?;
        self.data.rows.get(index).map(|row| row.detail.as_str())
    }

    /// 某一行可定位的连接 id（展开块里「在导航中定位」按它跳）。
    ///
    /// 越界 / 该行没记到连接 → `None`（入口就该摆不出来，而不是点了没反应）。
    pub fn conn_at(&self, index: usize) -> Option<&str> {
        self.data
            .rows
            .get(index)
            .and_then(|row| row.conn.as_deref())
    }

    /// 切桶：回到第 1 页再读；切到当前桶是空转（不重复读盘）
    pub fn select_bucket(&mut self, bucket: BucketTab, port: &dyn AuditPort) -> bool {
        if self.bucket == bucket {
            return false;
        }
        self.bucket = bucket;
        self.page = 1;
        self.refresh(port)
    }

    /// 下一页：已在尾页（或空结果）就空转
    pub fn next_page(&mut self, port: &dyn AuditPort) -> bool {
        if self.page >= self.data.total_pages.max(1) {
            return false;
        }
        self.page += 1;
        self.refresh(port)
    }

    /// 上一页：已在首页就空转
    pub fn prev_page(&mut self, port: &dyn AuditPort) -> bool {
        if self.page <= 1 {
            return false;
        }
        self.page -= 1;
        self.refresh(port)
    }

    pub fn bucket(&self) -> BucketTab {
        self.bucket
    }

    pub fn page(&self) -> u32 {
        self.page
    }

    pub fn page_size(&self) -> u32 {
        self.page_size
    }

    pub fn data(&self) -> &AuditPageView {
        &self.data
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn ev(level: &'static str, event: &str, subject: Option<&str>, detail: &str) -> AuditEventView {
        AuditEventView {
            bucket: AuditBucket::Sql,
            timestamp: "2026-11-29T03:12:45.123+00:00".to_string(),
            level,
            event: event.to_string(),
            subject: subject.map(str::to_string),
            conn: None,
            detail: detail.to_string(),
            is_alert: level == "WARN" || level == "ERROR",
        }
    }

    fn page(total: u32, page: u32, total_pages: u32) -> AuditPageView {
        AuditPageView {
            rows: vec![AuditRowView {
                text: format!("第 {page} 页的一行"),
                detail: format!("第 {page} 页完整明细"),
                conn: None,
                alert: false,
            }],
            total,
            page,
            total_pages,
        }
    }

    /// 假端口：按脚本逐次回页，并把收到的请求记下来
    struct FakePort {
        replies: RefCell<Vec<Result<AuditPageView, String>>>,
        seen: RefCell<Vec<AuditRequest>>,
        version: std::cell::Cell<Option<usize>>,
    }

    impl FakePort {
        fn new(replies: Vec<Result<AuditPageView, String>>) -> Self {
            Self {
                replies: RefCell::new(replies),
                seen: RefCell::new(Vec::new()),
                version: std::cell::Cell::new(None),
            }
        }

        fn with_version(replies: Vec<Result<AuditPageView, String>>, version: usize) -> Self {
            let port = Self::new(replies);
            port.version.set(Some(version));
            port
        }

        fn bump(&self) {
            let next = self.version.get().unwrap_or(0) + 1;
            self.version.set(Some(next));
        }
    }

    impl AuditPort for FakePort {
        fn load(&self, request: &AuditRequest) -> Result<AuditPageView, String> {
            self.seen.borrow_mut().push(request.clone());
            let mut replies = self.replies.borrow_mut();
            if replies.is_empty() {
                return Ok(AuditPageView::default());
            }
            replies.remove(0)
        }

        fn version(&self) -> Option<usize> {
            self.version.get()
        }
    }

    #[test]
    fn bucket_tabs_map_one_to_one_with_engine_buckets() {
        for tab in BucketTab::ALL {
            assert_eq!(BucketTab::from_bucket(tab.bucket()), tab);
        }
        // 默认是合并视图：排障第一眼要看到三条通道的因果，而不是先猜在哪个桶
        assert_eq!(BucketTab::default(), BucketTab::All);
        assert_eq!(BucketTab::Sql.label(), "语句");
        assert_eq!(BucketTab::All.label(), "全部");
        assert_eq!(BucketTab::Connection.bucket().target(), "audit.conn");
        assert_eq!(BucketTab::Tunnel.bucket().target(), "tunnel_audit");
        assert_eq!(BucketTab::Plugin.label(), "插件");
        assert_eq!(BucketTab::Plugin.bucket(), AuditBucket::Plugin);
    }

    /// 「全部」必须把八条精确 target 带上去查库（`target` 留空，不许退化成 LIKE 前缀）
    #[test]
    fn all_tab_requests_the_exact_channels() {
        let port = FakePort::new(vec![Ok(page(300, 1, 6))]);
        let mut state = AuditState::default();
        state.refresh(&port);
        let seen = port.seen.borrow();
        assert_eq!(seen[0].bucket, BucketTab::All);
        let lq = engine::services::audit_read::AuditQuery::new(seen[0].bucket.bucket());
        let request = lq.to_log_query();
        assert_eq!(request.target, None, "全部走 targets，不许再用 target LIKE");
        assert_eq!(
            request.targets,
            Some(
                [
                    "audit.sql",
                    "audit.conn",
                    "tunnel_audit",
                    "plugin_credential",
                    "plugin_secret",
                    "plugin_storage",
                    "plugin_notify",
                    "plugin_tunnel"
                ]
                .iter()
                .map(|t| t.to_string())
                .collect::<Vec<_>>()
            ),
            "八条通道要精确列出"
        );
    }

    /// 「插件」桶同样走精确列表：插件取凭据的审计必须能在面板里看到。
    #[test]
    fn plugin_tab_requests_the_five_plugin_channels() {
        let request = engine::services::audit_read::AuditQuery::new(BucketTab::Plugin.bucket())
            .to_log_query();
        assert_eq!(request.target, None);
        assert_eq!(
            request.targets,
            Some(
                [
                    "plugin_credential",
                    "plugin_secret",
                    "plugin_storage",
                    "plugin_notify",
                    "plugin_tunnel"
                ]
                .iter()
                .map(|t| t.to_string())
                .collect::<Vec<_>>()
            )
        );
    }

    #[test]
    fn page_number_never_leaves_the_range() {
        assert_eq!(clamp_page(0, 3), 1);
        assert_eq!(clamp_page(9, 3), 3);
        assert_eq!(clamp_page(2, 3), 2);
        // 空结果：total_pages == 0 也要落在第 1 页
        assert_eq!(clamp_page(1, 0), 1);
    }

    #[test]
    fn page_label_says_empty_plainly_and_pages_precisely() {
        assert_eq!(page_label(0, 1, 0, PAGE_SIZE), "暂无审计事件");
        assert_eq!(
            page_label(120, 2, 3, PAGE_SIZE),
            "共 120 条 · 第 2/3 页 · 每页 50"
        );
        assert_eq!(
            page_label(120, 9, 3, PAGE_SIZE),
            "共 120 条 · 第 3/3 页 · 每页 50"
        );
    }

    #[test]
    fn timestamp_is_cut_not_guessed() {
        assert_eq!(time_only("2026-11-29T03:12:45.123+00:00"), "11-29 03:12:45");
        assert_eq!(time_only("2026-11-29 03:12:45"), "2026-11-29 03:12:45");
        assert_eq!(time_only("short"), "short");
        assert_eq!(time_only(""), "");
        // 日期段太短（<10）不硬截
        assert_eq!(time_only("2026-1T03:12:45"), "2026-1T03:12:45");
    }

    #[test]
    fn event_line_keeps_facts_and_drops_empty_parts() {
        let line = event_line(&ev("WARN", "denied", Some("P_a"), "select * from ssn"));
        assert!(
            line.starts_with("11-29 03:12:45  WARN  denied  P_a"),
            "{line}"
        );
        assert!(line.contains("select * from ssn"), "{line}");

        let bare = event_line(&ev("INFO", "allowed", None, "   "));
        assert_eq!(bare, "11-29 03:12:45  INFO  allowed");
    }

    #[test]
    fn long_detail_is_trimmed_by_chars_not_bytes() {
        let long = "查".repeat(80);
        let out = trim_chars(&long, 60);
        assert_eq!(out.chars().count(), 61, "60 字 + 省略号");
        assert!(out.ends_with('…'));
        assert_eq!(trim_chars("  select 1 ", 60), "select 1");
        let exact = "a".repeat(60);
        assert_eq!(trim_chars(&exact, 60), exact);
    }

    #[test]
    fn first_refresh_asks_for_page_one_of_the_default_bucket() {
        let port = FakePort::new(vec![Ok(page(120, 1, 3))]);
        let mut state = AuditState::default();
        assert!(state.refresh(&port));
        let seen = port.seen.borrow();
        assert_eq!(seen.len(), 1);
        assert_eq!(
            seen[0],
            AuditRequest {
                bucket: BucketTab::All,
                page: 1,
                page_size: PAGE_SIZE,
                keyword: None,
                within: TimeWindow::All,
                level: LevelFloor::All,
            }
        );
        assert_eq!(state.data().total, 120);
        assert_eq!(state.page(), 1);
        assert_eq!(state.error(), None);
    }

    #[test]
    fn switching_bucket_restarts_from_page_one_and_same_tab_is_a_noop() {
        let port = FakePort::new(vec![
            Ok(page(120, 1, 3)),
            Ok(page(120, 2, 3)),
            Ok(page(7, 1, 1)),
        ]);
        let mut state = AuditState::default();
        state.refresh(&port);
        // 先翻到第 2 页：否则「切桶复位」这条规则根本没被覆盖（复位前 page 本来就是 1）
        assert!(state.next_page(&port));
        assert_eq!(state.page(), 2);
        // 切到同一桶（默认是「全部」）：不发请求
        assert!(!state.select_bucket(BucketTab::All, &port));
        assert_eq!(port.seen.borrow().len(), 2);
        // 切到连接桶：必须从第 1 页起（不能带着语句桶的第 2 页去查）
        assert!(state.select_bucket(BucketTab::Connection, &port));
        let seen = port.seen.borrow();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[2].bucket, BucketTab::Connection);
        assert_eq!(seen[2].page, 1, "切桶必须回到第 1 页");
        assert_eq!(state.page(), 1);
        assert_eq!(state.bucket(), BucketTab::Connection);
        assert_eq!(state.data().total, 7);
    }

    #[test]
    fn paging_stops_at_both_ends_and_moves_one_step_at_a_time() {
        let port = FakePort::new(vec![
            Ok(page(120, 1, 3)),
            Ok(page(120, 2, 3)),
            Ok(page(120, 3, 3)),
        ]);
        let mut state = AuditState::default();
        state.refresh(&port);
        // 首页再上一页：空转
        assert!(!state.prev_page(&port));
        assert_eq!(port.seen.borrow().len(), 1);
        // 下一页 ×2 到尾页
        assert!(state.next_page(&port));
        assert!(state.next_page(&port));
        assert_eq!(state.page(), 3);
        assert_eq!(port.seen.borrow().len(), 3);
        // 尾页再下一页：空转
        assert!(!state.next_page(&port));
        assert_eq!(port.seen.borrow().len(), 3);
        // 回到上一页，页码与请求一致
        assert!(state.prev_page(&port));
        assert_eq!(port.seen.borrow().len(), 4);
        assert_eq!(port.seen.borrow()[3].page, 2);
    }

    #[test]
    fn failure_clears_the_page_and_keeps_the_reason() {
        let port = FakePort::new(vec![Err("审计库未初始化".to_string())]);
        let mut state = AuditState::default();
        assert!(state.refresh(&port));
        assert_eq!(state.error(), Some("审计库未初始化"));
        assert!(
            state.data().rows.is_empty(),
            "失败不能留着上一页旧数据冒充成功"
        );
        assert_eq!(state.data().total, 0);
    }

    #[test]
    fn a_later_success_clears_the_previous_error() {
        let port = FakePort::with_version(
            vec![Err("审计库未初始化".to_string()), Ok(page(3, 1, 1))],
            1,
        );
        let mut state = AuditState::default();
        state.refresh(&port);
        assert!(state.error().is_some());
        state.refresh(&port);
        assert_eq!(
            state.error(),
            None,
            "重试成功后旧错误必须消失，否则面板永远像坏的"
        );
        assert_eq!(state.data().total, 3);
    }

    // ---- 版本轮询（C6g）：写入 1s 批量落库，面板必须自己能长出新事件 ----

    #[test]
    fn poll_does_nothing_while_the_version_is_unchanged() {
        let port = FakePort::with_version(vec![Ok(page(120, 1, 3))], 7);
        let mut state = AuditState::default();
        state.refresh(&port);
        assert_eq!(port.seen.borrow().len(), 1);
        // 版本没动：一拍空转，不重查库
        assert!(!state.poll(&port));
        assert!(!state.poll(&port));
        assert_eq!(port.seen.borrow().len(), 1, "版本没变就不许重读");
    }

    #[test]
    fn poll_on_the_first_page_reloads_in_place_without_jumping() {
        let port = FakePort::with_version(vec![Ok(page(120, 1, 3)), Ok(page(121, 1, 3))], 7);
        let mut state = AuditState::default();
        state.refresh(&port);
        port.bump(); // 新事件落库
        assert!(state.poll(&port));
        assert_eq!(port.seen.borrow().len(), 2);
        assert_eq!(state.page(), 1, "在看第 1 页：原地重读，页码不动");
        assert_eq!(state.data().total, 121, "新事件必须真的出现在页面上");
        assert!(!state.pending_new);
    }

    #[test]
    fn poll_on_an_old_page_only_hints_and_never_steals_the_page() {
        let port = FakePort::with_version(vec![Ok(page(120, 1, 3)), Ok(page(120, 2, 3))], 7);
        let mut state = AuditState::default();
        state.refresh(&port);
        assert!(state.next_page(&port));
        assert_eq!(state.page(), 2);
        port.bump();
        assert!(state.poll(&port));
        // 用户正在看第 2 页：不抢页面，只记一笔"有新事件"
        assert_eq!(port.seen.borrow().len(), 2, "翻旧页时不许偷偷重读");
        assert_eq!(state.page(), 2);
        assert!(state.pending_new);
        assert!(
            state.pager_text().contains("有新事件"),
            "提示必须出现在分页行，否则用户永远不知道有新条目"
        );
    }

    #[test]
    fn manual_refresh_clears_the_new_event_hint() {
        let port = FakePort::with_version(
            vec![
                Ok(page(120, 1, 3)),
                Ok(page(120, 2, 3)),
                Ok(page(121, 2, 3)),
            ],
            7,
        );
        let mut state = AuditState::default();
        state.refresh(&port);
        state.next_page(&port);
        port.bump();
        state.poll(&port);
        assert!(state.pending_new);
        // 用户点刷新：读当前页，提示清掉（新数据已经看得见了）
        state.refresh(&port);
        assert!(!state.pending_new);
        assert!(!state.pager_text().contains("有新事件"));
        assert_eq!(state.data().total, 121);
    }

    #[test]
    fn failed_read_does_not_record_the_version_so_the_next_tick_retries() {
        let port = FakePort::with_version(vec![Err("审计库未初始化".to_string())], 7);
        let mut state = AuditState::default();
        state.refresh(&port);
        assert!(state.error().is_some());
        // 读失败没记版本：同一版本下一拍仍会尝试（否则库晚一点就绪就永远读不到）
        assert!(state.poll(&port));
        assert_eq!(port.seen.borrow().len(), 2);
    }

    #[test]
    fn unknown_version_means_no_version_signal_at_all() {
        // 审计库未接线：版本恒为 None，轮询必须空转（不能把 None 当"变了"每拍重查）
        let port = FakePort::new(vec![Err("审计库未初始化".to_string())]);
        let mut state = AuditState::default();
        state.refresh(&port);
        assert!(!state.poll(&port), "None == None 视为没有版本信号");
        assert!(!state.poll(&port));
        assert_eq!(port.seen.borrow().len(), 1);
    }

    // ---- 过滤词（C6i）：输入不查库，提交才查；换词回第 1 页 ----

    #[test]
    fn typing_only_changes_the_box_and_never_hits_the_store() {
        let port = FakePort::new(vec![Ok(page(120, 1, 3))]);
        let mut state = AuditState::default();
        state.refresh(&port);
        assert_eq!(port.seen.borrow().len(), 1);

        // 逐字输入（模拟每次输入事件）：一次都不许查库
        assert!(state.set_keyword_input("d"));
        assert!(state.set_keyword_input("de"));
        assert!(state.set_keyword_input("denied"));
        assert_eq!(port.seen.borrow().len(), 1, "输入过程中不许读盘");
        // 没提交，请求里也不带关键词（否则会把"输入中"当作已过滤）
        assert_eq!(state.request().keyword, None);
        assert_eq!(state.keyword_input(), "denied");
        assert_eq!(state.applied_keyword(), "");
    }

    #[test]
    fn submitting_the_keyword_requeries_and_carries_it_in_the_request() {
        let port = FakePort::new(vec![Ok(page(120, 1, 3)), Ok(page(4, 1, 1))]);
        let mut state = AuditState::default();
        state.refresh(&port);
        state.set_keyword_input("  denied  ");
        assert!(state.apply_keyword(&port));
        assert_eq!(state.applied_keyword(), "denied", "提交前要 trim");
        let seen = port.seen.borrow();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[1].keyword.as_deref(), Some("denied"));
        assert_eq!(state.data().total, 4, "页面要换成筛选后的结果");
    }

    #[test]
    fn resubmitting_the_same_keyword_is_a_noop() {
        let port = FakePort::new(vec![Ok(page(120, 1, 3)), Ok(page(4, 1, 1))]);
        let mut state = AuditState::default();
        state.refresh(&port);
        state.set_keyword_input("denied");
        assert!(state.apply_keyword(&port));
        assert_eq!(port.seen.borrow().len(), 2);
        // 再按一次回车：同一个词不再查
        state.set_keyword_input("denied ");
        assert!(!state.apply_keyword(&port));
        assert_eq!(port.seen.borrow().len(), 2);
    }

    #[test]
    fn changing_the_keyword_returns_to_page_one() {
        let port = FakePort::new(vec![
            Ok(page(120, 1, 3)),
            Ok(page(120, 2, 3)),
            Ok(page(4, 1, 1)),
        ]);
        let mut state = AuditState::default();
        state.refresh(&port);
        assert!(state.next_page(&port));
        assert_eq!(state.page(), 2);
        state.set_keyword_input("denied");
        assert!(state.apply_keyword(&port));
        assert_eq!(state.page(), 1, "换词必须回第 1 页（旧页码属于旧结果集）");
        assert_eq!(port.seen.borrow()[2].page, 1);
    }

    #[test]
    fn clearing_the_filter_drops_it_from_the_request_and_the_pager() {
        let port = FakePort::with_version(
            vec![Ok(page(120, 1, 3)), Ok(page(4, 1, 1)), Ok(page(120, 1, 3))],
            5,
        );
        let mut state = AuditState::default();
        state.refresh(&port);
        state.set_keyword_input("denied");
        state.apply_keyword(&port);
        assert!(
            state.pager_text().contains("筛选「denied」"),
            "分页行要说明筛了什么"
        );
        assert_eq!(state.empty_text(), "没有匹配「denied」的审计事件");

        assert!(state.clear_keyword(&port));
        assert_eq!(state.keyword_input(), "");
        assert_eq!(state.applied_keyword(), "");
        assert_eq!(port.seen.borrow()[2].keyword, None);
        assert!(!state.pager_text().contains("筛选"));
        assert_eq!(state.empty_text(), "暂无审计事件——按当前口径没写过记录");
        // 本来就没过滤：清空是空转
        assert!(!state.clear_keyword(&port));
        assert_eq!(port.seen.borrow().len(), 3);
    }

    #[test]
    fn bucket_switch_keeps_the_active_filter() {
        let port = FakePort::new(vec![
            Ok(page(120, 1, 3)),
            Ok(page(4, 1, 1)),
            Ok(page(7, 1, 1)),
        ]);
        let mut state = AuditState::default();
        state.refresh(&port);
        state.set_keyword_input("P_a");
        state.apply_keyword(&port);
        assert!(state.select_bucket(BucketTab::Connection, &port));
        let seen = port.seen.borrow();
        assert_eq!(
            seen[2].keyword.as_deref(),
            Some("P_a"),
            "切桶不能把用户的筛选词丢掉（同一事件名在三个通道都可能出现）"
        );
        assert_eq!(seen[2].page, 1);
    }

    // ---- 展开明细（C6j）：摘要被截，全文只有一个出口 ----

    fn rows_page(rows: &[(&str, &str)], total: u32) -> AuditPageView {
        AuditPageView {
            rows: rows
                .iter()
                .map(|(text, detail)| AuditRowView {
                    text: text.to_string(),
                    detail: detail.to_string(),
                    conn: None,
                    alert: false,
                })
                .collect(),
            total,
            page: 1,
            total_pages: 1,
        }
    }

    #[test]
    fn expanding_a_row_shows_the_full_detail_that_the_summary_trimmed() {
        let long = "SELECT id, name, email FROM customers WHERE tenant = 'prod' AND created_at > now() - interval '7 days' ORDER BY id".to_string();
        let trimmed = trim_chars(&long, 60);
        assert_ne!(trimmed, long, "前提：摘要确实被截了");
        let port = FakePort::new(vec![Ok(rows_page(&[("摘要行", long.as_str())], 1))]);
        let mut state = AuditState::default();
        state.refresh(&port);

        assert_eq!(state.expanded(), None);
        assert_eq!(state.expanded_detail(), None);
        assert!(state.toggle_row(0));
        assert_eq!(state.expanded(), Some(0));
        assert_eq!(
            state.expanded_detail(),
            Some(long.as_str()),
            "展开必须给未截断的全文（摘要里的省略号不是事实全部）"
        );
        // 再点同一行：收起
        assert!(state.toggle_row(0));
        assert_eq!(state.expanded(), None);
        assert_eq!(state.expanded_detail(), None);
    }

    #[test]
    fn only_one_row_is_expanded_and_clicking_another_moves_it() {
        let port = FakePort::new(vec![Ok(rows_page(&[("a", "da"), ("b", "db")], 2))]);
        let mut state = AuditState::default();
        state.refresh(&port);
        assert!(state.toggle_row(0));
        assert!(state.toggle_row(1));
        assert_eq!(state.expanded(), Some(1), "同时只展开一行");
        assert_eq!(state.expanded_detail(), Some("db"));
    }

    /// 可定位连接只从结构化 `conn` 来；越界 / 没记到连接 → `None`
    /// （入口就该摆不出来，而不是点了没反应）。
    #[test]
    fn conn_at_only_answers_for_rows_that_recorded_a_connection() {
        let port = FakePort::new(vec![Ok(AuditPageView {
            rows: vec![
                AuditRowView {
                    text: "a".into(),
                    detail: "da".into(),
                    conn: Some("P_a".into()),
                    alert: false,
                },
                AuditRowView {
                    text: "b".into(),
                    detail: "db".into(),
                    conn: None,
                    alert: false,
                },
            ],
            total: 2,
            page: 1,
            total_pages: 1,
        })]);
        let mut state = AuditState::default();
        state.refresh(&port);
        assert_eq!(state.conn_at(0), Some("P_a"));
        assert_eq!(state.conn_at(1), None, "只有会话引用的事件不可定位");
        assert_eq!(state.conn_at(7), None, "越界下标不许借上一页的连接");
    }

    /// 「只看此连接」走的是与手输关键词**同一处**提交路径：
    /// 输入框、生效词、页码、请求里的 keyword 四件一起动；空/重复不查库。
    #[test]
    fn filtering_by_connection_reuses_the_keyword_path() {
        // 第 1 页给 2 页总量，才能真的翻到第 2 页（考"换筛选回第 1 页"）
        let mut first = rows_page(&[("a", "da")], 2);
        first.total_pages = 2;
        // 第 2 页的回包也必须"还在第 2 页、总量仍是 2"：
        // 否则 `refresh` 会把 `page` 写回 1，把"漏掉复位"这条规则掩盖成假绿。
        let mut second = rows_page(&[("b", "db")], 2);
        second.page = 2;
        second.total_pages = 2;
        let port = FakePort::new(vec![
            Ok(first),
            Ok(second),
            Ok(rows_page(&[("c", "dc")], 1)),
        ]);
        let mut state = AuditState::default();
        state.refresh(&port);
        assert!(state.next_page(&port), "先翻到第 2 页");

        assert!(state.filter_conn("  P_a  ", &port), "空格要 trim 后提交");
        assert_eq!(state.applied_keyword(), "P_a");
        assert_eq!(
            state.keyword_input(),
            "P_a",
            "输入框也要同步（否则清空按钮不可见）"
        );
        assert_eq!(state.page, 1, "换筛选回第 1 页");
        let request = port.seen.borrow().last().cloned().unwrap();
        assert_eq!(request.keyword.as_deref(), Some("P_a"));
        assert_eq!(request.page, 1);

        // 已经就在筛这个连接：空转，不重复读盘
        let before = port.seen.borrow().len();
        assert!(!state.filter_conn("P_a", &port));
        assert_eq!(port.seen.borrow().len(), before);
        // 空白连接：不把筛选清掉、也不查库
        assert!(!state.filter_conn("   ", &port));
        assert_eq!(state.applied_keyword(), "P_a");
        assert_eq!(port.seen.borrow().len(), before);
    }

    /// 时间窗：只表达意图（秒数），端口侧才换时间戳；换窗回第 1 页、同窗空转，
    /// 且"最近 X"必须写进分页文案（否则"共 3 条"会被读成库里只有 3 条）。
    #[test]
    fn time_window_controls_since_and_is_announced_in_the_pager() {
        let mut first = rows_page(&[("a", "da")], 2);
        first.total_pages = 2;
        let mut second = rows_page(&[("b", "db")], 2);
        second.page = 2;
        second.total_pages = 2;
        let port = FakePort::new(vec![
            Ok(first),
            Ok(second),
            Ok(rows_page(&[("c", "dc")], 1)),
        ]);
        let mut state = AuditState::default();
        state.refresh(&port);
        assert_eq!(state.window(), TimeWindow::All);
        assert!(
            !state.pager_text().contains("最近"),
            "不过滤时间时不写窗口：{}",
            state.pager_text()
        );

        assert!(state.next_page(&port), "先翻到第 2 页");
        assert!(state.select_window(TimeWindow::Day, &port), "换窗必须重读");
        assert_eq!(state.page, 1, "换窗回第 1 页");
        let request = port.seen.borrow().last().cloned().unwrap();
        assert_eq!(request.within, TimeWindow::Day);
        assert_eq!(request.page, 1);
        assert!(state.pager_text().contains("最近 24 小时"));

        // 同一个窗：空转，不重复读盘
        let before = port.seen.borrow().len();
        assert!(!state.select_window(TimeWindow::Day, &port));
        assert_eq!(port.seen.borrow().len(), before);

        // 秒数口径：与声明一致（1 小时 / 24 小时 / 7 天），All 不给 since
        assert_eq!(TimeWindow::All.seconds(), None);
        assert_eq!(TimeWindow::Hour.seconds(), Some(3_600));
        assert_eq!(TimeWindow::Day.seconds(), Some(86_400));
        assert_eq!(TimeWindow::Week.seconds(), Some(7 * 86_400));
        for window in TimeWindow::ALL {
            assert_eq!(TimeWindow::from_label(window.label()), Some(window));
        }
    }

    /// 等级下限：换档回第 1 页、同档空转、下限要写进分页文案与空位文案
    /// （否则"共 2 条"会被读成"只发生过 2 件事"）。
    #[test]
    fn level_floor_survives_the_refresh_and_is_announced() {
        let mut first = rows_page(&[("a", "da")], 2);
        first.total_pages = 2;
        let mut second = rows_page(&[("b", "db")], 2);
        // 第 2 页的假回包要实事求是（`refresh` 会把 `page` 写回，C6m 的假绿教训）
        second.page = 2;
        second.total_pages = 2;
        let port = FakePort::new(vec![
            Ok(first),
            Ok(second),
            Ok(rows_page(&[("c", "dc")], 1)),
            Ok(rows_page(&[], 0)),
        ]);
        let mut state = AuditState::default();
        state.refresh(&port);
        assert_eq!(state.level(), LevelFloor::All);
        assert!(
            !state.pager_text().contains("≥"),
            "不过滤等级时不写下限：{}",
            state.pager_text()
        );

        assert!(state.next_page(&port), "先翻到第 2 页");
        assert!(state.select_level(LevelFloor::Warn, &port), "换档必须重读");
        assert_eq!(state.page, 1, "换档回第 1 页");
        let request = port.seen.borrow().last().cloned().unwrap();
        assert_eq!(request.level, LevelFloor::Warn);
        assert_eq!(request.page, 1);
        assert!(state.pager_text().contains("≥ WARN"));

        // 同一档：空转，不重复读盘
        let before = port.seen.borrow().len();
        assert!(!state.select_level(LevelFloor::Warn, &port));
        assert_eq!(port.seen.borrow().len(), before);

        // 换到"仅 ERROR"后空页：空位文案要说清是等级筛掉的，不是没写过
        assert!(state.select_level(LevelFloor::Error, &port));
        assert_eq!(state.data.total, 0);
        assert_eq!(state.empty_text(), "没有「仅 ERROR」的审计事件");

        // 标签往返（`from_label` 与按钮文字必须一一对应）
        for floor in LevelFloor::ALL {
            assert_eq!(LevelFloor::from_label(floor.label()), Some(floor));
        }
    }

    /// CSV：只在真会破坏形状的字符上包裹；行号必须是**绝对页行号**；
    /// 明细不截断（留档要整条 SQL）；空页给空串（调用方据此提示）。
    #[test]
    fn page_csv_quotes_only_shape_breaking_fields_and_numbers_rows_across_pages() {
        // 第 1 页 2 行 → 翻到第 2 页（每页 50 行，所以第 2 页首行是 51）
        let mut first = rows_page(&[("a", "da"), ("b", "db")], 3);
        first.total_pages = 2;
        let mut second = rows_page(&[("c", "dc"), ("e", "de")], 3);
        second.page = 2;
        second.total_pages = 2;
        let port = FakePort::new(vec![Ok(first), Ok(second)]);
        let mut state = AuditState::default();
        state.refresh(&port);
        assert!(state.next_page(&port));

        // 换一条带逗号 / 引号 / 换行的明细，直接看编码结果
        state.data.rows[0].text = "[denied] SELECT a, b".to_string();
        state.data.rows[0].detail = "SELECT \"x\"\nFROM t".to_string();
        state.data.rows[0].conn = None;
        let csv = state.page_csv();
        // 末尾的 CRLF 会切出一个空元素：先去掉再切（"每行都以 CRLF 结束"单独断言）
        let lines: Vec<&str> = csv.trim_end_matches("\r\n").split("\r\n").collect();
        assert_eq!(lines.len(), 3, "表头 + 两行数据：{csv}");
        assert_eq!(lines[0], "序号,摘要,连接,明细");
        assert_eq!(
            lines[1], "51,\"[denied] SELECT a, b\",,\"SELECT \"\"x\"\"\nFROM t\"",
            "逗号要包、内部引号双写、NULL 连接留空格"
        );
        assert_eq!(lines[2], "52,e,,de", "没有连接的格子留空（不是写 NULL）");
        assert!(csv.ends_with("\r\n"), "每行都以 CRLF 结束（Excel 友好）");

        // 空页：给空串，而不是只有表头（否则"复制了 0 行"看起来像成功）
        let empty = rows_page(&[], 0);
        let port = FakePort::new(vec![Ok(empty)]);
        let mut blank = AuditState::default();
        blank.refresh(&port);
        assert_eq!(blank.page_csv(), "");

        // 编码器自身的边界
        assert_eq!(csv_field("plain"), "plain");
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_field("l1\nl2"), "\"l1\nl2\"");
        assert_eq!(csv_field(""), "");
    }

    #[test]
    fn toggling_a_row_past_the_page_is_a_noop() {
        let port = FakePort::new(vec![Ok(rows_page(&[("a", "da")], 1))]);
        let mut state = AuditState::default();
        state.refresh(&port);
        // 点击落在不存在的行（例如列表刚收缩）：不许留下悬空下标
        assert!(!state.toggle_row(9));
        assert_eq!(state.expanded(), None);
    }

    #[test]
    fn rereading_the_page_collapses_any_expanded_row() {
        let port = FakePort::new(vec![
            Ok(rows_page(&[("a", "da"), ("b", "db")], 2)),
            // 第二页给 2 行：让 `expanded()` 的越界兜底失效，真正考"复位"这条规则
            Ok(rows_page(&[("c", "dc"), ("d", "dd")], 2)),
        ]);
        let mut state = AuditState::default();
        state.refresh(&port);
        assert!(state.toggle_row(1));
        assert_eq!(state.expanded_detail(), Some("db"));
        // 重读后第 1 行是另一条事件：旧下标不能继续"展开"成别人
        state.refresh(&port);
        assert_eq!(state.expanded(), None);
        assert_eq!(state.expanded_detail(), None);
    }

    #[test]
    fn paging_also_collapses_the_expansion() {
        let first = AuditPageView {
            rows: vec![AuditRowView {
                text: "a".into(),
                detail: "da".into(),
                conn: None,
                alert: false,
            }],
            total: 2,
            page: 1,
            total_pages: 2,
        };
        let second = AuditPageView {
            rows: vec![AuditRowView {
                text: "b".into(),
                detail: "db".into(),
                conn: None,
                alert: false,
            }],
            total: 2,
            page: 2,
            total_pages: 2,
        };
        let port = FakePort::new(vec![Ok(first), Ok(second)]);
        let mut state = AuditState::default();
        state.refresh(&port);
        assert!(state.toggle_row(0));
        assert_eq!(state.expanded_detail(), Some("da"));
        assert!(state.next_page(&port));
        assert_eq!(state.expanded(), None, "翻页后旧行的展开不能跟着走");
    }
}
