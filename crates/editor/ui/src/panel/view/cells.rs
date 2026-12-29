// 责任: 分析模式（`Shape::Cells`）的视图态——缓存 `# %%` 分格结果、回答"光标在第几格"、
// 把光标送到某一格。切分判据在 `editor_model::cell_scan`，本层不重新实现、不改正文。
//
// 口径（用户 2026-12-04 裁决「整篇文本按 `# %%` 切分」）：正文始终是**一篇可编辑文本**，
// 格只是这篇文本上的区间；本层不持有第二份内容、不做 per-cell 输入框、也不落盘。
//
// 刷新点固定四处（重扫是 O(n) 行扫描，除这四处外不重算）：
//   1. 建视图（`EditorView::new`，打开文档那一刻）；
//   2. 用户编辑（`BodyEvent::Changed` 订阅）；
//   3. 程序化写入（`set_text` / `replace_text_keeping_undo`）；
//   4. 换模式（`set_mode`，切进 / 切出 `Cells`）。
// 非 `Cells` 形态一律清空：单文档面板不该在状态栏报"第几格"。

use editor_model::cell_scan::{self, CellSpan};
use gpui_kit::*;

use super::EditorView;

/// 一批「全部运行」的进度（视图态；文案由状态栏拼）
///
/// 跟 `running` 一样只是宿主推过来的数：谁在跑、跑到第几格、停没停，判据都在宿主那份格账。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellsRun {
    /// 已收终态的格数（失败也算跑过）
    pub done: usize,
    /// 这一批排了多少格（可执行格数，不是全篇格数）
    pub total: usize,
    /// 提前收尾（失败 / 取消）：`true` 时状态栏留一句"已停止"
    pub stopped: bool,
}

/// 分格缓存（与正文同一份文本，文本变即整篇重扫）
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Cells {
    spans: Vec<CellSpan>,
    /// 正在跑的那一格（0 基；`None` = 没有格在跑）
    ///
    /// 真相在宿主那份格账（只有它知道"已受理、终态没到"），本层只存宿主推过来的数。
    /// 编辑会让格号位移：这个值不随正文变，靠回执路径上每次 `resync` 重新推一遍纠正。
    running: Option<usize>,
    /// 「全部运行」的进度（`None` = 没有在跑的批次，也没有刚落下的"已停止"）
    run: Option<CellsRun>,
}

impl Cells {
    /// 整篇重扫；返回是否真的变了（没变就不必冒一次重绘）
    pub fn refresh(&mut self, text: &str) -> bool {
        let next = cell_scan::scan(text);
        if next == self.spans {
            return false;
        }
        self.spans = next;
        true
    }

    /// 清空（切出 `Cells` 形态时）
    pub fn clear(&mut self) {
        self.spans.clear();
        // 切出去就没有"格在跑"这回事了（单文档形态不报格数，也不报执行中）
        self.running = None;
        // 进度也一并摘掉：切出去之后没有"这一批"可言
        self.run = None;
    }

    /// 正在跑的那一格（0 基）
    pub fn running(&self) -> Option<usize> {
        self.running
    }

    /// 「全部运行」的进度（`None` = 没在跑也没留下"已停止"）
    pub fn run(&self) -> Option<CellsRun> {
        self.run
    }

    pub fn spans(&self) -> &[CellSpan] {
        &self.spans
    }

    pub fn len(&self) -> usize {
        self.spans.len()
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// 光标（字节偏移）落在第几格（0 基；空篇 `None`）
    pub fn index_at(&self, offset: usize) -> Option<usize> {
        cell_scan::index_at(&self.spans, offset)
    }

    /// 第 `index` 格的正文起点（送光标用；越界 `None`）
    pub fn head(&self, index: usize) -> Option<usize> {
        self.spans.get(index).map(|span| span.body.start)
    }
}

impl EditorView {
    /// 当前分格快照（状态栏与测试读口）
    pub fn cells(&self) -> &Cells {
        &self.cells
    }

    /// 宿主推过来的"正在跑哪一格"（0 基；`None` = 没有格在跑）
    ///
    /// 只在真的变了才 `notify`：回执会连续来（流式每块一次），不变还重绘等于每块刷一次状态栏。
    pub fn set_cells_running(&mut self, running: Option<usize>, cx: &mut Context<Self>) {
        if self.cells.running == running {
            return;
        }
        self.cells.running = running;
        cx.notify();
    }

    /// 状态栏"执行中"那一段的判据（0 基格号）
    pub fn cells_running(&self) -> Option<usize> {
        self.cells.running()
    }

    /// 宿主推过来的「全部运行」进度（`None` = 摘掉）
    ///
    /// 与 `set_cells_running` 同一条纪律：没变不 `notify`——跑完一格才推一次，
    /// 但 `resync` 每拍都会来，不变时不该让状态栏重排。
    pub fn set_cells_run(&mut self, run: Option<CellsRun>, cx: &mut Context<Self>) {
        if self.cells.run == run {
            return;
        }
        self.cells.run = run;
        cx.notify();
    }

    /// 「全部运行」进度快照（状态栏与测试读口）
    pub fn cells_run(&self) -> Option<CellsRun> {
        self.cells.run()
    }

    /// 状态栏那一格要的数字：(1 基当前格, 总数)
    ///
    /// 空篇 / 非 `Cells` 形态一律 `None`——状态栏不摆"0/0"（没有格就别报格数）。
    pub fn cell_position(&self, cx: &App) -> Option<(usize, usize)> {
        if self.cells.is_empty() {
            return None;
        }
        let offset = self
            .body
            .read(cx)
            .cursor_offsets(cx)
            .first()
            .copied()
            .unwrap_or(0);
        let index = self.cells.index_at(offset).unwrap_or(0);
        Some((index + 1, self.cells.len()))
    }

    /// 从正文重扫（编辑 / 程序化写入 / 换模式 / 打开文档的公共入口）
    pub fn refresh_cells(&mut self, cx: &mut Context<Self>) -> bool {
        if self.panel.spec().shape != editor_model::spec::Shape::Cells {
            let had = !self.cells.is_empty();
            self.cells.clear();
            return had;
        }
        let text = self.body.read(cx).text(cx);
        self.cells.refresh(&text)
    }

    /// 把光标送到第 `index` 格的行首（0 基，越界不动）
    ///
    /// 只移动光标、不选中：跳格之后用户接下来敲的字就落在这一格里（VSCode 的
    /// "Go to Next Cell" 同口径）。返回是否真的跳了。
    pub fn goto_cell(&mut self, index: usize, cx: &mut Context<Self>) -> bool {
        let Some(head) = self.cells.head(index) else {
            return false;
        };
        self.body
            .update(cx, |body, cx| body.select_range(head, head, cx));
        cx.notify();
        true
    }

    /// 下一格（末格绕回第一格；只有一格时不动作，避免"点了没反应"变成"位置在跳")
    pub fn next_cell(&mut self, cx: &mut Context<Self>) -> bool {
        let total = self.cells.len();
        if total < 2 {
            return false;
        }
        let offset = self
            .body
            .read(cx)
            .cursor_offsets(cx)
            .first()
            .copied()
            .unwrap_or(0);
        let current = self.cells.index_at(offset).unwrap_or(0);
        self.goto_cell((current + 1) % total, cx)
    }

    /// 上一格（首格绕回末格）
    pub fn prev_cell(&mut self, cx: &mut Context<Self>) -> bool {
        let total = self.cells.len();
        if total < 2 {
            return false;
        }
        let offset = self
            .body
            .read(cx)
            .cursor_offsets(cx)
            .first()
            .copied()
            .unwrap_or(0);
        let current = self.cells.index_at(offset).unwrap_or(0);
        self.goto_cell((current + total - 1) % total, cx)
    }
}
