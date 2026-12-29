//! 引用目录级展开（W3，2026-12-10）：排序 / 截断 / 后台回填 / 失败留痕。
//!
//! 这一层守的是「只读浏览」的数据侧：列目录的顺序与上限属于数据（可纯测），
//! 回填只写目录树缓存、失败不污染全局错误。真点击下钻仍靠人工验收（§9 清单）。

use std::time::{Duration, Instant};

use gpui_kit::TestAppContext;

use super::support::*;
use crate::ScratchpadView;
use crate::jobs as scratchpad_jobs;

/// 目录在前、同类按名称小写排序；超上限截断并置 `truncated`。
#[test]
fn ref_dir_listing_puts_directories_first_and_reports_truncation() {
    let base = panel_root("ref_listing");
    let dir = base.join("ext");
    std::fs::create_dir_all(dir.join("Zeta")).expect("建子目录");
    std::fs::write(dir.join("alpha.txt"), b"a").expect("写文件");
    std::fs::write(dir.join("Beta.txt"), b"b").expect("写文件");

    let payload = scratchpad_jobs::list_ref_dir_one_level(&dir, 10).expect("列目录");
    let names: Vec<&str> = payload.children.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["Zeta", "alpha.txt", "Beta.txt"],
        "目录在前、同类按小写名排序（大写不再额外排到前面）"
    );
    assert!(!payload.truncated);

    let capped = scratchpad_jobs::list_ref_dir_one_level(&dir, 2).expect("列目录（限 2）");
    assert_eq!(capped.children.len(), 2);
    assert!(
        capped.truncated,
        "超出上限必须标记 truncated，UI 才会说「仅显示前 N 项」"
    );
    assert!(capped.children[0].is_dir, "截断也不能把目录挤掉");

    let _ = std::fs::remove_dir_all(&base);
}

/// 后台读到的一层回填进目录树缓存：`children` 有值、`loading` 归位。
#[gpui_kit::test]
fn ref_dir_result_fills_the_tree_cache(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let base = panel_root("ref_cache");
    let ext = base.join("ext");
    std::fs::create_dir_all(ext.join("nested")).expect("建子目录");
    std::fs::write(ext.join("note.sql"), b"select 1").expect("写文件");

    let host = host_with(Some(base.clone()), false);
    let (panel, cx) = {
        let host = host.clone();
        cx.add_window_view(move |_window, cx| ScratchpadView::new(host, cx))
    };

    scratchpad_jobs::enqueue_ref_dir_load(&ext);
    let results = wait_ref_dirs();
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| view.apply_scratchpad_ref_dirs(results, cx));
    });

    let (children, loading, error) = cx.update(|_window, cx| {
        let view = panel.read(cx);
        let state = view.scratchpad.borrow();
        match state.ref_dir_nodes.get(&ext) {
            Some(node) => (
                node.children.as_ref().map(|p| {
                    p.children
                        .iter()
                        .map(|c| c.name.clone())
                        .collect::<Vec<_>>()
                }),
                node.loading,
                node.error.clone(),
            ),
            None => (None, true, None),
        }
    });
    assert_eq!(
        children,
        Some(vec!["nested".to_string(), "note.sql".to_string()]),
        "一层子项必须回填（目录在前）"
    );
    assert!(!loading, "回填后 loading 必须归位，否则行内一直转圈");
    assert!(error.is_none());

    let _ = std::fs::remove_dir_all(&base);
}

/// 读不到时只在该目录节点上留失败标记（不写全局 `error`，不盖掉草稿树）。
#[gpui_kit::test]
fn ref_dir_failure_stays_on_its_own_node(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let base = panel_root("ref_fail");
    let missing = base.join("definitely-missing");

    let host = host_with(Some(base.clone()), false);
    let (panel, cx) = {
        let host = host.clone();
        cx.add_window_view(move |_window, cx| ScratchpadView::new(host, cx))
    };

    scratchpad_jobs::enqueue_ref_dir_load(&missing);
    let results = wait_ref_dirs();
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| view.apply_scratchpad_ref_dirs(results, cx));
    });

    let (error, loading, global_error) = cx.update(|_window, cx| {
        let view = panel.read(cx);
        let state = view.scratchpad.borrow();
        let node = state.ref_dir_nodes.get(&missing);
        (
            node.and_then(|n| n.error.clone()),
            node.map(|n| n.loading).unwrap_or(true),
            state.error.clone(),
        )
    });
    assert!(
        error.is_some(),
        "读不到要留失败标记（行内显示「无法读取」并可重试）"
    );
    assert!(!loading);
    assert!(
        global_error.is_none(),
        "外部路径读不到不能写全局错误态（会盖掉草稿树的正常内容）"
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// 根加载只修剪「不再挂在任何引用下」的浏览缓存：引用还在 → 展开分支保留；
/// 引用没了 → 节点与展开态一并作废（缓存不许随增删引用无限长）。
#[gpui_kit::test]
fn root_reload_prunes_only_detached_ref_caches(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let base = panel_root("ref_prune");
    let ext = base.join("ext");
    std::fs::create_dir_all(&ext).expect("建目录");
    let gone = base.join("gone");

    let host = host_with(Some(base.clone()), false);
    let (panel, cx) = {
        let host = host.clone();
        cx.add_window_view(move |_window, cx| ScratchpadView::new(host, cx))
    };

    let payload = |dir: &std::path::Path| scratchpad_jobs::RefDirPayload {
        children: vec![scratchpad_jobs::RefChild {
            name: "nested".to_string(),
            path: dir.join("nested"),
            is_dir: true,
        }],
        truncated: false,
    };
    let results = vec![
        scratchpad_jobs::RefDirResult {
            dir: ext.clone(),
            result: Ok(payload(&ext)),
        },
        scratchpad_jobs::RefDirResult {
            dir: gone.clone(),
            result: Ok(payload(&gone)),
        },
    ];
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            view.apply_scratchpad_ref_dirs(results, cx);
            let mut state = view.scratchpad.borrow_mut();
            state.ref_dirs_expanded.insert(ext.clone());
            state.ref_dirs_expanded.insert(gone.clone());
        });
    });

    // 重载时项目里只剩 `ext` 这一条引用。
    let seq = scratchpad_jobs::enqueue_root_load(&base, vec![]);
    let mut load = panel_load(seq, vec![]);
    load.refs = vec![crate::ExternalReferenceStatus {
        alias: "ext".to_string(),
        path: ext.clone(),
        exists: true,
        is_dir: true,
    }];
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| view.apply_scratchpad_loads(vec![load], cx));
    });

    let (kept, dropped, kept_expanded) = cx.update(|_window, cx| {
        let view = panel.read(cx);
        let state = view.scratchpad.borrow();
        (
            state.ref_dir_nodes.contains_key(&ext),
            state.ref_dir_nodes.contains_key(&gone),
            state.ref_dirs_expanded.contains(&ext),
        )
    });
    assert!(
        kept,
        "引用仍在：已读到的子项必须保留（重载不应把用户展开的分支折回去）"
    );
    assert!(!dropped, "引用没了：旧路径下的浏览缓存必须作废");
    assert!(kept_expanded, "引用仍在：展开态保留");

    let _ = std::fs::remove_dir_all(&base);
}

/// 展开后真的画出来：一级子项拿到可见高度（同时把渲染路径的借用/ID 问题钉在测试里）。
#[gpui_kit::test]
fn expanded_ref_dir_draws_its_children(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let base = panel_root("ref_draw");
    let ext = base.join("ext");
    std::fs::create_dir_all(ext.join("nested")).expect("建子目录");
    std::fs::write(ext.join("note.sql"), b"select 1").expect("写文件");

    let host = host_with(Some(base.clone()), false);
    let (panel, cx) = {
        let host = host.clone();
        cx.add_window_view(move |_window, cx| ScratchpadView::new(host, cx))
    };

    let seq = scratchpad_jobs::enqueue_root_load(&base, vec![]);
    let mut load = panel_load(seq, vec![]);
    load.refs = vec![crate::ExternalReferenceStatus {
        alias: "ext".to_string(),
        path: ext.clone(),
        exists: true,
        is_dir: true,
    }];
    let payload = scratchpad_jobs::RefDirPayload {
        children: vec![
            scratchpad_jobs::RefChild {
                name: "nested".to_string(),
                path: ext.join("nested"),
                is_dir: true,
            },
            scratchpad_jobs::RefChild {
                name: "note.sql".to_string(),
                path: ext.join("note.sql"),
                is_dir: false,
            },
        ],
        truncated: false,
    };
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            view.apply_scratchpad_loads(vec![load], cx);
            view.apply_scratchpad_ref_dirs(
                vec![scratchpad_jobs::RefDirResult {
                    dir: ext.clone(),
                    result: Ok(payload.clone()),
                }],
                cx,
            );
            view.scratchpad
                .borrow_mut()
                .ref_dirs_expanded
                .insert(ext.clone());
        });
    });
    for _ in 0..3 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    let b = cx
        .debug_bounds("sp-ref-child-note.sql")
        .expect("展开的引用目录必须真的画出一级子项（渲染路径不得 panic / 不得空列表）");
    assert!(
        b.size.height > gpui_kit::Pixels::ZERO,
        "子项文本必须分配可见高度，实测 {:#?}",
        b.size
    );

    let _ = std::fs::remove_dir_all(&base);
}

/// 刷新只丢指定分支（含下钻子孙），不吃别的目录；同前缀的兄弟目录不受影响。
#[test]
fn refresh_prunes_only_the_target_branch() {
    use crate::scratchpad_view::{ScratchpadRefDirNode, prune_ref_dir_branch};

    let root = std::path::PathBuf::from("D:/ext");
    let node = || ScratchpadRefDirNode::default();
    let mut nodes: std::collections::HashMap<std::path::PathBuf, ScratchpadRefDirNode> =
        Default::default();
    for p in [
        root.clone(),
        root.join("nested"),
        root.join("nested").join("deep"),
        std::path::PathBuf::from("D:/ext2"),
    ] {
        nodes.insert(p, node());
    }

    prune_ref_dir_branch(&mut nodes, &root);

    assert!(
        !nodes.contains_key(&root),
        "目标目录自己的缓存也要丢（否则内容不变）"
    );
    assert!(
        !nodes.contains_key(&root.join("nested")),
        "下钻过的子目录必须一起丢"
    );
    assert!(
        !nodes.contains_key(&root.join("nested").join("deep")),
        "再深一层也要丢，否则子目录展开后还是旧内容"
    );
    assert!(
        nodes.contains_key(&std::path::PathBuf::from("D:/ext2")),
        "按路径分量匹配：同前缀的兄弟目录不能被误伤"
    );
}

/// 刷新语义：展开的目录清缓存后立刻重读（loading 起）；收起的只清缓存不白读盘。
#[gpui_kit::test]
fn refresh_reloads_expanded_dirs_and_skips_collapsed_ones(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let base = panel_root("ref_refresh");
    let open = base.join("open");
    let shut = base.join("shut");
    std::fs::create_dir_all(open.join("nested")).expect("建目录");
    std::fs::create_dir_all(&shut).expect("建目录");

    let host = host_with(Some(base.clone()), false);
    let (panel, cx) = {
        let host = host.clone();
        cx.add_window_view(move |_window, cx| ScratchpadView::new(host, cx))
    };

    // 先给两个目录都灌一份「旧内容」，模拟已经展开看过。
    let payload = |dir: &std::path::Path| scratchpad_jobs::RefDirPayload {
        children: vec![scratchpad_jobs::RefChild {
            name: "stale.txt".to_string(),
            path: dir.join("stale.txt"),
            is_dir: false,
        }],
        truncated: false,
    };
    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            view.apply_scratchpad_ref_dirs(
                vec![
                    scratchpad_jobs::RefDirResult {
                        dir: open.clone(),
                        result: Ok(payload(&open)),
                    },
                    scratchpad_jobs::RefDirResult {
                        dir: shut.clone(),
                        result: Ok(payload(&shut)),
                    },
                ],
                cx,
            );
            view.scratchpad
                .borrow_mut()
                .ref_dirs_expanded
                .insert(open.clone());
        });
    });

    cx.update(|_window, cx| {
        panel.update(cx, |view, cx| {
            view.refresh_scratchpad_ref_dir(open.clone(), cx);
            view.refresh_scratchpad_ref_dir(shut.clone(), cx);
        });
    });

    let (open_node, shut_node, still_expanded) = cx.update(|_window, cx| {
        let view = panel.read(cx);
        let state = view.scratchpad.borrow();
        (
            state
                .ref_dir_nodes
                .get(&open)
                .map(|n| (n.children.is_some(), n.loading)),
            state
                .ref_dir_nodes
                .get(&shut)
                .map(|n| (n.children.is_some(), n.loading)),
            state.ref_dirs_expanded.contains(&open),
        )
    });
    let (open_children, open_loading) = open_node.expect("展开的目录刷新后必须重新入队（有节点）");
    assert!(!open_children, "旧子项必须清掉，否则刷新后看到的还是旧内容");
    assert!(
        open_loading,
        "展开的目录刷新后应处于加载中（而不是留一个空节点）"
    );
    assert!(
        shut_node.is_none(),
        "收起的目录只丢缓存、不读盘：刷新不该在看不见的地方做 I/O"
    );
    assert!(still_expanded, "刷新不能把用户展开的状态折回去");

    // 收尾：丢掉落进队列的那次读取结果，别影响后续用例。
    let _ = scratchpad_jobs::drain_ref_dirs();
    let _ = std::fs::remove_dir_all(&base);
}

/// 轮询等一次引用目录浏览结果（真实后台线程）。
fn wait_ref_dirs() -> Vec<scratchpad_jobs::RefDirResult> {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        let results = scratchpad_jobs::drain_ref_dirs();
        if !results.is_empty() {
            return results;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("等待引用目录浏览结果超时（20 s）");
}
