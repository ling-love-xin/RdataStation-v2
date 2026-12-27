//! Inline edit lifecycle, delete, undo window.
//
//! Split out of `actions.rs` (W5) - pure move, behavior unchanged;
//! 渲染期零 I/O 的纪律沿用原模块（见 scratchpad-architecture.md §13.1 K1c）。

use super::*;
use shared::i18n::tr;

impl ScratchpadView {
    /// 开始内联编辑（新建 / 重命名）。
    pub(super) fn start_scratchpad_edit(
        &mut self,
        edit: ScratchpadEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // M1：只读打开时禁止新建/重命名草稿。
        if self.host.read_only() {
            self.host
                .notice(tr("只读模式：不允许修改草稿").to_string(), cx);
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
            self.host
                .notice(tr("只读模式：不允许修改草稿").to_string(), cx);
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
            self.host
                .notice(tr("只读模式：不允许删除草稿").to_string(), cx);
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
