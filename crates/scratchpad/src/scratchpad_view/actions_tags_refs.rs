//! Tag index and dialog actions, trash restore / empty, external reference relink.
//
//! Split out of `actions.rs` (W5) - pure move, behavior unchanged;
//! 渲染期零 I/O 的纪律沿用原模块（见 scratchpad-architecture.md §13.1 K1c）。

use super::*;
use shared::i18n::tr;

impl ScratchpadView {
    /// 打开标签编辑弹窗（右键「标签…」）：懒建新建输入框，记录目标条目相对路径。
    pub(super) fn open_tag_dialog(
        &mut self,
        window: &mut Window,
        rel_path: &str,
        cx: &mut Context<Self>,
    ) {
        // 标签写项目库属写操作，只读模式拒绝。
        if self.host.read_only() {
            self.host
                .notice(tr("只读模式：不能修改标签").to_string(), cx);
            return;
        }
        if self.scratchpad.borrow().tag_new_input.is_none() {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder(tr("新标签名，点添加")));
            self.scratchpad.borrow_mut().tag_new_input = Some(input);
        }
        self.scratchpad.borrow_mut().tag_dialog = Some(rel_path.to_string());
        cx.notify();
    }
    /// 书签分区展开/收起（2026-11-25 书签管理面）。展开即触发惰性扫描（见
    /// [`Self::ensure_bookmarks_loaded`]）；收起不取消在途任务（结果回填无害）。
    pub(super) fn toggle_bookmarks_section(&mut self, cx: &mut Context<Self>) {
        {
            let mut v = self.scratchpad.borrow_mut();
            v.bookmarks_expanded = !v.bookmarks_expanded;
        }
        self.ensure_bookmarks_loaded(cx);
        cx.notify();
    }
    /// 书签分区展开且未加载时入队扫描（render 路径调用，与根加载同款「只入队 +
    /// 起轮询」模式；空结果也置 `bookmarks_loaded`，不反复扫）。
    pub(super) fn ensure_bookmarks_loaded(&self, cx: &mut Context<Self>) {
        let need = {
            let v = self.scratchpad.borrow();
            v.bookmarks_expanded && !v.bookmarks_loading && !v.bookmarks_loaded
        };
        if !need {
            return;
        }
        let Some(root) = self.host.project_root() else {
            return;
        };
        self.scratchpad.borrow_mut().bookmarks_loading = true;
        scratchpad_jobs::enqueue_bookmarks(&root);
        self.ensure_scratchpad_pump(cx);
    }
    /// 关闭标签编辑弹窗。
    pub(super) fn close_tag_dialog(&mut self, cx: &mut Context<Self>) {
        self.scratchpad.borrow_mut().tag_dialog = None;
        cx.notify();
    }
    /// 勾选/取消一个标签（attach / detach；随后重读该条目标签更新缓存）。
    pub(super) fn toggle_entry_tag(
        &mut self,
        rel_path: &str,
        tag_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.host.project_root() else {
            return;
        };
        let store = ScratchpadStore::new(root);
        let attached = self
            .scratchpad
            .borrow()
            .entry_tags
            .get(rel_path)
            .map(|tags| tags.iter().any(|t| t.id == tag_id))
            .unwrap_or(false);
        let result = if attached {
            store.detach_tag(rel_path, tag_id)
        } else {
            store.attach_tag(rel_path, tag_id)
        };
        if let Err(e) = result {
            self.host.notice(format!("标签操作失败：{e}"), cx);
            return;
        }
        let fresh = store.tags_of_entry(rel_path).unwrap_or_default();
        let mut view = self.scratchpad.borrow_mut();
        view.entry_tags.insert(rel_path.to_string(), fresh);
        cx.notify();
    }
    /// 新建标签并打标（打标弹窗「添加」）：create_project_tag + attach；更新字典与条目缓存。
    pub(super) fn create_entry_tag(&mut self, rel_path: &str, cx: &mut Context<Self>) {
        let name = self
            .scratchpad
            .borrow()
            .tag_new_input
            .as_ref()
            .map(|i| i.read(cx).value().trim().to_string())
            .unwrap_or_default();
        if name.is_empty() {
            return;
        }
        let Some(root) = self.host.project_root() else {
            return;
        };
        let store = ScratchpadStore::new(root);
        let tag = match store.create_project_tag(&name) {
            Ok(tag) => tag,
            Err(e) => {
                self.host.notice(format!("新建标签失败：{e}"), cx);
                return;
            }
        };
        if let Err(e) = store.attach_tag(rel_path, &tag.id) {
            self.host.notice(format!("打标失败：{e}"), cx);
            return;
        }
        let mut view = self.scratchpad.borrow_mut();
        view.project_tags.push(tag.clone());
        view.entry_tags
            .entry(rel_path.to_string())
            .or_default()
            .push(tag);
        cx.notify();
    }
    /// 设置标签筛选（筛选下拉选中某标签）。
    pub(super) fn set_tag_filter(&mut self, tag_id: &str, cx: &mut Context<Self>) {
        self.scratchpad.borrow_mut().tag_filter = Some(tag_id.to_string());
        cx.notify();
    }
    /// 清空标签筛选（筛选下拉「全部」）。
    pub(super) fn clear_tag_filter(&mut self, cx: &mut Context<Self>) {
        self.scratchpad.borrow_mut().tag_filter = None;
        cx.notify();
    }
    /// 从回收站还原指定条目。
    pub(super) fn restore_scratchpad_trash(&mut self, trash_id: String, cx: &mut Context<Self>) {
        let result = match self.scratchpad_store() {
            Ok((store, rt)) => rt
                .block_on(store.restore_from_trash(&trash_id))
                .map(|_| ())
                .map_err(|e| e.to_string()),
            Err(e) => Err(e),
        };
        let mut view = self.scratchpad.borrow_mut();
        match result {
            Ok(()) => view.loaded = false,
            Err(e) => view.error = Some(format!("还原失败: {e}")),
        }
        drop(view);
        cx.notify();
    }
    /// 清空回收站（删的是可能很大的 payload，故入队后台）。
    pub(super) fn empty_scratchpad_trash(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.host.project_root() else {
            self.scratchpad.borrow_mut().error = Some("未打开项目".to_string());
            cx.notify();
            return;
        };
        scratchpad_jobs::enqueue_empty_trash(&root);
        self.ensure_scratchpad_pump(cx);
        cx.notify();
    }
    /// 移除外部引用。
    pub(super) fn remove_scratchpad_reference(&mut self, alias: String, cx: &mut Context<Self>) {
        let result = match self.scratchpad_store() {
            Ok((store, rt)) => rt
                .block_on(store.remove_external_reference(&alias))
                .map_err(|e| e.to_string()),
            Err(e) => Err(e),
        };
        let mut view = self.scratchpad.borrow_mut();
        match result {
            Ok(()) => {
                view.loaded = false;
                // 引用没了：它的目录浏览缓存与展开态一并作废（键是绝对路径，留着只会泄漏）。
                view.ref_dirs_expanded.clear();
                view.ref_dir_nodes.clear();
            }
            Err(e) => view.error = Some(format!("移除引用失败: {e}")),
        }
        drop(view);
        cx.notify();
    }
    /// 重新引用（失效引用专用）：选新路径 → 只改路径，别名不变。
    pub(super) fn relink_scratchpad_reference(
        &mut self,
        alias: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.host.read_only() {
            self.host
                .notice(tr("只读模式：不允许修改引用").to_string(), cx);
            cx.notify();
            return;
        }
        let entity = cx.entity();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: false,
            prompt: Some("选择引用目标（文件或目录）".into()),
        });
        window
            .spawn(cx, async move |cx| {
                if let Ok(Ok(Some(paths))) = receiver.await
                    && let Some(path) = paths.into_iter().next()
                {
                    let _ = cx.update(|_window, cx| {
                        entity.update(cx, |this, cx| this.apply_scratchpad_relink(alias, path, cx));
                    });
                }
            })
            .detach();
    }
    /// 写入新的引用路径（`relink_scratchpad_reference` 选定路径后的落盘步骤）。
    pub(super) fn apply_scratchpad_relink(
        &mut self,
        alias: String,
        path: std::path::PathBuf,
        cx: &mut Context<Self>,
    ) {
        let result = match self.scratchpad_store() {
            Ok((store, rt)) => rt
                .block_on(store.update_external_reference_path(&alias, path))
                .map_err(|e| e.to_string()),
            Err(e) => Err(e),
        };
        let mut view = self.scratchpad.borrow_mut();
        match result {
            Ok(()) => {
                view.loaded = false;
                // 目标换了：旧的目录浏览缓存与展开态一律作废（路径键已不成立）。
                view.ref_dirs_expanded.clear();
                view.ref_dir_nodes.clear();
            }
            Err(e) => view.error = Some(format!("重新引用失败: {e}")),
        }
        drop(view);
        cx.notify();
    }

    /// 引用目录树：展开 / 收起一个外部目录（W3，2026-12-10）。
    ///
    /// 只切展开态并（首次）入队一层读取；**不做递归预读**——引用可能是盘符根，
    /// 递归会把整棵树拖进内存，而这里只是「看一眼目录里有什么」。
    pub(super) fn toggle_scratchpad_ref_dir(
        &mut self,
        dir: std::path::PathBuf,
        cx: &mut Context<Self>,
    ) {
        let collapsed = {
            let mut v = self.scratchpad.borrow_mut();
            if v.ref_dirs_expanded.remove(&dir) {
                true
            } else {
                v.ref_dirs_expanded.insert(dir.clone());
                false
            }
        };
        if !collapsed {
            self.ensure_scratchpad_ref_dir(dir, cx);
        }
        cx.notify();
    }

    /// 展开态目录缺缓存时入队读取（已加载 / 加载中 / 上次失败都不自动重入队，
    /// 失败由行内「重试」显式触发 [`Self::retry_scratchpad_ref_dir`]）。
    ///
    /// 与 [`Self::ensure_bookmarks_loaded`] 同款「render 路径只入队」模式；缓存的
    /// 生命周期由根加载收口（`apply_scratchpad_loads` 只保留仍被引用的分支），
    /// 所以这里的「缺缓存就补」不会读到已经失效的引用路径。
    pub(super) fn ensure_scratchpad_ref_dir(
        &self,
        dir: std::path::PathBuf,
        cx: &mut Context<Self>,
    ) {
        let need = {
            let v = self.scratchpad.borrow();
            match v.ref_dir_nodes.get(&dir) {
                Some(node) => node.children.is_none() && !node.loading && node.error.is_none(),
                None => true,
            }
        };
        if !need {
            return;
        }
        {
            let mut v = self.scratchpad.borrow_mut();
            let node = v.ref_dir_nodes.entry(dir.clone()).or_default();
            node.loading = true;
            node.error = None;
        }
        scratchpad_jobs::enqueue_ref_dir_load(&dir);
        self.ensure_scratchpad_pump(cx);
    }

    /// 重试一次读取失败的外部目录（丢掉失败节点再入队）。
    pub(super) fn retry_scratchpad_ref_dir(
        &mut self,
        dir: std::path::PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.scratchpad.borrow_mut().ref_dir_nodes.remove(&dir);
        self.ensure_scratchpad_ref_dir(dir, cx);
        cx.notify();
    }

    /// 刷新一个外部目录的内容（W3 余项，2026-12-11）。
    ///
    /// 外部目录不归本模块的 watcher 管（watch 只盯草稿模块根），所以在应用外新增 /
    /// 删除文件不会自己冒出来——以前只能收起再展开。刷新 = 丢掉这棵分支的缓存
    /// （含下钻过的子目录，否则子目录还是旧内容）→ 仍展开就重读这一层；
    /// 收起状态只清缓存，等下次展开自然重读（不在看不见的地方白读一次盘）。
    pub(super) fn refresh_scratchpad_ref_dir(
        &mut self,
        dir: std::path::PathBuf,
        cx: &mut Context<Self>,
    ) {
        let expanded = {
            let mut v = self.scratchpad.borrow_mut();
            prune_ref_dir_branch(&mut v.ref_dir_nodes, &dir);
            v.ref_dirs_expanded.contains(&dir)
        };
        if expanded {
            self.ensure_scratchpad_ref_dir(dir, cx);
        }
        cx.notify();
    }
}
