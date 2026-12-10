//! 状态变更与后台接线：加载 / 懒加载 / 监控轮询 / 冲突检测 / 编辑提交 / 删除与撤销 /
//! 剪贴板 / 外部引用 / 打开位置。
//!
//! 纪律：**渲染期零 I/O**——本模块的方法只入队后台任务（[`crate::jobs`]）并回填结果；
//! 少数单次系统调用（新建 / 重命名 / 引用增删改，微秒~毫秒级）保持同步回填（判据见
//! `scratchpad-architecture.md` §13.1 K1c）。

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

    /// C-4：外部改动之后，把「编辑器里有未保存修改」的草稿标成冲突，并在后台算内容差异。
    ///
    /// 判据是**内容**而不是 mtime：`diff_with_content` 全是 `Unchanged` 就说明不是真冲突
    /// （外部改动可能已被写回，或者就是我们自己写的）。返回是否发起了差异计算
    /// （调用方据此确保轮询在跑）。
    pub(super) fn detect_scratchpad_conflicts(&mut self, cx: &App) -> bool {
        let Some(root) = self.host.project_root() else {
            return false;
        };
        let dirty = self.host.dirty_files();
        if dirty.is_empty() {
            return false;
        }
        let store = ScratchpadStore::new(root.clone());
        // 先在只读借用里算出新冲突（+ 要拿给后台任务算差异的缓冲区内容）。
        let mut fresh: Vec<(ScratchpadConflict, String)> = Vec::new();
        {
            let view = self.scratchpad.borrow();
            for absolute in dirty {
                let Some(relative) = store.relative_path_of(&absolute) else {
                    continue;
                };
                // 已在冲突列表（差异算好了或还在算）就不重复入队。
                if view.conflicts.iter().any(|c| c.relative == relative) {
                    continue;
                }
                let Some(content) = self.host.draft_content(&absolute, cx) else {
                    continue;
                };
                fresh.push((
                    ScratchpadConflict {
                        relative,
                        absolute,
                        diff: None,
                    },
                    content,
                ));
            }
        }
        if fresh.is_empty() {
            return false;
        }
        let mut view = self.scratchpad.borrow_mut();
        for (conflict, content) in fresh {
            scratchpad_jobs::enqueue_diff(&root, &conflict.relative, content);
            view.conflicts.push(conflict);
        }
        true
    }

    /// C-4「查看差异」：把某份冲突的行级差异投给中央编辑区（差异还没算好就先提示）。
    pub(super) fn show_scratchpad_conflict_diff(
        &mut self,
        relative: String,
        cx: &mut Context<Self>,
    ) {
        let ready = {
            let view = self.scratchpad.borrow();
            view.conflicts
                .iter()
                .find(|c| c.relative == relative)
                .and_then(|c| c.diff.clone())
        };
        let Some(diff) = ready else {
            self.host.notice(tr("差异正在计算…").to_string(), cx);
            return;
        };
        self.scratchpad.borrow_mut().shown_diff = Some(relative.clone());
        self.host.show_diff(
            Some(ScratchpadDiffView {
                relative_path: relative,
                diff,
            }),
            cx,
        );
    }

    /// 文件属性面板（右键 → 属性）：收集元数据投给中央编辑区。
    ///
    /// 用户点名（2026-10-10）：树行 meta 只留大小；时间与连接信息进属性面板。
    /// 连接信息读 per-file sidecar（`file_meta` 的 preferred_connection，存连接 ID，
    /// 展示名由宿主翻译——2026-11-24 接通，此前是占位 `None`）。
    pub(super) fn show_scratchpad_file_info(&mut self, relative: String, cx: &mut Context<Self>) {
        let Some(root) = self.host.project_root() else {
            self.host.notice(tr("未打开项目").to_string(), cx);
            return;
        };
        let abs = root.join(crate::MODULE_DIR_NAME).join(&relative);
        let meta = std::fs::metadata(&abs);
        let (name, kind_label, size_label, modified_at, created_at) = match meta {
            Ok(m) => {
                let is_dir = m.is_dir();
                let size_label = if is_dir {
                    String::new()
                } else {
                    scratchpad_size_label(m.len())
                };
                let modified_at = m.modified().ok().map(Self::to_rfc3339);
                let created_at = m.created().ok().map(Self::to_rfc3339);
                (
                    scratchpad_basename(&relative),
                    if is_dir { "文件夹" } else { "文件" }.to_string(),
                    size_label,
                    modified_at,
                    created_at,
                )
            }
            Err(_) => (
                scratchpad_basename(&relative),
                "文件".to_string(),
                String::new(),
                None,
                None,
            ),
        };
        let extension = if kind_label == "文件" {
            std::path::Path::new(&relative)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_string()
        } else {
            String::new()
        };
        // 标签是索引（项目库 `scratchpad_tags`），不在文件元数据里——从内存那份按相对路径取。
        let tags: Vec<String> = self
            .scratchpad
            .borrow()
            .entry_tags
            .get(&relative)
            .map(|tags| tags.iter().map(|tag| tag.name.clone()).collect())
            .unwrap_or_default();
        // 数据库连接（2026-11-24 反馈④接通）：读 per-file sidecar 的 `file_meta`
        // （preferred_connection = 显式绑定优先、其次最近执行），填的是**连接 ID**；
        // 展示名由宿主在弹窗渲染时翻译（本 crate 不依赖 connection，下拉只在宿主手里）。
        // 右键是事件路径，一次小 JSON 读按 K1c 保持同步；任何一步失败退化为「无绑定」。
        let db_connection = self
            .scratchpad_store()
            .ok()
            .and_then(|(store, rt)| {
                rt.block_on(store.file_meta(&relative))
                    .ok()
                    .and_then(|meta| meta.preferred_connection().map(str::to_string))
            });
        // 文档级元数据（编辑器写入的两层）：宿主经接缝读，草稿箱只拿"组"来画。
        // 与上面 sidecar 的 `preferred_connection` 是两份信息：这里给的是完整分组
        // （便携层 / 本机层 / 现算），那边的单值留给既有那行「数据库连接」。
        let meta_groups = self.host.doc_meta_groups(std::path::Path::new(&abs));
        self.host.show_file_info(
            Some(ScratchpadFileInfoView {
                relative_path: relative,
                name,
                kind_label,
                extension,
                size_label,
                modified_at,
                created_at,
                db_connection,
                tags,
                meta_groups,
            }),
            cx,
        );
    }

    /// 系统时间 → RFC3339（属性面板展示；与草稿箱 `modified_at` 同格式）。
    fn to_rfc3339(t: std::time::SystemTime) -> String {
        chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339()
    }

    /// C-4「照磁盘重载」：让编辑器用磁盘内容替掉缓冲区，冲突随之消解。
    pub(super) fn reload_scratchpad_conflict(
        &mut self,
        absolute: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.host.reload_draft(&absolute, window, cx) {
            Ok(()) => {
                let mut close = false;
                {
                    let mut view = self.scratchpad.borrow_mut();
                    if let Some(pos) = view.conflicts.iter().position(|c| c.absolute == absolute) {
                        let conflict = view.conflicts.remove(pos);
                        if view.shown_diff.as_deref() == Some(conflict.relative.as_str()) {
                            view.shown_diff = None;
                            close = true;
                        }
                    }
                }
                if close {
                    self.host.show_diff(None, cx);
                }
                self.host.notice(tr("已按磁盘内容重载").to_string(), cx);
                cx.notify();
            }
            Err(e) => self.host.notice(format!("重载失败: {e}"), cx),
        }
    }

    /// C-4「忽略」：本次保留我的缓冲；下次磁盘再变才会重新报冲突。
    pub(super) fn ignore_scratchpad_conflict(&mut self, relative: String, cx: &mut Context<Self>) {
        let mut close = false;
        {
            let mut view = self.scratchpad.borrow_mut();
            view.conflicts.retain(|c| c.relative != relative);
            if view.shown_diff.as_deref() == Some(relative.as_str()) {
                view.shown_diff = None;
                close = true;
            }
        }
        if close {
            self.host.show_diff(None, cx);
        }
        cx.notify();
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

    /// 打开标签编辑弹窗（右键「标签…」）：懒建新建输入框，记录目标条目相对路径。
    pub(super) fn open_tag_dialog(
        &mut self,
        window: &mut Window,
        rel_path: &str,
        cx: &mut Context<Self>,
    ) {
        // 标签写项目库属写操作，只读模式拒绝。
        if self.host.read_only() {
            self.host.notice(tr("只读模式：不能修改标签").to_string(), cx);
            return;
        }
        if self.scratchpad.borrow().tag_new_input.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("新标签名，点添加")));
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

    /// 开始内联编辑（新建 / 重命名）。
    pub(super) fn start_scratchpad_edit(
        &mut self,
        edit: ScratchpadEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // M1：只读打开时禁止新建/重命名草稿。
        if self.host.read_only() {
            self.host.notice(tr("只读模式：不允许修改草稿").to_string(), cx);
            cx.notify();
            return;
        }
        let edit_kind = match &edit {
            ScratchpadEdit::NewFile => "new_file",
            ScratchpadEdit::NewFolder => "new_folder",
            ScratchpadEdit::Rename { .. } => "rename",
            ScratchpadEdit::NewReference { .. } => "new_reference",
            ScratchpadEdit::RenameReference { .. } => "rename_reference",
        };
        tracing::info!(
            edit = edit_kind,
            "【探针】草稿箱 start_scratchpad_edit 触发（新建/重命名）"
        );
        self.ensure_scratchpad_inputs(window, cx);
        // 新建落点：唯一选中且为文件夹 → 该目录（并展开，使内联行可见）；否则模块根。
        // `new_target` 是**绝对**路径：树内插行位置按 `entry.path` 比对（chrome 侧），
        // 展开集也按绝对键存；后台建文件时 `resolve_path` 对绝对路径原样接住。
        if matches!(edit, ScratchpadEdit::NewFile | ScratchpadEdit::NewFolder) {
            let target = self.scratchpad_selected_dir().unwrap_or_default();
            let mut view = self.scratchpad.borrow_mut();
            view.new_target = target.clone();
            if !target.is_empty() {
                view.expanded.insert(target);
            }
        }
        let initial = match &edit {
            ScratchpadEdit::Rename { path } => std::path::Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
            ScratchpadEdit::NewReference { path } => path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
            ScratchpadEdit::RenameReference { alias } => alias.clone(),
            _ => String::new(),
        };
        self.scratchpad.borrow_mut().edit = Some(edit);
        if let Some(input) = self.scratchpad.borrow().name_input.clone() {
            input.update(cx, |s, cx| s.set_value(initial, window, cx));
            let handle = input.read(cx).focus_handle(cx);
            handle.focus(window, cx);
        }
        cx.notify();
    }

    /// 取消内联编辑。
    pub(super) fn cancel_scratchpad_edit(&mut self, cx: &mut Context<Self>) {
        self.scratchpad.borrow_mut().edit = None;
        cx.notify();
    }

    /// 重命名当前唯一选中的条目（F2）。
    pub(super) fn rename_scratchpad_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let path = {
            let view = self.scratchpad.borrow();
            if view.selected.len() == 1 {
                view.selected.iter().next().cloned()
            } else {
                None
            }
        };
        if let Some(path) = path {
            self.start_scratchpad_edit(ScratchpadEdit::Rename { path }, window, cx);
        }
    }

    /// 提交内联编辑（新建 / 重命名）。
    pub(super) fn commit_scratchpad_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.scratchpad.borrow_mut().edit.take() else {
            return;
        };
        // M1：只读打开时禁止提交草稿修改。
        if self.host.read_only() {
            self.host.notice(tr("只读模式：不允许修改草稿").to_string(), cx);
            cx.notify();
            return;
        }
        let name = self
            .scratchpad
            .borrow()
            .name_input
            .as_ref()
            .map(|i| i.read(cx).value().trim().to_string())
            .unwrap_or_default();
        if name.is_empty() {
            cx.notify();
            return;
        }

        let outcome = match self.scratchpad_store() {
            Ok((store, rt)) => {
                let result = match &edit {
                    ScratchpadEdit::NewFile => {
                        // 模板：自动补后缀 + 创建后写入占位内容（空白模板不写）。
                        let (template, target) = {
                            let view = self.scratchpad.borrow();
                            (view.new_template, view.new_target.clone())
                        };
                        let parent = if target.is_empty() {
                            None
                        } else {
                            Some(target.as_str())
                        };
                        let final_name = scratchpad_apply_template_ext(&name, template);
                        let body = template.content(&final_name);
                        rt.block_on(store.create_entry(&final_name, parent, false))
                            .and_then(|_| {
                                if body.is_empty() {
                                    Ok(())
                                } else {
                                    rt.block_on(store.save_file(
                                        &join_scratchpad_rel(&target, &final_name),
                                        &body,
                                    ))
                                }
                            })
                    }
                    ScratchpadEdit::NewFolder => {
                        let target = self.scratchpad.borrow().new_target.clone();
                        let parent = if target.is_empty() {
                            None
                        } else {
                            Some(target.as_str())
                        };
                        rt.block_on(store.create_entry(&name, parent, true))
                            .map(|_| ())
                    }
                    ScratchpadEdit::Rename { path } => {
                        rt.block_on(store.rename_entry(path, &name)).map(|_| ())
                    }
                    ScratchpadEdit::NewReference { path } => rt
                        .block_on(store.add_external_reference(name.clone(), path.clone()))
                        .map(|_| ()),
                    ScratchpadEdit::RenameReference { alias } => {
                        rt.block_on(store.rename_external_reference(alias, &name))
                    }
                };
                result.map(|_| ()).map_err(|e| e.to_string())
            }
            Err(e) => Err(e),
        };

        let mut view = self.scratchpad.borrow_mut();
        if let Some(input) = view.name_input.clone() {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        match outcome {
            Ok(()) => {
                view.loaded = false;
                view.error = None;
            }
            Err(e) => view.error = Some(format!("操作失败: {e}")),
        }
        drop(view);
        cx.notify();
    }

    /// 删除所选条目 → 项目级回收站，并记录撤销（批量）。
    pub(super) fn delete_scratchpad_selection(&mut self, cx: &mut Context<Self>) {
        // M1：只读打开时禁止删除草稿。
        if self.host.read_only() {
            self.host.notice(tr("只读模式：不允许删除草稿").to_string(), cx);
            cx.notify();
            return;
        }
        let mut paths: Vec<String> = self.scratchpad.borrow().selected.iter().cloned().collect();
        if paths.is_empty() {
            return;
        }
        paths.sort();
        tracing::info!(
            count = paths.len(),
            first = %paths[0],
            "【探针】草稿箱 delete_scratchpad_selection 触发（删除入回收站）"
        );
        let label = if paths.len() == 1 {
            scratchpad_basename(&paths[0])
        } else {
            format!("{} 项", paths.len())
        };

        let result = (|| -> Result<Vec<String>, String> {
            let (store, rt) = self.scratchpad_store()?;
            let before: HashSet<String> = rt
                .block_on(store.list_trash())
                .map_err(|e| e.to_string())?
                .into_iter()
                .map(|e| e.manifest.id)
                .collect();
            for path in &paths {
                rt.block_on(store.delete_entry(path))
                    .map_err(|e| e.to_string())?;
            }
            let after = rt.block_on(store.list_trash()).map_err(|e| e.to_string())?;
            Ok(after
                .into_iter()
                .map(|e| e.manifest.id)
                .filter(|id| !before.contains(id))
                .collect())
        })();

        let mut undo_ids: Option<Vec<String>> = None;
        let mut view = self.scratchpad.borrow_mut();
        match result {
            Ok(trash_ids) => {
                undo_ids = Some(trash_ids.clone());
                view.undo = Some(ScratchpadUndo { label, trash_ids });
                view.selected.clear();
                view.anchor = None;
                view.loaded = false;
                view.error = None;
            }
            Err(e) => view.error = Some(format!("删除失败: {e}")),
        }
        drop(view);
        if let Some(ids) = undo_ids {
            self.schedule_undo_expiry(ids, cx);
        }
        cx.notify();
    }

    /// 删除单条（行内 ✕）：先设为唯一选中，再走批量删除。
    pub(super) fn delete_scratchpad_entry(
        &mut self,
        relative_path: String,
        cx: &mut Context<Self>,
    ) {
        {
            let mut view = self.scratchpad.borrow_mut();
            view.selected.clear();
            view.selected.insert(relative_path.clone());
            view.anchor = Some(relative_path);
        }
        self.delete_scratchpad_selection(cx);
    }

    /// 撤销上一次删除（从回收站还原全部条目）。
    pub(super) fn undo_scratchpad_delete(&mut self, cx: &mut Context<Self>) {
        let Some(undo) = self.scratchpad.borrow().undo.clone() else {
            return;
        };
        let result = match self.scratchpad_store() {
            Ok((store, rt)) => {
                let mut failure: Option<String> = None;
                for id in &undo.trash_ids {
                    if let Err(e) = rt.block_on(store.restore_from_trash(id)) {
                        failure = Some(e.to_string());
                    }
                }
                match failure {
                    None => Ok(()),
                    Some(e) => Err(e),
                }
            }
            Err(e) => Err(e),
        };
        let mut view = self.scratchpad.borrow_mut();
        view.undo = None;
        match result {
            Ok(()) => view.loaded = false,
            Err(e) => view.error = Some(format!("撤销失败: {e}")),
        }
        drop(view);
        cx.notify();
    }

    /// 把当前选中项放入剪贴板（剪切 / 复制）。
    ///
    /// 「复制」同时把**绝对路径**投进系统文件剪贴板（`CF_HDROP`），于是同一批草稿可以在
    /// 资源管理器里直接粘贴；「剪切」不投（应用内粘贴已真搬文件，旧路径交给系统会二次搬运）。
    /// 系统剪贴板被占用时不提示：内部剪贴板照旧可用，草稿箱自己的粘贴不受影响。
    pub(super) fn set_scratchpad_clipboard(
        &mut self,
        mode: ScratchpadClipboardMode,
        cx: &mut Context<Self>,
    ) {
        let mut paths: Vec<String> = self.scratchpad.borrow().selected.iter().cloned().collect();
        if paths.is_empty() {
            return;
        }
        paths.sort();
        if mode == ScratchpadClipboardMode::Copy {
            let absolute: Vec<std::path::PathBuf> =
                paths.iter().map(std::path::PathBuf::from).collect();
            self.host.copy_files_to_system_clipboard(&absolute);
        }
        self.scratchpad.borrow_mut().clipboard = Some(ScratchpadClipboard { mode, paths });
        cx.notify();
    }

    /// 粘贴剪贴板到当前选中的落点（文件夹 → 该目录；文件 → 其父目录；无选中 → 模块根）。
    ///
    /// 复制可能搬运大量字节（递归复制），故入队到后台；结果由 `apply_scratchpad_ops` 回填。
    /// 入口三处：`ctrl-v`（`ScratchpadPaste`）、树行右键「粘贴」、粘贴后清选择（与剪切/复制成对）。
    pub(super) fn paste_scratchpad_clipboard(&mut self, cx: &mut Context<Self>) {
        // 内联编辑（重命名 / 新建）时 `ctrl-v` 归输入框的文本粘贴，不做草稿粘贴。
        if self.scratchpad.borrow().edit.is_some() {
            return;
        }
        // M1：只读打开时禁止写入草稿。
        if self.host.read_only() {
            self.host.notice(tr("只读模式：不允许粘贴草稿").to_string(), cx);
            cx.notify();
            return;
        }
        let Some(clipboard) = self.scratchpad.borrow().clipboard.clone() else {
            // 内部剪贴板空 → 看看系统剪贴板里有没有外部文件（资源管理器 Ctrl+C 过来的）。
            self.paste_from_system_clipboard(cx);
            return;
        };
        let Some(root) = self.host.project_root() else {
            self.scratchpad.borrow_mut().error = Some("未打开项目".to_string());
            cx.notify();
            return;
        };
        let target = self.scratchpad_paste_target();
        let cut = clipboard.mode == ScratchpadClipboardMode::Cut;
        // 剪贴板存绝对路径（与树行 `entry.path` 同源），`jobs::Paste` 的 `paths` 要**相对**：
        // 在这里一次性换算，不让后台任务依赖「`Path::join` 遇绝对路径会替换前缀」这种隐式行为。
        let store = ScratchpadStore::new(root.clone());
        let sources: Vec<String> = clipboard
            .paths
            .iter()
            .filter_map(|p| store.relative_path_of(std::path::Path::new(p)))
            .collect();
        if sources.is_empty() {
            self.host
                .notice(tr("剪贴板里的草稿已不在模块内，无法粘贴").to_string(), cx);
            cx.notify();
            return;
        }
        scratchpad_jobs::enqueue_paste(&root, cut, sources, &target);
        {
            let mut view = self.scratchpad.borrow_mut();
            view.selected.clear();
            view.anchor = None;
            // 剪切是「一次性」的：搬运成功后不能再粘第二次（否则源已不在，报路径不存在）。
            if cut {
                view.clipboard = None;
            }
        }
        self.ensure_scratchpad_pump(cx);
        cx.notify();
    }

    /// 系统剪贴板 → 草稿箱：把资源管理器（或任何应用）复制过来的文件/目录**复制**进来。
    ///
    /// 只做复制，不跟随外部剪贴板的「剪切」语义：草稿箱不认识外部条目，删除外部源文件
    /// 属于破坏性动作，不该由一次 `ctrl-v` 触发（Backlog W7 结论）。
    /// 落点沿用 [`Self::scratchpad_paste_target`]：选中目录 → 该目录，否则模块根。
    pub(super) fn paste_from_system_clipboard(&mut self, cx: &mut Context<Self>) {
        let external: Vec<std::path::PathBuf> = self
            .host
            .system_clipboard_files()
            .into_iter()
            .filter(|p| p.exists())
            .collect();
        if external.is_empty() {
            return;
        }
        let target = self.scratchpad_paste_target();
        // 成功提示交给导入回执统一发（`apply_scratchpad_ops` 的「已导入所选文件」）——
        // 这里再发一条会被随后到达的回执覆盖，等于同一次动作两条提示里只剩一条。
        self.import_scratchpad_files(external, &target, cx);
        cx.notify();
    }

    /// 粘贴落点（**模块内相对路径**，`jobs::Paste.target` 的口径）：
    /// 唯一选中为文件夹 → 该目录；唯一选中为文件 → 其父目录（VSCode 同级语义）；
    /// 其余（无选中 / 多选）→ 模块根（空串）。
    pub(super) fn scratchpad_paste_target(&self) -> String {
        let Some(root) = self.host.project_root() else {
            return String::new();
        };
        let view = self.scratchpad.borrow();
        if view.selected.len() != 1 {
            return String::new();
        }
        let Some(absolute) = view.selected.iter().next() else {
            return String::new();
        };
        let store = ScratchpadStore::new(root);
        let Some(relative) = store.relative_path_of(std::path::Path::new(absolute)) else {
            return String::new();
        };
        match view.kind_of(absolute) {
            Some(kind) => crate::scratchpad_view::scratchpad_paste_target_of(
                &relative,
                kind == ScratchpadEntryKind::Folder,
            ),
            None => String::new(),
        }
    }

    /// 新建落点（**绝对路径**，仅供树内「插行位置」与展开态使用）：
    /// 唯一选中为文件夹 → 该目录；否则 `None`。
    ///
    /// 与 [`Self::scratchpad_paste_target`] 分开：一个喂后台任务的相对路径，
    /// 一个喂 UI 的行定位（`entry.path` 是绝对路径），两套口径不可混用。
    pub(super) fn scratchpad_selected_dir(&self) -> Option<String> {
        let view = self.scratchpad.borrow();
        if view.selected.len() != 1 {
            return None;
        }
        let path = view.selected.iter().next()?;
        view.kind_of(path)
            .filter(|k| *k == ScratchpadEntryKind::Folder)
            .map(|_| path.clone())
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
            Ok(()) => view.loaded = false,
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
            self.host.notice(tr("只读模式：不允许修改引用").to_string(), cx);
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
                    && let Some(path) = paths.into_iter().next() {
                        let _ = cx.update(|_window, cx| {
                            entity.update(cx, |this, cx| {
                                this.apply_scratchpad_relink(alias, path, cx)
                            });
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
            Ok(()) => view.loaded = false,
            Err(e) => view.error = Some(format!("重新引用失败: {e}")),
        }
        drop(view);
        cx.notify();
    }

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
        let paths: Vec<std::path::PathBuf> = paths.into_iter().map(std::path::PathBuf::from).collect();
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

    /// 导入外部条目到草稿箱（复制进来；可能拷 GB 级文件，故入队后台）。
    ///
    /// `target` 是模块内相对落点（空串 = 模块根）：导入对话框与拖入给空串，
    /// 「从系统剪贴板粘贴」给当前选中目录（与其他粘贴的落点口径一致）。
    pub(super) fn import_scratchpad_files(
        &mut self,
        paths: Vec<std::path::PathBuf>,
        target: &str,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let Some(root) = self.host.project_root() else {
            self.scratchpad.borrow_mut().error = Some("未打开项目".to_string());
            cx.notify();
            return;
        };
        scratchpad_jobs::enqueue_import(&root, paths, target);
        self.ensure_scratchpad_pump(cx);
        cx.notify();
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

    /// 运行内容搜索（经端口投递到中央编辑区展示；参数留存供外部改动后重跑）。
    ///
    /// 搜索要遍历全树，故入队后台；结果由 `apply_scratchpad_ops` 回填。
    pub(super) fn run_scratchpad_content_search(&mut self, cx: &mut Context<Self>) {
        let query = self
            .scratchpad
            .borrow()
            .content_search_input
            .as_ref()
            .map(|i| i.read(cx).value().trim().to_string())
            .unwrap_or_default();
        if query.is_empty() {
            self.active_search = None;
            let mut v = self.scratchpad.borrow_mut();
            v.search_stats = None;
            v.search_view = None;
            v.search_expanded.clear();
            self.host.show_search_results(None, cx);
            self.host.notify_host(cx);
            cx.notify();
            return;
        }
        let (is_regex, case_sensitive) = {
            let v = self.scratchpad.borrow();
            (v.search_regex, v.search_case)
        };
        let whole_word = self.scratchpad.borrow().search_word;
        // VSCode「包含/排除文件」glob（空输入视为不限定）。
        let (include, exclude) = {
            let v = self.scratchpad.borrow();
            let read = |i: &Option<Entity<InputState>>, cx: &mut Context<Self>| {
                i.as_ref()
                    .map(|e| e.read(cx).value().trim().to_string())
                    .filter(|s| !s.is_empty())
            };
            (
                read(&v.search_include_input, cx),
                read(&v.search_exclude_input, cx),
            )
        };
        let Some(root) = self.host.project_root() else {
            self.scratchpad.borrow_mut().error = Some("未打开项目".to_string());
            cx.notify();
            return;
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
        self.ensure_scratchpad_pump(cx);
        cx.notify();
    }

    /// 侧栏「全部替换」（VSCode 搜索面板替换框右侧按钮 / 替换输入框 Enter）。
    ///
    /// 2026-12-10 起改成**两阶段**（W1）：这里只出「预览计划」（零写盘），弹窗里列出
    /// 每个文件会改哪几行、共多少处，用户点「替换」才走 [`Self::confirm_replace_all`]。
    /// 为什么要这样：替换是不可逆的批量写盘，之前 Enter 一按就直接改完，用户没有
    /// 任何反悔窗口；预览还顺手拿到每个文件的内容指纹，执行时据此拒绝覆盖别人的改动。
    pub(super) fn replace_scratchpad_all(&mut self, cx: &mut Context<Self>) {
        if self.host.read_only() {
            self.host
                .notice(tr("只读模式：不允许替换草稿内容").to_string(), cx);
            cx.notify();
            return;
        }
        let Some(replacement) = self
            .scratchpad
            .borrow()
            .search_replace_input
            .as_ref()
            .map(|i| i.read(cx).value().to_string())
        else {
            return;
        };
        if replacement.is_empty() {
            self.host.notice(tr("请先输入替换内容").to_string(), cx);
            cx.notify();
            return;
        }
        let query = self
            .scratchpad
            .borrow()
            .search_input
            .as_ref()
            .map(|i| i.read(cx).value().trim().to_string())
            .unwrap_or_default();
        if query.is_empty() {
            return;
        }
        let (is_regex, case_sensitive) = {
            let v = self.scratchpad.borrow();
            (v.search_regex, v.search_case)
        };
        let whole_word = self.scratchpad.borrow().search_word;
        let preserve_case = self.scratchpad.borrow().search_replace_case;
        let (include, exclude) = {
            let v = self.scratchpad.borrow();
            let read = |i: &Option<Entity<InputState>>, cx: &mut Context<Self>| {
                i.as_ref()
                    .map(|e| e.read(cx).value().trim().to_string())
                    .filter(|s| !s.is_empty())
            };
            (
                read(&v.search_include_input, cx),
                read(&v.search_exclude_input, cx),
            )
        };
        let Some(root) = self.host.project_root() else {
            self.scratchpad.borrow_mut().error = Some("未打开项目".to_string());
            cx.notify();
            return;
        };
        let request = crate::ReplaceRequest {
            query,
            replacement,
            case_sensitive,
            is_regex,
            whole_word,
            preserve_case,
            include,
            exclude,
        };
        // 弹窗先开、显示「正在统计」：大目录全树扫一遍要时间，不能等结果回来才开窗。
        self.scratchpad.borrow_mut().replace_review = Some(crate::ReplaceReview {
            request: request.clone(),
            plan: None,
        });
        scratchpad_jobs::enqueue_replace_plan(&root, request);
        self.ensure_scratchpad_pump(cx);
        cx.notify();
    }

    /// 预览弹窗里点「替换」：按预览时的参数与指纹入队执行。
    pub(super) fn confirm_replace_all(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(review) = self.scratchpad.borrow_mut().replace_review.take() else {
            return false;
        };
        let Some(plan) = review.plan else {
            // 还在统计：不关窗，避免"点了确定但什么都没发生"。
            self.scratchpad.borrow_mut().replace_review = Some(review);
            cx.notify();
            return false;
        };
        let Some(root) = self.host.project_root() else {
            self.scratchpad.borrow_mut().error = Some("未打开项目".to_string());
            cx.notify();
            return true;
        };
        let stamps: Vec<(String, u64)> = plan
            .files
            .iter()
            .map(|f| (f.file.clone(), f.fingerprint))
            .collect();
        scratchpad_jobs::enqueue_replace_all(&root, review.request, stamps);
        self.ensure_scratchpad_pump(cx);
        cx.notify();
        true
    }

    /// 预览弹窗取消（不改任何文件）。
    pub(super) fn cancel_replace_all(&mut self, cx: &mut Context<Self>) {
        self.scratchpad.borrow_mut().replace_review = None;
        cx.notify();
    }

    /// 侧栏搜索结果树：展开 / 收起某文件的命中明细（点击文件节点切换）。
    pub(super) fn toggle_search_file_expanded(&mut self, file: &str, cx: &mut Context<Self>) {
        let mut v = self.scratchpad.borrow_mut();
        if !v.search_expanded.remove(file) {
            v.search_expanded.insert(file.to_string());
        }
        cx.notify();
    }

    /// 侧栏搜索结果树：仅替换单个文件内的命中（hover 文件节点的 ⇄）。
    ///
    /// 校验与 `replace_scratchpad_all` 同口径（只读 / 空替换 / 空查询拒绝）；
    /// 入队 `ReplaceOne`——任务内对指定文件写回后**全量重搜**，保持结果视图口径一致。
    pub(super) fn replace_scratchpad_file(&mut self, file: &str, cx: &mut Context<Self>) {
        if self.host.read_only() {
            self.host
                .notice(tr("只读模式：不允许替换草稿内容").to_string(), cx);
            cx.notify();
            return;
        }
        let Some(replacement) = self
            .scratchpad
            .borrow()
            .search_replace_input
            .as_ref()
            .map(|i| i.read(cx).value().to_string())
        else {
            return;
        };
        if replacement.is_empty() {
            self.host.notice(tr("请先输入替换内容").to_string(), cx);
            cx.notify();
            return;
        }
        let query = self
            .scratchpad
            .borrow()
            .search_input
            .as_ref()
            .map(|i| i.read(cx).value().trim().to_string())
            .unwrap_or_default();
        if query.is_empty() {
            return;
        }
        let (is_regex, case_sensitive) = {
            let v = self.scratchpad.borrow();
            (v.search_regex, v.search_case)
        };
        let whole_word = self.scratchpad.borrow().search_word;
        let preserve_case = self.scratchpad.borrow().search_replace_case;
        let (include, exclude) = {
            let v = self.scratchpad.borrow();
            let read = |i: &Option<Entity<InputState>>, cx: &mut Context<Self>| {
                i.as_ref()
                    .map(|e| e.read(cx).value().trim().to_string())
                    .filter(|s| !s.is_empty())
            };
            (
                read(&v.search_include_input, cx),
                read(&v.search_exclude_input, cx),
            )
        };
        let Some(root) = self.host.project_root() else {
            self.scratchpad.borrow_mut().error = Some("未打开项目".to_string());
            cx.notify();
            return;
        };
        scratchpad_jobs::enqueue_replace_one(
            &root,
            &query,
            &replacement,
            case_sensitive,
            is_regex,
            whole_word,
            preserve_case,
            include,
            exclude,
            file,
        );
        self.ensure_scratchpad_pump(cx);
        cx.notify();
    }

    /// 懒加载子目录（展开文件夹时调用）。
    /// 安排撤销栏 5 秒后自动消失（仅当仍指向同一次删除）。
    pub(super) fn schedule_undo_expiry(&self, trash_ids: Vec<String>, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |_this, cx| {
            executor.timer(std::time::Duration::from_secs(5)).await;
            let _ = weak.update(cx, |this, cx| {
                let matches = this
                    .scratchpad
                    .borrow()
                    .undo
                    .as_ref()
                    .map(|u| u.trash_ids == trash_ids)
                    .unwrap_or(false);
                if matches {
                    this.scratchpad.borrow_mut().undo = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl ScratchpadView {
    /// 打开「导入外部文件」弹窗（2026-11-28 用户拍板：改用**应用内** Dialog，
    /// 与「添加外部引用」成套；系统文件选择器退为弹窗里的「浏览…」填表入口，
    /// 不再直接弹系统框，避免两个入口观感不成一套）。
    ///
    /// 入口：工具栏「⬇」与空态「导入」共用（调用点保持 `pick_scratchpad_imports`）。
    pub(super) fn pick_scratchpad_imports(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_scratchpad_inputs(window, cx);
        if let Some(input) = self.scratchpad.borrow().import_path_input.clone() {
            input.update(cx, |s, cx| s.set_value(String::new(), window, cx));
            let handle = input.read(cx).focus_handle(cx);
            handle.focus(window, cx);
        }
        {
            let mut view = self.scratchpad.borrow_mut();
            view.import_paths.clear();
            view.import_dialog_open = true;
        }
        cx.notify();
    }

    /// 工具栏「打开文件」：选一个磁盘文件，**原地**交给编辑器打开（不复制进草稿箱）。
    ///
    /// 与 [`Self::pick_scratchpad_imports`] 的分工：导入 = 复制副本进草稿箱目录；
    /// 打开 = 只把绝对路径交给宿主（`ScratchpadHost::open_in_editor`），草稿箱目录不变。
    pub(super) fn pick_scratchpad_open_file(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entity = cx.entity();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择要在编辑器中打开的文件".into()),
        });
        window
            .spawn(cx, async move |cx| {
                if let Ok(Ok(Some(paths))) = receiver.await
                    && let Some(path) = paths.into_iter().next() {
                        let text = path.to_string_lossy().to_string();
                        let _ = cx.update(|_window, cx| {
                            entity.update(cx, |this, cx| {
                                this.request_open_scratchpad_file(text, cx)
                            });
                        });
                    }
            })
            .detach();
    }

    /// 弹窗里的「浏览…」：开系统选择器，把选中的路径**回填**进待导入列表（不直接导入）。
    pub(super) fn browse_scratchpad_imports(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entity = cx.entity();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("选择要导入的文件".into()),
        });
        window
            .spawn(cx, async move |cx| {
                if let Ok(Ok(Some(paths))) = receiver.await {
                    let _ = cx.update(|_window, cx| {
                        entity.update(cx, |this, cx| {
                            let mut view = this.scratchpad.borrow_mut();
                            for path in paths {
                                let text = path.to_string_lossy().to_string();
                                if !view.import_paths.iter().any(|e| e.eq_ignore_ascii_case(&text))
                                {
                                    view.import_paths.push(text);
                                }
                            }
                            cx.notify();
                        });
                    });
                }
            })
            .detach();
    }

    /// 把输入框里的路径并入待导入列表（换行 / 分号分隔；去重，大小写不敏感）。
    pub(super) fn add_scratchpad_import_paths(&mut self, cx: &mut Context<Self>) {
        let raw = self
            .scratchpad
            .borrow()
            .import_path_input
            .as_ref()
            .map(|i| i.read(cx).value().to_string())
            .unwrap_or_default();
        let mut added = 0usize;
        {
            let mut view = self.scratchpad.borrow_mut();
            for part in raw.split(['\n', ';']) {
                let part = part.trim().trim_matches('"').trim();
                if part.is_empty() {
                    continue;
                }
                if !view.import_paths.iter().any(|e| e.eq_ignore_ascii_case(part)) {
                    view.import_paths.push(part.to_string());
                    added += 1;
                }
            }
        }
        if added == 0 && !raw.trim().is_empty() {
            self.host.notice(tr("这些路径已在列表里").to_string(), cx);
        }
        cx.notify();
    }

    /// 从待导入列表移除一项（按路径文本移除：列表快照渲染，下标会因前一项删除而漂移）。
    pub(super) fn remove_scratchpad_import_path(&mut self, path: &str, cx: &mut Context<Self>) {
        {
            let mut view = self.scratchpad.borrow_mut();
            if let Some(index) = view.import_paths.iter().position(|p| p == path) {
                view.import_paths.remove(index);
            }
        }
        cx.notify();
    }

    /// 确认导入：把输入框里尚未加入的路径一并收下 → 过滤不存在的 → 入队后台复制 → 关闭。
    ///
    /// 返回 `true` = 关闭弹窗（Dialog `on_ok` 语义）；一个有效路径都没有时提示并保持打开。
    pub(super) fn confirm_scratchpad_imports(&mut self, cx: &mut Context<Self>) -> bool {
        self.add_scratchpad_import_paths(cx);
        let candidates = self.scratchpad.borrow().import_paths.clone();
        let mut accepted: Vec<std::path::PathBuf> = Vec::new();
        let mut missing = 0usize;
        for text in &candidates {
            let path = std::path::Path::new(text);
            if path.exists() {
                accepted.push(path.to_path_buf());
            } else {
                missing += 1;
            }
        }
        if accepted.is_empty() {
            self.host
                .notice(tr("请先添加要导入的文件路径").to_string(), cx);
            return false;
        }
        if missing > 0 {
            self.host
                .notice(format!("{missing} 个路径不存在，已跳过"), cx);
        }
        self.import_scratchpad_files(accepted, "", cx);
        self.close_scratchpad_import_dialog(cx);
        true
    }

    /// 关闭导入弹窗（取消按钮 / Esc / 右上角 ×）。
    pub(super) fn close_scratchpad_import_dialog(&mut self, cx: &mut Context<Self>) {
        self.scratchpad.borrow_mut().import_dialog_open = false;
        cx.notify();
    }

    /// 打开「添加外部引用」弹窗（2026-10-12 原型「弹窗输入路径+别名」对齐）：
    /// 清空上次输入、置打开标志、聚焦路径输入框。
    pub(super) fn open_ref_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.scratchpad.borrow().ref_path_input.clone() {
            input.update(cx, |s, cx| s.set_value(String::new(), window, cx));
            let handle = input.read(cx).focus_handle(cx);
            handle.focus(window, cx);
        }
        if let Some(input) = self.scratchpad.borrow().ref_alias_input.clone() {
            input.update(cx, |s, cx| s.set_value(String::new(), window, cx));
        }
        self.scratchpad.borrow_mut().ref_dialog_open = true;
        cx.notify();
    }

    /// 确认「添加外部引用」：校验路径存在 + 别名（空则取路径文件名），
    /// 创建成功返回 `true`（Dialog `on_ok` 据此关闭弹窗），失败提示并不关闭。
    pub(super) fn confirm_ref_dialog(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (path, alias) = {
            let v = self.scratchpad.borrow();
            (
                v.ref_path_input
                    .as_ref()
                    .map(|i| i.read(cx).value().trim().to_string())
                    .unwrap_or_default(),
                v.ref_alias_input
                    .as_ref()
                    .map(|i| i.read(cx).value().trim().to_string())
                    .unwrap_or_default(),
            )
        };
        if path.is_empty() {
            self.host.notice(tr("请填写外部文件或目录路径").to_string(), cx);
            return false;
        }
        if !std::path::Path::new(&path).exists() {
            self.host.notice(tr("路径不存在，请检查").to_string(), cx);
            return false;
        }
        let alias = if alias.is_empty() {
            std::path::Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()
        } else {
            alias
        };
        if alias.is_empty() {
            self.host.notice(tr("别名不能为空").to_string(), cx);
            return false;
        }
        match self.scratchpad_store() {
            Ok((store, rt)) => {
                match rt.block_on(store.add_external_reference(alias.clone(), path.into())) {
                    Ok(_) => {
                        self.scratchpad.borrow_mut().ref_dialog_open = false;
                        self.host.notice(format!("已添加引用：{alias}"), cx);
                        cx.notify();
                        true
                    }
                    Err(e) => {
                        self.host.notice(format!("添加引用失败：{e}"), cx);
                        false
                    }
                }
            }
            Err(e) => {
                self.host.notice(e, cx);
                false
            }
        }
    }
}
