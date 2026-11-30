// 责任: `notebook` 模式的面板装配点——单元格列表（`cell_card`）与输出展示（`output`）两层，
// 只声明模块与重导出。
//
// 边界：单元格正文编辑仍走内核编辑器（`body`）；执行排程在 runtime（`NotebookRunner`）；
// 把"哪一格在跑 / 结果是什么"喂进来、以及整块面板的绘制，归 M5 `app/editor_adapter`。

pub mod cell_card;
pub mod output;

pub use cell_card::{
    build as build_cells, card_of, preview, Card as CellCard, CellList, CellState,
    CELL_PREVIEW_CHARS,
};
pub use output::{
    render as render_output, Lines as OutputLines, OUTPUT_MAX_LINES, MAX_TABLE_ROWS,
};
