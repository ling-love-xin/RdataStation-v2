// 责任: 输出侧的出口——MIME 择优在 `normalize`。
//
// 纯文本 / 表格的展示形态由 ui 决定，不在 runtime 再包一层：包了就有两份"显示口径"，
// 导出与界面迟早不一致。

pub mod normalize;

pub use normalize::{pick, pick_with_note, rank, PREFERENCE};
