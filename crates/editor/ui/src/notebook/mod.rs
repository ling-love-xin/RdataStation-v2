// 责任: `notebook` 模式的面板装配点——单元格列表（`cell_card`）与输出展示（`output`）两层，
// 只声明模块与重导出。
//
// 边界：单元格正文编辑仍走内核编辑器（`body`）；执行排程在 runtime（`NotebookRunner`）；
// 把"哪一格在跑 / 结果是什么"喂进来、以及整块面板的绘制，归 M5 `app/editor_adapter`。

pub mod cell_card;
pub mod output;

pub use cell_card::{
    CELL_PREVIEW_CHARS, Card as CellCard, CellList, CellState, build as build_cells, card_of,
    preview,
};
pub use output::{Lines as OutputLines, MAX_TABLE_ROWS, OUTPUT_MAX_LINES, render as render_output};
