//! Load / lazy-load / watch poll / pump / operation backfill / toolbar + inputs.
//
//! Split out of `actions.rs` (W5) - pure move, behavior unchanged;
//! 渲染期零 I/O 的纪律沿用原模块（见 scratchpad-architecture.md §13.1 K1c）。

use shared::i18n::tr;
use super::*;


impl ScratchpadView {
    /// 请求重载草稿箱（渲染与事件路径共用）：**只入队 + 起轮询，不做 I/O**。
    ///
    /// 实际读盘在 `scratchpad_jobs` 的工作线程；结果由 [`Self::apply_scratchpad_loads`] 回填。
    /// 重载时保留已展开子目录（在后台重新拉取），避免「操作后展开态看起来空了」。
    pub(super) fn request_scratchpad_load(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.host.project_root() else {
            // 项目关闭：停掉监控（不再关心旧项目的目录事件）。
            self.scratchpad_watch = None;
            let mut view = self.scratchpad.borrow_mut();
            view.loaded = true;
            view.loading = false;
            // 失效在途结果：项目已关闭，旧项目的加载结果不得回填。
            view.load_seq = scratchpad_jobs::invalidate_loads();
            view.error = Some("未打开项目：草稿箱根即项目目录，请先打开项目。".to_string());
            view.entries.clear();
            view.children.clear();
            view.external_refs.clear();
            view.trash.clear();
            return;
        };
        self.ensure_scratchpad_watch(&root, cx);
        let parents: Vec<String> = self.scratchpad.borrow().children.keys().cloned().collect();
        let seq = scratchpad_jobs::enqueue_root_load(&root, parents);
        // 本次重拉已覆盖“此刻之前的全部改动”（含我们自己刚写的文件），
        // 清掉标记避免紧接着再来一次多余的重拉。
        if let Some(watcher) = &self.scratchpad_watch {
            let _ = watcher.take_changed();
        }
        {
            let mut view = self.scratchpad.borrow_mut();
            // `loaded` = 已受理本次请求（防渲染帧重复入队）；加载中状态另行标记。
            view.loaded = true;
            view.loading = true;
            view.load_seq = seq;
            view.error = None;
        }
        self.ensure_scratchpad_pump(cx);
    }
    /// 确保草稿箱目录监控在跑（项目根变化时换监控点）。
    ///
    /// 注册监控是一次轻量 OS 调用（不读盘），且只在「项目根首次出现或变化」时发生，
    /// 因此放在请求加载路径（不在渲染循环里反复执行）。
    pub(super) fn ensure_scratchpad_watch(
        &mut self,
        root: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        let dir = root.join(crate::MODULE_DIR_NAME);
        if self
            .scratchpad_watch
            .as_ref()
            .map(|w| w.dir() == dir.as_path())
            .unwrap_or(false)
        {
            return;
        }
        match crate::ScratchpadWatcher::start(dir) {
            Ok(watcher) => self.scratchpad_watch = Some(watcher),
            Err(e) => {
                // 监控失败不影响使用（只是不能自动刷新）：降级为手动 `↻`。
                tracing::warn!("[Scratchpad] 目录监控启动失败，将退化为手动刷新: {e}");
                self.scratchpad_watch = None;
                return;
            }
        }
        self.ensure_scratchpad_watch_poll(cx);
    }
    /// 刷新「编辑器脏文档」缓存；有变化返回 `true`（调用方据此重绘）。
    ///
    /// 脏点的判据在编辑器手里（哪些文档有未保存修改），草稿箱只经宿主端口要一份
    /// 绝对路径集合——不依赖 `editor` crate。与目录监控同拍调用，不在 `render` 里碰宿主。
    pub(super) fn refresh_dirty_cache(&self) -> bool {
        let now: HashSet<String> = self
            .host
            .dirty_files()
            .into_iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        let mut cache = self.dirty_seen.borrow_mut();
        if **cache == now {
            return false;
        }
        *cache = Rc::new(now);
        true
    }
    /// 启动监控轮询（常驻任务：每 ~1.2 s 看一次变更标记，有变化就重拉一次）。
    ///
    /// 轮询而非“事件驱动立即重拉”，是为了**去抖**：编辑器保存一次常触发多条 OS 事件，
    /// 立即刷新会把 UI 打成刷新循环。
    ///
    /// 同一拍里若结果面板还开着，还会用同一套查询/开关重跑一次搜索（K4）。
    pub(super) fn ensure_scratchpad_watch_poll(&self, cx: &mut Context<Self>) {
        if let Some(task) = self.scratchpad_watch_poll.borrow().as_ref()
            && !task.is_ready() {
                return;
            }
        let weak = cx.entity().downgrade();
        let executor = cx.background_executor().clone();
        let task = cx.spawn(async move |_this, cx| {
            loop {
                executor.timer(std::time::Duration::from_millis(1200)).await;
                let action = weak.update(cx, |this, cx| {
                    // 拖放提示条残留兜底：`on_file_drop_exit` / `on_mouse_exit`
                    // 都可能在拖放会话异常结束时收不到（例如拖到其它窗口松开，
                    // 或平台只发 `Ended` 不发 `Exited`）。置位超过 5 s 仍无新
                    // 动作 → 强制复位，避免「松开以导入」提示条永远挂在那里。
                    {
                        let mut state = this.scratchpad.borrow_mut();
                        if state.external_drag_over
                            && state.external_drag_since.is_some_and(|since| {
                                since.elapsed() > std::time::Duration::from_secs(5)
                            })
                        {
                            state.external_drag_over = false;
                            state.external_drag_count = 0;
                            state.external_drag_since = None;
                            cx.notify();
                        }
                    }
                    // 脏点与目录监控同一拍：编辑器里存/改都会让这个集合变。
                    let dirty_changed = this.refresh_dirty_cache();
                    // 书签 sidecar 落在 `.RSmeta/scratchpad/meta/`（watcher 不监听该目录），
                    // 编辑器保存书签后由宿主置位。这里只作废书签分区缓存，不重拉文件列表
                    // —— 文件本身没变，重拉一次列表是白扫盘。
                    let bookmarks_dirty = scratchpad_jobs::take_bookmarks_dirty();
                    if bookmarks_dirty {
                        let mut v = this.scratchpad.borrow_mut();
                        if v.bookmarks_expanded {
                            v.bookmarks_loaded = false;
                        }
                    }
                    let changed = this
                        .scratchpad_watch
                        .as_ref()
                        .map(|w| w.take_changed())
                        .unwrap_or(false);
                    if !changed {
                        return dirty_changed || bookmarks_dirty;
                    }
                    // 正在内联编辑（新建/重命名）或已有加载在途：本次不打断，留给下一拍。
                    {
                        let view = this.scratchpad.borrow();
                        if view.edit.is_some() || view.loading {
                            return dirty_changed;
                        }
                    }
                    this.scratchpad.borrow_mut().loaded = false;
                    // 书签分区开着 → 外部改动后 sidecar 可能已变（增删书签/删文件），
                    // 置「未加载」，下一帧 render 重新入队扫描（与列表重拉同一时机）。
                    {
                        let mut v = this.scratchpad.borrow_mut();
                        if v.bookmarks_expanded {
                            v.bookmarks_loaded = false;
                        }
                    }
                    // C-4：外部改动 + 编辑器里有未保存修改 → 冲突（差异在后台算）。
                    if this.detect_scratchpad_conflicts(cx) {
                        this.ensure_scratchpad_pump(cx);
                    }
                    // 结果面板若还开着，顺带重跑一次搜索：外部改动后旧的命中列表已是快照。
                    let pending_search = this.active_search.clone();
                    if let Some((query, is_regex, case_sensitive)) = pending_search
                        && let Some(root) = this.host.project_root() {
                            let read = |i: &Option<Entity<InputState>>, cx: &mut Context<Self>| {
                                i.as_ref()
                                    .map(|e| e.read(cx).value().trim().to_string())
                                    .filter(|s| !s.is_empty())
                            };
                            let (include, exclude) = {
                                let v = this.scratchpad.borrow();
                                (
                                    read(&v.search_include_input, cx),
                                    read(&v.search_exclude_input, cx),
                                )
                            };
                            let whole_word = {
                                let v = this.scratchpad.borrow();
                                v.search_word
                            };
                            scratchpad_jobs::enqueue_search(
                                &root,
                                &query,
                                case_sensitive,
                                is_regex,
                                whole_word,
                                include,
                                exclude,
                            );
                            this.ensure_scratchpad_pump(cx);
                        }
                    true
                });
                match action {
                    Ok(true) => {
                        if weak.update(cx, |_, cx| cx.notify()).is_err() {
                            return;
                        }
                    }
                    Ok(false) => {}
                    Err(_) => return,
                }
            }
        });
        *self.scratchpad_watch_poll.borrow_mut() = Some(task);
    }
    /// 启动草稿箱加载结果轮询（已有存活任务时不重复启动）。
    pub fn ensure_scratchpad_pump(&self, cx: &mut Context<Self>) {
        if let Some(task) = self.scratchpad_pump.borrow().as_ref()
            && !task.is_ready() {
                return;
            }
        let weak = cx.entity().downgrade();
        let executor = cx.background_executor().clone();
        let task = cx.spawn(async move |_this, cx| {
            loop {
                executor.timer(std::time::Duration::from_millis(60)).await;
                let loads = scratchpad_jobs::drain_loads();
                if !loads.is_empty()
                    && weak
                        .update(cx, |this, cx| this.apply_scratchpad_loads(loads, cx))
                        .is_err()
                {
                    return;
                }
                let dirs = scratchpad_jobs::drain_dirs();
                if !dirs.is_empty()
                    && weak
                        .update(cx, |this, cx| this.apply_scratchpad_dirs(dirs, cx))
                        .is_err()
                {
                    return;
                }
                let ref_dirs = scratchpad_jobs::drain_ref_dirs();
                if !ref_dirs.is_empty()
                    && weak
                        .update(cx, |this, cx| this.apply_scratchpad_ref_dirs(ref_dirs, cx))
                        .is_err()
                {
                    return;
                }
                let ops = scratchpad_jobs::drain_ops();
                if !ops.is_empty()
                    && weak
                        .update(cx, |this, cx| this.apply_scratchpad_ops(ops, cx))
                        .is_err()
                {
                    return;
                }
                if !scratchpad_jobs::has_pending() {
                    // 多等一拍确认没有新任务（render 可能刚入队）。
                    executor.timer(std::time::Duration::from_millis(120)).await;
                    if !scratchpad_jobs::has_pending() {
                        break;
                    }
                }
            }
        });
        *self.scratchpad_pump.borrow_mut() = Some(task);
    }
    /// 回填模块根加载结果（主线程）：丢弃过期序号，写入条目/引用/回收站/子目录缓存。
    pub(super) fn apply_scratchpad_loads(
        &mut self,
        results: Vec<scratchpad_jobs::LoadResult>,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        {
            let mut view = self.scratchpad.borrow_mut();
            // 同一帧可能收到多份（连续重载）：只应用最新序号。
            let newest = results.iter().map(|r| r.seq).max().unwrap_or(0);
            if newest < view.load_seq {
                return;
            }
            for r in results.into_iter().filter(|r| r.seq == newest) {
                match r.entries {
                    Ok(entries) => {
                        view.entries = entries;
                        view.external_refs = r.refs;
                        view.trash = r.trash;
                        view.children = r.children.into_iter().collect();
                        view.error = None;
                        // 引用目录浏览缓存只保留「仍挂在某条引用下面」的分支：引用被移除、
                        // 或改了个路径，它旧键下的节点与展开态在这里一并作废（不让缓存随
                        // 增删引用无限长）。**不整体清空**——文件操作会频繁触发重载，
                        // 清空等于把用户刚展开的分支反复折回去。
                        let ref_roots: Vec<_> = view
                            .external_refs
                            .iter()
                            .map(|r| r.path.clone())
                            .collect();
                        view.ref_dir_nodes
                            .retain(|dir, _| ref_roots.iter().any(|root| dir.starts_with(root)));
                        view.ref_dirs_expanded
                            .retain(|dir| ref_roots.iter().any(|root| dir.starts_with(root)));
                        // 标签字典回填（统一规格 §7.3）：项目标签 + 条目关联一次读全；
                        // 失败降级为空（标签是索引，读不到不阻断树加载）。
                        if let Some(root) = self.host.project_root() {
                            let store = ScratchpadStore::new(root);
                            if let Ok(tags) = store.list_project_tags() {
                                view.project_tags = tags;
                            }
                            if let Ok(by_entry) = store.tags_by_entry() {
                                view.entry_tags = by_entry;
                            }
                        }
                    }
                    Err(e) => {
                        view.error = Some(format!("加载草稿箱失败: {e}"));
                    }
                }
                changed = true;
            }
            if changed {
                // 已应用最新序号（更晚的请求会走上面的 early return），加载态结束。
                view.loading = false;
            }
        }
        if changed {
            cx.notify();
        }
    }
    /// 回填子目录懒加载结果（主线程）。
    pub(super) fn apply_scratchpad_dirs(
        &mut self,
        results: Vec<scratchpad_jobs::DirResult>,
        cx: &mut Context<Self>,
    ) {
        {
            let mut view = self.scratchpad.borrow_mut();
            for r in results {
                match r.result {
                    Ok(kids) => {
                        view.children.insert(r.parent, kids);
                    }
                    Err(e) => view.error = Some(format!("展开失败: {e}")),
                }
            }
        }
        cx.notify();
    }
    /// 回填外部引用目录的浏览结果（W3，主线程）：只写目录树缓存，不动草稿树状态。
    ///
    /// 失败留在节点上（行内「无法读取 + 重试」），不写全局 `error`——外部路径读不到
    /// 是本机环境问题，把整块面板打成错误态会盖掉草稿树的正常内容。
    pub(super) fn apply_scratchpad_ref_dirs(
        &mut self,
        results: Vec<scratchpad_jobs::RefDirResult>,
        cx: &mut Context<Self>,
    ) {
        {
            let mut view = self.scratchpad.borrow_mut();
            for r in results {
                let node = view.ref_dir_nodes.entry(r.dir).or_default();
                node.loading = false;
                match r.result {
                    Ok(payload) => {
                        node.children = Some(Rc::new(payload));
                        node.error = None;
                    }
                    Err(e) => {
                        node.children = None;
                        node.error = Some(e);
                    }
                }
            }
        }
        cx.notify();
    }
    /// 回填写操作 / 搜索替换结果（主线程）。
    ///
    /// 文案、刷新与通知都在这里统一处理：任务层只回传「做了什么 + 成功/失败」。
    pub(super) fn apply_scratchpad_ops(
        &mut self,
        results: Vec<scratchpad_jobs::OpResult>,
        cx: &mut Context<Self>,
    ) {
        let mut reload = false;
        let mut notice: Option<String> = None;
        let mut error: Option<String> = None;
        let mut search_view: Option<Option<ScratchpadSearchView>> = None;
        let mut close_diff = false;

        for result in results {
            match result {
                scratchpad_jobs::OpResult::Import { outcome } => match outcome {
                    Ok(()) => {
                        reload = true;
                        notice = Some(tr("已导入所选文件").to_string());
                    }
                    Err(e) => {
                        // 部分成功是可能的（逐个导入遇错即停），仍要刷新一次。
                        reload = true;
                        error = Some(format!("导入失败: {e}"));
                    }
                },
                scratchpad_jobs::OpResult::Paste { cut, outcome } => match outcome {
                    Ok(()) => {
                        reload = true;
                        if cut {
                            // 剪切粘贴成功才收起剪贴板（与同步版语义一致）。
                            self.scratchpad.borrow_mut().clipboard = None;
                        }
                        notice = Some(tr("已粘贴").to_string());
                    }
                    Err(e) => {
                        reload = true;
                        error = Some(format!("粘贴失败: {e}"));
                    }
                },
                scratchpad_jobs::OpResult::EmptyTrash { outcome } => match outcome {
                    Ok(()) => {
                        reload = true;
                        self.scratchpad.borrow_mut().trash_expanded = false;
                        notice = Some(tr("回收站已清空").to_string());
                    }
                    Err(e) => error = Some(format!("清空回收站失败: {e}")),
                },
                scratchpad_jobs::OpResult::Search {
                    query,
                    is_regex,
                    case_sensitive,
                    replaced,
                    outcome,
                } => match outcome {
                    Ok(payload) => {
                        if let Some((total, files)) = replaced {
                            // 有文件因「预览后被改过」被跳过时必须说出来：静默少改等于骗人。
                            if payload.skipped > 0 {
                                notice = Some(format!(
                                    "已替换 {total} 处（{files} 个文件），{} 个文件因预览后被改动而跳过",
                                    payload.skipped
                                ));
                            } else {
                                notice = Some(format!("已替换 {total} 处（{files} 个文件）"));
                            }
                        }
                        search_view = Some(Some(search_view_from_payload(
                            query,
                            is_regex,
                            case_sensitive,
                            payload,
                        )));
                        error = None;
                    }
                    Err(e) => match replaced {
                        // 替换任务失败：提示走通知栏（结果栏保持旧内容）。
                        Some(_) => notice = Some(format!("替换失败: {e}")),
                        None => {
                            search_view = Some(None);
                            error = Some(format!("搜索失败: {e}"));
                        }
                    },
                },
                // 替换预览回填：弹窗从「正在统计」切到清单；无命中直接关窗并说明。
                scratchpad_jobs::OpResult::ReplacePlan { request, outcome } => {
                    let mut view = self.scratchpad.borrow_mut();
                    // 用户已取消 / 已改参数重开：这份结果作废，不能把旧计划塞回弹窗。
                    let matches_current = view
                        .replace_review
                        .as_ref()
                        .is_some_and(|review| review.request == request);
                    if !matches_current {
                        continue;
                    }
                    match outcome {
                        Ok(plan) if plan.is_empty() => {
                            view.replace_review = None;
                            notice = Some(tr("没有可替换的命中").to_string());
                        }
                        Ok(plan) => {
                            if let Some(review) = view.replace_review.as_mut() {
                                review.plan = Some(plan);
                            }
                        }
                        Err(e) => {
                            view.replace_review = None;
                            error = Some(format!("替换预览失败: {e}"));
                        }
                    }
                }
                scratchpad_jobs::OpResult::Diff {
                    relative_path,
                    outcome,
                } => match outcome {
                    Ok(diff) => {
                        // 内容一致 → 不是真冲突（外部改动已被写回 / 就是自己写的），直接撤掉提示。
                        let real = diff.lines.iter().any(|l| l.kind != DiffLineKind::Unchanged);
                        let mut view = self.scratchpad.borrow_mut();
                        if real {
                            if let Some(slot) = view
                                .conflicts
                                .iter_mut()
                                .find(|c| c.relative == relative_path)
                            {
                                slot.diff = Some(diff);
                            }
                        } else {
                            view.conflicts.retain(|c| c.relative != relative_path);
                            if view.shown_diff.as_deref() == Some(relative_path.as_str()) {
                                view.shown_diff = None;
                                close_diff = true;
                            }
                        }
                    }
                    Err(e) => {
                        self.scratchpad
                            .borrow_mut()
                            .conflicts
                            .retain(|c| c.relative != relative_path);
                        error = Some(format!("差异计算失败: {e}"));
                    }
                },
                // 书签管理面扫描回填：分区行数据 + 便签；失败进状态栏不静默。
                scratchpad_jobs::OpResult::Bookmarks { outcome } => {
                    let mut view = self.scratchpad.borrow_mut();
                    view.bookmarks_loading = false;
                    view.bookmarks_loaded = true;
                    match outcome {
                        Ok(rows) => view.bookmarks = rows,
                        Err(e) => error = Some(format!("书签扫描失败: {e}")),
                    }
                },
            }
        }

        if close_diff {
            self.host.show_diff(None, cx);
        }

        {
            let mut view = self.scratchpad.borrow_mut();
            if reload {
                view.loaded = false;
                if error.is_none() {
                    view.error = None;
                }
            }
            if let Some(e) = error {
                view.error = Some(e);
            }
        }
        if let Some(view) = search_view {
            self.active_search = view
                .as_ref()
                .map(|v| (v.query.clone(), v.is_regex, v.case_sensitive));
            // 侧栏搜索结果树数据源：完整结果视图落地到状态（中央面板仍走宿主投递）。
            {
                let mut v = self.scratchpad.borrow_mut();
                v.search_view = view.clone();
                // 命中明细展开集合：清掉已不在结果里的文件（替换/重搜后旧展开失效）。
                if let Some(vw) = &view {
                    let alive: std::collections::HashSet<String> =
                        vw.hits.iter().map(|h| h.file.clone()).collect();
                    v.search_expanded.retain(|f| alive.contains(f));
                } else {
                    v.search_expanded.clear();
                }
            }
            // 侧栏搜索面板统计行（VSCode「N 文件中有 M 个结果」）：从结果载荷取数。
            // 文件数 = 去重（hits 的 file 是相对路径）；命中数 = hits 总条数；扫描数 = scanned。
            self.scratchpad.borrow_mut().search_stats = view.as_ref().map(|v| {
                let mut seen = std::collections::HashSet::new();
                for h in &v.hits {
                    seen.insert(h.file.as_str());
                }
                (seen.len(), v.hits.len(), v.scanned)
            });
            self.host.show_search_results(view, cx);
            self.host.notify_host(cx);
        }
        if let Some(text) = notice {
            self.host.notice(text, cx);
        }
        cx.notify();
    }
    /// 构建草稿箱存储 + 运行时（未打开项目时报错）。
    pub(super) fn scratchpad_store(
        &self,
    ) -> Result<(ScratchpadStore, tokio::runtime::Runtime), String> {
        let root = self
            .host
            .project_root()
            .ok_or_else(|| "未打开项目".to_string())?;
        let rt = tokio::runtime::Runtime::new().map_err(|e| format!("运行时错误: {e}"))?;
        Ok((ScratchpadStore::new(root), rt))
    }
    /// 自定义工具栏面板发出的一次布局改动：改权威布局 → 变了就落盘 → 出帧
    ///
    /// 回调只经这一个入口（面板按行挂 [`ScratchpadToolbarOp`]）。与编辑器同款语义：
    /// 只有真的改了才写设置（`persist_toolbar_cfg` 写的是编码串，没变就不该动磁盘）；
    /// 没变化（边缘移动 / 项不在布局里）也 `notify`，让面板上的控件回弹到实际态。
    pub(super) fn apply_toolbar_op(
        &mut self,
        op: ScratchpadToolbarOp,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use toolbar_ui::ToolbarOp;
        let changed = {
            let mut v = self.scratchpad.borrow_mut();
            match op {
                ToolbarOp::SetVisible { id, on } => v.toolbar.set_visible(id, on),
                ToolbarOp::ToggleCollapsed { group } => v.toolbar.toggle_collapsed(group).is_some(),
                ToolbarOp::MoveItem { group, id, step } => v.toolbar.move_item(group, id, step),
                ToolbarOp::MoveItemTo { group, id, edge } => {
                    v.toolbar.move_item_to(group, id, edge)
                }
                ToolbarOp::MoveNode { node, step } => v.toolbar.move_node(node, step),
                ToolbarOp::MoveNodeTo { node, edge } => v.toolbar.move_node_to(node, edge),
                // 分槽工具栏的核心动作：整组 / 独立项换右区或回左区
                ToolbarOp::Flip { node } => v.toolbar.flip_side(node),
                ToolbarOp::SplitAfter { group, item } => {
                    v.toolbar.split_group_after(group, item).is_some()
                }
                ToolbarOp::MergeWithNext { group } => v.toolbar.merge_with_next(group),
                // 画法：草稿箱是分槽工具栏，三态同样适用（形态落库走同一份 cfg）
                ToolbarOp::SetGroupRender { group, render } => {
                    v.toolbar.set_group_render(group, render)
                }
                // 草稿箱没有"全局默认"：重置就是回出厂（左 6 右 2）
                ToolbarOp::Reset => {
                    v.toolbar = scratchpad_toolbar::factory_layout();
                    true
                }
                // 面板上没摆「设为默认」（`save_default_label: None`），这条到不了
                ToolbarOp::SaveAsDefault => false,
            }
        };
        if changed {
            self.persist_toolbar_cfg(cx);
        }
        cx.notify();
        changed
    }
    /// 懒创建草稿箱输入框（名称内联编辑 + 文件名过滤）并订阅事件。
    pub(super) fn ensure_scratchpad_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scratchpad.borrow().name_input.is_some() {
            return;
        }
        let name_input = cx.new(|cx| InputState::new(window, cx));
        let name_sub = cx.subscribe_in(
            &name_input,
            window,
            |this, _e, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.commit_scratchpad_edit(window, cx);
                }
            },
        );
        let search_input = cx.new(|cx| {
            // #32/#5 初始（文件过滤）搜索框提示词：搜索文件名或文件夹名（与内容搜索态区分）。
            InputState::new(window, cx).placeholder(tr("搜索文件名或文件夹名"))
        });
        let search_sub = cx.subscribe_in(
            &search_input,
            window,
            |_this, _e, ev: &InputEvent, _w, cx| {
                // #5 初始过滤框 Enter 仅作为过滤确认（过滤本身实时）；内容搜索由
                // `content_search_input`（搜索面板查询框）独立触发。
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        // #5 内容搜索查询输入：搜索面板打开后独立于文件过滤框，placeholder「搜索文件内容」。
        let content_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索文件内容")));
        let content_search_sub = cx.subscribe_in(
            &content_search_input,
            window,
            |this, _e, ev: &InputEvent, _w, cx| match ev {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => this.run_scratchpad_content_search(cx),
                _ => {}
            },
        );
        // VSCode 搜索面板形态（2026-10-10 对齐）：替换输入在搜索框正下方，
        // 包含/排除文件 glob 输入在高级选项里（展开后显示）。
        let replace_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("替换")));
        let replace_sub = cx.subscribe_in(
            &replace_input,
            window,
            |this, _e, ev: &InputEvent, _w, cx| match ev {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => this.replace_scratchpad_all(cx),
                _ => {}
            },
        );
        let include_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("包含的文件")));
        let exclude_input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("排除的文件")));
        // 添加外部引用弹窗（2026-10-12 原型「弹窗输入路径+别名」对齐）：路径 + 别名两个输入框。
        let ref_path_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("外部文件或目录路径")));
        let ref_alias_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("别名（默认取名称）")));
        // 导入弹窗（2026-11-28）：路径输入（多个路径分行或分号分隔）。
        let import_path_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr("文件或目录路径（多个用换行 / 分号分隔）"))
        });
        let mut view = self.scratchpad.borrow_mut();
        view.name_input = Some(name_input);
        view._name_sub = Some(name_sub);
        view.search_input = Some(search_input);
        view._search_sub = Some(search_sub);
        view.content_search_input = Some(content_search_input);
        view._content_search_sub = Some(content_search_sub);
        view.search_replace_input = Some(replace_input);
        view.search_include_input = Some(include_input);
        view.search_exclude_input = Some(exclude_input);
        view._search_replace_sub = Some(replace_sub);
        view.ref_path_input = Some(ref_path_input);
        view.ref_alias_input = Some(ref_alias_input);
        view.import_path_input = Some(import_path_input);
    }

    // ===== 标签（统一规格 §7.3：打标弹窗 / 筛选） =====
    //
    // 标签写项目库（`tags` + `scratchpad_tags`），是同步 SQLite 的**单次系统调用**（微秒级，
    // K1c 口径同新建/重命名）；读取在加载回填时一次读全缓存进状态，事件路径不再开库。
}
