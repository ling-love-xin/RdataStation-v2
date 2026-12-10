//! Conflict detection, diff pane, file info, reload / ignore a conflict.
//
//! Split out of `actions.rs` (W5) - pure move, behavior unchanged;
//! 渲染期零 I/O 的纪律沿用原模块（见 scratchpad-architecture.md §13.1 K1c）。

use shared::i18n::tr;
use super::*;


impl ScratchpadView {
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
    pub(super) fn to_rfc3339(t: std::time::SystemTime) -> String {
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
}
