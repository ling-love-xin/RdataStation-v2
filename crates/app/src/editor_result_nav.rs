// 责任: 结果区纯视图导航（M7-3-4b-2b-2 第二刀）——状态栏翻页（`GoPage`）与行号跳转（`GoRow`）。
//
// 为什么这两条不需要执行层：行已经在内存里（已抓到的结果就是网格的全部数据），
// 翻页 / 跳行只是把视口挪过去。旧宿主 `host/results/copy.rs:319-386` 把这条口径写死：
//
// > 为什么不是带 OFFSET 重取：分段取数依赖源库给出稳定顺序，无 `ORDER BY` 的查询上
// > 翻页会重复 / 跳行；而已抓到的行本来就在内存里，翻页只是把视口挪过去——零重查、零风险。
//
// 所以本模块只做三件事：读网格真值（总行数 / 可见首行）→ 算出目标行 → 滚过去（跳行再选中）。
// 目标行的算法单独抽成纯函数：翻页 / 夹逼的边界（空结果、越过末尾、`Prev` 到头）都在那里
// 逐条断言，不靠手点窗口验。
//
// 与旧实现的一处**差异**（如实记）：旧 `GoPage::Next` 到底且这份结果还有下一段时会顺带发一次
// 「取下一段」（`fetch_more`）。新栈的分段取数尚未接进执行契约（矩阵 §3-1），所以这里只滚到
// 末尾，不发查询——不假装取了数据。

use gpui_kit::*;
use result_panel::ports::PageTarget;

use crate::editor_result_view::EditorResultHost;

/// 翻页目标行（0 基；`None` = 空结果集，没有可滚的地方）。
///
/// `total` = 已抓到的行数，`top` = 网格当前可见首行，`page` = 一屏行数（面板段大小）。
pub(crate) fn page_target_row(
    target: PageTarget,
    total: usize,
    top: usize,
    page: usize,
) -> Option<usize> {
    let last = total.checked_sub(1)?;
    let row = match target {
        PageTarget::First => 0,
        PageTarget::Last => last,
        // 上一页：以可见首行为基准上移一屏；到 0 就停（夹逼而不是回绕）
        PageTarget::Prev => top.saturating_sub(page),
        PageTarget::Next => {
            let next = top.saturating_add(page);
            // 越过末尾就停在最后一行（"到底了"比"滚过界"更接近用户想问的）
            if next >= last { last } else { next }
        }
    };
    Some(row.min(last))
}

/// 行号跳转目标行（0 基；`None` = 空结果集）。
///
/// `row` 是**1 基**行号（与行号列显示同口径）。越界不报错而是夹到最后一行——
/// 用户敲 `9999` 时想要的是"到底"，弹一句"没有这一行"只会多一次点击。
pub(crate) fn row_target_row(row: usize, total: usize) -> Option<usize> {
    let last = total.checked_sub(1)?;
    Some(row.saturating_sub(1).min(last))
}

impl EditorResultHost {
    /// 状态栏翻页（`GoPage`）：纯视图滚动，**不重查源库**。
    pub(crate) fn go_page(&mut self, target: PageTarget, cx: &mut Context<Self>) {
        // 一屏行数取面板段大小（状态行输入框可改，对齐 DBeaver `resultSetSize`）
        let page = self.panel().read(cx).segment_rows();
        let (total, top) = {
            let state = self.main_grid().read(cx);
            (
                state.delegate().view_total(),
                state.delegate().visible_top(),
            )
        };
        let Some(row) = page_target_row(target, total, top, page) else {
            // 空结果集：按钮本就不该出现，这里防御一次（不报错、不留噪）
            return;
        };
        let grid = self.main_grid().clone();
        grid.update(cx, |state, cx| state.scroll_to_row(row, cx));
        cx.notify();
    }

    /// 状态栏行号跳转（`GoRow`，1 基）：滚到该行并选中（状态行「已选第 N 行」随之更新）。
    pub(crate) fn go_row(&mut self, row: usize, cx: &mut Context<Self>) {
        let total = {
            let state = self.main_grid().read(cx);
            state.delegate().view_total()
        };
        let Some(target) = row_target_row(row, total) else {
            self.panel().update(cx, |panel, cx| {
                panel.set_notice(Some("这份结果还没有行".to_string()), cx);
            });
            return;
        };
        let grid = self.main_grid().clone();
        grid.update(cx, |state, cx| {
            state.scroll_to_row(target, cx);
            // 选中同一行：否则滚过去了但"选中的"还停在原处
            state.set_selected_row(target, cx);
        });
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{page_target_row, row_target_row};
    use result_panel::ports::PageTarget;

    /// 首页 / 末页取的是首行与已抓到的最后一行（末页语义 = "到底了"，不是库里的第 N 页）
    #[test]
    fn first_and_last_page_hit_the_edges() {
        assert_eq!(page_target_row(PageTarget::First, 100, 37, 10), Some(0));
        assert_eq!(page_target_row(PageTarget::Last, 100, 37, 10), Some(99));
        // 只有一行也算"末页 = 0"
        assert_eq!(page_target_row(PageTarget::Last, 1, 0, 10), Some(0));
    }

    /// 上一页 / 下一页以可见首行为基准移动一屏，到头 / 到底都夹住，不回绕、不越界
    #[test]
    fn prev_and_next_step_one_screen_and_clamp() {
        assert_eq!(page_target_row(PageTarget::Next, 100, 0, 10), Some(10));
        assert_eq!(page_target_row(PageTarget::Prev, 100, 10, 10), Some(0));
        // 到头再按上一页：停在 0
        assert_eq!(page_target_row(PageTarget::Prev, 100, 3, 10), Some(0));
        // 越过末尾：停在最后一行
        assert_eq!(page_target_row(PageTarget::Next, 25, 20, 10), Some(24));
        assert_eq!(page_target_row(PageTarget::Next, 25, 24, 10), Some(24));
    }

    /// 空结果集没有可滚的地方：所有目标都给 `None`（调用方据此什么都不做）
    #[test]
    fn an_empty_grid_has_no_target() {
        for target in [
            PageTarget::First,
            PageTarget::Prev,
            PageTarget::Next,
            PageTarget::Last,
        ] {
            assert_eq!(page_target_row(target, 0, 0, 10), None);
        }
    }

    /// 行号跳转：1 基入参 → 0 基目标；越界夹到最后一行；空结果集给 `None`
    #[test]
    fn row_jump_converts_and_clamps() {
        assert_eq!(row_target_row(1, 3), Some(0));
        assert_eq!(row_target_row(3, 3), Some(2));
        assert_eq!(row_target_row(9_999, 3), Some(2), "越界要夹到最后一行");
        assert_eq!(row_target_row(0, 3), Some(0), "0 行按 1 基夹到首行");
        assert_eq!(row_target_row(1, 0), None);
    }
}
