//! 洞察面板的 UI 契约测试（对齐 `crates/workbench/tests/ui_contract.rs` 的口径）。
//!
//! workbench 的 `ui_contract` 只扫 `view.rs` / `panels/`，**不覆盖本 crate**——洞察的
//! `ui.rs` 登记约定（结构尺寸进常量、零裸 px、零裸色）此前靠自觉。这里把同样的
//! 不变式固化成测试，防止后续改动静默破坏：
//!
//! 1. **尺寸常量契约**：`ui.rs` 的 M8 倍率 × 16 必须等于注释里的设计值；
//! 2. **源码契约**：视图层不出现裸 `px(<数字>` 字面量（结构尺寸走 `ui.rs` 常量，
//!    局部间距走 Tailwind 尺度方法）；
//! 3. **源码契约**：视图层不直接构造颜色（`rgb(` / `hsla(` / `Hsla::`），一律
//!    `cx.theme().colors.*`；
//! 4. **清单守卫**：`src/view/` 下每个 `.rs` 与显式点名的顶层视图文件必须登记进
//!    共享清单（漏登会让 2 / 3 对那个文件静默失效）。

/// 默认正文字号（`ui.rs` 倍率换算基准；与 workbench 契约同一口径）。
const BASE_FONT_SIZE: f32 = 16.0;

/// 契约 1：M8 专用结构尺寸倍率 × 16 必须等于设计值。
///
/// 数值来源：`crates/insight/src/ui.rs` 各常量的文档注释（新增常量时同步加一行）。
#[test]
fn ui_size_constants_match_design() {
    use rds_insight::ui::*;

    let cases: &[(f32, f32, &str)] = &[
        (INSIGHT_HISTOGRAM_BAR_HEIGHT, 8.0, "直方图条高度"),
        (INSIGHT_RATIO_BAR_HEIGHT, 6.0, "单条占比条高度"),
        (INSIGHT_INLINE_ICON_SIZE, 14.0, "行内小图标"),
        (INSIGHT_SECTION_TITLE_FONT, 12.0, "分区标题字号"),
        (
            INSIGHT_CARD_VALUE_REM,
            17.0,
            "概览五卡主数值字号（原型 .o-card .v）",
        ),
        (INSIGHT_HEALTH_SCORE_FONT, 36.0, "Schema 健康分字号"),
        (INSIGHT_RULES_DIALOG_WIDTH, 640.0, "规则管理对话框宽度"),
        (INSIGHT_TABLE_INDEX_WIDTH, 20.0, "表探查序号列宽"),
        (INSIGHT_TABLE_TYPE_WIDTH, 72.0, "表探查类型列宽"),
        (INSIGHT_TABLE_FLAG_WIDTH, 28.0, "表探查可空列宽"),
        (INSIGHT_TABLE_NULL_RATE_WIDTH, 52.0, "表探查缺失率列宽"),
        (INSIGHT_DIFF_LABEL_WIDTH, 64.0, "版本对比标签列宽"),
        (INSIGHT_WS_RING_SIZE, 88.0, "中间工作页检查器命中环直径"),
        (INSIGHT_WS_TITLE_MAX_WIDTH, 240.0, "中间工作页标题最大宽度"),
        (INSIGHT_WS_TAB_MAX_WIDTH, 288.0, "顶部多标签单 tab 最大宽度"),
        (INSIGHT_OVERVIEW_RING_SIZE, 68.0, "右栏摘要检查器命中环直径"),
        (INSIGHT_PICKER_WIDTH, 216.0, "列选择浮层宽度"),
        (INSIGHT_WS_NUM_WIDTH, 72.0, "中间工作页数值列宽"),
        (INSIGHT_WS_STATUS_WIDTH, 52.0, "中间工作页状态词列宽"),
        (INSIGHT_WS_SOURCE_WIDTH, 56.0, "中间工作页数据源列宽"),
        (
            INSIGHT_WS_MIN_WIDTH,
            672.0,
            "中间工作页最小宽度（原型 body min-width:1000px）",
        ),
        (
            INSIGHT_WS_METRIC_LABEL_WIDTH,
            80.0,
            "转置对比表指标标签列宽",
        ),
        (INSIGHT_WS_METRIC_COL_MIN_WIDTH, 104.0, "转置对比表每表列宽"),
        (INSIGHT_SET_LIST_MAX_HEIGHT, 288.0, "右栏集合列表最大高度"),
        (INSIGHT_PROBE_DIALOG_WIDTH, 480.0, "探查确认弹窗宽度"),
        (INSIGHT_SET_KIND_WIDTH, 64.0, "右栏集合行来源徽标列宽"),
        (
            INSIGHT_CARD_VIS_WIDTH,
            240.0,
            "列卡折叠行迷你图 / 基础统计右栏图宽",
        ),
        (
            INSIGHT_PICKER_LIST_MAX_HEIGHT,
            256.0,
            "探查确认窗列清单最大高度",
        ),
        (
            INSIGHT_PROBE_COL_LIST_MAX_HEIGHT,
            192.0,
            "探查确认窗列候选清单最大高度",
        ),
        (
            INSIGHT_WS_TABLE_COL_MIN_WIDTH,
            96.0,
            "对比表「表」列最小宽度",
        ),
        (INSIGHT_WS_CHECKBOX_WIDTH, 20.0, "对比候选表勾选框占位列宽"),
        (
            INSIGHT_WS_CANDIDATE_MIN_WIDTH,
            424.0,
            "对比候选表最小内容宽度",
        ),
    ];

    for (ratio, expected_px, label) in cases {
        assert_eq!(
            ratio * BASE_FONT_SIZE,
            *expected_px,
            "{label} 常量 {ratio}rem 偏离设计值 {expected_px}px（见 ui.rs 注释）"
        );
    }
}

/// 契约 1b：概览卡数值字号只由 `ui::INSIGHT_CARD_VALUE_REM` 一处决定。
///
/// 历史 bug：`ui.rs` 登记 28px（设计锚点），视图里写 `* 0.75` 画 21px——契约锁了一个
/// 从未被画出来的数字，真正上屏的 21px 无人看守。2026-11-01 对齐原型后收敛为单一
/// 常量（原型 `.o-card .v` 的 17px），「基准」与「缩放」两个中间量已删除；本守卫
/// 防止它们以任何形式复活。
#[test]
fn card_value_font_has_no_intermediate_scaling() {
    assert_eq!(
        rds_insight::ui::INSIGHT_CARD_VALUE_REM * BASE_FONT_SIZE,
        17.0,
        "卡片数值字号必须是原型 .o-card .v 的 17px"
    );
    for (name, src) in view_sources() {
        assert!(
            !src.contains("INSIGHT_CARD_VALUE_FONT") && !src.contains("INSIGHT_CARD_VALUE_SCALE"),
            "{name} 仍在引用已删除的卡片数值「基准 / 缩放」中间量；请直接用 ui::INSIGHT_CARD_VALUE_REM"
        );
    }
}

/// 契约 1c：`ui.rs` 的**每个** `pub const …: f32` 都必须在本文件现身。
///
/// 契约 1 / 1b 是手写清单，新常量漏登记就**静默失去守卫**（这是此前真实发生过的
/// 漂移：`INSIGHT_WS_TAB_MAX_WIDTH` / `INSIGHT_WS_COL_CARD_MIN` 曾双双漏登记，
/// 后者当时是全模块唯一的响应式换行阈值——2026-11-01 栅格改固定列数后该常量已删）。
/// 故用 `ui.rs` 的源文本反查清单覆盖度。
#[test]
fn every_ui_size_constant_is_registered() {
    let ui_src = include_str!("../src/ui.rs");
    let this = include_str!("ui_contract.rs");
    for name in public_f32_constants(ui_src) {
        assert!(
            this.contains(&name),
            "ui.rs 的 f32 常量 {name} 未在本契约现身：\
             尺寸类请往 `ui_size_constants_match_design` 加一行；\
             非 px 换算量（如缩放系数）请在 1b 类守卫里按语义断言"
        );
    }
}

/// 契约 1d：`ui.rs` 的计数类常量（`usize`）同样不得无人看守。
#[test]
fn ui_count_constants_match_design() {
    use rds_insight::ui::{INSIGHT_SAMPLE_MAX_CHARS, INSIGHT_SCHEMA_DRILLDOWN_LIMIT};
    assert_eq!(
        INSIGHT_SAMPLE_MAX_CHARS, 200,
        "样本单元格最大字符数偏离设计值 200（见 ui.rs 注释）"
    );
    assert_eq!(
        INSIGHT_SCHEMA_DRILLDOWN_LIMIT, 4,
        "结构报告下钻热点数偏离设计值 4（见 ui.rs 注释）"
    );
}

/// 抽出 `ui.rs` 里所有 `pub const <NAME>: f32` 的名字。
fn public_f32_constants(src: &str) -> Vec<String> {
    src.lines()
        .filter(|line| line.starts_with("pub const ") && line.contains(": f32 = "))
        .filter_map(|line| {
            let rest = line.split("const ").nth(1)?;
            let name = rest.split(':').next()?;
            Some(name.trim().to_string())
        })
        .collect()
}

/// 契约 2a：视图层不得出现裸尺寸字面量。
///
/// 判定与 workbench 契约同一实现：只拦 `px(<数字>`（`px(` 后直接跟数字）；
/// `py_px()` / `px_3()` 等命名方法、`.px(rems(ui::…))` 的结构性写法都不命中。
#[test]
fn view_layer_has_no_raw_size_literals() {
    for (name, src) in view_sources() {
        assert!(
            !has_literal_px(src),
            "{name} 出现裸 `px(...)` 尺寸字面量；结构尺寸请用 ui.rs 常量，局部间距用 Tailwind 尺度方法"
        );
    }
}

/// 契约 2b：UI 源码不得直接构造颜色，一律走主题 token。
#[test]
fn view_sources_have_no_raw_color_literals() {
    for (name, src) in view_sources() {
        assert!(
            !src.contains("rgb(") && !src.contains("hsla(") && !src.contains("Hsla::"),
            "{name} 出现裸色值构造；请从 `cx.theme().colors` 取色（透明用 transparent_black()）"
        );
    }
}

/// 契约 2c：受契约约束的每个视图文件必须登记进共享清单。
///
/// 契约 2a / 2b 依赖 [`view_sources`] 的显式清单——拆分 / 新增文件漏登记会让
/// 尺寸 / 颜色契约**静默失效**（扫不到就永不报错）。清单是编译期字面量、无法在
/// 运行期反射，故用本文件自身的源文本做覆盖校验。
#[test]
fn every_view_module_is_registered_in_the_manifests() {
    let manifest = include_str!("ui_contract.rs");
    for (name, _) in view_sources() {
        let quoted = format!("\"{name}\"");
        assert!(
            manifest.matches(quoted.as_str()).count() >= 1,
            "src/{name} 未登记进共享清单；漏登会让尺寸与颜色契约对该文件静默失效"
        );
    }
}

/// 受契约约束的视图文件清单（名字 + 源码；尺寸与颜色契约共用）。
///
/// - `src/view/` 目录递归收集（与 workbench `scan_rs_sources` 同模式）；
/// - 顶层视图文件（宿主 `InsightView` 渲染、Schema 报告、规则管理对话框）显式
///   点名——它们不在 `view/` 目录下，目录遍历发现不了。
///
/// 新增视图文件时：在 `view/` 目录内新增 → 在 `scan_view_sources` 自动出现，
/// 但必须在此处补 `include_str` 分支（守卫测试会拦住）；在 `src/` 顶层新增 →
/// 在此处的显式清单加一行。
fn view_sources() -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> = vec![
        (
            // 宿主 `InsightView` 已拆分为 insight_view/ 目录（mod.rs + probe.rs +
            // render.rs + state.rs），四个文件都在裸 px / 裸色守卫范围内，逐个登记。
            "insight_view/mod.rs".to_string(),
            include_str!("../src/insight_view/mod.rs"),
        ),
        (
            "insight_view/probe.rs".to_string(),
            include_str!("../src/insight_view/probe.rs"),
        ),
        (
            "insight_view/render.rs".to_string(),
            include_str!("../src/insight_view/render.rs"),
        ),
        (
            "insight_view/state.rs".to_string(),
            include_str!("../src/insight_view/state.rs"),
        ),
        (
            "schema_view.rs".to_string(),
            include_str!("../src/schema_view.rs"),
        ),
        (
            // 规则管理对话框已拆分为 rule_view/ 目录（mod.rs + data.rs + view.rs），
            // 三个文件都在裸 px / 裸色守卫范围内，逐个登记。
            "rule_view/mod.rs".to_string(),
            include_str!("../src/rule_view/mod.rs"),
        ),
        (
            "rule_view/data.rs".to_string(),
            include_str!("../src/rule_view/data.rs"),
        ),
        (
            "rule_view/view.rs".to_string(),
            include_str!("../src/rule_view/view.rs"),
        ),
        (
            // 中间 EDA 工作页（工具栏 / 概览 / 列分布 / 关联 / 样本 / 对比 / 集合）。
            // 已由 workspace.rs 拆分为 workspace/ 目录（mod.rs + 8 个子模块），
            // 不在 view/ 目录下，必须逐个显式登记，否则裸 px / 裸色守卫静默失效。
            "workspace/mod.rs".to_string(),
            include_str!("../src/workspace/mod.rs"),
        ),
        (
            "workspace/compare/mod.rs".to_string(),
            include_str!("../src/workspace/compare/mod.rs"),
        ),
        (
            "workspace/eda.rs".to_string(),
            include_str!("../src/workspace/eda.rs"),
        ),
        (
            "workspace/colcard/mod.rs".to_string(),
            include_str!("../src/workspace/colcard/mod.rs"),
        ),
        (
            "workspace/colcard/numeric.rs".to_string(),
            include_str!("../src/workspace/colcard/numeric.rs"),
        ),
        (
            "workspace/colcard/text.rs".to_string(),
            include_str!("../src/workspace/colcard/text.rs"),
        ),
        (
            "workspace/colcard/datetime.rs".to_string(),
            include_str!("../src/workspace/colcard/datetime.rs"),
        ),
        (
            "workspace/colcard/boolean.rs".to_string(),
            include_str!("../src/workspace/colcard/boolean.rs"),
        ),
        (
            "workspace/colcard/folded.rs".to_string(),
            include_str!("../src/workspace/colcard/folded.rs"),
        ),
        (
            "workspace/helpers.rs".to_string(),
            include_str!("../src/workspace/helpers.rs"),
        ),
        (
            "workspace/markdown.rs".to_string(),
            include_str!("../src/workspace/markdown.rs"),
        ),
        (
            "workspace/overview.rs".to_string(),
            include_str!("../src/workspace/overview.rs"),
        ),
        (
            "workspace/rel.rs".to_string(),
            include_str!("../src/workspace/rel.rs"),
        ),
        (
            "workspace/sample.rs".to_string(),
            include_str!("../src/workspace/sample.rs"),
        ),
        (
            "workspace/toolbar.rs".to_string(),
            include_str!("../src/workspace/toolbar.rs"),
        ),
    ];

    for rel in scan_view_sources() {
        let src: &'static str = match rel.as_str() {
            "workspace/view/mod.rs" => include_str!("../src/workspace/view/mod.rs"),
            "workspace/view/column.rs" => include_str!("../src/workspace/view/column.rs"),
            "workspace/view/drill.rs" => include_str!("../src/workspace/view/drill.rs"),
            "workspace/view/header.rs" => include_str!("../src/workspace/view/header.rs"),
            "workspace/view/history.rs" => include_str!("../src/workspace/view/history.rs"),
            "workspace/view/multi.rs" => include_str!("../src/workspace/view/multi.rs"),
            "workspace/view/overview.rs" => include_str!("../src/workspace/view/overview.rs"),
            "workspace/view/schema.rs" => include_str!("../src/workspace/view/schema.rs"),
            "workspace/view/set.rs" => include_str!("../src/workspace/view/set.rs"),
            "workspace/view/table.rs" => include_str!("../src/workspace/view/table.rs"),
            other => {
                panic!(
                    "workspace/view/ 目录出现未登记的源文件：{other}（请在本函数补 include_str 分支）"
                )
            }
        };
        out.push((rel, src));
    }

    out
}

/// 递归收集 `src/workspace/view/` 下的全部 `.rs` 文件（返回相对 `src/` 的路径，`/` 分隔）。
fn scan_view_sources() -> Vec<String> {
    fn walk(dir: &std::path::Path, base: &std::path::Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, base, out);
            } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
                let rel = path.strip_prefix(base).expect("已在 base 前缀约束下");
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }

    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out = Vec::new();
    walk(&base.join("workspace/view"), &base, &mut out);
    out.sort();
    out
}

/// 是否存在 `px(<数字>` 形式的裸尺寸字面量（判定与 workbench 契约一致）。
fn has_literal_px(src: &str) -> bool {
    src.lines().any(|line| {
        line.find("px(")
            .map(|i| line.as_bytes().get(i + 3).is_some_and(u8::is_ascii_digit))
            .unwrap_or(false)
    })
}
