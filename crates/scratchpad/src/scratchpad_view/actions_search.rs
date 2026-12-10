//! Content search and two-stage replace-all.
//
//! Split out of `actions.rs` (W5) - pure move, behavior unchanged;
//! 渲染期零 I/O 的纪律沿用原模块（见 scratchpad-architecture.md §13.1 K1c）。

use shared::i18n::tr;
use super::*;


impl ScratchpadView {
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
}
