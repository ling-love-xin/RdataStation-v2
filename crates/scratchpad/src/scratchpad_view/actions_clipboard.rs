//! Clipboard set / paste, system clipboard paste, import handoff.
//
//! Split out of `actions.rs` (W5) - pure move, behavior unchanged;
//! 渲染期零 I/O 的纪律沿用原模块（见 scratchpad-architecture.md §13.1 K1c）。

use super::*;
use shared::i18n::tr;

impl ScratchpadView {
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
            self.host
                .notice(tr("只读模式：不允许粘贴草稿").to_string(), cx);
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
}
