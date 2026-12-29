// 责任: 编辑器视图的工具栏布局口——读 / 回写 / 灌默认 / 自定义面板的一次点击落地，四条都在这里。
//
// 边界: 只写视图侧的布局状态（`EditorPanel.toolbar` / `toolbar_default`）；**不落盘**——
// `SavedDoc.toolbar` 与会话恢复在宿主（app 侧 `editor_gateway`），本层只把事实说出去
// （`StatusChanged` / `ToolbarDefaultRequested`），不自己开文件、不自己写设置库。
//
// 为什么单独拆出来: `view/mod.rs` 贴 1200 行硬拦（门禁 ⑦），而"工具栏布局"自成一事——
// 它和会话的其它五项（文本 / 光标 / 缩进 / schema）分属不同的存储位，调用方只认四个方法名，
// 迁出后 API 与签名一字未变。

use editor_model::toolbar::ToolbarLayout;
use gpui_kit::*;

use super::EditorView;
use super::EditorViewEvent;
use crate::chrome::toolbar_customize;

impl EditorView {
    /// 回写工具栏布局（会话恢复 / 自定义面板排过顺序后由宿主或面板自身调）
    pub fn set_toolbar_layout(&mut self, layout: ToolbarLayout, cx: &mut Context<Self>) {
        self.panel.set_toolbar_layout(layout);
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
    }

    /// 当前工具栏布局（落盘与会话恢复读这一份）
    pub fn toolbar_layout(&self) -> &ToolbarLayout {
        self.panel.toolbar_layout()
    }

    /// 灌入全局默认工具栏布局（刀 3：宿主从设置库读出来注入）
    ///
    /// 只影响之后点「重置」的落点，不动当前排布；要"新文档按默认出生"由宿主在建视图时
    /// 同时调 [`Self::set_toolbar_layout`]（`materialize` 那一路）。
    pub fn set_toolbar_default(&mut self, layout: Option<ToolbarLayout>, cx: &mut Context<Self>) {
        self.panel.set_toolbar_default(layout);
        cx.notify();
    }

    /// 自定义面板发出的一次布局改动：改面板状态 → 通知宿主 → 出帧
    ///
    /// 回调只经这一个入口（渲染侧按行挂 [`toolbar_customize::ToolbarOp`]）：布局是视图偏好，
    /// 改完要落进 `SavedDoc.toolbar`（宿主在快照里 `toolbar_layout().encode()` 现取），所以
    /// 真变了才发 `StatusChanged`；没变化（边缘移动 / 隐藏固定项）也 `notify`，让控件回弹到实际态。
    pub fn apply_toolbar_op(
        &mut self,
        op: toolbar_customize::ToolbarOp,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use toolbar_customize::ToolbarOp;
        let changed = match op {
            ToolbarOp::SetVisible { id, on } => self.panel.set_toolbar_visible(id, on),
            ToolbarOp::ToggleCollapsed { group } => {
                self.panel.toggle_toolbar_collapsed(group);
                // 折叠只是面板里的收拢，不改工具栏本体：它仍算"布局变过"以便出帧
                true
            }
            ToolbarOp::MoveItem { group, id, step } => {
                self.panel.move_toolbar_item(group, id, step)
            }
            ToolbarOp::MoveItemTo { group, id, edge } => {
                self.panel.move_toolbar_item_to(group, id, edge)
            }
            ToolbarOp::MoveNode { node, step } => self.panel.move_toolbar_node(node, step),
            ToolbarOp::MoveNodeTo { node, edge } => self.panel.move_toolbar_node_to(node, edge),
            // 编辑器是单区工具栏（副区恒空），面板上根本不摆换区控件，这条到不了；
            // 留着是为了 match 穷尽——真被调到时不改任何状态、不回「变过」。
            ToolbarOp::Flip { .. } => false,
            ToolbarOp::SplitAfter { group, item } => {
                self.panel.split_toolbar_group(group, item).is_some()
            }
            ToolbarOp::MergeWithNext { group } => self.panel.merge_toolbar_group_with_next(group),
            // 画法动的是工具栏本体（下拉 / 平铺 / 只显首项），不是面板收拢
            ToolbarOp::SetGroupRender { group, render } => {
                self.panel.set_toolbar_group_render(group, render)
            }
            ToolbarOp::Reset => {
                self.panel.reset_toolbar();
                true
            }
            // 存默认不改布局本身：把当前编码串交给宿主落设置，本会话的工具栏一动不动
            // （所以这里回 `false`：不需要 `StatusChanged`；默认字段的回写由宿主做完设置后广播）
            ToolbarOp::SaveAsDefault => {
                cx.emit(EditorViewEvent::ToolbarDefaultRequested {
                    code: self.panel.toolbar_layout().encode(),
                });
                false
            }
        };
        if changed {
            cx.emit(EditorViewEvent::StatusChanged);
        }
        cx.notify();
        changed
    }
}
