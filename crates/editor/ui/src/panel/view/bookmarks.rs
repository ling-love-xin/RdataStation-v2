// 责任: 书签说明的落点与 gutter 投影——写说明（`apply_bookmark_note`）、弹输入框
// （`open_bookmark_note_dialog`）、把书签集合画到 gutter（`sync_bookmarks`）。
//
// 为什么单独一支：`panel/view/mod.rs` 受门禁 ⑦ 规模线约束（1200 行硬拦），这三段只读写
// `panel.state()` 与 `body`，与「工具栏 / 正文 / 状态栏」三条渲染主线无耦合；搬出去不产生
// 第二份路由表（命令分派仍在 `view/mod.rs` 的 `handle`）。
//
// 不拆理由：三个函数共用一份 `bookmark_note` 校验口径与「状态权威、记号投影」这条纪律，
// 再拆两个文件只会把这条纪律复制两遍。

use gpui_kit::base::StyledExt as _;
use gpui_kit::base::input::RopeExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::Theme;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;

use editor_model::meta::resolve::{self, BookmarkState};
use editor_model::meta::types::Bookmark;

use crate::dialogs::bookmark_note;

use super::{EditorView, EditorViewEvent};

/// 书签 gutter 的两档开关（宿主按设置推；`Default` 是缓存初值，取内核出厂值，见下）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BookmarkOptions {
    /// 指针停在书签行时弹说明（设置 `editor.bookmark_hover_note`）
    pub hover_note: bool,
    /// 零书签也留出书签列（设置 `editor.bookmark_column`）
    pub always_column: bool,
}

impl Default for BookmarkOptions {
    fn default() -> Self {
        Self {
            hover_note: true,
            // **缓存初值，不是设置默认值**：必须等于内核 `EditorState` 的出厂值
            // `gutter_marker_column: true`（gpui-base `input/base/state.rs`）。
            // `set_bookmark_options` 是「值变了才推」，若这里跟着设置项写 false，
            // 设置为关时首推即相等而早退，内核永远停在 true（零书签照样留 18px 空列）。
            // 设置项 `editor.bookmark_column` 的默认值是 false（对齐 VS Code glyph margin）。
            always_column: true,
        }
    }
}

impl EditorView {
    /// 翻转某行（**0 起**）的书签，并把结果投影出去
    ///
    /// `nav.toggle-bookmark`（光标行）与 gutter 单击（点到哪行就是哪行）共用这一条：
    /// 状态是权威、记号是投影——落状态后立刻重画 + 通知宿主落盘，调用方不必记得再画一次。
    pub(crate) fn toggle_bookmark_at(&mut self, line: usize, cx: &mut Context<Self>) {
        self.panel_mut().state_mut().toggle_bookmark(line);
        self.sync_bookmarks(cx);
        // 书签是宿主要落盘的事实：整份快照一起带出（宿主只比对、不重建）
        self.emit_bookmarks_changed(cx);
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
    }

    /// 注入书签两档开关（宿主按设置推；变了才重画，没变不打扰）
    ///
    /// 两档都是**投影参数**而不是状态：悬停说明关掉只是不下发说明文本，常显书签列关掉只是
    /// 零书签时不留宽——书签集合本身一动不动，所以这里不需要通知宿主落盘。
    pub fn set_bookmark_options(
        &mut self,
        hover_note: bool,
        always_column: bool,
        cx: &mut Context<Self>,
    ) {
        let next = BookmarkOptions {
            hover_note,
            always_column,
        };
        if self.bookmark_options == next {
            return;
        }
        self.bookmark_options = next;
        if !self.panel().state().bookmarks().is_empty() {
            self.sync_bookmarks(cx);
        } else {
            // 零书签：常显列这一档也要生效（空文档首次打开就按设置留宽 / 不留宽）
            let show = self.bookmark_options.always_column;
            self.body
                .update(cx, |body, body_cx| body.set_bookmark_column(show, body_cx));
        }
        cx.notify();
    }

    /// 落一条书签说明：对话框「保存」与测试共用**同一个**入口（行号 **0 起**）。
    ///
    /// 返回是否真的写了。无改动 / 超长（`MAX_CHARS`）/ "本来就没有说明又清空一遍"，都算没写，
    /// 面板状态一动不动——点保存不该凭空造出一个空说明。校验与定稿全在
    /// [`bookmark_note::Note`]，本层不重复判长度、不自己截断。
    ///
    /// 落状态后自己同步 gutter（与 `nav.toggle-bookmark` 分支同一条纪律：状态是权威、
    /// 记号是它的投影，投影只在落状态这一处更新，别让调用方记得再画一次）。
    pub fn apply_bookmark_note(&mut self, line: usize, text: &str, cx: &mut Context<Self>) -> bool {
        let initial = self
            .panel()
            .state()
            .bookmark_note(line)
            .unwrap_or_default()
            .to_string();
        // `Note` 的行号口径是「界面上看得见的行号」（1 起，`title()` 直接印出来），这里换算一次
        let mut note = bookmark_note::Note::new(line.saturating_add(1), initial);
        note.set_draft(text);
        let Some(label) = note.apply() else {
            return false;
        };
        self.panel_mut()
            .state_mut()
            .set_bookmark_note(line, Some(label));
        self.sync_bookmarks(cx);
        self.emit_bookmarks_changed(cx);
        cx.emit(EditorViewEvent::StatusChanged);
        true
    }

    /// 持久层快照（**1 基**行号 + 说明 + 行锚）——宿主拿它写便携层 `DocMeta.bookmarks`
    ///
    /// 行锚 = 行文本归一后的指纹（`resolve::anchor_of`）：下次打开按锚找回，行号被加删行
    /// 挤动也能落回原句，而不是"第 N 行"。空行锚为空串，退化为按行号直用。
    pub fn bookmark_snapshot(&self, cx: &App) -> Vec<Bookmark> {
        let entries = self.panel().state().bookmark_entries();
        if entries.is_empty() {
            return Vec::new();
        }
        let rope = self.body.read(cx).state().read(cx).text().clone();
        entries
            .into_iter()
            .map(|(line, note)| Bookmark {
                line: line.saturating_add(1),
                label: note.unwrap_or_default(),
                anchor: resolve::anchor_of(&rope.slice_line(line).to_string()),
            })
            .collect()
    }

    /// 打开文档时把持久层的书签按行锚落到当前文本上（入参 **1 基**）
    ///
    /// 三种结局：行号与锚都对上（`Kept`）、行号变了但锚找到（`Drifted`）、锚也找不到（`Lost`）。
    /// Kept / Drifted 落进面板并**按新行号**重算锚（下次保存写回的是刷新过的锚）；
    /// Lost 直接丢弃——留一条指向无关行的书签比没有更糟，下一次保存也就把它从便携层清掉了。
    ///
    /// 返回真正落进去的条数（宿主日志与测试用）。
    pub fn adopt_bookmarks(&mut self, stored: &[Bookmark], cx: &mut Context<Self>) -> usize {
        if stored.is_empty() {
            return 0;
        }
        let rope = self.body.read(cx).state().read(cx).text().clone();
        let lines: Vec<String> = (0..rope.lines_len())
            .map(|row| rope.slice_line(row).to_string())
            .collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let placed: Vec<(usize, Option<String>)> = resolve::place_bookmarks(stored, &refs)
            .into_iter()
            .filter(|item| item.state != BookmarkState::Lost)
            .map(|item| {
                let note = Some(item.label).filter(|label| !label.trim().is_empty());
                (item.line.saturating_sub(1), note)
            })
            .collect();
        let count = placed.len();
        self.panel_mut().state_mut().replace_bookmarks(placed);
        self.sync_bookmarks(cx);
        if count > 0 {
            cx.emit(EditorViewEvent::StatusChanged);
        }
        count
    }

    /// 把"书签变了"这件事交给宿主（事件只带快照，落不落盘由宿主定）
    pub(crate) fn emit_bookmarks_changed(&mut self, cx: &mut Context<Self>) {
        let document = self.panel().document_id().clone();
        let bookmarks = self.bookmark_snapshot(&*cx);
        cx.emit(EditorViewEvent::BookmarksChanged {
            document,
            bookmarks,
        });
    }

    /// 编辑后把面板状态里的书签行号对齐到 gutter 装饰的**真实位置**
    ///
    /// 病根：装饰是内核的 tracked decoration，编辑事务里已被调整到位，**视觉上**跟着文本走；
    /// 但 `PanelState` 里的行号不会自己动。不校正的话下一次 `sync_bookmarks`（再打一个书签 /
    /// 写说明 / 重开面板）会拿旧行号整批重建，已经跟对的书签集体跳回原位。
    ///
    /// 为什么反读装饰而不是记 `LineDelta`：一次 `Changed` 里可能含多次编辑（自动缩进、多光标、
    /// 粘贴），内核的 `take_last_edit_delta` 只保留最后一条，按它平移会逐帧累积误差；装饰则
    /// 累积了全部编辑。顺序上两者都源自同一批**行号升序**的输入（`get_ranges` 明确按插入序返回），
    /// 所以能与状态条目一一配对；只有两枚书签被并到同一行时数目会少一个，那属于"这几行已被
    /// 同一处编辑吃掉"，此时交给下一次整批 sync 重建，不硬配。
    ///
    /// 返回行号是否变化（调用方据此决定重绘 + 通知宿主）。
    pub(crate) fn reanchor_bookmarks(&mut self, cx: &mut Context<Self>) -> bool {
        let entries = self.panel().state().bookmark_entries();
        if entries.is_empty() {
            return false;
        }
        let marks = self.body.read(cx).gutter_marks(&*cx);
        if marks.len() != entries.len() {
            return false;
        }
        let rope = self.body.read(cx).state().read(cx).text().clone();
        let lines: Vec<usize> = marks
            .iter()
            .map(|mark| rope.offset_to_point(mark.start).row)
            .collect();
        if lines
            .iter()
            .zip(&entries)
            .all(|(line, (old, _))| line == old)
        {
            return false;
        }
        let items: Vec<(usize, Option<String>)> = lines
            .into_iter()
            .zip(entries)
            .map(|(line, (_, note))| (line, note))
            .collect();
        self.panel_mut().state_mut().replace_bookmarks(items);
        true
    }

    /// 给某行（**0 起**）弹书签说明输入框。
    ///
    /// 输入实体必须在**开窗前**建好：`window.open_dialog` 的 builder 每次重绘都会重跑，
    /// 在 builder 里 `cx.new` 会一帧造一个实体。预填 = 该行现有说明；没有说明就是空框
    /// （旧实现填「行号文本」是为了 sidecar 的 label 字段非空，新栈用 `Option` 表达同一件事）。
    pub(crate) fn open_bookmark_note_dialog(
        &self,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use gpui_kit::component::button::ButtonVariant;
        use gpui_kit::component::dialog::DialogFooter;
        use gpui_kit::component::input::{Input, InputState};
        use gpui_kit::component::{Sizable as _, WindowExt as _};

        let initial = self
            .panel()
            .state()
            .bookmark_note(line)
            .unwrap_or_default()
            .to_string();
        let line_1 = line.saturating_add(1);
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(initial, window, cx);
            state
        });
        let entity = cx.entity();

        window.open_dialog(cx, move |dialog, _window, cx| {
            let muted = cx.theme().colors.muted_foreground;
            let body = div()
                .v_flex()
                .w_full()
                .gap_2()
                .child(div().text_xs().text_color(muted).child(format!(
                    "第 {line_1} 行 · 写一句为什么记在这里（最多 {} 字）",
                    bookmark_note::MAX_CHARS
                )))
                .child(Input::new(&input));

            let cancel = Button::new("editor-bookmark-note-cancel")
                .with_variant(ButtonVariant::Ghost)
                .small()
                .label("取消")
                .on_click(|_, window, cx| window.close_dialog(cx));
            let save = Button::new("editor-bookmark-note-save")
                .with_variant(ButtonVariant::Primary)
                .small()
                .label("保存")
                .on_click({
                    let entity = entity.clone();
                    let input = input.clone();
                    move |_, window, cx| {
                        // `read` 只要 `&App`：显式重借用，别让同一个 `cx` 被推断成不可变的
                        let text = input.read(&*cx).value().to_string();
                        window.close_dialog(cx);
                        entity.update(cx, |this, this_cx| {
                            // 无改动时 `apply` 只返回 false，不必刷新；有改动它会自己同步 gutter
                            this.apply_bookmark_note(line, &text, this_cx);
                            this_cx.notify();
                        });
                    }
                });

            dialog
                .title(format!("书签说明 · 第 {line_1} 行"))
                .child(body)
                .footer(DialogFooter::new().child(cancel).child(save))
        });
    }

    /// 打开书签管理器（列表 + 双击跳转 / 改说明 / 删除）
    ///
    /// 列表数据在**开窗前**拍快照：管理器是模态浮层，三个动作都先关窗再回写，
    /// 与旧栈 v4 同一交互（改完 / 删完要看新列表就再开一次，不在浮层里做局部刷新）。
    pub(crate) fn open_bookmark_manager(&self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::dialogs::bookmark_manager::{self, Row};
        let rows: Vec<Row> = self
            .panel()
            .state()
            .bookmark_entries()
            .into_iter()
            .map(|(line, label)| Row {
                line: line.saturating_add(1),
                label,
            })
            .collect();
        let entity = cx.entity();
        let jump = entity.clone();
        let edit = entity.clone();
        let delete = entity;
        bookmark_manager::open(
            window,
            cx,
            rows,
            // 双击跳转：关窗后定位到那一行（首列），该行有说明就把说明钉在 gutter 上
            move |line, window, cx| {
                jump.update(cx, |this, this_cx| {
                    this.jump_to_bookmark(line.saturating_sub(1), window, this_cx);
                });
            },
            // 编辑说明：复用单行说明输入框（预填现有说明由它自己读面板状态）
            move |line, _current, window, cx| {
                edit.update(cx, |this, this_cx| {
                    this.open_bookmark_note_dialog(line.saturating_sub(1), window, this_cx);
                });
            },
            // 删除：摘书签 + 重画 gutter + 通知宿主落盘
            move |line, _window, cx| {
                delete.update(cx, |this, this_cx| {
                    this.remove_bookmark(line.saturating_sub(1), this_cx);
                });
            },
        );
    }

    /// 跳到书签行（**0 起**）：定位到首列，并在该行有说明时把说明钉在 gutter 上
    ///
    /// 书签管理器双击与 `F8` / `Shift+F8` 共用这一条。钉住（内核 `set_gutter_note_pin`）
    /// 解决的是"跳过去之后不知道为什么这行被标了书签"：指针一动不动也能看见说明，
    /// 一移开就交还给 hover 说明。
    /// 跳到某行（**0 起**）并钉住它那条说明：指针一动 pin 即失效，属「刚跳过来」的一次性提示。
    /// **只有书签列开着（`editor.bookmark_column` = 开）才看得见**——气泡的 note 取自
    /// `GutterMarkerLayout.markers`，零宽列早退时内核不登记 markers；关档下这一步仍是空操作，
    /// 不会报错，也不会留下悬空状态。
    pub(crate) fn jump_to_bookmark(
        &mut self,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let has_note = self.panel().state().bookmark_note(line).is_some();
        self.reveal(line, 0, window, cx);
        self.body().update(cx, |body, body_cx| {
            body.set_gutter_note_pin(has_note.then_some(line), body_cx)
        });
    }

    /// 摘掉某行（**0 起**）书签并同步 gutter + 落盘；那一行没有书签时不动
    pub(crate) fn remove_bookmark(&mut self, line: usize, cx: &mut Context<Self>) -> bool {
        if !self.panel_mut().state_mut().remove_bookmark(line) {
            return false;
        }
        self.sync_bookmarks(cx);
        self.emit_bookmarks_changed(cx);
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
        true
    }

    /// 把面板的书签集合投影到 gutter（三层：行级 tracked 条带 + 书签字形 + 常显列档位）
    ///
    /// 颜色取主题 accent Token（本层不造色）。条带是**锚**——它是 tracked decoration，
    /// 编辑时由内核跟着文本移动，`reanchor_bookmarks` 反读它回填状态行号；字形与说明是
    /// **壳**——内核 gutter marker 只按行号画，编辑后由下一次 `sync_bookmarks` 整批重放。
    pub(crate) fn sync_bookmarks(&mut self, cx: &mut Context<Self>) {
        let entries = self.panel().state().bookmark_entries();
        let lines: Vec<usize> = entries.iter().map(|(line, _)| *line).collect();
        let options = self.bookmark_options;
        // 没装主题全局（headless 测试）时取不到 Token：这一帧不画条带（字形照旧下发——
        // 那是行号不是颜色，测试与真实界面都该有）
        let color = cx.try_global::<Theme>().map(|theme| theme.colors.accent);
        self.body().update(cx, |body, body_cx| {
            if let Some(color) = color {
                body.set_bookmarks(&lines, color, body_cx);
            }
            body.set_bookmark_markers(&entries, options.hover_note, body_cx);
            body.set_bookmark_column(options.always_column, body_cx);
        });
    }

    /// 书签命令的面板级落点（`Route::Panel` 的四条）
    ///
    /// 为什么搬出 `view/mod.rs`：那支已顶到门禁 ⑦ 的 1200 行硬拦；这四条只读写
    /// `panel.state()` 与 `body`，与「工具栏 / 正文 / 状态栏」三条渲染主线无耦合，
    /// 搬出来不产生第二份路由表（命令分派仍在 `view/mod.rs` 的 `handle`）。
    ///
    /// 返回是否认领了这条 tag：未认领交回调用方（`nav.next-cell` 等继续往下走）。
    /// 行号口径与光标 / `reveal` 一致：**0 起**。
    pub(crate) fn handle_bookmark_command(
        &mut self,
        tag: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match tag {
            "nav.toggle-bookmark" => {
                let (line, _) = self.cursor_position(cx);
                self.toggle_bookmark_at(line, cx);
            }
            "nav.next-bookmark" | "nav.prev-bookmark" => {
                let (line, _) = self.cursor_position(cx);
                let target = if tag == "nav.next-bookmark" {
                    self.panel.state().next_bookmark(line)
                } else {
                    self.panel.state().prev_bookmark(line)
                };
                // 无书签 = 本次无可跳目标：不报错（命令谓词已管可点性），如实报"做完"
                if let Some(target) = target {
                    self.jump_to_bookmark(target, window, cx);
                }
            }
            // 说明弹窗：模型（`dialogs::bookmark_note`）管校验与定稿，本层管挂窗与提交
            "nav.bookmark-note" => {
                let (line, _) = self.cursor_position(cx);
                self.open_bookmark_note_dialog(line, window, cx);
            }
            // 管理器：列表 + 搜索 + 双击跳转 / 改说明 / 删除（三个动作都先关窗再回写）
            "nav.bookmark-manager" => self.open_bookmark_manager(window, cx),
            _ => return false,
        }
        true
    }
}
