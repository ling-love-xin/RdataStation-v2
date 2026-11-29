// 责任: 历史面板的装配点——把 `editor_ui` 的 `HistoryPanel` 包成工作台认得的"挂载闭包"。
//
// 边界：
//   - 工作台不许 import `editor_ui`（门禁 ② 之三：只有 `rds-app` 可以依赖 editor_* 新四 crate），
//     所以面板实体在这里建、闭包递过去，工作台只摆位（`Shared::install_history_panel`）；
//   - 工厂**每次渲染都会被调用**：实体懒建一次（首帧才拿到 `window`）、之后复用同一句柄，
//     面板自己的筛选条件 / 勾选集因此在跨帧之间保得住；
//   - 存 `WeakEntity`：Dock tab 关掉后面板连同它的 1s 轮询一起释放，再次打开时重建
//     （重建即重新读一页，与本面板"打开即最新"的口径一致）；
//   - 重放口每帧都是新的（它捕获工作台的 `Shared`），`set_replay` 静默替换、不触发重绘。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use editor_model::contract::svc::HistoryPort;
use editor_ui::history::{HistoryPanel, HistoryReplay};
use gpui_kit::*;
use workbench::editor_seam::{HistoryPanelFactory, HistoryReplay as SeamHistoryReplay};
use workbench::panels::Shared;

/// 建历史面板工厂（在 `editor_install::install` 里装进 `Shared`）
pub fn factory(port: Arc<dyn HistoryPort>) -> HistoryPanelFactory {
    let slot: Rc<RefCell<Option<WeakEntity<HistoryPanel>>>> = Rc::new(RefCell::new(None));
    Rc::new(
        move |replay: SeamHistoryReplay, window: &mut Window, cx: &mut App| -> AnyElement {
            let ui_replay: HistoryReplay =
                Rc::new(move |sql: &str, conn: Option<&str>, app: &mut App| {
                    replay(sql, conn, app)
                });
            let existing = slot.borrow().as_ref().and_then(|weak| weak.upgrade());
            let entity = match existing {
                Some(entity) => {
                    entity.update(cx, |panel, _cx| panel.set_replay(ui_replay));
                    entity
                }
                None => {
                    let entity = cx.new(|cx| {
                        HistoryPanel::new(Arc::clone(&port), window, cx).with_replay(ui_replay)
                    });
                    *slot.borrow_mut() = Some(entity.downgrade());
                    entity
                }
            };
            entity.into_any_element()
        },
    )
}

/// 装配：把工厂装进工作台插座（`Shared` 未装时历史 tab 显示空态）
pub fn install(shared: &Shared, port: Arc<dyn HistoryPort>) {
    shared.install_history_panel(factory(port));
}
