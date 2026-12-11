//! 引擎类浮层的尺寸常量（rem）。
//!
//! 一律走 rem：字号调大时输入框与标签列一起变宽，写死 px 会把里面的数字裁掉
//! （本项目约定：视图层不写裸 px，尺寸进常量表）。换算基准 1rem = 16px（默认字号）。
//!
//! **两份共用**：分析引擎浮层（`engine_health`）与引擎扩展浮层（`engine_extensions`）
//! 用同一套宽度 / 高度上限，否则并排两个 chip 弹出来的面板大小不一，像两个人画的。
//! 2026-12-11 由「38 × 34 铺满感」收到「32 × 28」：内容高度 auto，只有超过上限才滚，
//! 面板不再为占满而撑高。

/// 浮层宽度（512px）：四块全是 `v_flex().w_full()`（无并排多列），chip 行自带
/// `flex_wrap()`，收窄到这一档不会把一个 chip 挤成两行；引擎扩展的
/// 「扩展名 + 能力」两列（各 10rem）也放得下。
pub(crate) const PANEL_WIDTH: f32 = 32.0;

/// 浮层高度上限（448px）：内容不足时按内容收，超过才由主体区自己滚。
pub(crate) const PANEL_MAX_HEIGHT: f32 = 28.0;

/// 主体滚动区高度上限（368px）：`PANEL_MAX_HEIGHT` 减去标题行、页脚与两处 `gap_2`。
///
/// 为什么要给 `max_h` 而不是 `flex_1`：浮层根节点用的是 `max_h`（高度 auto），
/// 而 auto 高度容器里的 `flex_1`（`flex_basis: 0`）会把主体压成 0 高 —— 面板就只剩
/// 标题与页脚。高度随内容长，超过这条线由主体自己滚。
pub(crate) const PANEL_BODY_MAX_HEIGHT: f32 = 23.0;

/// 资源限制行的标签列（64px）：让「内存上限 / 溢写上限 / 线程」的左缘对齐。
pub(crate) const LIMIT_LABEL_WIDTH: f32 = 4.0;

/// 内存上限自定义输入框（88px）：放得下七位数字（1048576 MB）+ 小号内距。
pub(crate) const MEMORY_INPUT_WIDTH: f32 = 5.5;

/// 溢写上限自定义输入框（72px）：只填 GB 数，两位数字够用。
pub(crate) const TEMP_INPUT_WIDTH: f32 = 4.5;

/// 内存去向每行的标签列（112px）：「元数据 1.2 MB」这类两段文案不折行。
pub(crate) const TAG_LABEL_WIDTH: f32 = 7.0;

/// 库与临时存储每行的库名（80px）：库名超长时从这里开始截断。
pub(crate) const STORAGE_LABEL_WIDTH: f32 = 5.0;