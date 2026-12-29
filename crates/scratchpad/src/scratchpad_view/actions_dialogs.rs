//! Import and external-reference dialogs (pick / browse / confirm).
//
//! Split out of `actions.rs` (W5) - pure move, behavior unchanged;
//! 渲染期零 I/O 的纪律沿用原模块（见 scratchpad-architecture.md §13.1 K1c）。

use super::*;
use shared::i18n::tr;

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
                    && let Some(path) = paths.into_iter().next()
                {
                    let text = path.to_string_lossy().to_string();
                    let _ = cx.update(|_window, cx| {
                        entity.update(cx, |this, cx| this.request_open_scratchpad_file(text, cx));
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
                                if !view
                                    .import_paths
                                    .iter()
                                    .any(|e| e.eq_ignore_ascii_case(&text))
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
                if !view
                    .import_paths
                    .iter()
                    .any(|e| e.eq_ignore_ascii_case(part))
                {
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
            self.host
                .notice(tr("请填写外部文件或目录路径").to_string(), cx);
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
