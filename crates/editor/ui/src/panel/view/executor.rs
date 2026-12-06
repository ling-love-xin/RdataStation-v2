// 责任: 工具栏「换连接」的视图侧出口——把下拉里选中的连接 id 随命令交出去，由宿主整份重绑。
//
// 为什么单独一支：绑定决定执行目标、便携层 `DocMeta.binding`、补全目录、连接方言与事务态，
// 真相全在宿主；ui 只搬运这个 id，不自己改 `SessionView.exec`（与 `request_channel` 同一条口径）。
// 拆出来只为过规模硬线（`panel/view/mod.rs` 贴门禁 ⑦ 的 1200 行）。

use gpui_kit::*;

use super::{EditorView, HostCommandArgs};

impl EditorView {
    /// 工具栏连接下拉点了一条：把目标连接交给宿主（换绑是整条会话的事）
    ///
    /// 宿主改完再用 `bind_session` 回写这份快照——同 `sql.channel` / `sql.tx` 的口径：
    /// ui 发命令、宿主落状态、宿主回写视图。
    pub fn request_bind(&mut self, conn_id: String, window: &mut Window, cx: &mut App) {
        self.fire_args(
            "session.bind",
            Some(HostCommandArgs::Connection(conn_id)),
            window,
            cx,
        );
    }
}
