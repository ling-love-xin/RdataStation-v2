//! 审计面板的可测内核：分桶 / 分页文案 / 时间与摘要格式 / 一页状态机。
//!
//! 无 I/O、无 GPUI —— 每条规则都能在单测里穷举；视图壳（`mod.rs`）只负责把
//! `AuditState` 的字段画出来，并在状态变过之后 `cx.notify()`。

use engine::services::audit_read::{AuditBucket, AuditEventView};

/// 每页条数（与引擎 `AuditQuery::new` 的默认一致；改动要两边对齐）
pub const PAGE_SIZE: u32 = 50;

/// 三个审计桶（UI 侧的 tab；与引擎 `AuditBucket` 一一对应）
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BucketTab {
    /// 语句审计（`audit.sql`）
    #[default]
    Sql,
    /// 连接审计（`audit.conn`）
    Connection,
    /// 隧道审计（`tunnel_audit`）
    Tunnel,
}

impl BucketTab {
    pub const ALL: [Self; 3] = [Self::Sql, Self::Connection, Self::Tunnel];

    pub fn label(self) -> &'static str {
        match self {
            Self::Sql => "语句",
            Self::Connection => "连接",
            Self::Tunnel => "隧道",
        }
    }

    /// UI tab → 引擎桶（映射只在这一处，别处不写字面量）
    pub fn bucket(self) -> AuditBucket {
        match self {
            Self::Sql => AuditBucket::Sql,
            Self::Connection => AuditBucket::Connection,
            Self::Tunnel => AuditBucket::Tunnel,
        }
    }

    /// 引擎桶 → UI tab（`ALL` 保证双射）
    pub fn from_bucket(bucket: AuditBucket) -> Self {
        match bucket {
            AuditBucket::Sql => Self::Sql,
            AuditBucket::Connection => Self::Connection,
            AuditBucket::Tunnel => Self::Tunnel,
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

/// 一次审计查询（端口入参；测试据此断言翻页/切桶真的改了下发参数）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditRequest {
    pub bucket: BucketTab,
    pub page: u32,
    pub page_size: u32,
}

/// 面板里的一行
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditRowView {
    pub text: String,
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
}

impl Default for AuditState {
    fn default() -> Self {
        Self {
            bucket: BucketTab::default(),
            page: 1,
            page_size: PAGE_SIZE,
            data: AuditPageView::default(),
            error: None,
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
        }
    }

    /// 按当前桶/页重读一页；返回 `true` 表示状态变了（调用方据此 `notify`）
    pub fn refresh(&mut self, port: &dyn AuditPort) -> bool {
        let request = self.request();
        match port.load(&request) {
            Ok(page) => {
                self.error = None;
                // 页码以引擎回来的夹取值为准（与 `LogQuery` 的 clamp 同口径）
                self.page = page.page.max(1);
                self.data = page;
                true
            }
            Err(reason) => {
                self.error = Some(reason);
                // 失败不留上一页旧数据：否则“读失败”会看起来像“还有数据”
                self.data = AuditPageView::default();
                true
            }
        }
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
            detail: detail.to_string(),
            is_alert: level == "WARN" || level == "ERROR",
        }
    }

    fn page(total: u32, page: u32, total_pages: u32) -> AuditPageView {
        AuditPageView {
            rows: vec![AuditRowView {
                text: format!("第 {page} 页的一行"),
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
    }

    impl FakePort {
        fn new(replies: Vec<Result<AuditPageView, String>>) -> Self {
            Self {
                replies: RefCell::new(replies),
                seen: RefCell::new(Vec::new()),
            }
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
    }

    #[test]
    fn bucket_tabs_map_one_to_one_with_engine_buckets() {
        for tab in BucketTab::ALL {
            assert_eq!(BucketTab::from_bucket(tab.bucket()), tab);
        }
        assert_eq!(BucketTab::default(), BucketTab::Sql);
        assert_eq!(BucketTab::Sql.label(), "语句");
        assert_eq!(BucketTab::Connection.bucket().target(), "audit.conn");
        assert_eq!(BucketTab::Tunnel.bucket().target(), "tunnel_audit");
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
        assert!(line.starts_with("11-29 03:12:45  WARN  denied  P_a"), "{line}");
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
                bucket: BucketTab::Sql,
                page: 1,
                page_size: PAGE_SIZE,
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
        // 切到同一桶：不发请求
        assert!(!state.select_bucket(BucketTab::Sql, &port));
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
        let port = FakePort::new(vec![
            Err("审计库未初始化".to_string()),
            Ok(page(3, 1, 1)),
        ]);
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
}
