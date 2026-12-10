//! 草稿箱视图的**宿主端口**（`workbench` 实现并注入）。
//!
//! ## 为什么需要
//!
//! 草稿箱视图从 `workbench` 下沉到本 crate 后，不能再看见 `Shared` 与工作台组件。
//! 沿用本仓已有的三个正例（`mock::MockHost` / `insight` 取数端口 / `database::NavHost`）：
//! 视图只拿一个**本 crate 定义**的 trait。
//!
//! ## 边界怎么划
//!
//! 端口只收「换个宿主还成立吗」这个判据下真正需要宿主的能力：
//!
//! | 能力 | 去向 | 理由 |
//! | --- | --- | --- |
//! | 草稿库读写（`ScratchpadStore`）、回收站、文件监控 | **不进端口** | `scratchpad` 自己的设施，只需项目根 |
//! | 读盘 / 导入 / 搜索 / 替换等重活 | **不进端口** | 走 [`crate::jobs`] 的工作线程 |
//! | 项目根、只读判定 | 端口读取器 | 宿主自持的会话状态（`project_ui`） |
//! | 状态栏提示、宿主重绘 | 端口 | 提示与模态层都在宿主 |
//! | 内容搜索结果展示、在编辑器中打开文件 | 端口 | 结果与文件都在中央编辑区，属宿主 |
//! | 洞察「查看统计」（可分析判定 + 落地面板） | 端口 | 读取器口径在 `engine`，草稿箱不依赖它 |
//! | 复制草稿 → 系统文件剪贴板（`CF_HDROP`） | 端口 | 平台 FFI 在 `shared`，草稿箱只递绝对路径 |
//!
//! 注入方式：`ScratchpadView::new(host, cx)`。宿主实现见
//! `crates/workbench/src/components/scratchpad_host.rs`。
//!
//! 冲突 Diff 的两个方向：**读**缓冲区（`draft_content`）与**改**缓冲区（`reload_draft`）
//! 都在编辑器手里，所以走端口；展示归中央编辑区（`show_diff`）。

use std::path::{Path, PathBuf};

use gpui_kit::{App, Window};

use crate::scratchpad_view::{ScratchpadDiffView, ScratchpadFileInfoView, ScratchpadSearchView};

/// 宿主注入的能力。
pub trait ScratchpadHost: 'static {
    /// 当前项目根（未打开项目为 `None`；草稿箱是项目级能力，此时按空态呈现）。
    fn project_root(&self) -> Option<PathBuf>;

    /// 项目只读？写操作（新建 / 重命名 / 删除 / 粘贴 / 改引用）据此拒绝。
    fn read_only(&self) -> bool;

    /// 状态栏提示（一行文本）。
    fn notice(&self, message: String, cx: &mut App);

    /// 让宿主重绘（模态层挂在宿主 render 上；只 `cx.notify` 子视图不够）。
    fn notify_host(&self, cx: &mut App);

    /// 把内容搜索结果投给中央编辑区（`None` = 清空）。
    fn show_search_results(&self, view: Option<ScratchpadSearchView>, cx: &mut App);

    /// 在中央编辑器里打开一个文件（**绝对路径**；编辑器按路径自己判定模式与只读等级）。
    fn open_in_editor(&self, path: PathBuf);

    /// 打开搜索命中并定位到行（侧栏搜索结果树点击命中明细 / 文件节点）。
    ///
    /// 默认实现只打开文件（退化为 `open_in_editor`）；`workbench` 覆盖为
    /// 打开 + 落光标/选区（`request_open_in_editor_at` + `RevealTarget`）。
    fn open_search_hit(&self, target: crate::scratchpad_view::ScratchpadSearchHitTarget) {
        let path = PathBuf::from(target.file);
        self.open_in_editor(path);
    }

    /// 这份草稿的文档级元数据分组（属性面板扩组：便携层 / 本机层 / 现算）。
    ///
    /// 默认实现不提供（空 = 面板只画文件系统那几行）：元数据语义归编辑器侧，
    /// 草稿箱不 import 编辑器 crate，由宿主经接缝取来再交给面板。
    /// `path` 是**绝对路径**（元数据载体按真实文件定位）。
    fn doc_meta_groups(
        &self,
        _path: &Path,
    ) -> Vec<shared::doc_meta_view::MetaGroup> {
        Vec::new()
    }

    /// 这份草稿能不能「查看统计」（M8 洞察）：宿主按文件类型判定。
    ///
    /// 判定为什么要问宿主：草稿箱不认识 DuckDB 的读取器口径（也不该认识——
    /// 它不依赖 `engine`），而“哪些文件能分析”只有那一处口径。
    /// 默认 `false`：不接洞察的宿主（测试 / 其他入口）不用实现它，也不会摆出
    /// 一个点了没反应的入口。
    fn can_view_stats(&self, path: &Path) -> bool {
        let _ = path;
        false
    }

    /// 在洞察面板里看这份草稿的数据统计（M8：右键「查看统计」）。
    ///
    /// 与 [`Self::open_in_editor`] 同理只给**绝对路径**：取样来源（`SampleSource`）
    /// 的构造在宿主侧——那里才知道 DuckDB 的读取器与路径转义。
    fn view_stats(&self, path: PathBuf, label: String, cx: &mut App) {
        let _ = (path, label, cx);
    }

    /// 当前**有未保存修改**的文件（绝对路径）：草稿树在这些条目上打脏点。
    ///
    /// 由宿主从编辑器的文档集合取（草稿箱不依赖 `editor`）；未接编辑器或没有脏文档时为空集。
    /// 默认实现返回空集——不接编辑器的宿主（测试 / 其他入口）不用实现它。
    fn dirty_files(&self) -> std::collections::HashSet<PathBuf> {
        std::collections::HashSet::new()
    }

    /// 该文件在编辑器里的**当前内容**（未打开 / 不是文件 → `None`）。
    ///
    /// 冲突 Diff 用：缓冲区在编辑器手里，草稿箱只能问宿主。
    /// 要 `App` 是因为「当前内容」就是编辑视图里的内核文本（宿主经接缝从视图读，
    /// 不在自己这边另存一份副本——副本与视图迟早不一致）。
    fn draft_content(&self, path: &Path, cx: &App) -> Option<String> {
        let _ = (path, cx);
        None
    }

    /// 用磁盘上的当前内容重载编辑器里这份文档（「照磁盘重载」的右侧），并清掉未保存标记。
    ///
    /// 要窗口是因为整篇替换要写进编辑内核（内核写口要窗口上下文）。
    fn reload_draft(&self, path: &Path, window: &mut Window, cx: &mut App) -> Result<(), String> {
        let _ = (path, window, cx);
        Err("当前宿主未接入编辑器".to_string())
    }

    /// 把冲突 Diff 投给中央编辑区（`None` = 关闭）。
    ///
    /// 与搜索结果同一理由：宽内容不往 240 px 的侧栅里塞。
    fn show_diff(&self, view: Option<ScratchpadDiffView>, cx: &mut App) {
        let _ = (view, cx);
    }

    /// 把文件属性投给中央编辑区（右键 → 属性；`None` = 关闭）。
    ///
    /// 树行 meta 只留大小（用户点名 2026-10-10），时间与连接信息挪进属性面板。
    fn show_file_info(&self, view: Option<ScratchpadFileInfoView>, cx: &mut App) {
        let _ = (view, cx);
    }

    /// 把草稿**绝对路径**投进系统文件剪贴板（`CF_HDROP`），让资源管理器能直接粘贴。
    ///
    /// 只有「复制」会调它：草稿箱的剪切在应用内粘贴时已经真搬文件，若再把旧路径
    /// 以 move 语义交给系统，资源管理器粘贴会二次搬运/报路径不存在。
    ///
    /// 默认实现走 [`shared::file_clipboard::write_paths`]（平台细节在本 crate 之外的
    /// `shared`，草稿箱不碰 FFI）；返回 `false` = 系统剪贴板被别的进程占用或写入失败，
    /// 此时**内部剪贴板照旧可用**，调用点不提示、不阻断。
    fn copy_files_to_system_clipboard(&self, paths: &[PathBuf]) -> bool {
        shared::file_clipboard::write_paths(paths)
    }

    /// 系统剪贴板里的文件清单（从资源管理器 / 其他应用复制过来的）。
    ///
    /// 默认实现走 [`shared::file_clipboard::read_paths`]；没有文件格式时为空。
    fn system_clipboard_files(&self) -> Vec<PathBuf> {
        shared::file_clipboard::read_paths()
    }

    /// 这个宿主接过资产库（M6）没有？只影响右键菜单里摆不摆「归档为存档…」。
    ///
    /// 默认 `false`：不接资产库的宿主（测试 / 其他入口）不该摆出一个点了没反应的入口。
    fn can_archive(&self) -> bool {
        false
    }

    /// 右键「归档为存档…」：把这几份草稿交给**资产库**的归档入口。
    ///
    /// 走端口而不是直接调用：依赖方向是 `analytics_resource → scratchpad`（资产库要读
    /// 草稿箱的目录与 `file_meta` 才能备候选），反过来依赖会成环。所以草稿箱只递
    /// **绝对路径**，归档确认对话框（显示名 / 分组 / 标签继承 / 目标冲突）全在资产库那一侧。
    ///
    /// 默认实现什么都不做（见 [`Self::can_archive`]）。
    fn archive_drafts(&self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
        let _ = (paths, window, cx);
    }

    /// 这个宿主接过资产库回收站没有？只影响回收站分区里摆不摆「资产库归档…」入口。
    ///
    /// 项目回收站是**唯一一个**回收站：草稿箱条目与资产库条目都在这里进出，
    /// 资产库面板不再单独摆「回收站…」菜单。
    fn can_open_asset_trash(&self) -> bool {
        false
    }

    /// 打开资产库回收站（项目 `.RSmeta/trash` 里 `origin = resources` 的条目）。
    ///
    /// 与回收站分区里的草稿条目同一个入口：宿主把资产库的回收站对话框打开，
    /// 还原 / 永久删除 / 清空都在那里执行。
    fn open_asset_trash(&self, window: &mut Window, cx: &mut App) {
        let _ = (window, cx);
    }
}
