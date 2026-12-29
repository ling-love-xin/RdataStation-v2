//! 连接对话框**渲染状态矩阵**（降级路径）。
//!
//! 目标是覆盖“状态 × 渲染”的组合面，防止某一状态下的渲染分支无人触碰：
//! - 未选类型的空态引导条 → 填名称后消失 → 清空后复现（判据是表单内容，不是一次性标记）；
//! - 3 个 Tab（常规 / 网络 / 高级；文件型两页）在**全局库未初始化**时全部可渲染，
//!   旧索引 2（能力）/ 3（驱动属性）归一到「高级」而不是打到空白页；
//! - 作用域三态（仅全局 / 仅项目 / 全局+项目）切换后渲染；
//! - 结果行四个级别（Info / Success / Warning / Error）各渲染一帧；
//! - 暂存区固定高度：草稿累加到 13 条时区域高度**不得增长**（用户实测过“拉长页面”）。
//!
//! 本文件**不注入**全局库单例：走的就是“服务不可用”的降级路径（与 UI 首启、
//! 服务未就绪时的真实分支一致），也因此不会写到用户真实库。
//!
//! 注意：不使用 `use gpui_kit::*` / `use super::*` 通配导入——它们会把 gpui 的
//! `test` 属性宏带入作用域，导致 `#[gpui_kit::test]` 展开出的裸 `#[test]`
//! 解析到它自己，造成无限递归。所有依赖显式列举。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui_kit::component::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    App, AppContext as _, Context, ElementId, Entity, IntoElement, ParentElement, Render,
    SharedString, Styled as _, TestAppContext, VisualTestContext, Window, div,
};

use rds_workbench::components::connection_dialog::{
    ConnectionDialogState, ResultLevel, ResultLine,
};
use rds_workbench::panels::{EditorPanel, Shared};

/// 测试宿主：与 `WorkbenchView` 同构（渲染面板 + 挂对话框层 + 宿主重绘桥）。
struct Harness {
    _shared: Shared,
    editor: Entity<EditorPanel>,
}

impl Harness {
    fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let shared = Shared::new();
        // 面板构造会读设置 global（`SettingsService::*`）：注入默认值，不读用户磁盘配置。
        if !cx.has_global::<settings::model::Settings>() {
            cx.set_global(settings::model::Settings::default());
        }
        let editor = cx.new(|cx| EditorPanel::new(shared.clone(), cx));
        let weak = cx.entity().downgrade();
        let bridge: Rc<dyn Fn(&mut App)> = Rc::new(move |cx: &mut App| {
            let _ = weak.update(cx, |_, cx| cx.notify());
        });
        *shared.host_redraw.borrow_mut() = Some(bridge);
        Self {
            _shared: shared,
            editor,
        }
    }

    /// 走生产入口打开「新建连接」对话框。
    ///
    /// 注意：调用点必须在 `Harness` 的 update 上下文**之外**（先取 `Entity<EditorPanel>`，
    /// 再单独 `update`）——面板入口会通过 `notify_host` 回调宿主重绘，嵌套 update 会重入 panic。
    fn editor(&self) -> Entity<EditorPanel> {
        self.editor.clone()
    }

    /// 面板持有的对话框状态（首次 open 后才有）。
    fn dialog(&self, cx: &App) -> Rc<ConnectionDialogState<EditorPanel>> {
        self.editor
            .read(cx)
            .dialog_state()
            .expect("对话框状态已创建")
    }
}

impl Render for Harness {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.editor.clone())
    }
}

fn open_harness(cx: &mut TestAppContext) -> (Entity<Harness>, &mut VisualTestContext) {
    let slot: Rc<RefCell<Option<Entity<Harness>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let harness = cx.new(|cx| Harness::new(window, cx));
        *slot_in.borrow_mut() = Some(harness.clone());
        Root::new(harness, window, cx)
    });
    let harness = slot.borrow().clone().expect("harness 已创建");
    (harness, cx)
}

/// 走生产入口打开对话框：先取面板实体，再单独 update（避开 `notify_host` → 宿主重绘的嵌套 update）。
fn open_new(harness: &Entity<Harness>, cx: &mut VisualTestContext) {
    let editor = cx.update(|_, cx| harness.read(cx).editor());
    cx.update(|window, cx| editor.update(cx, |e, cx| e.request_new_connection(window, cx)));
}

// ===== 观测快照（gpui-kit 的窗口测试 API）=====
//
// 对话框里的可断言元素一律 `.id(...)` + `.test_support()`（kit 观测），用 `find` 取快照：
// 它比 `debug_bounds` 强在两点——(1) `visible()` 能区分「不在元素树里」与「在树里但被裁掉 /
// 隐藏」，(2) 取不到时 panic 里带已登记路径（id 拼错一眼可见）。
// 注：这些元素在 headless 下点不到（鼠标事件到不了对话框的 deferred 子层），
// 所以快照只用于可见性与几何；真点击见 `helpers.rs::tests::header_interaction`。

/// 按 id 取快照（不在树里就 panic，带已登记路径）。
fn snap(cx: &mut VisualTestContext, id: &str) -> gpui_kit::test::ElementSnapshot {
    cx.update(|window, _| window.find(ElementId::Name(SharedString::from(id.to_string()))))
}

/// 元素是否**真可见**（在元素树里 + 没被裁掉 / 隐藏 / 透明）。
fn visible(cx: &mut VisualTestContext, id: &str) -> bool {
    cx.update(|window, _| {
        window
            .try_find(ElementId::Name(SharedString::from(id.to_string())))
            .is_some_and(|s| s.visible())
    })
}

/// 空态引导 / 五个 Tab / 作用域三态 / 结果行四级：逐一渲染不 panic。
#[gpui_kit::test]
fn dialog_state_matrix_renders_on_degraded_path(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    open_new(&harness, cx);
    cx.update(|window, cx| window.draw(cx).clear(cx));

    // 1) 空态（未选类型 + 名称/地址为空）：首次引导条出现。
    assert!(
        visible(cx, "conn-general-guide"),
        "空态应渲染首次引导条（且真可见，不只是进了元素树）"
    );
    // 同时：类型树降级（目录为空）也要有交代——空白侧栏分不清“搜不到”与“没加载到”。
    assert!(
        visible(cx, "conn-type-empty"),
        "类型目录为空时应渲染空态提示"
    );
    let dialog = cx.update(|_, cx| harness.read(cx).dialog(cx));

    // 2) 填名称 → 引导条消失（老手版面不被占用）。
    cx.update(|window, cx| {
        dialog
            .name
            .update(cx, |s, cx| s.set_value("矩阵用例", window, cx));
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(!visible(cx, "conn-general-guide"), "名称非空后引导条应消失");

    // 3) 清空名称 → 引导条复现（判据是表单内容，不是"已展示过"标记）。
    cx.update(|window, cx| {
        dialog.name.update(cx, |s, cx| s.set_value("", window, cx));
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visible(cx, "conn-general-guide"), "清空后引导条应复现");

    // 4) 收敛后三页 + 旧索引（2 能力 / 3 驱动属性）逐一渲染（类型 / 驱动 / 引用目录均为空的降级分支），
    //    并断言**行高锁定**：切 Tab 不得改变对话框高度（布局不跳动）。
    //    量的是两列行（`conn-body-row`）而不是内容区：内容区是滚动容器，它的
    //    快照落在滚动**内容**上（内容多高它多高，可大于视口——正常行为）。
    let mut row_height = None;
    for tab in 0..5 {
        dialog.active_tab.set(tab);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let height = snap(cx, "conn-body-row").bounds().size.height;
        match row_height {
            None => row_height = Some(height),
            Some(first) => assert_eq!(
                height, first,
                "Tab {tab}：两列行高应与首个 Tab 一致（切 Tab 不改变对话框高度）"
            ),
        }
    }

    // 5) 作用域三态：切换后各渲染一帧。
    for label in ["仅全局", "仅项目", "全局+项目"] {
        cx.update(|window, cx| {
            dialog.scope.update(cx, |s, cx| {
                s.set_selected_value(&SharedString::from(label), window, cx)
            });
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    // 6) 结果行四级：级别可读（UI 据此着色），渲染不 panic。
    for (level, summary) in [
        (ResultLevel::Info, "正在连接…"),
        (ResultLevel::Success, "连接成功 · 12 ms"),
        (ResultLevel::Warning, "已保存（分组未同步）"),
        (ResultLevel::Error, "保存失败: 名称为空"),
    ] {
        cx.update(|_, _cx| {
            *dialog.result.borrow_mut() = Some(ResultLine::new(level, summary));
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(
            cx.update(|_, _cx| dialog.result_level()),
            Some(level),
            "结果行级别应为 {level:?}"
        );
    }
    // 7) 两列同底 + **右列不得溢出**：
    //    ・侧栏高 = 行高（目录为空时也不得把对话框撑高）；
    //    ・右列的最后一个固定块（结果行）必须还在行内——旧实现里 Tab 内容区写死
    //      `rems(BODY_H)`，结果行被顶到行底之外 168px，底部一截被 Dialog 的
    //      body（`overflow_hidden`）裁掉，怎么滚都看不到。
    let row = snap(cx, "conn-body-row").bounds();
    let side = snap(cx, "conn-side-panel").bounds();
    // 侧栏宽度受可拖动分栏约束（`side_panel_width_range`：下限 8rem、上限 = 行宽 2/5）：
    // 默认宽必须落在范围里，否则拖动条一上手就把侧栏弹回去。
    assert!(
        side.size.width >= gpui_kit::Pixels::from(128.),
        "侧栏宽不得低于下限 8rem（当前 {:?}）",
        side.size.width
    );
    assert!(
        side.size.width <= row.size.width * 0.4 + gpui_kit::Pixels::from(1.),
        "侧栏宽不得超过行宽的 2/5（侧栏 {:?} / 行 {:?}）",
        side.size.width,
        row.size.width
    );
    let result = snap(cx, "conn-result-row").bounds();
    assert_eq!(
        side.size.height, row.size.height,
        "侧栏应填满行高（而不是按内容自适应）"
    );
    let row_bottom = row.origin.y + row.size.height;
    let result_bottom = result.origin.y + result.size.height;
    assert!(
        result_bottom <= row_bottom,
        "右列不得越出行高（行底 {row_bottom:?} / 结果行底 {result_bottom:?}）；越出即被裁掉"
    );
}

/// 暂存区固定高度：草稿累加不得拉长区域（用户实测过该回归）。
#[gpui_kit::test]
fn staging_area_keeps_fixed_height_with_many_drafts(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    open_new(&harness, cx);
    cx.update(|window, cx| window.draw(cx).clear(cx));

    let h0 = snap(cx, "conn-staging-scroll").bounds().size.height;
    assert!(
        h0 > gpui_kit::Pixels::default(),
        "暂存区应有固定高度（当前 {h0:?}）"
    );

    let dialog = cx.update(|_, cx| harness.read(cx).dialog(cx));
    // 累加到 13 条（1 条初始空草稿 + 12 次「+ 添加」）。
    for _ in 0..12 {
        cx.update(|window, cx| dialog.staging_add(window, cx));
        cx.update(|_, cx| harness.update(cx, |_, cx| cx.notify()));
    }
    cx.update(|window, cx| window.draw(cx).clear(cx));

    let h1 = snap(cx, "conn-staging-scroll").bounds().size.height;
    assert_eq!(h1, h0, "草稿增多不得拉长暂存区（应为固定高度 + 内部滚动）");
    assert!(
        cx.update(|_, _cx| dialog.drafts.borrow().len()) >= 13,
        "草稿应已累加"
    );
}

/// 密码框：默认**掩码显示**，但 `value()` 必须仍是明文。
///
/// 这不是“好不好看”的问题：掩码一旦改掉取值语义，存下去的密码就是错的，
/// 而错误要等到连接时才发现（而且看起来像“凭据不对”）。
#[gpui_kit::test]
fn password_input_masks_display_without_hiding_the_value(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    open_new(&harness, cx);
    let dialog = cx.update(|_, cx| harness.read(cx).dialog(cx));

    cx.update(|window, cx| {
        dialog
            .pass
            .update(cx, |s, cx| s.set_value("s3cret-pw", window, cx));
    });
    let (masked, value) = cx.update(|_, cx| {
        let input = dialog.pass.read(cx);
        // `is_masked` 在输入状态的表现层（`presentation()`）上：掩码是**渲染语义**，
        // 不是取值语义——这正是本用例要钉住的区别。
        (input.presentation().is_masked(), input.value().to_string())
    });
    assert!(masked, "密码框应默认掩码显示（输入框里不该出现明文）");
    assert_eq!(value, "s3cret-pw", "掩码只影响渲染：取值必须仍是明文");
}

/// 键盘选型路径（决策 #107）：焦点在类型列表上时，↑↓ 选行、Enter 选中该类型。
///
/// 这是把自绘行换成 `List` 组件的核心收益——自绘行 Tab 到不了、也不收 ↑↓。
/// （鼠标点击行也会聚焦列表，随后同样能键盘操作。）
#[gpui_kit::test]
fn type_list_is_keyboard_navigable(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    open_new(&harness, cx);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let dialog = cx.update(|_, cx| harness.read(cx).dialog(cx));
    // 注入目录（不依赖服务）：MySQL 有启用驱动、SQLite 没有。
    cx.update(|_, _cx| {
        *dialog.types.borrow_mut() = vec![
            ds_type("mysql", "MySQL", "relational"),
            ds_type("sqlite", "SQLite", "file-based"),
        ];
        *dialog.drivers.borrow_mut() = vec![driver("mysql", "mysql", "MySQL (sqlx)", true)];
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));

    let list = cx
        .update(|_, _cx| dialog.type_tree.borrow().clone())
        .expect("类型列表应已在 open() 里建好");
    // 聚焦列表（等价于鼠标点了一下行）。
    cx.update(|window, cx| list.update(cx, |st, cx| st.focus(window, cx)));
    cx.update(|window, cx| window.draw(cx).clear(cx));

    // ↓ 第一行是分类头（关系型）→ ↓ 第二次落到 MySQL → Enter 选中；再 ↓ 到 SQLite → Enter。
    // （2026-11-30 分类改成可折叠的树行后，键盘路径多了一行分类头，这是树的标准行为：
    //   分类头也能被选中，Enter 在它上面是折叠 / 展开，不是选类型。）
    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        cx.update(|_, _cx| dialog.selected_type.borrow().clone()),
        "mysql",
        "↑↓ + Enter 应能选中类型（键盘路径）"
    );
    // 再 ↓ 到「文件型」分类头，再 ↓ 到 SQLite → Enter：无驱动类型给原因、不改选中。
    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        cx.update(|_, _cx| dialog.selected_type.borrow().clone()),
        "mysql",
        "无可用驱动的类型：键盘确认也不改选中，但结果行给原因"
    );
    let msg = cx
        .update(|_, _cx| dialog.result_summary())
        .unwrap_or_default();
    assert!(msg.contains("暂无可用驱动"), "应给出原因：{msg}");
}

fn ds_type(
    id: &str,
    name: &str,
    category: &str,
) -> engine::persistence::driver_store::DataSourceType {
    engine::persistence::driver_store::DataSourceType {
        id: id.into(),
        name: name.into(),
        category: category.into(),
        icon: Some("🗄".into()),
        enabled: true,
        created_at: String::new(),
    }
}

fn driver(
    id: &str,
    type_id: &str,
    name: &str,
    enabled: bool,
) -> engine::persistence::driver_store::Driver {
    engine::persistence::driver_store::Driver {
        id: id.into(),
        type_id: type_id.into(),
        name: name.into(),
        driver_kind: "native".into(),
        is_file: false,
        default_port: None,
        url_template: None,
        download_url: None,
        download_checksum: None,
        version: None,
        config_schema: String::new(),
        supported_auth_types: None,
        capabilities: None,
        driver_properties: None,
        enabled,
        plugin_code: None,
    }
}

/// 推进组件内 spring（揭示动效）直到收敛。
///
/// headless 下时钟不会自己走（`spring` 取的是 `background_executor().now()`，只有显式推进才动），
/// 所以必须“推时钟 + 出帧”成对做：只 `draw` 不推时钟，让步永远停在原处。
fn settle_reveal(cx: &mut VisualTestContext) {
    for _ in 0..60 {
        cx.update(|window, cx| {
            cx.background_executor()
                .advance_clock(std::time::Duration::from_millis(16));
            // gpui-fast 0.1.17：保留子树未被失效时 `window.draw` 只重放不重算，
            // 揭示动画会停在首帧；必须 refresh 才能每帧推进 spring。
            window.refresh();
            window.draw(cx).clear(cx);
        });
    }
}

/// 分组折叠（决策 #108）：标题行是语义 `Button` + `Collapsible`（组件内 spring 揭示动效）。
///
/// 钉住三件事：
/// 1. 标题行是**可交互的真元素**：被 kit 的观测登记（`.id()` + `.test_support()`）、当前可见、
///    行宽 == 面板内宽（按钮 `w_full` + `px_0`，不是只包住 chevron 与标题）；
/// 2. 折叠是**几何**上的——正文不可见（仍挂载）+ 下一个分组的标题行上移（布局真的变短），
///    不是只翻一个状态位；
/// 3. **只动被切换的那个分组**，再展开原样复原。
///
/// 这里用 `toggle_section` 驱动而不是坐标点击：headless 下鼠标事件到不了对话框层
/// （本仓第二次撞到，同款注记见 `analytics_resource/tests/dialog_window.rs` 与
/// `editor/src/view/tests.rs`；已实测：同样结构的行在**普通窗口**里一点就中，在对话框里点不中），
/// 而 `toggle_section` 正是标题行 `Button::on_click` 里调用的同一个方法。
/// “点击 / 悬停 / 键盘的真观感”归真机验收（用户指南 §9.1 F 段）；
/// 点击→回调这一段接线由 `helpers.rs` 的 `header_interaction` 窗口用例盯住（那里没有对话框层）。
#[gpui_kit::test]
fn outline_section_collapses_from_its_whole_title_row(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    open_new(&harness, cx);
    // 先让布局收敛到**稳定帧**再量基线：conn 正文含组件内 spring 揭示动效，只 draw 不推时钟
    // 会让 spring 停在半展开态（基线偏矮，曾实测 951px vs 稳定 1043px）；必须“推时钟 + 出帧”
    // 成对推进到收敛（gpui-kit 动效规范「首帧 ≠ 稳定帧」）。
    settle_reveal(cx);
    let dialog = cx.update(|_, cx| harness.read(cx).dialog(cx));

    let is_collapsed = |cx: &mut VisualTestContext, id: &'static str| {
        cx.update(|_, _cx| dialog.section_collapsed(id))
    };
    // 下一个分组的标题行底边（“布局真的变短了”的直接证据）。
    // 探针用「数据库认证」（`auth`）：它是 `conn` 之后第一个**必然存在**的分组
    // （`ssl` 要驱动声明、`org` 已随标签/分组搬到 Header 而移除）。
    let next_row_bottom = |cx: &mut VisualTestContext| {
        let b = snap(cx, "conn-sec-auth").bounds();
        b.origin.y + b.size.height
    };

    // 标题行：观察快照与命中测试同一套登记（`.id()` + `.test_support()`），
    // 和“只给 debug_bounds 看的锚点”不同——它是真元素，真机上也点得中。
    let row = snap(cx, "conn-sec-conn");
    assert!(row.visible(), "标题行应可见");
    let panel_width = row.bounds().size.width;
    assert!(!is_collapsed(cx, "conn"), "默认应为展开");
    assert!(visible(cx, "conn-sec-body-conn"), "展开时正文应可见");
    let expanded_bottom = next_row_bottom(cx);

    // 收起：状态 + 几何（spring 收敛后正文不再绘制，后面的分组上移）。
    cx.update(|_, _| dialog.toggle_section("conn"));
    settle_reveal(cx);
    assert!(is_collapsed(cx, "conn"), "收起后状态应为折叠");
    assert!(!visible(cx, "conn-sec-body-conn"), "收起后正文应不可见");
    // 完全收起 = 揭示进度归 0，`MotionReveal` 连 prepaint 都跳过，内容体在观测里
    // 直接查不到（不是夹成 0 高）——收起因此不付布局 / 绘制成本；展开可逆由下面覆盖。
    assert!(
        cx.update(|window, _| window
            .try_find(ElementId::Name(SharedString::from("conn-sec-body-conn")))
            .is_none()),
        "完全收起后内容体不再挂载（MotionReveal 跳过 prepaint），而不是只被夹成 0 高"
    );
    let folded_bottom = next_row_bottom(cx);
    assert!(
        folded_bottom < expanded_bottom,
        "收起后后面的分组应上移（布局真的变短）：{expanded_bottom:?} → {folded_bottom:?}"
    );
    assert_eq!(
        snap(cx, "conn-sec-conn").bounds().size.width,
        panel_width,
        "标题行宽度不因折叠而变（整行仍是按钮）"
    );
    assert!(
        !is_collapsed(cx, "auth"),
        "只该收起被切换的那个分组（旁边的分组仍是展开态）"
    );
    // 下面这句同时是断言：取不到快照就 panic（相邻分组不得因折叠被移除）。
    let _auth_row = snap(cx, "conn-sec-auth");

    // 再展开：回到原高（揭示动效是可逆的，不是只能单向收起）。
    cx.update(|_, _| dialog.toggle_section("conn"));
    settle_reveal(cx);
    assert!(!is_collapsed(cx, "conn"), "再点应展开");
    assert!(visible(cx, "conn-sec-body-conn"), "展开后正文应重新可见");
    let restored_bottom = next_row_bottom(cx);
    assert_eq!(
        restored_bottom, expanded_bottom,
        "展开后应回到原高度（后面的分组回到原位）"
    );
}

/// 草稿列表键盘路径（决策 #107）：焦点在草稿列表里时 ↑↓ 直接切换条目
/// （列表自己的绑定比对话框容器级的 DraftPrev/DraftNext 更深，不会两边都动）。
#[gpui_kit::test]
fn draft_list_is_keyboard_navigable(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    open_new(&harness, cx);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let dialog = cx.update(|_, cx| harness.read(cx).dialog(cx));
    // 加一条草稿 → 共两条，光标在最后一条。
    cx.update(|window, cx| dialog.staging_add(window, cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(cx.update(|_, _cx| dialog.draft_cursor.get()), 1);

    let list = cx
        .update(|_, _cx| dialog.draft_list.borrow().clone())
        .expect("草稿列表应已在 open() 里建好");
    cx.update(|window, cx| list.update(cx, |st, cx| st.focus(window, cx)));
    cx.update(|window, cx| window.draw(cx).clear(cx));

    cx.simulate_keystrokes("up");
    assert_eq!(
        cx.update(|_, _cx| dialog.draft_cursor.get()),
        0,
        "↑ 应切到上一条草稿（无需再按 Enter）"
    );
    cx.simulate_keystrokes("down");
    assert_eq!(
        cx.update(|_, _cx| dialog.draft_cursor.get()),
        1,
        "↓ 应切回下一条草稿"
    );
}

/// 收敛（#110）：能力矩阵 / 驱动属性并入「高级」页尾，**不是删掉**。
///
/// 三页之外的两页在 `active_tab` 里仍是合法数字（旧草稿存的就是 2 / 3）：
/// 渲染入口把它们归一到「高级」，所以选旧索引不该得到一张空白页。
#[gpui_kit::test]
fn advanced_tab_absorbs_capability_and_driver_props(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    open_new(&harness, cx);
    let dialog = cx.update(|_, cx| harness.read(cx).dialog(cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));

    // 1) 「高级」页里两块都在（标题可见 = 面板被挂上了）。
    dialog.active_tab.set(4);
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(
        visible(cx, "conn-sec-capability"),
        "「高级」页应包含能力面板标题（收敛不是删掉）"
    );
    // 驱动属性在能力面板之后，落在滚动区视口之下：`visible()` 为假是正常的，
    // 判据只能是“在元素树里”（取不到快照会 panic）。
    let _props_heading = snap(cx, "conn-sec-driver-props");
    // 2) 旧索引 2 / 3 落到同一页（不是空白页）：能力标题仍在元素树里。
    //    这里用 `snap`（在树里）而不是 `visible`——标题在高级页下半区，可能被滚动视口裁掉。
    for legacy in [2usize, 3] {
        dialog.active_tab.set(legacy);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let _cap = snap(cx, "conn-sec-capability");
        let _env = snap(cx, "conn-sec-env");
    }
}

/// 地址单一权威（#110）：**字段改了，URI 立刻重建**——新表单（URI 还是空的）也一样。
///
/// 「URI → 字段」的回读另有 `connection_fields_and_uri_stay_in_sync` 守；这里只盯新表单：
/// 曾经只要 URI 为空、「已同步」标记就永远不置位，用户填完主机 / 端口 / 库，地址栏仍空着。
#[gpui_kit::test]
fn uri_is_derived_from_fields(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    open_new(&harness, cx);
    let dialog = cx.update(|_, cx| harness.read(cx).dialog(cx));

    // 注入一个网络型驱动并选中（否则表单整体置灰，地址不参与重建）。
    cx.update(|_, _cx| {
        let mut d = driver("postgres", "postgres", "PostgreSQL", true);
        d.default_port = Some(5432);
        *dialog.drivers.borrow_mut() = vec![d];
        *dialog.types.borrow_mut() = vec![ds_type("postgres", "PostgreSQL", "🐘")];
    });
    cx.update(|window, cx| dialog.select_type("postgres", window, cx));

    // 新表单：URI 为空，只填地址字段 → 一帧后 URI 就该出现。
    cx.update(|window, cx| {
        dialog
            .host_input
            .update(cx, |s, cx| s.set_value("db.example.com", window, cx));
        dialog
            .port_input
            .update(cx, |s, cx| s.set_value("5433", window, cx));
        dialog
            .db_input
            .update(cx, |s, cx| s.set_value("app", window, cx));
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let url = cx.update(|_, cx| dialog.url.read(cx).value().to_string());
    assert_eq!(
        url, "postgres://db.example.com:5433/app",
        "字段是唯一权威：新表单填完字段，URI 必须由字段重建"
    );
}

/// 无驱动类型：类型区块头常驻「安装驱动」入口（2026-11-30 起不再在区内放提示行）。
///
/// 灰色「暂无驱动」只说明了事实，没给出下一步——用户得自己知道去插件管理页。
/// 这条用例守「入口存在」：没有它，类型目录里没驱动的那几族永远是死路。
#[gpui_kit::test]
fn driverless_types_offer_an_install_entry(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    open_new(&harness, cx);
    let dialog = cx.update(|_, cx| harness.read(cx).dialog(cx));

    cx.update(|_, _cx| {
        *dialog.types.borrow_mut() = vec![
            ds_type("mysql", "MySQL", "relational"),
            ds_type("oracle", "Oracle", "relational"),
        ];
        // 只登记 mysql 的驱动：oracle 落到「暂无驱动」。
        *dialog.drivers.borrow_mut() = vec![driver("mysql", "mysql", "MySQL (sqlx)", true)];
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(
        visible(cx, "install-driver-entry"),
        "存在无驱动类型时，类型区块头必须换成安装入口"
    );
    assert!(
        !visible(cx, "conn-driver-install"),
        "区内那条「N 个类型暂无驱动」提示行已按用户口径撤掉"
    );
}

/// 无驱动类型行：**真的能点**。
///
/// 它曾经是 `disabled(true)` 的灰行——不进点击、不进键盘序列，用户看着「暂无驱动」
/// 却没有任何下一步。这条用例点的是行的真实几何（`ListItem` 自带 `test_support`，
/// 行 id 以 `type-` 开头），守的就是「点得动 + 点完有话说」这条最容易被回归吃掉的行为。
#[gpui_kit::test]
fn driverless_type_row_is_clickable(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    open_new(&harness, cx);
    let dialog = cx.update(|_, cx| harness.read(cx).dialog(cx));

    cx.update(|_, _cx| {
        *dialog.types.borrow_mut() = vec![
            ds_type("mysql", "MySQL", "relational"),
            ds_type("oracle", "Oracle", "relational"),
        ];
        *dialog.drivers.borrow_mut() = vec![driver("mysql", "mysql", "MySQL (sqlx)", true)];
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));

    let before = cx.update(|_, _cx| dialog.selected_type.borrow().clone());
    let row = snap(cx, "type-oracle");
    cx.simulate_click(row.bounds().center(), gpui_kit::Modifiers::default());
    cx.update(|window, cx| window.draw(cx).clear(cx));

    let after = cx.update(|_, _cx| dialog.selected_type.borrow().clone());
    assert_eq!(before, after, "无驱动类型仍然选不上（这条不变）");
    let msg = cx
        .update(|_, _cx| dialog.result_summary())
        .unwrap_or_default();
    assert!(
        msg.contains("暂无可用驱动"),
        "点灰行必须给出「为什么不能选、去哪装」，实际：{msg}"
    );
}

/// 无驱动类型行：**确认 = 去插件管理页**（不是「选不上就完事」）。
///
/// 上一轮把 `confirm` 改成「先开插件管理页、宿主没挂回调再退回说明」，但宿主回退分支
/// 的文案与旧行为一模一样——只有挂上回调才能看出区别。这条用例注入回调，钉住「真跳转」。
#[gpui_kit::test]
fn driverless_type_row_opens_plugin_manager(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    open_new(&harness, cx);
    let dialog = cx.update(|_, cx| harness.read(cx).dialog(cx));

    // 注入「插件管理页」回调：等价于工作台把 Dock 面板挂上。
    let opened = Rc::new(Cell::new(false));
    let opened_in = opened.clone();
    let slot = cx.update(|_, cx| harness.read(cx)._shared.open_plugin_manager.clone());
    *slot.borrow_mut() = Some(Rc::new(move |_, _| opened_in.set(true)));

    cx.update(|_, _cx| {
        *dialog.types.borrow_mut() = vec![
            ds_type("mysql", "MySQL", "relational"),
            ds_type("oracle", "Oracle", "relational"),
        ];
        *dialog.drivers.borrow_mut() = vec![driver("mysql", "mysql", "MySQL (sqlx)", true)];
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));

    let row = snap(cx, "type-oracle");
    cx.simulate_click(row.bounds().center(), gpui_kit::Modifiers::default());
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(
        opened.get(),
        "无驱动类型的行，确认时必须真的把插件管理页叫出来"
    );
    let msg = cx
        .update(|_, _cx| dialog.result_summary())
        .unwrap_or_default();
    assert!(
        !msg.contains("暂无可用驱动"),
        "已经跳到插件管理页，就不该再往结果行写错误：{msg}"
    );
}

/// 侧栏信息架构：**暂存列表在上、数据源类型在下**（2026-11-30 调整为“先攒草稿、再挑类型”）。
///
/// 两块各自收在自己的区域里、可独立折叠；顺序反了不会报错、不会崩，只会让用户
/// 每次都要多滑一次眼——所以只能靠几何断言守。
#[gpui_kit::test]
fn staging_list_sits_above_type_tree(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    open_new(&harness, cx);
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(visible(cx, "conn-type-list"), "类型树应可见");
    assert!(visible(cx, "conn-staging-scroll"), "暂存列表应可见");

    let types = snap(cx, "conn-type-list").bounds();
    let staging = snap(cx, "conn-staging-scroll").bounds();
    assert!(
        staging.origin.y < types.origin.y,
        "暂存列表应在类型树之上：staging.y={:?}，types.y={:?}",
        staging.origin.y,
        types.origin.y
    );
    // 顺序换了，两块的约束不许跟着换：暂存区仍是固定高度，类型区仍吃剩余高度。
    assert!(
        types.size.height > staging.size.height,
        "类型区应占剩余高度（{:?}），暂存区保持固定高度（{:?}）",
        types.size.height,
        staging.size.height
    );
}

/// 搜索框在**最上面**（2026-11-30 用户口径：搜索框 → 暂存区 → 数据源类型）。
///
/// 它只筛类型树，但位置属于侧栏的全局入口；落回类型区里会让顺序变成
/// 「暂存 → 搜索 → 类型」，用户找东西先看到草稿、再看到搜索。
#[gpui_kit::test]
fn search_sits_above_staging_region(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    open_new(&harness, cx);
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(visible(cx, "side-search"), "搜索框应可见");
    assert!(visible(cx, "staging-region"), "暂存区应可见");

    let search = snap(cx, "side-search").bounds();
    let staging = snap(cx, "staging-region").bounds();
    assert!(
        search.origin.y < staging.origin.y,
        "搜索框应在暂存区之上：search.y={:?}，staging.y={:?}",
        search.origin.y,
        staging.origin.y
    );
}

/// 类型分类**可折叠**：点分类头 → 其下类型行收起；再点一次 → 回来。
///
/// `List` 的小节头是不可点的装饰行，所以分类头改成了普通行（点击经 `confirm` 翻折叠位）。
/// 这条用例守的就是「折叠真的作用在行上」——只翻状态位不重建行，用户点了会“没反应”。
#[gpui_kit::test]
fn category_row_collapses_its_types(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (harness, cx) = open_harness(cx);
    open_new(&harness, cx);
    let dialog = cx.update(|_, cx| harness.read(cx).dialog(cx));
    cx.update(|_, _cx| {
        *dialog.types.borrow_mut() = vec![
            ds_type("mysql", "MySQL", "relational"),
            ds_type("postgres", "PostgreSQL", "relational"),
            ds_type("sqlite", "SQLite", "file-based"),
        ];
        *dialog.drivers.borrow_mut() = vec![
            driver("mysql", "mysql", "MySQL (sqlx)", true),
            driver("postgres", "postgres", "PostgreSQL (sqlx)", true),
            driver("sqlite", "sqlite", "SQLite (rusqlite)", true),
        ];
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(visible(cx, "type-mysql"), "默认展开：类型行可见");
    let head = snap(cx, "type-cat-relational");
    cx.simulate_click(head.bounds().center(), gpui_kit::Modifiers::default());
    cx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(
        !visible(cx, "type-mysql"),
        "点分类头后，关系型的类型行应收起"
    );
    assert!(
        visible(cx, "type-cat-relational"),
        "分类头本身必须还在（否则没有重新展开的入口）"
    );

    let head = snap(cx, "type-cat-relational");
    cx.simulate_click(head.bounds().center(), gpui_kit::Modifiers::default());
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(visible(cx, "type-mysql"), "再点一次应重新展开");
}
