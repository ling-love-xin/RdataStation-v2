//! 真落盘的写操作：粘贴 / 导入 / 系统剪贴板双向（后台线程 + 磁盘断言）。
//!

use gpui_kit::TestAppContext;

use super::support::*;
use crate::ScratchpadView;
use crate::scratchpad_view::primitives::{
    ScratchpadClipboard, ScratchpadClipboardMode,
};
use crate::scratchpad_view::scratchpad_jobs;

/// K41：粘贴整链——视图动作（剪贴板绝对路径 → 相对路径 → 入队）→ 后台任务 → 结果回填，
/// 最后只看磁盘。
///
/// 三层各自都有单测（`store::copy_entry` 域、`jobs::paste_job_moves_and_copies` 任务、
/// `scratchpad_paste_target_of` 纯函数），但**接缝**从没被覆盖：剪贴板存绝对路径、入队要
/// 相对路径，换算错一点就静默粘到模块根或什么都不发生，三处单测照样全绿。
/// 这里钉住两段：「选中文件夹 → 粘进去」与「无选中 → 模块根 + 同目录 `_copy` 改名」。
#[gpui_kit::test]
fn paste_lands_on_disk_beside_selection_and_at_root(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    // 写操作结果队列是进程级单例：与 `jobs` 的用例互斥，否则会互抢 `drain_ops()`。
    let _guard = scratchpad_jobs::test_lock();

    let root = panel_root("k41_paste");
    let scratch = root.join("scratchpad");
    std::fs::create_dir_all(scratch.join("dir")).expect("建目录落点");
    std::fs::write(scratch.join("a.sql"), "select 1").expect("写源文件");

    let host = host_with(Some(root.clone()), false);
    let (panel, cx) = {
        let host = host.clone();
        cx.add_window_view(move |_window, cx| ScratchpadView::new(host, cx))
    };

    let seq = scratchpad_jobs::enqueue_root_load(&root, vec![]);
    let mut dir_entry = folder("dir", "2026-12-10", None);
    dir_entry.path = scratch.join("dir");
    let mut file_entry = file("a.sql", 8, "2026-12-10");
    file_entry.path = scratch.join("a.sql");
    let dir_key = dir_entry.path.to_string_lossy().into_owned();
    let file_key = file_entry.path.to_string_lossy().into_owned();
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            view.apply_scratchpad_loads(vec![panel_load(seq, vec![dir_entry, file_entry])], cx);
        });
    });

    // ① 选中文件夹 → 粘贴（复制）→ 落进该目录。
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            {
                let mut state = view.scratchpad.borrow_mut();
                state.selected.clear();
                state.selected.insert(dir_key.clone());
                state.clipboard = Some(ScratchpadClipboard {
                    mode: ScratchpadClipboardMode::Copy,
                    paths: vec![file_key.clone()],
                });
            }
            view.paste_scratchpad_clipboard(cx);
        });
    });
    let ops = wait_ops();
    assert!(
        matches!(
            ops.as_slice(),
            [scratchpad_jobs::OpResult::Paste { cut: false, .. }]
        ),
        "复制粘贴应回传一条 `Paste {{ cut: false }}`（实际 {} 条）",
        ops.len()
    );
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            view.apply_scratchpad_ops(ops, cx);
            assert!(
                view.scratchpad.borrow().selected.is_empty(),
                "粘贴成功后要清选择（与剪切/复制成对，否则下一次粘贴落点会漂）"
            );
            assert!(
                view.scratchpad.borrow().clipboard.is_some(),
                "复制不是一次性动作，剪贴板必须留着"
            );
        });
    });
    assert!(
        scratch.join("dir/a.sql").is_file(),
        "选中文件夹后粘贴，文件必须真的写进 {scratch:?}/dir"
    );
    assert!(scratch.join("a.sql").is_file(), "复制不应动源文件");
    assert_eq!(
        std::fs::read_to_string(scratch.join("dir/a.sql")).unwrap(),
        "select 1",
        "内容要跟着搬"
    );
    let notice = host.notices.borrow().last().cloned().unwrap_or_default();
    assert_eq!(notice, "已粘贴", "回填要给出成功提示");

    // ② 无选中 → 模块根；根下已有同名 → 同目录规则改名 `_copy`。
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            view.scratchpad.borrow_mut().selected.clear();
            view.paste_scratchpad_clipboard(cx);
        });
    });
    let ops = wait_ops();
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| view.apply_scratchpad_ops(ops, cx));
    });
    assert!(
        scratch.join("a_copy.sql").is_file(),
        "无选中应落到模块根，且同目录撞名走 `_copy`（不是覆盖源文件）"
    );
    assert_eq!(
        std::fs::read_to_string(scratch.join("a.sql")).unwrap(),
        "select 1",
        "撞名时源文件不得被覆盖"
    );

    std::fs::remove_dir_all(&root).ok();
}

/// K42：导入整链——弹窗状态 → 路径校验 → 入队 → 后台复制 → 回填，最后看磁盘。
///
/// 钉两条：① 一个有效路径都没有时**不关窗**（静默关窗会让用户以为导入成功）；
/// ② 有效路径确实复制进模块根、内容一致、给出「已导入所选文件」，且弹窗关闭。
#[gpui_kit::test]
fn import_dialog_copies_into_module_root_and_rejects_missing_paths(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let _guard = scratchpad_jobs::test_lock();

    let root = panel_root("k42_import");
    std::fs::create_dir_all(root.join("scratchpad")).expect("建模块目录");
    let outside = panel_root("k42_import_src");
    let source = outside.join("raw.csv");
    std::fs::write(&source, "a,b").expect("写源文件");
    let missing = outside.join("nope.bin");

    let host = host_with(Some(root.clone()), false);
    let (panel, cx) = {
        let host = host.clone();
        cx.add_window_view(move |_window, cx| ScratchpadView::new(host, cx))
    };
    let seq = scratchpad_jobs::enqueue_root_load(&root, vec![]);
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            view.apply_scratchpad_loads(vec![panel_load(seq, vec![])], cx);
        });
    });

    // ① 路径不存在：提示 + 返回 false（不关窗，调用方据此保留弹窗）。
    //    注意：测试窗口里**不能**把 `import_dialog_open` 置真——Dialog 的 render 要
    //    `WindowState` 根实体（`Root::read`），测试窗没有，会 panic；弹窗本身的可见性
    //    归 §8 手工验收，这里只钉「校验 + 入队 + 回填」这条链。
    let closed = cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            {
                let mut state = view.scratchpad.borrow_mut();
                state.import_paths = vec![missing.to_string_lossy().into_owned()];
            }
            view.confirm_scratchpad_imports(cx)
        })
    });
    assert!(!closed, "没有可导入的路径时不得返回「已关闭」");
    assert_eq!(
        host.notices.borrow().last().cloned().unwrap_or_default(),
        "请先添加要导入的文件路径"
    );

    // ② 有效路径：关窗 → 后台复制 → 回填 → 磁盘上有文件。
    let closed = cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            {
                let mut state = view.scratchpad.borrow_mut();
                state.import_paths = vec![source.to_string_lossy().into_owned()];
            }
            view.confirm_scratchpad_imports(cx)
        })
    });
    assert!(closed, "有可导入路径时应关闭弹窗");
    let dialog_open = cx.update(|_window, cx| {
        panel.update(cx, |view, _cx| view.scratchpad.borrow().import_dialog_open)
    });
    assert!(!dialog_open, "导入出队后弹窗应关闭");

    let ops = wait_ops();
    assert!(
        matches!(
            ops.as_slice(),
            [scratchpad_jobs::OpResult::Import { outcome: Ok(()) }]
        ),
        "导入应回传一条成功结果（实际 {} 条）",
        ops.len()
    );
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| view.apply_scratchpad_ops(ops, cx));
    });
    let imported = root.join("scratchpad/raw.csv");
    assert!(imported.is_file(), "导入必须真的复制进模块根（{imported:?}）");
    assert_eq!(
        std::fs::read_to_string(&imported).unwrap(),
        "a,b",
        "内容要原样带过来"
    );
    assert_eq!(
        host.notices.borrow().last().cloned().unwrap_or_default(),
        "已导入所选文件"
    );

    std::fs::remove_dir_all(&root).ok();
    std::fs::remove_dir_all(&outside).ok();
}

/// W7：草稿箱 → 系统剪贴板（`CF_HDROP`）的接缝。
///
/// 钉两条规则：①「复制」把**绝对路径**（视图里存的就是绝对路径）原样交给宿主端口，
/// 顺序按排序后的选择集（同一批两次复制得到同一串，资源管理器粘贴顺序才稳定）；
/// ②「剪切」**不投**——应用内粘贴已经真搬文件，旧路径交给系统会让资源管理器二次搬运。
#[gpui_kit::test]
fn copy_publishes_absolute_paths_to_system_clipboard_but_cut_does_not(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let root = panel_root("w7_copy_publish");
    std::fs::create_dir_all(root.join("scratchpad")).expect("建模块目录");
    std::fs::write(root.join("scratchpad/b.sql"), "b").expect("写文件");
    std::fs::write(root.join("scratchpad/a.sql"), "a").expect("写文件");

    let host = host_with(Some(root.clone()), false);
    let (panel, cx) = {
        let host = host.clone();
        cx.add_window_view(move |_window, cx| ScratchpadView::new(host, cx))
    };
    let seq = scratchpad_jobs::enqueue_root_load(&root, vec![]);
    let abs_a = root.join("scratchpad/a.sql");
    let abs_b = root.join("scratchpad/b.sql");
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            view.apply_scratchpad_loads(vec![panel_load(seq, vec![])], cx);
            let mut state = view.scratchpad.borrow_mut();
            state.selected.clear();
            // 故意乱序插入：端口收到的必须是排序后的顺序。
            state.selected.insert(abs_b.to_string_lossy().into_owned());
            state.selected.insert(abs_a.to_string_lossy().into_owned());
            drop(state);
            view.set_scratchpad_clipboard(ScratchpadClipboardMode::Copy, cx);
        });
    });

    let published = host.published.borrow().clone();
    assert_eq!(
        published,
        vec![vec![abs_a.clone(), abs_b.clone()]],
        "复制必须把绝对路径（排序后）投进系统文件剪贴板"
    );
    assert!(
        panel.read_with(cx, |view, _| view
            .scratchpad
            .borrow()
            .clipboard
            .is_some()),
        "内部剪贴板照旧要有（跨应用互通是附加能力，不是替代）"
    );

    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| view.set_scratchpad_clipboard(ScratchpadClipboardMode::Cut, cx));
    });
    assert_eq!(
        host.published.borrow().len(),
        1,
        "剪切不得投系统剪贴板（否则资源管理器粘贴会二次搬运）"
    );

    std::fs::remove_dir_all(&root).ok();
}

/// W7 反方向：系统剪贴板里的外部文件（资源管理器 Ctrl+C）→ `ctrl-v` 复制进草稿箱。
///
/// 钉三条：① 内部剪贴板为空时才看系统剪贴板（草稿箱自己的粘贴优先级更高）；
/// ② 落点沿用选中目录；目录本身也能导入（递归复制内容）；③ 回执与导入一致（同一条提示）。
#[gpui_kit::test]
fn paste_imports_files_from_system_clipboard_into_selected_folder(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let _guard = scratchpad_jobs::test_lock();

    let root = panel_root("w7_paste_external");
    let scratch = root.join("scratchpad");
    std::fs::create_dir_all(scratch.join("dir")).expect("建落点目录");
    let outside = panel_root("w7_paste_src");
    let source = outside.join("ext.sql");
    std::fs::write(&source, "select 42").expect("写外部文件");
    // 外部目录：导入应递归带内容进来。
    std::fs::create_dir_all(outside.join("tree/sub")).expect("建外部目录");
    std::fs::write(outside.join("tree/sub/k.csv"), "k").expect("写外部目录内文件");

    let host = host_with(Some(root.clone()), false);
    *host.system_files.borrow_mut() = vec![source.clone(), outside.join("tree")];
    let (panel, cx) = {
        let host = host.clone();
        cx.add_window_view(move |_window, cx| ScratchpadView::new(host, cx))
    };

    let seq = scratchpad_jobs::enqueue_root_load(&root, vec![]);
    let mut dir_entry = folder("dir", "2026-12-10", None);
    dir_entry.path = scratch.join("dir");
    let dir_key = dir_entry.path.to_string_lossy().into_owned();
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            view.apply_scratchpad_loads(vec![panel_load(seq, vec![dir_entry])], cx);
            {
                let mut state = view.scratchpad.borrow_mut();
                state.selected.clear();
                state.selected.insert(dir_key.clone());
                state.clipboard = None;
            }
            view.paste_scratchpad_clipboard(cx);
        });
    });

    let ops = wait_ops();
    assert!(
        matches!(
            ops.as_slice(),
            [scratchpad_jobs::OpResult::Import { outcome: Ok(()) }]
        ),
        "外部粘贴应走导入通道（复制，不删外部源）"
    );
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| view.apply_scratchpad_ops(ops, cx));
    });

    assert_eq!(
        std::fs::read_to_string(scratch.join("dir/ext.sql")).unwrap(),
        "select 42",
        "外部文件要落到选中目录，内容原样"
    );
    assert_eq!(
        std::fs::read_to_string(scratch.join("dir/tree/sub/k.csv")).unwrap(),
        "k",
        "外部目录要递归带内容进来（不搬空壳）"
    );
    assert!(source.is_file(), "外部源文件不得被删（只复制）");
    assert_eq!(
        host.notices.borrow().last().cloned().unwrap_or_default(),
        "已导入所选文件",
        "外部粘贴复用导入回执，不再另发一条会被覆盖的提示"
    );

    std::fs::remove_dir_all(&root).ok();
    std::fs::remove_dir_all(&outside).ok();
}
