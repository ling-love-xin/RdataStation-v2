//! 窗口级测试的共享夹具：最小宿主 `TestHost`、临时项目根、假系统剪贴板、尺寸测试壳。
//!
//! 由 2026-12-10 刀55（`tests.rs` 拆分）从原单文件搬出，用例与断言未改；
//! 夹具对同级测试模块可见（`pub(super)`），不改任何行为。

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::App;
use gpui_kit::{
    Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window, div, px,
};

use super::super::{ScratchpadEntry, ScratchpadEntryKind, ScratchpadSearchView};
use crate::ScratchpadView;
use crate::host::ScratchpadHost;
use crate::jobs::LoadResult;
use crate::scratchpad_view::scratchpad_jobs;

pub(super) fn file(name: &str, size: u64, modified: &str) -> ScratchpadEntry {
    ScratchpadEntry {
        name: name.to_string(),
        path: PathBuf::from(format!("/p/{name}")),
        kind: ScratchpadEntryKind::File,
        size,
        modified_at: Some(modified.to_string()),
        children: None,
    }
}

pub(super) fn folder(
    name: &str,
    modified: &str,
    kids: Option<Vec<ScratchpadEntry>>,
) -> ScratchpadEntry {
    ScratchpadEntry {
        name: name.to_string(),
        path: PathBuf::from(format!("/p/{name}")),
        kind: ScratchpadEntryKind::Folder,
        size: 0,
        modified_at: Some(modified.to_string()),
        children: kids,
    }
}

/// 最小宿主：记录打开请求、状态栏提示与搜索结果落地（不接编辑器 / 不接洞察）。
pub(super) struct TestHost {
    pub(super) root: Option<std::path::PathBuf>,
    pub(super) read_only: bool,
    pub(super) opened: RefCell<Vec<std::path::PathBuf>>,
    pub(super) notices: RefCell<Vec<String>>,
    pub(super) searches: RefCell<Vec<Option<ScratchpadSearchView>>>,
    /// 接过资产库回收站没有（只影响回收站分区的「资产库归档…」入口）。
    pub(super) asset_trash: bool,
    pub(super) asset_trash_opened: RefCell<usize>,
    /// 假系统剪贴板：`system_clipboard_files` 返回什么（真剪贴板由 `shared` 覆盖，
    /// 测试宿主必须替身，否则用例会污染/依赖本机剪贴板）。
    pub(super) system_files: RefCell<Vec<std::path::PathBuf>>,
    /// 「复制」投进系统文件剪贴板的路径（按调用顺序记）。
    pub(super) published: RefCell<Vec<Vec<std::path::PathBuf>>>,
}

impl ScratchpadHost for TestHost {
    fn project_root(&self) -> Option<std::path::PathBuf> {
        self.root.clone()
    }
    fn read_only(&self) -> bool {
        self.read_only
    }
    fn notice(&self, message: String, _cx: &mut App) {
        self.notices.borrow_mut().push(message);
    }
    fn notify_host(&self, _cx: &mut App) {}
    fn show_search_results(&self, view: Option<ScratchpadSearchView>, _cx: &mut App) {
        self.searches.borrow_mut().push(view);
    }
    fn open_in_editor(&self, path: std::path::PathBuf) {
        self.opened.borrow_mut().push(path);
    }
    fn can_open_asset_trash(&self) -> bool {
        self.asset_trash
    }
    fn open_asset_trash(&self, _window: &mut gpui_kit::Window, _cx: &mut App) {
        *self.asset_trash_opened.borrow_mut() += 1;
    }
    fn copy_files_to_system_clipboard(&self, paths: &[std::path::PathBuf]) -> bool {
        self.published.borrow_mut().push(paths.to_vec());
        true
    }
    fn system_clipboard_files(&self) -> Vec<std::path::PathBuf> {
        self.system_files.borrow().clone()
    }
}

/// 每个用例一个临时项目根（互不干扰；用完尽力清理）。
pub(super) fn panel_root(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rds_scratchpad_panel_{name}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("建临时目录");
    dir
}

pub(super) fn panel_load(seq: u64, entries: Vec<ScratchpadEntry>) -> LoadResult {
    LoadResult {
        seq,
        entries: Ok(entries),
        refs: vec![],
        trash: vec![],
        children: vec![],
    }
}

pub(super) fn host_with(root: Option<std::path::PathBuf>, read_only: bool) -> Rc<TestHost> {
    Rc::new(TestHost {
        root,
        read_only,
        opened: RefCell::new(Vec::new()),
        notices: RefCell::new(Vec::new()),
        searches: RefCell::new(Vec::new()),
        asset_trash: false,
        asset_trash_opened: RefCell::new(0),
        system_files: RefCell::new(Vec::new()),
        published: RefCell::new(Vec::new()),
    })
}

/// 接过资产库回收站的宿主（回收站分区要摆「资产库归档…」入口）。
pub(super) fn host_with_asset_trash(root: std::path::PathBuf) -> Rc<TestHost> {
    Rc::new(TestHost {
        root: Some(root),
        read_only: false,
        opened: RefCell::new(Vec::new()),
        notices: RefCell::new(Vec::new()),
        searches: RefCell::new(Vec::new()),
        asset_trash: true,
        asset_trash_opened: RefCell::new(0),
        system_files: RefCell::new(Vec::new()),
        published: RefCell::new(Vec::new()),
    })
}

/// 固定尺寸 Harness：模拟真实 LeftPanel（约 320×860）承载草稿箱面板。
pub(super) struct SizedDraftsHarness {
    pub(super) panel: Entity<ScratchpadView>,
}

/// 可变宽 Harness：验证动作条在**指定面板宽**下不被裁切（宽度 = 侧栏拖拽的最窄档）。
pub(super) struct WidthHarness {
    pub(super) panel: Entity<ScratchpadView>,
    pub(super) width: f32,
}

impl Render for WidthHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(self.width))
            .h(px(860.))
            .child(self.panel.clone())
    }
}

impl Render for SizedDraftsHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(320.)).h(px(860.)).child(self.panel.clone())
    }
}

/// 轮询等一次写操作结果（真实后台线程；与 `jobs` 的用例共用一把锁，见调用处）。
pub(super) fn wait_ops() -> Vec<scratchpad_jobs::OpResult> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        let ops = scratchpad_jobs::drain_ops();
        if !ops.is_empty() {
            return ops;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("等待草稿箱写操作结果超时（20 s）");
}
