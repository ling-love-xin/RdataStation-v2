// 责任: `results` 模式的装配点——结果集翻译（`adapter`）与差异视图（`diff`），只声明模块与重导出。
//
// 边界：结果网格的绘制（虚拟滚动、列宽、右键菜单）归 M5/结果集面板；本层只保证"数据怎么翻、
// 差异怎么摆"这一层的口径。

pub mod adapter;
pub mod diff;

pub use adapter::{adapt, value_of, Adapted, AdapterError, QueryData};
pub use diff::{stats_of, Row, Stats, View as DiffView, HunkView};
