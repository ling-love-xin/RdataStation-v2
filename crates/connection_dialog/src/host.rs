//! 连接对话框宿主解耦接口。
//!
//! connection_dialog 不直接依赖 workbench 的 `panels::Shared`（聚合层，依赖整个工作台），
//! 只依赖本 trait 暴露的最小能力：重绘通知 + 当前项目快照 + 两个项目入口请求标记 +
//! 保存成功后的宿主副作用（连接列表 / Mock 刷新 / 状态栏提示）。
//! workbench 的 `Shared` 实现本 trait（见 `rds-workbench` `panels/shared.rs`）。

use gpui_kit::{App, Window};
use project::ui::OpenProject;
use workbench_shell::model::ConnectionItem;

use crate::components::connection_dialog::ManagerKind;

/// 连接对话框的宿主能力（由工作台面板状态 `Shared` 实现）。
///
/// 方法与 workbench `Shared` 的对应面一一对应：
/// - [`Self::dialog_redraw`] ← `Shared::notify_host`（经 host_redraw 桥触发宿主重绘）；
/// - [`Self::current_project`] ← `Shared.project`（当前项目会话快照，未打开为 `None`）；
/// - [`Self::request_new_project`] / [`Self::request_open_project`] ← `Shared.project_new_request` /
///   `project_open_request` 置位 + 通知宿主（宿主 render 消费并打开对应入口）。
pub trait ConnectionDialogHost {
    /// 通知宿主重绘（对话框内容挂在宿主 render 上，状态变更后必须调）。
    fn dialog_redraw(&self, cx: &mut App);

    /// 当前项目会话快照（名称 + 根路径；未打开项目为 `None`）。
    fn current_project(&self) -> Option<OpenProject>;

    /// 请求宿主打开「＋ 新增项目」入口（置位标记 + 通知宿主重绘）。
    fn request_new_project(&self, cx: &mut App);

    /// 请求宿主打开「打开现有目录…」入口（置位标记 + 通知宿主重绘）。
    fn request_open_project(&self, cx: &mut App);

    /// 打开 / 聚焦「插件管理」页（无驱动类型的就近安装入口）。
    ///
    /// 返回是否真的打开了：宿主没挂上回调时返回 `false`，调用方据此给出可读提示，
    /// 而不是让按钮点了像没反应。
    fn show_plugin_manager(&self, window: &mut Window, cx: &mut App) -> bool;

    /// 打开 / 聚焦「配置中心」页，并切到指定域（认证 / 网络 / 环境）。
    ///
    /// 与 [`Self::show_plugin_manager`] 同口径：返回 `false` 表示宿主没挂页面，
    /// 调用方回落到旧的内层对话框，不让「管理」按钮变哑。
    fn show_config_center(&self, kind: ManagerKind, window: &mut Window, cx: &mut App) -> bool;

    /// 打开 / 聚焦「配置中心」并尽量定位到某条档案（连接对话框「编辑此档案」）。
    ///
    /// 默认实现只切域、不定位：宿主没接深链时行为与「管理」按钮一致，
    /// 不假装打开了某条档案。
    fn show_config_center_at(
        &self,
        kind: ManagerKind,
        name: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let _ = name;
        self.show_config_center(kind, window, cx)
    }

    /// 打开「数据库可见性」对话框（常规页 › 过滤器 › 数据库）。
    ///
    /// 与 [`Self::show_plugin_manager`] 同口径：返回 `false` 表示宿主没挂这个对话框，
    /// 调用方据此不假装成功。
    ///
    /// **写入时机**：该对话框自带保存按钮，保存即落盘，不受连接对话框「取消」影响
    /// （常规页组底有一行固定说明，见 `pages::filters_section::WRITE_NOTE`）。
    fn open_visible_databases(
        &self,
        conn_id: &str,
        conn_name: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let _ = (conn_id, conn_name, window, cx);
        false
    }

    /// 打开「对象名过滤器」对话框（常规页 › 过滤器 › 表 / 视图 与 面板级）。
    ///
    /// `conn_id = None` 走**面板级**规则（`navigator.global_mask`，作用于所有连接）——
    /// 这与 DBeaver 的 “Global filter”（本连接、该对象类型的统一规则）**不是一回事**，
    /// 命名上不要混用。写入时机同上：保存即生效。
    fn open_object_mask(
        &self,
        conn_id: Option<&str>,
        conn_name: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let _ = (conn_id, conn_name, window, cx);
        false
    }

    /// 运行时是否已连上这条连接（刀 9b「保存后要重连吗」的询问判据）。
    ///
    /// 默认 `false`：宿主没接这个能力时**不弹询问**，保存流程与以前逐字节一致——
    /// 宁可少一次贴心，也不要对着一堆"没连上"的连接弹无意义的重连确认。
    fn is_connection_open(&self, conn_id: &str) -> bool {
        let _ = conn_id;
        false
    }

    /// 按刚落库的新配置重连（先断开再建连）。
    ///
    /// 返回是否**已发起**重连：建连本身是后台线程，这里只能承诺"已经发出去了"。
    /// 默认 `false` ⇒ 调用方把提示降级成「请手动重连」，不假装连上了。
    fn reconnect_connection(&self, conn_id: &str, cx: &mut App) -> bool {
        let _ = (conn_id, cx);
        false
    }

    /// 批量保存成功后的宿主副作用（对应 workbench `Shared` 的
    /// `connections` 替换 + `refresh_mock_connections` + `notice` 提示）。
    ///
    /// 对话框不直接写宿主状态，由宿主实现按自身结构落盘。
    fn apply_saved_connections(&self, items: Vec<ConnectionItem>, notice: String, cx: &mut App);
}
