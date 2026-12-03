// 责任: 方言这一轴的视图落点——注入表 / 读口 / 换方言 / 交宿主开转译预览 / 收起 / 转译确认。
//
// 为什么单拆: 刀 6 + 6b 把"方言"从单个 `set_dialect` 长成"请求 → 预览 → 确认后同一次换"的
// 五步，`view/mod.rs` 到 1197 行（门禁 ⑦ 硬拦 1200）。方言与正文的耦合只有
// `apply_translation` 一处，搬出来不会引出第二份路由表；渲染仍在 `status.rs` 与
// `chrome/dialect_picker.rs`。

use gpui_kit::*;

use crate::body::SqlDialect;

use super::{DialectChoice, EditorView, EditorViewEvent, HostCommand, HostCommandArgs};

impl EditorView {
    /// 注入方言表（宿主把 18 可选 + 12 社区一次折成 `DialectChoice` 给全）
    ///
    /// 与 `set_templates` 同一条纪律：本层不查注册表、不生成列表，宿主给什么就摆什么；
    /// 空表 = 选择器里只有当前项，没得挑（不编"自动"之类哨兵项）。
    pub fn with_dialects(mut self, dialects: Vec<DialectChoice>) -> Self {
        self.dialects = dialects;
        self
    }

    /// 注入**初始**方言（打开时由宿主按便携层 / 连接方言定好）。
    ///
    /// 与 `set_dialect` 分开：初值不是用户选择，不发 `DialectChanged`——否则每次打开
    /// 都会触发一次"落盘"，把连接方言当成用户的显式选择写进文件。
    ///
    /// 但**着色要跟上**：方言是文档属性（`DocMeta.dialect`），档案里的 `generic` 只是默认值；
    /// 这里把口径直接交给正文，否则打开一份 MySQL 文档时 `# 注释` 会从第一帧起就不上色。
    pub fn with_dialect(mut self, dialect: Option<DialectChoice>, cx: &mut App) -> Self {
        if let Some(choice) = dialect.as_ref() {
            let token = SqlDialect::from_slug(&choice.slug);
            self.body.update(cx, |body, body_cx| {
                body.set_sql_dialect(token, body_cx);
            });
        }
        self.dialect = dialect;
        self
    }

    /// 当前文档方言（状态栏左段与测试读口；`None` = 非 SQL 文档，不摆方言段）
    pub fn dialect(&self) -> Option<&DialectChoice> {
        self.dialect.as_ref()
    }

    /// 选择器可列的方言（含置灰项；宿主与测试读口）
    pub fn dialects(&self) -> &[DialectChoice] {
        &self.dialects
    }

    /// 设文档方言：改**解析口径**（宿主按 `DialectChanged` 落盘）、状态栏文案与**词法着色**，
    /// 文本 / 版本 / 执行绑定一律不动。
    ///
    /// 这是视图层换方言的唯一落点（方言选择器 / 宿主回写都走它）：
    /// - 同方言 → `false`（重复点当前项不该重绘）；
    /// - 与 [`Self::clear_dialect`] 成对：切到非 SQL 语言时只收起显示、不抹记忆。
    pub fn set_dialect(&mut self, dialect: DialectChoice, cx: &mut Context<Self>) -> bool {
        if self.dialect.as_ref() == Some(&dialect) {
            return false;
        }
        let slug = dialect.slug.clone();
        self.dialect = Some(dialect);
        // 着色跟着文档方言走：MySQL 的 `#` 注释 / SQLite 的反引号在这里才真正进词法
        let token = SqlDialect::from_slug(&slug);
        self.body.update(cx, |body, body_cx| {
            body.set_sql_dialect(token, body_cx);
        });
        cx.emit(EditorViewEvent::DialectChanged {
            document: self.panel.document_id().clone(),
            dialect: slug,
        });
        // 状态栏左段按新方言出文案：沿用"面板可观察状态变了"这条通道
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
        true
    }

    /// 状态栏点了**另一个**方言：不直接换，交宿主开「转译预览」窗（刀 6b）
    ///
    /// 用户裁决「方言切换 = 方言转换（预览窗确认）」：先换方言会出现"状态栏已经写着 Athena、
    /// 正文还是 MySQL 写法"的中间态，用户点取消或发现转不过去时还得再改回来。所以这一层只发
    /// 请求，等宿主在预览窗里确认后**同一次**换正文 + 换方言（`set_dialect` 由宿主调）。
    ///
    /// 三种例外直接落方言、不弹窗（都没有"要转的内容"）：
    /// - 重复点当前项：什么都不做；
    /// - 空文档（只可能是空白字符）：没有可转的语句，换方言本身不产生任何差异；
    /// - 尚未定过方言（`from == None`，非 SQL 文档不会有这一段）：同样无从谈起"转换"。
    pub fn request_dialect(
        &mut self,
        dialect: DialectChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.dialect.as_ref() == Some(&dialect) {
            return false;
        }
        let text = self.text(cx);
        let from = self.dialect.as_ref().map(|choice| choice.slug.clone());
        if text.trim().is_empty() || from.is_none() {
            return self.set_dialect(dialect, cx);
        }
        let Some(sink) = self.sink.clone() else {
            // 没装出口（纯渲染测试 / 装配未走到宿主）：没有确认入口，就按"只换解析口径"落下去，
            // 不能因为"弹不出窗"把点击吞掉
            return self.set_dialect(dialect, cx);
        };
        let command = HostCommand {
            tag: "sql.translate.to",
            args: Some(HostCommandArgs::TranslateTo {
                from,
                to: dialect.slug,
            }),
            text,
            offsets: self.body.read(cx).cursor_offsets(cx),
            selection: self.body.read(cx).selection_offsets(cx),
        };
        sink(command, window, cx);
        true
    }

    /// 收起方言段（语言切到非 SQL 时由宿主调用）：只动显示，不发 `DialectChanged`。
    ///
    /// 为什么不清便携层：方言说的是"这份文档的 sql 写法"，切到 Markdown 只是这一段不适用，
    /// 切回来应当恢复；顺藤抹掉会让一次误点永久丢记忆。
    pub fn clear_dialect(&mut self, cx: &mut Context<Self>) {
        if self.dialect.take().is_some() {
            // 显示上已经没有方言了，着色不能还按上一档走：回到档案默认（标准 SQL）
            self.body.update(cx, |body, body_cx| {
                body.set_sql_dialect(SqlDialect::Generic, body_cx);
            });
            cx.emit(EditorViewEvent::StatusChanged);
            cx.notify();
        }
    }

    /// 确认一次转译：整篇替换 +（可选）换方言——**要么一起成，要么都不做**（刀 6b）
    ///
    /// 为什么合成一个落点：状态栏入口的语义是"把这份文档换成另一种方言的写法"，
    /// 正文换成新写法而方言还留在旧值，等于把文件里记的"写法"写错。只读时
    /// `replace_text_keeping_undo` 会拒，这里就不跟进换方言（不能出现"方言跳了、正文没换"）。
    pub fn apply_translation(
        &mut self,
        text: impl Into<String>,
        commit: Option<DialectChoice>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.replace_text_keeping_undo(text, window, cx) {
            return false;
        }
        if let Some(choice) = commit {
            self.set_dialect(choice, cx);
        }
        true
    }

    /// 确认一次**选区**内的转译：只替换 `range`（字节），其余正文与文档方言都不动
    ///
    /// `expected` 是开窗那一刻选区里的文本。写回前拿当前正文比对一次：文档在这期间被改过
    /// （同一视图另一处编辑、外部重载）时区间已经不可信，宁可拒写也不要把半截文本塞进别人
    /// 刚改过的位置。只读文档同样拒。
    pub fn apply_translation_in_range(
        &mut self,
        range: (usize, usize),
        expected: &str,
        text: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.panel.read_only() {
            return false;
        }
        let current = self.text(cx);
        if current.get(range.0..range.1) != Some(expected) {
            return false;
        }
        let text = text.into();
        self.body.update(cx, |body, cx| {
            body.replace_range(range.0, range.1, text, window, cx);
        });
        // 与整篇替换同理：区间外的格边界被后面的位移带走了，单元格缓存要重算
        self.refresh_cells(cx);
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
        true
    }
}
