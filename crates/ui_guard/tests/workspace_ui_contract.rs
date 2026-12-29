//! 全工作区 UI 契约守门（25 个 crate 全覆盖）。
//!
//! 与 `crates/{workbench,insight}/tests/ui_contract.rs` 的关系：那两份只覆盖各自 crate，
//! 本守门扫 `crates/**/src/**/*.rs` 全量，是它们的**超集补充**而非替代。
//!
//! ## 口径：冻结基线，只拦新增
//! 存量命中登记在 `BASELINE` 里 —— 其中绝大多数是各 crate `ui.rs` 中的**合法常量定义**
//! （`pub const COLUMN_DIALOG_WIDTH: Pixels = px(840.)`），这类写法是本项目推荐做法，不是违规。
//! 因此守门不要求一次性清零，而是：
//! - 命中数**上升** → 立即失败（有人在视图层新写了裸色值 / 裸尺寸）；
//! - 命中数**下降** → 只提示不失败（鼓励顺手把基线调下来）。
//!
//! 新增豁免时必须同步上调 `BASELINE` 并写明理由，否则守门形同虚设。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// (相对仓库根的路径, 裸颜色构造命中数, 裸 `px(<数字>` 命中数)
const BASELINE: &[(&str, usize, usize)] = &[
    // 1 = 血缘独立窗口的最小尺寸 `window_min_size = Size::new(px(720.), px(480.))`（`sql_lineage_window.rs:76`）：
    // 窗口尺寸是**物理像素**、不随界面字号缩放（缩放会让画板一屏放不下，画板本身另有 zoom），
    // 与 `export_dialog` / `unlock` 那几档窗口宽度同口径；
    // 它不是视图内距 / 字号档位，提去 `ui.rs` 会把「窗口多大」与「控件留白」混成一张表，故就地写并登记。
    ("crates/app/src/sql_lineage_window.rs", 0, 1),
    // 1 = 方言转译独立窗口的最小尺寸 `window_min_size = Size::new(px(760.), px(560.))`（`sql_translate.rs:82`）：
    // 同上，窗口尺寸是物理像素，按内容上下两段（原文对比 / 管道回执）定死，不随字号缩放。
    ("crates/app/src/sql_translate.rs", 0, 1),
    // 2 = 本文件是 `editor-ui` 的尺寸常量单一来源，两处都是**物理像素**、按设计不随字号缩放：
    // `CHROME_BORDER = px(1.)`（工具栏与正文之间的分隔线粗细，文件头「尺寸约定」写明唯一例外；
    // 与 `workbench_shell::ui::HAIRLINE` 同值）· `LINEAGE_EDGE_WIDTH = px(1.5)`（列血缘图折线 /
    // 箭头描边，1px 在高分屏随缩放抖动，与 ER 图那份同源写法一致）。
    // `px(N.)` 写在常量单源处是**推荐写法**，图 / 视图里只引用常量、不再写字面量。
    ("crates/editor/ui/src/chrome/mod.rs", 0, 2),
    // 1 = 字段卡片左缘色条宽 `FIELD_EDGE_WIDTH = px(2.)`（`sql_lineage_cards.rs:52`，常量单源）：
    // `px(N.)` 写在常量单源处是**推荐写法**（同 `chrome/mod.rs` / `mock/ui.rs` 那几条口径），
    // 卡片几何只引用常量、不再写字面量（`:861` 原来硬编码 `px(2.)`，2026-12-04 已改回引用本常量）。
    ("crates/editor/ui/src/chrome/sql_lineage_cards.rs", 0, 1),
    // 1 = 书签 gutter 条带宽度 `set_gutter_decorations_width(px(3.))`（`body/mod.rs:148`）：
    // 内核 `Editor` 组件没有透传口，宽度只能设在 `EditorState` 上；条带是几何原语，
    // 跟着 rem 缩放会让标记列随字号变宽、挤占正文。旧栈同口径（书签标记列固定宽）。
    ("crates/editor/ui/src/body/mod.rs", 0, 1),
    ("crates/mock/src/mock_view/progress.rs", 0, 3),
    // 3 = 几何原语，都是**物理像素**、不随字号缩放，放在本文件（样式原语层）单一来源：
    // `px(0.)` 标识条左缘归零 · `px(1.)` 卡片内分隔发丝线 · `px(3.)` chip 圆角。
    // 提去 ui.rs 反而把「形态在函数内单一来源」拆散，故登记不迁。
    ("crates/mock/src/mock_view/style.rs", 0, 3),
    ("crates/mock/src/schema_map.rs", 1, 0),
    // 26 = 原 12 + 拆分补齐的 8 个 Pixels 常量（`CHIP_RADIUS` / `ROW_CARD_PY` /
    // `DETAIL_COLUMNS_MAX_HEIGHT` / `FLEX_BASIS_ZERO` / `GENERATOR_BODY_HEIGHT` /
    // `GENERATOR_MENU_WIDTH` / `GENERATOR_MENU_MAX_HEIGHT` / `GENERATOR_PICK_INDENT`）。
    // 本文件是尺寸常量单一来源，`px(N.)` 在此是**推荐写法**，不是违规。
    ("crates/mock/src/ui.rs", 0, 26),
    ("crates/notification/src/view.rs", 0, 2),
    // 1 = 标题栏项目下拉的最小宽 `.min_w(px(200.))`（2026-11-26 实测）：`PopupMenuItem` 的标签
    // 装在 `w_full()` 容器里、不参与菜单宽计算，默认 128 时超过 5 个全角字的文案会画出右缘
    // （弹层不裁剪）。它是「弹层最小宽」这一个形态事实，不是内距 / 字号档位，故就地写并登记。
    ("crates/project/src/ui/picker.rs", 0, 1),
    ("crates/result_panel/src/grid/header.rs", 0, 1),
    // 1 = 状态行左右两列之间的固定间距 `.gap(px(5.))`：DBeaver 外层 `GridLayout(2, false)`
    // 用的是 SWT 默认 `horizontalSpacing = 5`（未显式设置，`ResultSetFilterPanel.java:163-166`
    // 只改了 margin）。它不是字号档位，跟着 rem 缩放会让状态行在放大字号时挤到换行，
    // 故就地写物理像素、在这里登记。
    ("crates/result_panel/src/grid/status.rs", 0, 1),
    // 5 = 结果面板对话框的三处几何 + 本版两个新对话框各一处窗口宽度。
    // 3 = 列宽对话框的 `.w(px(680.))` / `.max_h(px(480.))` / `.h(px(360.))`（窗口尺寸按内容
    // 行宽定死的物理像素，同 `export_dialog` 那一档，提去 `ui.rs` 会把
    // 「窗口多大」与「控件留白」混成一张表）。
    // 2026-11-26 3 → 5：新增两个对话框（`editor-result-auto-refresh-config` 自动刷新配置、
    // `editor-result-copy-names` 复制列名选项）各一处 `.w(px(420.))`——同一档窗口宽度原值。
    // 2026-12-02 5 → 3：其中两处窗口宽度已提为 `ui.rs` 常量（`COLUMN_DIALOG_WIDTH` 一族），
    // 只剩列宽对话框的三处几何，基线随实际命中数下调。
    ("crates/result_panel/src/panel/dialog.rs", 0, 3),
    // 7 = 筛选条 / 对象格信息浮层的描边内距：`.offset(px(2.))` ×2 与 `.p/.py(px(2.))` ×5，
    // 都是 DBeaver 侧 `ResultSetFilterPanel` / 对象格浮层的原值（2px 边框内距），
    // 与 `RESULT_TOOLBAR_PADDING` 同属「跟 DBeaver 像素相等」的一类，不随字号缩放。
    ("crates/result_panel/src/panel/render.rs", 1, 7),
    ("crates/result_panel/src/panel/sidebars.rs", 0, 2),
    // 16 = 原 4 + 类型默认列宽 8 档（numeric / boolean / date·time / timestamp / uuid /
    // json / binary / text，`20fb50a4`）+ 列宽自适应 3 档（`RESULT_FIT_CELL_PADDING` /
    // `RESULT_FIT_HEADER_GAP` / `RESULT_FIT_BADGE_PADDING`，`44040e21` 起原先散在
    // `grid/fit.rs`，2026-11-08 按「结构尺寸进常量表」收上来）+ 注释表头两行高 1 档
    // （`RESULT_HEADER_COMMENT_ROW_HEIGHT`：注释开启时表头抬到 40px，否则两行挤在 22px
    // 内容高里各被裁一半）。列头菜单占宽那档（`RESULT_FIT_COLUMN_MENU`）已删除——菜单
    // 改成绝对定位、悬停才显形，不再占列宽也不再参与测宽。
    // 本文件是尺寸常量单一来源，`px(N.)` 在此是**推荐写法**，不是违规。
    // 2026-11-08 16 → 17：新增 `RESULT_TOOLBAR_PADDING = px(3.)`，对齐 DBeaver
    // `ResultSetFilterPanel` 的 `GridLayout.marginWidth = 3`（`ResultSetFilterPanel.java:165`）。
    // 3px 是 DBeaver 原值，不能拿 `px_1`(4px) 凑档位。
    // 2026-11-17 17 → 18：新增 `RESULT_CELL_VERTICAL_PADDING = px(2.)`（单元格上下内距，
    // 沿用组件 XSmall 档 `table_cell_padding()` 的上下原值；左右 6px 由单元格自己画，
    // 让竖分隔线落在列边界，见 `grid/table_impl.rs::cell_paddings`）。
    // 2026-11-18 18 → 20：新增 `RESULT_FIT_HEADER_ICON = px(12.)`（表头筛选漏斗图标宽，
    // 图标量不出字形推进宽，只能按 `Icon::size_3()` 的尺寸档记常量）与
    // `RESULT_FIT_HEADER_CHROME = px(20.)`（组件排序图标槽 16 + 右侧偏移 4：自适应宽度
    // 原来漏算这 20px，双击算出的列宽会把列名挤成省略号）。
    // 2026-11-18 20 → 21：新增 `RESULT_CELL_PADDING_X = px(6.)`（单元格**单侧**左右内距，
    // 渲染侧（`grid/cell.rs` / `grid/header.rs`）与列宽自适应（`grid/fit.rs`）共用这一个来源；
    // 原先渲染写 `rems(0.375)`、自适应写 `RESULT_FIT_CELL_PADDING = px(12.)`，两个独立编码
    // 一旦分叉，双击算出的列宽就会差 12px）。
    // 2026-11-25 21 → 22：**不是新增常量**，只多一处文档注释 —— `TAB_STATUS_SLOT` 的注释里
    // 引用了 Zed 的 `START_TAB_SLOT_SIZE = px(12.)` 作为出处。守门按全文匹配，注释也算命中。
    // 2026-11-26 22 → 25：行号槽补数组展开三角（真值 `GridRowRenderer.java:51-86`）带来三档
    // 新常量——`RESULT_ROW_HEAD_MARGIN_X = px(4.)`（行号槽单侧内距）、
    // `RESULT_ROW_EXPANDER_SIZE = px(16.)`（三角图标盒，SVG 原尺寸）、
    // `RESULT_ROW_EXPANDER_SPACING = px(2.)`（三角与数字间距）。
    // 2026-11-27 25 → 29：列头几何按 DBeaver 真值收紧，四档新常量——
    // `RESULT_HEADER_TRIANGLE_SLOT = px(19.)`（三角槽 = `drop_down` 16 + `IMAGE_SPACING` 3，
    // 取代组件 `.small()` 的 28px；上一批已落地但漏登记基线）、
    // `RESULT_HEADER_SORT_SLOT = px(16.)`（排序三态图标槽 = 真值 `SORT_WIDTH`）、
    // `RESULT_HEADER_ICON_SPACING = px(3.)`（真值 `IMAGE_SPACING`，列头元素间距）、
    // `RESULT_FIT_HEADER_SIDES = px(16.)`（不挂排序/菜单的表头格 = 左右内距 12 + 组件右偏移 4）。
    // 2026-11-27 29 → 30：表体行高改走真值公式，`RESULT_TABLE_SIZE` 由 `XSmall` 档改为
    // `Size::Size(px(20.))`（真值 `LightGrid.computeHeaderSizes:1871`
    // `itemHeight = fontMetrics.getHeight() + 3` ≈ 19~20），并新增
    // `RESULT_HEADER_ROW_HEIGHT = px(28.)`（真值 `GridColumn.getHeaderHeight:196-208`
    // = topMargin 6 + fontHeight 16 + bottomMargin 6；单行表头此前走组件默认 26）。
    // 同一批 `RESULT_HEADER_COMMENT_ROW_HEIGHT` 40 → 50（两行 = 28 + 6 + 16）、
    // `RESULT_FIT_HEADER_CHROME` 57 → 61 与 `RESULT_FIT_HEADER_SIDES` 16 → 20（表体档
    // `Size::Size` 落 `table_cell_padding()` 的 Medium 分支，`offset_pr` 4 → 8）。
    // 2026-11-27 30 → 31：行号槽宽改「按行号文本实测宽只增不减」，
    // `RESULT_ROW_NUMBER_MAX_WIDTH = px(400.)`（真值 `LightGrid.java:74` 的 `MAX_ROW_HEADER_WIDTH`）。
    // 2026-11-30 31 → 32：数据列宽上限 `RESULT_COLUMN_MAX_WIDTH = px(600.)`（`4258d5ec`）——
    // DBeaver 的 `lightgrid` 对数据列**没有**上限（只有行头 `MAX_ROW_HEADER_WIDTH = 400`），
    // 600 是本仓自加闸（防止 JSON / 长文本列把整屏顶掉），理由见该常量注释。
    // 2026-12-01：新增网格外观三项设置（斑马 / 竖线 / 密度）**不引入**新的裸 px——
    // 密度档由 `workbench_shell::result_style::GridDensity::row_height()` 给值，
    // 渲染处写 `px(grid_density.row_height())`（变量，不是字面量），不命中本守门。
    ("crates/result_panel/src/ui.rs", 0, 32),
    ("crates/settings/src/skeleton.rs", 0, 1),
    ("crates/workbench/src/components/dialog_helpers.rs", 0, 1),
    (
        "crates/workbench/src/components/group_manager_dialog.rs",
        0,
        1,
    ),
    ("crates/workbench/src/components/saved_view_dialog.rs", 0, 1),
    ("crates/workbench/src/components/tag_assign_dialog.rs", 0, 1),
    (
        "crates/workbench/src/components/tag_manager_dialog.rs",
        0,
        1,
    ),
    // 【补登记 2026-12-01】分析引擎健康度面板（既存已上屏模块，非本轮新增代码）。
    // 9 = 行内几何：三档窄格 `.w(px(88./72./64.))`、一处 `.w(px(112.))`、一处 `.w(px(80.))`，
    // 以及三处 `min_w(px(0.))`（弹性占位的零下限，不是尺寸档位）；1 = 浮层 `.size(px(460.))`
    // 的固定宽度（按内容行宽定死的物理像素，与 `export_dialog` 同档）。
    // 这些是引擎健康度页自己的布局取值，不随主题字号缩放，就地登记现状。
    // 2026-12-02 下调到 0：整页几何已提为 `engine_health` 自己的 `ui.rs` 常量（窄格档位 /
    // 浮层宽度 / 弹性零下限），源码里不再有字面量，两条基线一并归零保留，防止回退。
    (
        "crates/workbench/src/components/engine_health/sections.rs",
        0,
        0,
    ),
    (
        "crates/workbench/src/components/engine_health/view.rs",
        0,
        0,
    ),
    // 1 = 导出对话框宽度 `w(px(520.0))`：同上（窗口尺寸按内容行宽定死，DBeaver 导出页同档）。
    ("crates/workbench/src/components/export_dialog.rs", 0, 1),
    // 3 = 对象属性弹窗的三处几何：`label_width(px(96.0))`（属性名列宽，按最长中文标签量出）、
    // `w(px(560.0))`（窗口宽度）、`h(px(1.0))`（基本信息与列结构之间的发丝分隔线）。
    // 三者都是「这一张窗口的形态」，不是可复用的字号 / 内距档位，故就地写并登记。
    ("crates/workbench/src/components/object_props.rs", 0, 3),
    // 「加源」窗口三件（0.2.21 新增，登记现状而非豁免）：
    // 127 / 8 / 9 处裸 `px(<数字>)` 全部是**原型像素稿的格子几何与字号档**
    // （`docs/architecture/layout/add-source-prototype.html`：三栏等高、行高、9.5–12.5px 字号档、
    // 弹性零下限），颜色命中为 0。
    // 没有当场提成 `ui.rs` 常量，是因为全仓文本令牌 `text_xs/text_sm` 按 base 16px 折算成 12/14px，
    // 与原型 9.5–12.5px 的档位不一致——一提就是观感变化，得先真机看一眼再定档。
    // 因此本版按「原型 1:1 还原」直写并登记；令牌化排在加源窗口真机验收之后，
    // 届时按 `engine_health` 那一档收进本区域自己的 `ui.rs`，再把这三条基线归零。
    (
        "crates/workbench/src/components/add_source/dialog.rs",
        0,
        127,
    ),
    (
        "crates/workbench/src/components/add_source/registry_host.rs",
        0,
        8,
    ),
    // 2026-12-23 9 → 7：标题栏那一行原先是裸写（`px_3` + `text_size(px(11.0))`），
    // 已换成 `WindowTitleBar`（高度 / 字号 / 内距全走组件与 `ui.rs` 常量）。
    ("crates/workbench/src/components/add_source/window.rs", 0, 7),
    // 【补登记 2026-12-23】加源家族的两个表单窗 + 密钥窗 + 数据源设置窗：都是既存已上屏代码，
    // 此前漏登记，导致 `no_new_hardcoded_color_or_pixel` 在 main 上长期为红（本轮清账）。
    // 命中里没有色值，全是「弹性零下限」与「原型像素稿的文本域高」：
    //   3 = 文件源表单：roots / options 两个 `Textarea` 的 `.h(px(96.0))` / `.h(px(72.0))`
    //       + 正文列 `.min_h(px(0.0))`；
    //   5 = 源表单：三处 `.min_w(px(0.0))`（并排输入框的零下限）+ 两处 `.min_h(px(0.0))`；
    //   3 = 密钥窗：窗口尺寸 `size(px(560.0), px(560.0))`（同一行两值计一次）+ 两个列表的
    //       `.min_h(px(0.0))`；
    //   1 = 数据源设置窗：登记列表的 `.min_h(px(0.0))`。
    // 窗口尺寸那两处与 `unlock` 同档（物理像素、不随字号缩放）；
    // 零下限是弹性占位语义，不是尺寸档位。文本域高度等加源窗真机验收时，与 9.5–12.5px
    // 字号档一并收进本区域 `ui.rs`，届时把这四条基线归零。
    (
        "crates/workbench/src/components/add_source/file_form_window.rs",
        0,
        3,
    ),
    (
        "crates/workbench/src/components/add_source/source_form_window.rs",
        0,
        5,
    ),
    ("crates/workbench/src/components/cred_manager.rs", 0, 3),
    ("crates/workbench/src/components/registry_settings.rs", 0, 1),
    // 「关于」弹窗（`version_dialog.rs`）的 1 处裸 px 已随版本弹窗改 `DescriptionList` 收进
    // `ui.rs` 常量，本版把该文件从基线里删掉（再出现就算新增）。

    // 1 = 解锁窗尺寸 `size(px(440.), px(250.))`：窗口尺寸是**物理像素**（不随字号缩放，
    // 缩放会让口令框一屏放不下），且只有这一处来源；它不是视图内距/字号档位，
    // 提去 `ui.rs` 反而把「窗口多大」与「控件留白」两件事混在一张表里。
    ("crates/workbench/src/unlock.rs", 0, 1),
    // 8 = `ui.rs` 里的几何常量：`NAV_GROUP_DIALOG_WIDTH`(300) / `HAIRLINE`(1) /
    // `ACTIVITY_ACCENT_BAR`(2) / `TREE_ACTIVE_BAR`(2) / `TREE_ACTIVE_BAR_INSET`(3) /
    // `NAV_GROUP_BAR_WIDTH`(2) / `ER_EDGE_WIDTH`(1.5) / `STATUS_LSP_OFFSET`(4)。
    // 这些都是"发丝线 / 状态条"的物理像素，本来就是常量表里的值（原先写 7 是漏了一次新增）。
    ("crates/workbench_shell/src/ui.rs", 0, 8),
    // 2 = 刀4b 内层 Dock「日志」页的两个状态点几何常量（`editor_output_log_panel.rs`）：
    // `LOG_DOT_SIZE = px(6.)`（页签未读红点 + 每行级别圆点共用）与
    // `LOG_DOT_TOP_OFFSET = px(3.)`（圆点相对首行文字的顶部对齐偏移）。
    // 已提成文件内常量单源，渲染处只引用常量；6/3px 是高密度日志 chrome 的物理像素，不随字号缩放。
    ("crates/app/src/editor_output_log_panel.rs", 0, 2),
    // 8 = 列浏览器四张元数据列（列名 / 类型 / 注释 / 可见性）在 `width()` / `min_width()`
    // 两个 match 里的固定宽与最小宽（112/72/132/34 与 56/48/56/34）。它们已按列枚举集中在
    // 同一文件的两个函数中（单一来源，非散落视图），属高密度元数据表的物理列宽；
    // 后续与 `result_panel/src/ui.rs` 的列宽令牌一并令牌化，届时把基线归零。
    ("crates/result_panel/src/column_browser.rs", 0, 8),
];

/// 颜色构造（与既有 `ui_contract.rs` 同口径：视图层不得自己造颜色，只能用 token + `.opacity()`）
const COLOR_PATTERNS: &[&str] = &["hsla(", "Hsla::", "rgb(", "Rgba::"];

/// 允许「跨 crate 同名但取值不同」的常量（新增必须登记并写明理由，否则守门失败）。
///
/// 背景：2026-11-02 收敛 `RESULT_*` 时发现，`editor/src/support/ui.rs` 与
/// `result_panel/src/ui.rs` 各定义一份，且 `RESULT_PANE_HEIGHT` 已漂移到 20.0 / 18.0
/// 两个值 —— 两份都是「结果区默认高度」，却只有一个真正生效。同类漂移不会报编译错，
/// 只会表现为「改了常量没反应」，所以放在这里拦。
const CONST_DIVERGENCE_ALLOWED: &[(&str, &str)] = &[
    (
        "ALL",
        "各模块的枚举全集关联常量（`Self::A, Self::B`），同名纯属巧合、语义无关",
    ),
    // 关联常量惯用法（`Self { … }` 字面量）在各 newtype / 结构体上各自出现，不是同一口径：
    // 2026-11-30 新四 crate（`editor/{model,ui,services}`）带入多份。
    ("DEFAULT", "各结构体的默认实例关联常量（`Self { … }`），同名纯属巧合、语义无关"),
    ("EMPTY", "各 newtype / 结构体的空实例关联常量（`Self { … }`），同名纯属巧合、语义无关"),
    ("NONE", "各 newtype / 结构体的无实例关联常量（`Self { … }`），同名纯属巧合、语义无关"),
    (
        "SQL",
        "`LangId::new(\"sql\")`（`editor/model/src/lang/registry.rs`）、语言预设 `lang::Preset::SQL` 与 \
         折叠预设 `fold::Preset::SQL` 都是 `Self { … }` 关联常量——同指 SQL 这门语言，但各是各的 \
         预设结构体，取值形态不同不是漂移",
    ),
    (
        "CURRENT_SCHEMA_VERSION",
        "编辑器文档元数据（`editor/model/src/meta/types.rs`，2）与文件元数据（`file-meta/src/lib.rs`，1）\
         是两份不同的 schema，各自演进",
    ),
    (
        "HISTORY_LIMIT",
        "editor 的撤销历史栈(500) 与 mock 的运行日志(20) 是两个功能，不是同一档口径",
    ),
    (
        "TOOLBAR_HEIGHT",
        "编辑器工具栏 2.25rem（对齐标题栏统一高，`editor/ui/src/chrome/mod.rs` 文件头）与 \
         资产分析页工具栏 2.0rem（原型 §2.2，`analytics_resource/src/ui.rs`）是两个面板各自的 \
         容器口径，各有原型依据；2026-11-30 登记时两处都在用，统一与否归 M7 工具栏切片决定",
    ),
    (
        "MIN_NEEDLE_LEN",
        "新栈编辑器 quick open（`editor/model/src/lang/quick_open.rs`，1：展示名允许单字符搜命令）\
         与工作台 quick open（`workbench/src/quick_open/model/types.rs`，2：对齐导航搜索框）是 \
         两套解析器各自的最小词长；M6 删旧 crate 后仍是两套，统一口径归 M7 决定",
    ),
    (
        "PAGE_SIZE",
        "日志对话框每页 500 条（`components/log_dialog.rs`）与审计页分页 \
         （`audit_view::pure::PAGE_SIZE` = 50）是两个列表各自的页长；\
         导航树类别文件夹 2026-12-10 改为一次拉全、`nav_jobs::PAGE_SIZE` 已删除，\
         与本次登记无关（本条继续覆盖上面这两处）",
    ),
    (
        "HTML",
        "`LangId::new(\"html\")`（`editor/model/src/lang/catalog.rs`）是语言 id，\
         `lang::Preset::HTML`（`editor/model/src/lang/mod.rs`，`Self { line: None, block: Some((\"<!--\", \"-->\")), … }`）\
         是 HTML 的注释包裹预设——同指 HTML 这门语言，但一个是 id、一个是注释语法结构，\
         取值形态不同不是漂移；与上面 `SQL` 条目同构（2026-12-04 语言档案扩到 38 档时带入）",
    ),
];

/// `product-tokens.json` 的合法角色名（`ProductTokens` 结构体字段决定，写错即静默丢弃）
const PRODUCT_ROLES: &[&str] = &[
    "activity_bar.background",
    "activity_bar.active_border",
    "activity_bar.icon.active",
    "activity_bar.icon.inactive",
    "title_bar.slot.background",
    "quick_open.group.header",
    "search.match.background",
    "staged.drop",
    "result.local_row_background",
    // 【结果集配色槽】对齐 DBeaver 结果集 colorDefinition 的两个高亮槽
    //（斑马行不设产品槽：2026-11-21 定案 A，斑马底色跟随主题 `table_even`）
    "result.cell.modified.background",
    "result.cell.error.background",
    // 表头分隔线：DBeaver 明暗两套强度不同（浅色系统阴影色 / 深色 css 明确 #696969），
    // 一个标准字段顶不住，见 docs/architecture/editor/result-panel.md §8.38
    "result.header.border",
];

struct Hits {
    color: usize,
    px: usize,
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/ui_guard 的上两级即仓库根")
        .to_path_buf()
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

/// 匹配 `px(` 后（可含空白）紧跟数字：`px(280.)`、`gpui_kit::px(3.)` 命中；
/// `px(w)`（变量）不命中 —— 后者是随字号缩放的正确写法。
fn has_literal_px(line: &str) -> bool {
    line.match_indices("px(").any(|(i, _)| {
        matches!(
            line[i + 3..].chars().find(|c| !c.is_whitespace()),
            Some(c) if c.is_ascii_digit()
        )
    })
}

fn scan_hits(path: &Path) -> Hits {
    let Ok(content) = fs::read_to_string(path) else {
        return Hits { color: 0, px: 0 };
    };
    let mut hits = Hits { color: 0, px: 0 };
    for line in content.lines() {
        // 文件内的 `#[cfg(test)]` 之后是测试代码，裸色值在那里是合法的。
        if line.trim_start().starts_with("#[cfg(test)]") {
            break;
        }
        // 注释里写 `px(300.)` 是在讲"这个值当初是裸的"，不是代码；扫进来会让基线
        // 随着一句说明文字漂移（`ui.rs` 就踩过：一条收进常量的历史注释把 8 变成 9）。
        if line.trim_start().starts_with("//") {
            continue;
        }
        if COLOR_PATTERNS.iter().any(|p| line.contains(p)) {
            hits.color += 1;
        }
        if has_literal_px(line) {
            hits.px += 1;
        }
    }
    hits
}

#[test]
fn no_new_hardcoded_color_or_pixel() {
    let root = repo_root();
    let mut files = Vec::new();
    collect_rs_files(&root.join("crates"), &mut files);
    assert!(!files.is_empty(), "没扫到任何 .rs —— 仓库根解析有误");

    let mut failures = Vec::new();
    let mut lower = Vec::new();
    for path in &files {
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        if rel.contains("/tests/") || rel.ends_with("/tests.rs") || rel.contains("/examples/") {
            continue;
        }
        let hits = scan_hits(path);
        match BASELINE.iter().find(|(p, _, _)| *p == rel) {
            Some((_, base_color, base_px)) => {
                if hits.color > *base_color {
                    failures.push(format!(
                        "{rel}: 裸颜色构造 {base_color} -> {}（新增，请改用主题 token）",
                        hits.color
                    ));
                }
                if hits.px > *base_px {
                    failures.push(format!(
                        "{rel}: 裸 px({base_px}) -> {}（新增，请提为 ui.rs 常量并随字号缩放）",
                        hits.px
                    ));
                }
                if hits.color < *base_color || hits.px < *base_px {
                    lower.push(format!(
                        "{rel}: 基线 ({base_color},{base_px}) 可下调为 ({},{})",
                        hits.color, hits.px
                    ));
                }
            }
            None => {
                if hits.color > 0 || hits.px > 0 {
                    failures.push(format!(
                        "{rel}: 未登记的新文件出现裸色值 {} / 裸 px {}（请登记 BASELINE 并写明理由）",
                        hits.color, hits.px
                    ));
                }
            }
        }
    }

    if !lower.is_empty() {
        eprintln!(
            "[提示] 以下文件命中数已低于基线，可顺手下调 BASELINE：\n  {}",
            lower.join("\n  ")
        );
    }
    assert!(
        failures.is_empty(),
        "新增了硬编码色值或裸 px：\n  {}",
        failures.join("\n  ")
    );
}

/// 找 vendor 里 gpui-kit 的主题 schema（`vendor/*/crates/component/src/theme/schema.rs`）。
///
/// **不写死 vendor 目录名**：目录随升级变（`vendor/gpui-component` → `vendor/gpui-kit-1.1.0`）。
/// 写死的后果不是"少校验一条"，而是**整条守卫 panic**——2026-12-26 实测：
/// 0.13.0 → 1.1.0 升级后本函数一直读旧路径并 `expect("读 vendor schema.rs")` 直接失败，
/// 主题色键名这条校验实际上从升级那天起就没再跑过。多个 vendor 并存时取名字靠后的
/// （`gpui-kit-1.10.0` > `gpui-kit-1.1.0`，版本号递增时字典序可比）。
fn theme_schema_path(root: &Path) -> PathBuf {
    let vendor = root.join("vendor");
    let Ok(entries) = fs::read_dir(&vendor) else {
        panic!("找不到 vendor 目录：{}", vendor.display());
    };
    let mut hits: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path().join("crates/component/src/theme/schema.rs"))
        .filter(|p| p.is_file())
        .collect();
    hits.sort();
    hits.pop().unwrap_or_else(|| {
        panic!(
            "{} 下没有任何 `<vendor>/crates/component/src/theme/schema.rs`，vendor 布局又变了，请更新本函数",
            vendor.display()
        )
    })
}

/// 从 gpui-kit 的 schema 抽取 `ThemeConfigColors` 的全部合法 JSON 键名。
///
/// 注意 `base.*` 系列字段是**私有**的（`blue: Option<String>`，无 `pub`），
/// 只按 `pub` 匹配会漏掉 12 个键 —— 这里对可选 `pub` 都匹配。
fn schema_color_keys(root: &Path) -> Vec<String> {
    let path = theme_schema_path(root);
    let src = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("读 vendor schema {}：{e}", path.display()));

    let start = src
        .find("pub struct ThemeConfigColors {")
        .expect("找不到 ThemeConfigColors");
    let bytes = src.as_bytes();
    let mut depth = 0i32;
    let mut end = start;
    for (i, &b) in bytes.iter().enumerate().skip(start) {
        match b {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    end = i;
                    break;
                }
            }
            _ => {}
        }
    }
    let mut keys: Vec<String> = Vec::new();
    let mut pending: Option<String> = None;
    for line in src[start..=end].lines() {
        if let Some(rest) = line.split_once("#[serde(rename = \"").map(|(_, r)| r) {
            if let Some((k, _)) = rest.split_once("\")]") {
                pending = Some(k.to_string());
            }
        }
        let t = line.trim_start();
        let t = t.strip_prefix("pub ").unwrap_or(t).trim_start();
        let b = t.as_bytes();
        let n = b
            .iter()
            .take_while(|c| c.is_ascii_alphanumeric() || **c == b'_')
            .count();
        if n > 0 && n < b.len() && b[n] == b':' {
            if let Some(k) = pending.take() {
                keys.push(k);
            }
        }
    }
    keys.sort();
    keys.dedup();
    keys
}

#[test]
fn theme_asset_colors_only_use_schema_keys() {
    let root = repo_root();
    let keys: HashSet<String> = schema_color_keys(&root).into_iter().collect();
    assert_eq!(
        keys.len(),
        143,
        "ThemeConfigColors 键数变了：gpui-kit 升级了？升级后请重跑 tools/gen_theme_keys.py"
    );

    let content =
        fs::read_to_string(root.join("assets/themes/rds-theme.json")).expect("读主题资产");
    let value: serde_json::Value = serde_json::from_str(&content).expect("解析主题资产");
    let themes = value
        .get("themes")
        .and_then(|v| v.as_array())
        .expect("themes 数组");
    let empty = serde_json::Map::new();
    let mut unknown = Vec::new();
    for theme in themes {
        let name = theme.get("name").and_then(|v| v.as_str()).unwrap_or("?");
        let colors = theme
            .get("colors")
            .and_then(|v| v.as_object())
            .unwrap_or(&empty);
        for k in colors.keys() {
            if !keys.contains(k) {
                unknown.push(format!("{name}: {k}"));
            }
        }
    }
    assert!(
        unknown.is_empty(),
        "主题资产含未知 colors 键 —— 会被 serde 静默忽略并回退默认色：{unknown:?}"
    );

    let wl_content = fs::read_to_string(root.join("assets/themes/theme-keys.json"))
        .expect("读 theme-keys.json（由 tools/gen_theme_keys.py 生成）");
    let wl: serde_json::Value = serde_json::from_str(&wl_content).expect("解析 theme-keys.json");
    let wl_keys: HashSet<String> = wl
        .get("keys")
        .and_then(|v| v.as_array())
        .expect("keys 数组")
        .iter()
        .filter_map(|v| v.as_str())
        .map(str::to_string)
        .collect();
    assert_eq!(
        wl_keys, keys,
        "theme-keys.json 与 schema 不一致，请重跑 tools/gen_theme_keys.py"
    );
}

/// 收集全仓 `pub const NAME: T = VALUE;`（跳过测试代码）。
fn collect_consts(root: &Path) -> HashMap<String, Vec<(String, String)>> {
    let mut files = Vec::new();
    collect_rs_files(&root.join("crates"), &mut files);
    let mut out: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for path in &files {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        if rel.contains("/tests/") || rel.ends_with("/tests.rs") || rel.contains("/examples/") {
            continue;
        }
        let Ok(content) = fs::read_to_string(path) else {
            continue;
        };
        // 只收**模块级** `pub const`。`impl` 内的关联常量（`Type::KEY`）属于类型命名
        // 空间：同一类型重复定义同名常量会直接编译失败，跨文件「取值分叉」在语义上
        // 不成立；原来的按名聚合会把 `NavigatorSettings::KEY` / `SessionSettings::KEY`
        // / `TimeoutSettings::KEY` 这类三处不同值误报成分叉。用大括号深度判定是否在
        // `impl` 块内（`impl` 单行开头且带 `{` 是本仓的统一写法）。
        let mut depth: i32 = 0;
        let mut impl_base: Option<i32> = None;
        for line in content.lines() {
            if line.trim_start().starts_with("#[cfg(test)]") {
                break;
            }
            let trimmed = line.trim_start();
            if impl_base.is_none() && trimmed.starts_with("impl") && line.contains('{') {
                impl_base = Some(depth);
            }
            if impl_base.is_none() {
                if let Some((name, value)) = const_from_line(trimmed) {
                    out.entry(name).or_default().push((rel.clone(), value));
                }
            }
            depth += line.matches('{').count() as i32;
            depth -= line.matches('}').count() as i32;
            if impl_base.is_some_and(|base| depth <= base) {
                impl_base = None;
            }
        }
    }
    out
}

/// `pub const NAME: T = VALUE;`（已去掉行首空白）→ `(NAME, VALUE)`。
fn const_from_line(trimmed: &str) -> Option<(String, String)> {
    let rest = trimmed.strip_prefix("pub const ")?;
    let name: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if name.is_empty() {
        return None;
    }
    let eq = rest.find('=')?;
    let value = rest[eq + 1..]
        .trim()
        .trim_end_matches(';')
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if value.is_empty() {
        return None;
    }
    Some((name, value))
}

/// 字面量取值集合（不含 `::` 的才算字面量；别名交给 [`alias_names`]）。
fn literal_values(defs: &[(String, String)]) -> HashSet<&str> {
    defs.iter()
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.contains("::"))
        .collect()
}

/// 别名指向的常量名（`paths::project::META_DIR_NAME` → `META_DIR_NAME`）。
fn alias_names(defs: &[(String, String)]) -> HashSet<&str> {
    defs.iter()
        .map(|(_, v)| v.as_str())
        .filter(|v| v.contains("::"))
        .filter_map(|v| v.rsplit("::").next())
        .collect()
}

/// 真分叉：两个及以上**字面量**且取值不同 → 返回可读明细；否则 `None`。
///
/// 别名不参与：它的值由被指向的常量决定，改别名不会造成"两个值只有一个生效"。
fn divergent_literals(defs: &[(String, String)]) -> Option<String> {
    if literal_values(defs).len() <= 1 {
        return None;
    }
    Some(
        defs.iter()
            .filter(|(_, v)| !v.contains("::"))
            .map(|(f, v)| format!("{v}  ({f})"))
            .collect::<Vec<_>>()
            .join("\n      "),
    )
}

/// 负数自检：守门口径放宽后仍要能报出真分叉，且不能把别名判成违规。
#[test]
fn divergence_guard_still_catches_real_splits() {
    let def = |f: &str, v: &str| (f.to_string(), v.to_string());

    // 真分叉：`RESULT_PANE_HEIGHT` 20.0 / 18.0 那种
    assert!(
        divergent_literals(&[def("a.rs", "20.0"), def("b.rs", "18.0")]).is_some(),
        "两个字面量不同必须判为分叉"
    );
    // 收敛后：同一字面量两处
    assert!(
        divergent_literals(&[def("a.rs", "\".RSmeta\""), def("b.rs", "\".RSmeta\"")]).is_none()
    );
    // 单一来源 + re-export：别名不该被判成分叉（本次修订的起因）
    assert!(
        divergent_literals(&[
            def("paths/src/project.rs", "\".RSmeta\""),
            def(
                "payload/mod.rs",
                "engine::persistence::connection_org_store::RS_META_DIR_NAME"
            ),
        ])
        .is_none(),
        "别名与字面量并存不是分叉"
    );
    // 纯别名，指向同一常量
    let alias_a = def("a.rs", "paths::project::TRASH_DIR_NAME");
    let alias_b = def("b.rs", "paths::project::TRASH_DIR_NAME");
    assert!(divergent_literals(&[alias_a, alias_b]).is_none());
    assert_eq!(
        alias_names(&[def("a.rs", "paths::project::TRASH_DIR_NAME")]),
        HashSet::from(["TRASH_DIR_NAME"])
    );
}

/// 同名 `pub const` 跨 crate 定义时，取值必须一致（或登记在 `CONST_DIVERGENCE_ALLOWED`）。
///
/// ## 口径（2026-12-07 修订）
///
/// 只比**字面量**：文件里写死的 `".RSmeta"` / `30` / `Self { … }` 这种。
/// 带 `::` 的取值是**别名**（`META_DIR_NAME = paths::project::META_DIR_NAME`），
/// 它的值由被指向的常量决定，不存在"两个值只会有一个生效"的问题。
///
/// 改口径的原因：原实现拿取值文本直接比，于是**它自己推荐的** re-export 收敛
/// （提示语就写着"改成 re-export 即可单一来源"）反倒被判成分叉——
/// `paths::project::META_DIR_NAME` 与 `".RSmeta"` 文本不同、语义相同。
/// 修完单一来源后守门变红，只能说明守门把对的写法当成了错的。
///
/// 现在分三档：
/// - 字面量之间不一致 → 失败（真分叉）
/// - 字面量 + 别名并存 → 只提示（需要人确认别名指向同一来源）
/// - 纯别名，且指向不同的常量名 → 提示（同上）
#[test]
fn shared_constants_do_not_diverge() {
    let root = repo_root();
    let consts = collect_consts(&root);
    let allowed: HashSet<&str> = CONST_DIVERGENCE_ALLOWED.iter().map(|(n, _)| *n).collect();

    let mut failures = Vec::new();
    let mut duplicates = Vec::new();
    for (name, defs) in &consts {
        if defs.len() < 2 || allowed.contains(name.as_str()) {
            continue;
        }
        // 字面量定义（不含 `::`）
        let literals: HashSet<&str> = literal_values(defs);
        // 别名定义指向的常量名（取 `::` 链的最后一段）
        let alias_targets: HashSet<&str> = alias_names(defs);

        if let Some(detail) = divergent_literals(defs) {
            failures.push(format!(
                "{name}: 跨文件取值分叉 —— 同名常量两个值只会有一个生效，\
                 改另一个不会报错也不会生效：\n      {detail}"
            ));
            continue;
        }

        let literal_note = match literals.iter().next() {
            Some(v) => (*v).to_string(),
            None => format!(
                "（纯别名 → {}）",
                alias_targets
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" / ")
            ),
        };
        let mixed = !literals.is_empty() && !alias_targets.is_empty();
        let multi_target = alias_targets.len() > 1;
        duplicates.push(format!(
            "{name} = {literal_note}  （{} 处：{}）{}",
            defs.len(),
            defs.iter()
                .map(|(f, _)| f.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            if mixed {
                "  ← 字面量与别名并存，需确认别名指向同一来源"
            } else if multi_target {
                "  ← 别名指向不同常量，需确认最终取值一致"
            } else {
                ""
            }
        ));
    }

    if !duplicates.is_empty() {
        duplicates.sort();
        eprintln!(
            "[提示] 以下同名常量重复定义且取值一致（收敛候选，改成 re-export 即可单一来源）：\n  {}",
            duplicates.join("\n  ")
        );
    }
    assert!(
        failures.is_empty(),
        "跨 crate 同名常量取值分叉：\n  {}",
        failures.join("\n  ")
    );
}

#[test]
fn product_tokens_use_declared_role_names() {
    let root = repo_root();
    let content =
        fs::read_to_string(root.join("assets/themes/product-tokens.json")).expect("读产品 token");
    let value: serde_json::Value = serde_json::from_str(&content).expect("解析产品 token");
    let known: HashSet<&str> = PRODUCT_ROLES.iter().copied().collect();
    let mut unknown = Vec::new();
    for mode in ["light", "dark"] {
        if let Some(obj) = value.get(mode).and_then(|v| v.as_object()) {
            for k in obj.keys() {
                if !known.contains(k.as_str()) {
                    unknown.push(format!("{mode}: {k}"));
                }
            }
        }
    }
    assert!(
        unknown.is_empty(),
        "product-tokens.json 含未声明的角色名 —— ProductTokens 无此字段，值会被静默丢弃：{unknown:?}"
    );
}

/// 编辑器高亮词汇名 ↔ 主题资产（原 `crates/workbench/tests/ui_contract.rs` 契约 5，
/// 2026-11-30 随旧 `rds-editor` crate 退役迁到这里）。
///
/// 新栈 `editor_ui::body::highlight::TokenClass::theme_name()` 按名字在活跃 `HighlightTheme`
/// 的 `syntax` 里解析颜色，查不到时内核**静默跳过**该 token（不报错、不警告）：现象是
/// "这几个词就是没颜色"，原因在资产里。门禁 ② 不许 workbench 依赖 `editor_ui`，所以这里
/// 用源码扫描：从 `theme_name()` 的 match 臂提取字面量，对明暗两套 `highlight.syntax`
/// 各核一次存在性（切主题不该掉色）。
#[test]
fn editor_highlight_vocabulary_names_exist_in_the_theme_asset() {
    let root = repo_root();
    let source = fs::read_to_string(root.join("crates/editor/ui/src/body/highlight.rs"))
        .expect("读 editor_ui 高亮源码");
    // 只取 `fn theme_name` 到它下一个 `}` 之间的 match 臂字面量
    let start = source
        .find("pub fn theme_name(self) -> &'static str {")
        .expect("找到 TokenClass::theme_name");
    let body = &source[start..];
    let end = body.find("\n    }").expect("theme_name 函数体结束");
    let body = &body[..end];
    let mut names: Vec<&str> = Vec::new();
    for line in body.lines() {
        let Some((_, rhs)) = line.split_once("=> \"") else {
            continue;
        };
        let Some((name, _)) = rhs.split_once('"') else {
            continue;
        };
        if !name.is_empty() {
            names.push(name);
        }
    }
    // 去重（`Parameter` 与 `Variable` 都映到 `variable`）
    names.sort_unstable();
    names.dedup();
    assert!(
        names.len() >= 9,
        "从 theme_name() 只提取到 {:?}，少于预期 9 个词汇名——提取口径失效",
        names
    );

    let content =
        fs::read_to_string(root.join("assets/themes/rds-theme.json")).expect("读主题资产");
    let value: serde_json::Value = serde_json::from_str(&content).expect("解析主题资产");
    let themes = value
        .get("themes")
        .and_then(|v| v.as_array())
        .expect("themes 数组");
    assert_eq!(themes.len(), 2, "主题资产应恰有明暗两套");
    let mut missing = Vec::new();
    for theme in themes {
        let theme_name = theme.get("name").and_then(|v| v.as_str()).unwrap_or("?");
        let syntax = theme
            .get("highlight")
            .and_then(|h| h.get("syntax"))
            .and_then(|s| s.as_object())
            .unwrap_or_else(|| panic!("主题 `{theme_name}` 缺 highlight.syntax"));
        for name in &names {
            if !syntax.contains_key(*name) {
                missing.push(format!("{theme_name}: {name}"));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "新栈高亮词汇名在主题资产里缺项 —— 内核静默跳过、这些词就是没颜色：{missing:?}"
    );
}
