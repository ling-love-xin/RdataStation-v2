// 责任: 把 `EditorView` 接成**可停靠面板**——只实现 Dock 两层 trait 要求的钩子
// （基础行为：名字 / 可关闭 / 激活时把焦点交给正文；皮肤表现：标签名 / 脏点槽 / zoom 入口 / 内距）。
//
// 边界：
//   - 本层**不裁决**"这份文档该不该关"：脏标与只读位归 `EditorPanel`，执行中 / 事务 / 保存
//     三态确认属宿主关闭闸门；`request_close` 只把 Dock 标签 ✕ 转发给注入的关闭口，未注入时
//     才退回 vendor 默认关闭。本层同时把脏状态**画出来**（非激活标签也要看得见）。
//   - 不碰文件 IO、不碰执行：那是 services / app 的事。
//   - `on_removed` 不关文档：面板被摘掉 ≠ 文档关闭，关闭语义由宿主的 `close` 路径决定
//     （旧实现在 `on_removed` 里关文档+落会话；新栈的会话持久化还没落，写成静默会丢改动）。

use gpui_kit::base::dock::{Panel as BasePanel, PanelEvent as BasePanelEvent};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::dock::{Panel as ComponentPanel, PanelControl};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;

use super::view::EditorView;

/// 标签左端状态槽宽度（脏点固定占位：变脏只换内容不改宽，标签不抖）
const TAB_STATUS_SLOT: f32 = 0.75;
/// 脏点直径
const STATUS_DOT_SIZE: f32 = 0.375;
impl EventEmitter<BasePanelEvent> for EditorView {}

impl Focusable for EditorView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus()
    }
}

impl BasePanel for EditorView {
    fn panel_name(&self) -> &'static str {
        // 与旧实现同名：布局持久化按这个名字记，换名等于丢用户的分组结构
        "editor"
    }

    /// 恒可关闭（`closable` 只决定 ✕ 画不画）。
    ///
    /// 脏文档的关闭确认要等宿主的「保存 / 不保存 / 取消」对话框（M7）；在此之前
    /// 脏标恒为假（编辑内核还没回写 `Doc::touch`），所以这里不做假承诺。
    fn closable(&self, _cx: &App) -> bool {
        true
    }

    /// 成为当前显示的标签 → 焦点交给正文内核，切过去就能直接打字
    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !active {
            return;
        }
        let state = self.body().read(cx).state().clone();
        let handle = state.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    // 组句柄本层不留：拖拽 / 关闭请求都不由面板发起（旧实现要它做 `Ctrl+W` 与关闭确认），
    // 所以 `on_added_to` 用默认空实现，不覆写。

    fn on_removed(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
    }
}

impl ComponentPanel for EditorView {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        Some(SharedString::from(self.panel().title().to_string()))
    }

    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().text_sm().child(self.panel().title().to_string())
    }

    /// 标签左端：固定状态槽（脏点）+ 只读标记位置。
    ///
    /// 中央编辑区恒为标签条形态，标签文字只走 `tab_name()`（纯字符串），所以状态必须在这里
    /// 或 `title_suffix` 上可见，否则非激活的脏标签就"看不出来"。
    fn tab_prefix(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dirty = self.panel().dirty();
        let color = cx.theme().colors.primary;
        let mut slot = div()
            .w(rems(TAB_STATUS_SLOT))
            .h_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center();
        if dirty {
            slot = slot.child(div().size(rems(STATUS_DOT_SIZE)).rounded_full().bg(color));
        }
        Some(slot.into_any_element())
    }

    fn title_suffix(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        // 脏点已在 `tab_prefix`；标签 ✕ 用 vendor 原生关闭钮，关闭拦截走下面的
        // `request_close`，不在后缀槽自绘第二颗 ✕（避免与原生关闭钮重复）。
        None::<Div>
    }

    /// Dock 标签 ✕：转发宿主关闭闸门（执行中 / 事务 / 脏文档三态），与 `EditorResultHost` 同构。
    ///
    /// 有宿主回调时先返回 [`CloseRequest::Cancel`] 阻止 vendor 在本调用栈内直接移除面板；
    /// 实际关闭（含弹确认框）推迟到本次点击派发结束后，由工作台经网关 `discard` 摘面板，
    /// 避免在面板实体的 `request_close` 借用栈内同步重入 `remove_panel` / 开对话框。
    /// 未装配关闭口（单元测试 / 裸面板）时退回 vendor 默认 `Proceed`。
    fn request_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::dock::CloseRequest {
        let Some(close_request) = self.close_request_sink() else {
            return gpui_kit::component::dock::CloseRequest::Proceed;
        };
        cx.defer_in(window, move |_this, window, cx| {
            close_request(window, cx);
        });
        gpui_kit::component::dock::CloseRequest::Cancel
    }

    /// zoom 入口：标题栏内联按钮 + 三点菜单都可用（只开一处用户找不到）
    fn zoom_control(&self, _cx: &App) -> Option<PanelControl> {
        Some(PanelControl::Both)
    }

    /// 内容区顶部内距：不要（面板自己画了工具栏，再垫 8px 会露一条异色空带）
    fn inner_padding(&self, _cx: &App) -> bool {
        false
    }

    /// 【项目私有 patch：tab 右键菜单】文件节：打开 / 保存 / 另存为。
    ///
    /// 三条命令在 `editor/model/command.rs` 里声明为 `ALL_PLACES`（工具栏+菜单+命令面板），
    /// 但此前**没有任何鼠标入口**：工具栏 14 个槽位全是执行/分析类，`chrome/menu.rs` 只有
    /// 模型、`Place::Palette` 零消费，于是只剩 `Ctrl+S / Ctrl+O / Ctrl+Shift+S` 三条快捷键。
    /// 文档级动作挂在文档标签自己的右键菜单上最直接：右键这一份就是"这份文档能做什么"。
    ///
    /// 走的是与快捷键同一条链（`handle` → `Route::Host` → 宿主 sink → `doc.*` 端口），
    /// 因此不会出现第二套保存实现；没有宿主（测试/裸面板）时 `Landing::NoHost`，点了不动。
    fn tab_context_menu(
        &mut self,
        menu: PopupMenu,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PopupMenu {
        let entity = cx.entity();
        let dirty = self.panel().dirty();
        let item =
            |tag: &'static str, label: &'static str, disabled: bool, entity: Entity<Self>| {
                PopupMenuItem::new(label)
                    .disabled(disabled)
                    .on_click(move |_, window, cx| {
                        entity.update(cx, |this, cx| {
                            let _ = this.handle(tag, window, cx);
                        });
                    })
            };
        menu.item(item("doc.open", "打开文件…", false, entity.clone()))
            // 干净文档点「保存」没有语义（不脏 = 磁盘已是最新），置灰而不是隐藏：位置稳定
            .item(item("doc.save", "保存", !dirty, entity.clone()))
            .item(item("doc.save-as", "另存为…", false, entity))
    }
}
