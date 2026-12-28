//! 草稿箱 → 编辑器：**宿主消费分支**的窗口级用例（2026-09-21，USIT 第 1 轮补的账）。
//!
//! 链路：草稿行（双击 / `Enter` / 右键「打开」）→ `ScratchpadHost::open_in_editor`（只给绝对路径）
//! → `Shared::request_open_in_editor`（请求槽）→ `WorkbenchView::render` 消费 → 接缝
//! `EditorGateway::open_file` → 文档入册并挂进中央 Dock。前两跳由
//! `components::scratchpad_host.rs` 的接口用例钉住；**本用例钉住最后一跳**——
//! 它此前没有自动化，因为要的是**真工作台**，而 `WorkbenchView::new` 带了四个真机副作用
//! （会话解析 / 项目写锁 / 项目名册读盘 / 规则目录监听，见 `view.rs::new_for_test` 的文档）。
//!
//! 走的是 `new_for_test`（临时项目目录 + 空连接列表）：**只有装配档位不同**，
//! 之后的请求槽 / render 消费 / 打开调用与生产完全同一条路。
//!
//! 关于网关：杀 B-1b 之后编辑区由 `rds-app` 的 `AppEditorGateway` 提供（工作台只认接缝），
//! 而 `rds-app` 依赖本 crate——测试里装不了真实现。这里装一个**记录型**网关，
//! 只做三件事：记住 `open_file` 收到的路径、让文档出现在 `documents()`、让 `mount` 返回成功。
//! 于是本用例的判据回到它的原始职责：**宿主把草稿请求落到了「打开这个路径」这一步，并把它挂上了**。
//! 真实现那一侧（读盘 / 按扩展名定档 / 建面板 / 脏标）由 `crates/app/tests/editor_gateway.rs`
//! 的 `open_file` 用例逐条覆盖，这里不重复也不替代。
//!
//! 不覆盖：草稿行上的**双击**本身——`click_count >= 2` 由平台给，headless 造不出来
//! （`scratchpad_view/rows.rs` 的 `on_click` 分支仍属人工看一眼）。
//!
//! 注意：不使用 `use gpui_kit::*` 通配导入（会把 gpui 的 `test` 宏带入作用域，
//! 与 `#[gpui_kit::test]` 冲突）。

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::dock::DockArea;
use gpui_kit::component::Root;
use gpui_kit::{App, AppContext as _, Entity, TestAppContext, VisualTestContext, Window};

use rds_workbench::editor_seam::{
    DocKey, DocPreset, DocTier, DocumentFace, EditorGateway, EditorSignalSeat, OpenedDoc,
    PanelFactory, SaveProblem,
};
use rds_workbench::view::WorkbenchView;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rds_draft_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

/// 记录型网关：只记「被要求打开哪些路径」和「现在有哪些文档」，不碰任何编辑器实现。
#[derive(Default)]
struct Seam {
    docs: Vec<DocumentFace>,
    opened_files: Vec<String>,
    active: Option<DocKey>,
}

struct RecordingGateway(Rc<RefCell<Seam>>);

impl RecordingGateway {
    fn new() -> Self {
        Self(Rc::new(RefCell::new(Seam::default())))
    }

    fn opened_files(&self) -> Vec<String> {
        self.0.borrow().opened_files.clone()
    }
}

impl EditorGateway for RecordingGateway {
    fn documents(&self) -> Vec<DocumentFace> {
        self.0.borrow().docs.clone()
    }

    fn active(&self) -> Option<DocKey> {
        self.0.borrow().active.clone()
    }

    fn content(&self, _key: &DocKey, _cx: &App) -> Option<String> {
        None
    }

    fn panel(&self, _key: &DocKey) -> Option<PanelFactory> {
        None
    }

    fn mount(
        &self,
        _key: &DocKey,
        _area: &Entity<DockArea>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Result<(), String> {
        // 面板本体是 app 侧的事（见文件头）：这里只回答「挂得上」
        Ok(())
    }

    fn open_untitled(
        &self,
        preset: DocPreset,
        _conn: Option<&str>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Result<DocKey, String> {
        let mut seam = self.0.borrow_mut();
        let key = DocKey::new(format!("untitled:{}", seam.docs.len()));
        seam.docs.push(DocumentFace {
            key: key.clone(),
            title: "未命名".to_string(),
            preset,
            untitled: true,
            transient: false,
            connection: None,
            path: None,
            dirty: false,
            executing: false,
            read_only: false,
            tier: DocTier::Normal,
            notice: None,
        });
        seam.active = Some(key.clone());
        Ok(key)
    }

    fn open_query(
        &self,
        _sql: &str,
        _run: bool,
        _conn: Option<&str>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Result<DocKey, String> {
        Err("记录型网关不实现 open_query".to_string())
    }

    fn open_console(
        &self,
        _preset: DocPreset,
        _conn: Option<&str>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Result<DocKey, String> {
        Err("记录型网关不实现 open_console".to_string())
    }

    fn open_file(
        &self,
        path: &Path,
        read_only: bool,
        _conn: Option<&str>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Result<OpenedDoc, String> {
        let mut seam = self.0.borrow_mut();
        let display = path.display().to_string();
        seam.opened_files.push(display.clone());
        // 同路径只激活（与真实现同语义：不重读、不冲掉用户改动）
        let existing = seam
            .docs
            .iter()
            .find(|face| face.path.as_deref() == Some(display.as_str()))
            .map(|face| face.key.clone());
        if let Some(key) = existing {
            seam.active = Some(key.clone());
            return Ok(OpenedDoc {
                key,
                activated: true,
            });
        }
        let key = DocKey::new(format!("file:{display}"));
        let title = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| display.clone());
        seam.docs.push(DocumentFace {
            key: key.clone(),
            title,
            preset: DocPreset::Sql,
            untitled: false,
            transient: false,
            connection: None,
            path: Some(display),
            dirty: false,
            executing: false,
            read_only,
            tier: DocTier::Normal,
            notice: None,
        });
        seam.active = Some(key.clone());
        Ok(OpenedDoc {
            key,
            activated: false,
        })
    }

    fn append_sql(&self, _key: &DocKey, _snippet: &str, _window: &mut Window, _cx: &mut App) {}

    fn focus(&self, key: &DocKey, _cx: &mut App) {
        self.0.borrow_mut().active = Some(key.clone());
    }

    fn reveal(
        &self,
        _key: &DocKey,
        _line: usize,
        _column: usize,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Result<(), String> {
        Ok(())
    }

    fn save_as(&self, _key: &DocKey, _path: &Path, _cx: &mut App) -> Result<(), SaveProblem> {
        Ok(())
    }

    fn save(&self, _key: &DocKey, _cx: &mut App) -> Result<PathBuf, SaveProblem> {
        Ok(PathBuf::new())
    }

    fn reload(&self, _key: &DocKey, _window: &mut Window, _cx: &mut App) -> Result<(), String> {
        Err("记录型网关不实现 reload".to_string())
    }

    fn close(&self, key: &DocKey, _window: &mut Window, _cx: &mut App) -> Result<(), String> {
        self.0.borrow_mut().docs.retain(|face| &face.key != key);
        Ok(())
    }

    fn discard(&self, key: &DocKey, _window: &mut Window, _cx: &mut App) -> Result<(), String> {
        self.0.borrow_mut().docs.retain(|face| &face.key != key);
        Ok(())
    }

    fn cancel_execution(&self, _key: &DocKey, _cx: &mut App) -> bool {
        true
    }

    fn signals(&self, _key: &DocKey, _cx: &mut App) -> Option<Entity<EditorSignalSeat>> {
        None
    }

    fn save_sessions(&self, _cx: &App) -> Result<usize, String> {
        Ok(0)
    }

    fn restore_sessions(
        &self,
        _project_root: Option<&std::path::Path>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Result<Vec<DocKey>, String> {
        Ok(Vec::new())
    }

    fn take_exec_receipts(&self) -> Vec<DocKey> {
        Vec::new()
    }

    /// 诊断泵与本测试的合同（草稿入口）无关：喊一声不做事，别真的去读目录
    fn refresh_diagnostics(&self, _cx: &mut App) {}

    fn refresh_locks(&self, _cx: &mut App) {}
}

/// 把工作台装进窗口（根视图包 `Root`：`WorkbenchView::render` 要挂对话框层），
/// 并在**首帧之前**把记录型网关装进接缝插座（生产里这一步由 `rds-app` 的装配做）。
fn open_workbench(
    project: project::ui::OpenProject,
    cx: &mut TestAppContext,
) -> (
    Entity<WorkbenchView>,
    Rc<RecordingGateway>,
    &mut VisualTestContext,
) {
    let slot = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    // 网关必须在**窗口建出来之前**装好：`add_window_view` 会立刻出首帧，
    // 而 `init_workspace`（开启动那份未命名文档）就跑在那一帧里。
    let gateway = Rc::new(RecordingGateway::new());
    let gateway_in = gateway.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let view = cx.new(|cx| WorkbenchView::new_for_test(Some(project), cx));
        let erased: Rc<dyn EditorGateway> = gateway_in.clone();
        view.read(cx).shared_for_test().install_editor_gateway(erased);
        *slot_in.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let view = slot.borrow().clone().expect("工作台已创建");
    (view, gateway, cx)
}

#[gpui_kit::test]
fn an_open_request_lands_in_a_sql_editor_tab(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // 面板装配会读设置 global（`SettingsService::*`）：注入默认值，不读用户磁盘配置。
    cx.update(|cx| {
        if !cx.has_global::<settings::model::Settings>() {
            cx.set_global(settings::model::Settings::default());
        }
    });

    // 真项目骨架：草稿箱根 = 项目下的可见目录
    let root = temp_dir("open");
    let draft = root.join("scratchpad").join("a.sql");
    std::fs::create_dir_all(draft.parent().expect("父目录")).expect("建草稿目录");
    std::fs::write(&draft, "select 1;\n").expect("写草稿");

    // `OpenProject` 是 non_exhaustive：从构造器建，再补名字（与 `project_session::from_recent_projects` 同口径）
    let mut project = project::ui::OpenProject::from_root(root.clone());
    project.name = "临时项目".to_string();
    let (view, gateway, cx) = open_workbench(project, cx);

    // 首帧：完成装配（端口 / 侧栏 / 中央 Dock / 启动那份未命名文档）。
    // 0.9 起手动 `draw` 只重放保留帧：先 `refresh` 置脏，`render` 才会真走一趟
    //（`init_workspace` 就在那里首跑）。
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    let shared = cx.update(|_, cx| view.read(cx).shared_for_test());
    assert!(
        shared.project_root().is_some(),
        "临时项目要真的进会话（草稿箱根从它来）"
    );
    assert!(
        shared.editor_gateway().is_some(),
        "首帧前装上的网关应当能被工作台读到"
    );
    assert_eq!(
        gateway.documents().len(),
        1,
        "首帧应当由工作台自己开一份未命名文档"
    );
    assert_eq!(
        cx.update(|_, cx| view.read(cx).editor_panels_for_test()).len(),
        1,
        "首帧只应有启动那份未命名文档"
    );

    // 草稿箱发起打开（生产里由 `ScratchpadHost::open_in_editor` 落到同一个槽）
    cx.update(|_, _| shared.request_open_in_editor(draft.clone()));
    // 渲染一帧：宿主 render 消费请求（生产里由宿主重绘桥 defer 到下一帧）。
    // 0.9 起手动 `draw` 只重放保留帧，窗口不脏时宿主 render 不会重走——
    // 先 `refresh` 置脏再出帧（等价于 `TestWindowExt::render_frame`）。
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });

    assert!(
        cx.update(|_, _| shared.take_open_in_editor()).is_none(),
        "请求应已被消费（取出即清空）"
    );

    // 最后一跳：宿主把请求落到「打开这个绝对路径」上，且只落一次
    let opened = gateway.opened_files();
    assert_eq!(
        opened,
        vec![draft.display().to_string()],
        "草稿请求应当原样（绝对路径）交给编辑器，且只开一次"
    );

    let panels = cx.update(|_, cx| view.read(cx).editor_panels_for_test());
    assert_eq!(panels.len(), 2, "草稿应当新开一份文档");

    // 文档事实走接缝的只读快照：刀 B-1b 后工作台不再持有编辑器面板类型，
    // 标题 / 路径 / 形态都在 `DocumentFace` 上（面板本体由 `rds-app` 网关持有并已挂进 Dock）。
    let faces = gateway.documents();
    let draft_path = draft.display().to_string();
    let face = faces
        .iter()
        .find(|face| face.path.as_deref() == Some(draft_path.as_str()))
        .expect("要有一份文档指向那份草稿");
    assert_eq!(face.title, "a.sql", "标签名跟文件名走");
    assert!(!face.untitled, "有落点的文档不是未命名草稿");
    assert!(
        panels.contains(&face.key),
        "这份文档也要出现在已挂进中央 Dock 的钥匙表里"
    );

    // 不覆盖：面板**元素树**与「按扩展名定档」（旧断言用 `debug_bounds("editor-format")`
    // 证明工具栏渲染出来，那是旧宿主的按钮 id）。这两件如今分属 `editor_ui` 的面板用例与
    // `crates/app/tests/editor_gateway.rs` 的 `open_file`/`preset` 用例，见文件头。

    let _ = std::fs::remove_dir_all(&root);
}

/// `Ctrl+O` 多选（对齐 DBeaver）：一次选 N 个文件 → N 个页签，顺序按对话框给的顺序，
/// 前台是最后打开的那份；同一路径重复选中只激活、不重复入册。
#[gpui_kit::test]
fn open_paths_opens_one_tab_per_file(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(|cx| {
        if !cx.has_global::<settings::model::Settings>() {
            cx.set_global(settings::model::Settings::default());
        }
    });

    let root = temp_dir("multi");
    let a = root.join("a.sql");
    let b = root.join("b.sql");
    std::fs::write(&a, "select 1;\n").expect("写 a.sql");
    std::fs::write(&b, "select 2;\n").expect("写 b.sql");
    let a_path = a.display().to_string();
    let b_path = b.display().to_string();

    let mut project = project::ui::OpenProject::from_root(root.clone());
    project.name = "临时项目".to_string();
    let (view, gateway, cx) = open_workbench(project, cx);
    // 首帧：装配完成，启动那份未命名文档入册
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    assert_eq!(
        gateway.documents().len(),
        1,
        "首帧只该有启动那份未命名文档"
    );

    // 对话框返回两个路径（生产里由 `pick_open_paths` 给）
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.open_paths(vec![a.clone(), b.clone()], window, cx)
        })
    });

    assert_eq!(
        gateway.opened_files(),
        vec![a_path.clone(), b_path.clone()],
        "按对话框给的顺序逐个打开，一个文件一个页签"
    );
    assert_eq!(
        gateway.documents().len(),
        3,
        "1 份启动文档 + 2 份新开文档"
    );
    let active = gateway.0.borrow().active.clone().expect("应当有前台文档");
    let b_key = gateway
        .documents()
        .into_iter()
        .find(|face| face.path.as_deref() == Some(b_path.as_str()))
        .expect("b.sql 应当已入册")
        .key;
    assert_eq!(
        active, b_key,
        "最后打开的那份是前台（对齐 DBeaver 逐个 openEditor 的观感）"
    );

    // 同一路径再选一次：只激活，不再入册一份
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.open_paths(vec![a.clone()], window, cx))
    });
    assert_eq!(
        gateway.documents().len(),
        3,
        "已打开的路径不该重复入册（去重规则在网关 open_file）"
    );

    let _ = std::fs::remove_dir_all(&root);
}
