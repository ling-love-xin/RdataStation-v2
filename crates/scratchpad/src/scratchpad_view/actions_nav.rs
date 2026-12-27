//! Selection navigation, opening files, locations, view / archive requests.
//
//! Split out of `actions.rs` (W5) - pure move, behavior unchanged;
//! 渲染期零 I/O 的纪律沿用原模块（见 scratchpad-architecture.md §13.1 K1c）。

use super::*;

impl ScratchpadView {
    /// 请求在中央编辑器中打开草稿文件（双击 / Enter / 右键「打开」共用）。
    ///
    /// 只把**绝对路径**交给宿主（`ScratchpadHost::open_in_editor`）；编辑器无根，
    /// 自己按路径判定模式与只读等级（Phase C 契约）。
    pub(super) fn request_open_scratchpad_file(&mut self, path: String, cx: &mut Context<Self>) {
        self.host.open_in_editor(std::path::PathBuf::from(path));
        self.host.notify_host(cx);
        cx.notify();
    }
    /// 请求在洞察面板里看这份草稿的数据统计（右键「查看统计」）。
    ///
    /// 与 [`Self::request_open_scratchpad_file`] 同理只给路径与显示名：能不能分析、
    /// 怎么取数都在宿主侧（`ScratchpadHost::view_stats`），草稿箱不依赖 `engine`。
    pub(super) fn request_view_stats(
        &mut self,
        path: String,
        label: String,
        cx: &mut Context<Self>,
    ) {
        self.host
            .view_stats(std::path::PathBuf::from(path), label, cx);
        self.host.notify_host(cx);
        cx.notify();
    }
    /// 请求把这几份草稿归档为存档（右键「归档为存档…」，M6 资产库）。
    ///
    /// 只把**绝对路径**交出去：归档的确认对话框（显示名 / 分组 / 标签继承 / 目标冲突）
    /// 在资产库那一侧，草稿箱不认识它（依赖方向见 `ScratchpadHost::archive_drafts`）。
    pub(super) fn request_archive_drafts(
        &mut self,
        paths: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let paths: Vec<std::path::PathBuf> =
            paths.into_iter().map(std::path::PathBuf::from).collect();
        self.host.archive_drafts(paths, window, cx);
        self.host.notify_host(cx);
        cx.notify();
    }
    /// 懒加载子目录（展开文件夹时调用）：只入队 + 起轮询，结果由 `apply_scratchpad_dirs` 回填。
    pub(super) fn request_scratchpad_dir(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(root) = self.host.project_root() else {
            self.scratchpad.borrow_mut().error =
                Some("未打开项目：草稿箱根即项目目录，请先打开项目。".to_string());
            cx.notify();
            return;
        };
        scratchpad_jobs::enqueue_dir_load(&root, &path);
        self.ensure_scratchpad_pump(cx);
    }
    /// 在系统文件管理器中打开条目（需绝对路径）。
    pub(super) fn open_scratchpad_location(&mut self, path: String, cx: &mut Context<Self>) {
        let result = match self.scratchpad_store() {
            Ok((store, rt)) => rt
                .block_on(store.open_in_system_explorer(std::path::Path::new(&path)))
                .map_err(|e| e.to_string()),
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            self.scratchpad.borrow_mut().error = Some(format!("打开位置失败: {e}"));
            cx.notify();
        }
    }
    /// 在系统文件管理器中定位条目（需绝对路径）。
    pub(super) fn reveal_scratchpad_location(&mut self, path: String, cx: &mut Context<Self>) {
        let result = match self.scratchpad_store() {
            Ok((store, rt)) => rt
                .block_on(store.reveal_in_file_manager(std::path::Path::new(&path)))
                .map_err(|e| e.to_string()),
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            self.scratchpad.borrow_mut().error = Some(format!("在文件管理器中显示失败: {e}"));
            cx.notify();
        }
    }
    /// 当前可见行（渲染顺序）的条目路径，供键盘导航与滚动定位。
    pub(super) fn scratchpad_visible_keys(&self, cx: &App) -> Vec<String> {
        let view = self.scratchpad.borrow();
        let filter = view
            .search_input
            .as_ref()
            .map(|i| i.read(cx).value().trim().to_string())
            .unwrap_or_default();
        let (search_mode, search_regex, search_case) =
            (view.search_mode, view.search_regex, view.search_case);
        // 标签筛选（§7.3）：键盘导航与可见行同步（按筛选后的行序走）。
        let module_root = self
            .host
            .project_root()
            .map(|root| ScratchpadStore::new(root).scratchpad_dir().to_path_buf());
        let tag_filter = view.tag_filter.clone();
        let entry_tags = view.entry_tags.clone();
        let mut flat = Vec::new();
        flatten_scratchpad(
            &view.entries,
            0,
            &view.expanded,
            &view.children,
            view.sort,
            view.sort_desc,
            &filter,
            search_mode,
            search_regex,
            search_case,
            module_root.as_deref(),
            tag_filter.as_deref(),
            &entry_tags,
            &mut flat,
        );
        flat.into_iter()
            .map(|(_, e)| e.path.to_string_lossy().to_string())
            .collect()
    }
    /// 树内键盘导航（↑↓）：按可见行顺序移动单选，并把选中项滚到视口内。
    pub(super) fn scratchpad_move(&mut self, delta: isize, cx: &mut Context<Self>) {
        let keys = self.scratchpad_visible_keys(cx);
        if keys.is_empty() {
            return;
        }
        let current = {
            let view = self.scratchpad.borrow();
            view.anchor
                .clone()
                .or_else(|| view.selected.iter().next().cloned())
        };
        let position = current.and_then(|k| keys.iter().position(|key| key == &k));
        let next = match position {
            Some(i) => (i as isize + delta).clamp(0, keys.len() as isize - 1) as usize,
            // 无选中：↓ 取首项，↑ 取末项。
            None if delta >= 0 => 0,
            None => keys.len() - 1,
        };
        let key = keys[next].clone();
        {
            let mut view = self.scratchpad.borrow_mut();
            view.selected.clear();
            view.selected.insert(key.clone());
            view.anchor = Some(key);
        }
        self.scratchpad
            .borrow()
            .list_scroll
            .handle()
            .scroll_to_item(next, ScrollStrategy::Center);
        cx.notify();
    }
    /// Enter / →：文件夹展开折叠（展开时顺带懒加载）；文件在中央编辑器中打开。
    pub(super) fn scratchpad_open_selection(&mut self, cx: &mut Context<Self>) {
        let path = {
            let view = self.scratchpad.borrow();
            if view.selected.len() == 1 {
                view.selected.iter().next().cloned()
            } else {
                None
            }
        };
        let Some(path) = path else {
            return;
        };
        tracing::info!(
            path = %path,
            "【探针】草稿箱 scratchpad_open_selection 触发（打开/展开选中）"
        );
        let is_folder = self
            .scratchpad
            .borrow()
            .kind_of(&path)
            .map(|k| k == ScratchpadEntryKind::Folder)
            .unwrap_or(false);
        if !is_folder {
            // 文件：交给中央编辑器（同路径已打开只激活，不重读）。
            self.request_open_scratchpad_file(path.clone(), cx);
            return;
        }
        let needs_load = {
            let mut view = self.scratchpad.borrow_mut();
            if view.expanded.contains(&path) {
                view.expanded.remove(&path);
                false
            } else {
                view.expanded.insert(path.clone());
                !view.children.contains_key(&path)
            }
        };
        if needs_load {
            self.request_scratchpad_dir(path, cx);
        } else {
            cx.notify();
        }
    }
    /// 全选已加载条目（Ctrl+A）。
    pub(super) fn select_all_scratchpad(&mut self, cx: &mut Context<Self>) {
        fn walk(entries: &[ScratchpadEntry], out: &mut Vec<String>) {
            for e in entries {
                out.push(e.path.to_string_lossy().to_string());
                if let Some(kids) = &e.children {
                    walk(kids, out);
                }
            }
        }
        let mut keys = Vec::new();
        {
            let view = self.scratchpad.borrow();
            walk(&view.entries, &mut keys);
            for kids in view.children.values() {
                walk(kids, &mut keys);
            }
        }
        let mut view = self.scratchpad.borrow_mut();
        view.selected = keys.into_iter().collect();
        view.anchor = None;
        drop(view);
        cx.notify();
    }
}
