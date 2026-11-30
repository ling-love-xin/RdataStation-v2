//! 引擎健康度面板的尺寸常量（rem）。
//!
//! 一律走 rem：字号调大时输入框与标签列一起变宽，写死 px 会把里面的数字裁掉
//! （本项目约定：视图层不写裸 px，尺寸进常量表）。换算基准 1rem = 16px（默认字号）。

/// 底部 `Sheet` 的初始高度（460px）：四块版式一屏摊开，不滚动。
pub(crate) const SHEET_HEIGHT: f32 = 28.75;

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
