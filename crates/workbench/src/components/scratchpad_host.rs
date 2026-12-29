//! 草稿箱的宿主端口实现（`scratchpad::ScratchpadHost`）。
//!
//! 与 `nav_host.rs` / `mock_host.rs` 同形：特性 crate 定义 trait，宿主持 `Shared`
//! 并实现它，装配期注入面板（`ScratchpadView::new`）。
//!
//! 实现原则——**只做转接，不加戏**：项目根 / 只读判定 / 提示 / 重绘 / 搜索结果落地 /
//! 在编辑器中打开文件 / 脏文档集合 / 洞察「查看统计」（路径 → 取样来源 → 右 Dock 面板），
//! 全部直接落到 `Shared` 的对应字段与端口。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::{App, Window};

use scratchpad::{
    ScratchpadDiffView, ScratchpadFileInfoView, ScratchpadHost, ScratchpadSearchView,
};

use crate::editor_seam::DocKey;
use crate::panels::Shared;

/// 宿主端口实现（无状态外壳，状态全在 [`Shared`]）。
pub struct WorkbenchScratchpadHost {
    shared: Shared,
}

impl ScratchpadHost for WorkbenchScratchpadHost {
    fn project_root(&self) -> Option<PathBuf> {
        self.shared.project_root()
    }

    fn read_only(&self) -> bool {
        self.shared.project_ui.borrow().read_only
    }

    fn notice(&self, message: String, cx: &mut App) {
        // 治理（2026-10-30）：草稿箱状态栏回执统一走 say（写 notice + notify_host + info 日志）。
        self.shared.say(message, cx);
    }

    fn notify_host(&self, cx: &mut App) {
        self.shared.notify_host(cx);
    }

    /// 属性面板扩组：路径 → 文档级元数据分组。实现方是 `rds-app` 装的检查器
    /// （编辑器侧才知道两层元数据怎么拼），工作台这里只转接。
    fn doc_meta_groups(&self, path: &Path) -> Vec<shared::doc_meta_view::MetaGroup> {
        self.shared.doc_meta_groups(path)
    }

    fn show_search_results(&self, view: Option<ScratchpadSearchView>, cx: &mut App) {
        // 结果的渲染在编辑区（`EditorPanel`）；草稿箱不再回读这份展示数据。
        self.shared.show_scratchpad_search(view, cx);
    }

    fn open_in_editor(&self, path: PathBuf) {
        self.shared.request_open_in_editor(path);
    }

    fn open_search_hit(&self, target: scratchpad::ScratchpadSearchHitTarget) {
        // 与中央搜索结果面板同一跳行口径：相对路径 → 模块内绝对路径 → 打开 + 落光标/选区。
        // 绝对路径原样用：草稿箱「书签」分组里的**项目文件**行（书签在项目库
        // `file_bookmarks`）不属于草稿箱，拼上草稿目录会跳到一个不存在的路径。
        let reveal = |abs: PathBuf| {
            self.shared.request_open_in_editor_at(
                abs,
                crate::panels::RevealTarget {
                    line: target.line,
                    span: target.span,
                },
            );
        };
        let direct = std::path::Path::new(&target.file);
        if direct.is_absolute() {
            reveal(direct.to_path_buf());
            return;
        }
        if let Some(root) = self.shared.project_root() {
            reveal(
                root.join(scratchpad::MODULE_DIR_NAME)
                    .join(target.file.as_str()),
            );
        }
    }

    /// 「查看统计」的可行性判定：与取样共**同一处口径**（DuckDB 的读取器映射）。
    ///
    /// 判定与执行各写一份，迟早会出现“菜单亮着但点了报不支持”。
    fn can_view_stats(&self, path: &Path) -> bool {
        engine::file_reader_function(&path.display().to_string()).is_some()
    }

    /// 洞察落地面板（M8）：路径 → 取样来源 → 右 Dock 的洞察面板（D58）。
    fn view_stats(&self, path: PathBuf, label: String, cx: &mut App) {
        match insight::SampleSource::duckdb_file(&path, label.clone()) {
            Ok(source) => self.shared.open_insight_source_table(source, label, cx),
            // 判定已经挡过（`can_view_stats`）：走到这里是可分析格式但读不到
            // （路径刚被挪走 / 删了），把真实原因说清。
            Err(error) => self.notice(format!("草稿箱：{error}"), cx),
        }
    }

    /// 脏点：把编辑器里带未保存修改的文档路径报给草稿箱。
    ///
    /// 不过滤“是否在草稿模块内”——视图侧用条目自己的绝对路径比对，天然只命中模块内的条目。
    /// 只认接缝的文档面（`path` + `dirty`）：B-1b 之后面板已换，旧服务不再渲染，
    /// 那份文档集合与当前所见可能不是同一批。
    fn dirty_files(&self) -> HashSet<PathBuf> {
        self.shared
            .editor_gateway()
            .map(|gateway| {
                gateway
                    .documents()
                    .into_iter()
                    .filter(|face| face.dirty)
                    .filter_map(|face| face.path.map(PathBuf::from))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn draft_content(&self, path: &Path, cx: &App) -> Option<String> {
        let gateway = self.shared.editor_gateway()?;
        gateway.content(&self.seam_key_of(&gateway, path)?, cx)
    }

    /// 「照磁盘重载」：读盘 → 替掉缓冲区 → 清脏（都在接缝实现方那一侧，顺序也由它保证）。
    fn reload_draft(&self, path: &Path, window: &mut Window, cx: &mut App) -> Result<(), String> {
        let gateway = self
            .shared
            .editor_gateway()
            .ok_or_else(|| "当前宿主未接入编辑器".to_string())?;
        let key = self
            .seam_key_of(&gateway, path)
            .ok_or_else(|| "该文件未在编辑器中打开".to_string())?;
        gateway.reload(&key, window, cx)
    }

    fn show_diff(&self, view: Option<ScratchpadDiffView>, cx: &mut App) {
        self.shared.show_scratchpad_diff(view, cx);
    }

    fn show_file_info(&self, view: Option<ScratchpadFileInfoView>, cx: &mut App) {
        self.shared.show_scratchpad_file_info(view, cx);
    }

    /// 有项目才有归档可谈（归档要落到 `{项目}/resources/`）。
    fn can_archive(&self) -> bool {
        self.shared.project_root().is_some()
    }

    /// 右键「归档为存档…」→ 资产库的归档入口。
    ///
    /// 只做转接：按同一处 `Shared` 现建一份资产库宿主（与资产库面板装配时同一个
    /// `build_host`，无自有状态），把草稿的绝对路径交给它——候选构造、来源连接、
    /// 标签继承与确认对话框都在资产库那一侧。
    fn archive_drafts(&self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
        let host = crate::components::resource_host::build_host(&self.shared);
        host.request_archive_drafts(paths, window, cx);
    }

    /// 有项目才有资产库回收站可看（回收站落在 `{项目}/.RSmeta/trash`）。
    fn can_open_asset_trash(&self) -> bool {
        self.shared.project_root().is_some()
    }

    /// 草稿箱栏 → 资产库回收站：与资产库面板原来的「回收站…」同一个对话框。
    fn open_asset_trash(&self, window: &mut Window, cx: &mut App) {
        let host = crate::components::resource_host::build_host(&self.shared);
        host.request_open_trash(window, cx);
    }
}

/// 构造宿主端口（装配期调用；生产入口 `SidebarPanel::new`）。
pub fn build_host(shared: &Shared) -> Rc<dyn ScratchpadHost> {
    Rc::new(WorkbenchScratchpadHost {
        shared: shared.clone(),
    })
}

impl WorkbenchScratchpadHost {
    /// 绝对路径 → 接缝文档钥匙（未打开 = `None`）。
    ///
    /// 精确比路径（不做大小写折叠）：接缝的 `path` 是打开时那一份路径的 `display()` 结果，
    /// 草稿箱递进来的也是同一条绝对路径——两边同一处来源，折叠只会掩盖真不一致。
    fn seam_key_of(
        &self,
        gateway: &Rc<dyn crate::editor_seam::EditorGateway>,
        path: &Path,
    ) -> Option<DocKey> {
        gateway
            .documents()
            .into_iter()
            .find(|face| face.path.as_deref().map(Path::new) == Some(path))
            .map(|face| face.key)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::build_host;
    use crate::panels::Shared;

    /// 没开项目时不摆「归档为存档…」：归档要落到 `{项目}/resources/`，没有项目根就无从归档。
    ///
    /// 钉这条是因为菜单的摆与不摆由端口决定（`ScratchpadHost::can_archive`），
    /// 草稿箱那一侧看不到项目状态——端口一改，菜单会在「点了没反应」的状态下重现。
    #[test]
    fn archive_entry_is_hidden_without_a_project() {
        let shared = Shared::new();
        let host = build_host(&shared);

        assert!(shared.project_root().is_none(), "前提：没打开项目");
        assert!(!host.can_archive(), "没有项目根就没有归档目标");
    }

    /// 没装编辑器网关：脏点为空集。
    ///
    /// 钉这条是因为 B-2c 把脏点来源从「旧编辑器服务」换成了「接缝文档面」——
    /// 网关未装时若还有第二条来源可问，就会把已经不在渲染链上的文档当脏点显示出来。
    #[test]
    fn no_gateway_means_no_dirty_marks() {
        let shared = Shared::new();
        let host = build_host(&shared);

        assert!(shared.editor_gateway().is_none(), "前提：未装网关");
        assert!(host.dirty_files().is_empty(), "没有网关就没有脏文档");
    }

    /// 草稿箱 → 编辑器这颗接口：双击 / `Enter` / 右键「打开」最后都落到
    /// `ScratchpadHost::open_in_editor`，这里断言它真的把**绝对路径**递进了宿主的请求槽
    /// （消费在 `WorkbenchView::render` 的 `take_open_in_editor`）。
    ///
    /// 为何单独立这一条：链路两端分属两个 crate（草稿箱不认识编辑器，靠端口反接），
    /// 任一端改名 / 换槽都不会让另一端的单测变红——钉住这颗接口才拦得住。
    #[test]
    fn opening_a_draft_hands_the_absolute_path_to_the_host() {
        let shared = Shared::new();
        let host = build_host(&shared);

        let path = PathBuf::from(r"D:\proj\scratchpad\a.sql");
        host.open_in_editor(path.clone());

        let request = shared.take_open_in_editor().expect("应当入队一份打开请求");
        assert_eq!(request.path, path, "递过去的必须是草稿的绝对路径");
        assert!(
            !request.read_only,
            "草稿是可写的（只读那一档是资产库存档本体）"
        );
        assert!(shared.take_open_in_editor().is_none(), "取出即清空");
    }
}
