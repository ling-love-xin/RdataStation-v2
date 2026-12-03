// 责任: 文件属性（换行 / 编码 / 磁盘格式 / 磁盘大小）的读写口——状态栏那几格选了什么怎么交给
// 宿主，以及宿主回写后怎么让面板快照跟着变。
//
// 从 `panel/view/mod.rs` 拆出来的原因只有规模：那一文件已经贴着 1200 行硬拦，而这一组
// 方法是**同一条责任线**——状态栏那几格（编码 / 行尾 / 磁盘大小）选了什么，怎么交给宿主，
// 以及宿主回写后怎么让面板快照跟着变。它们与正文、工具栏、弹层都无关，可以整体搬走。
//
// 口径：磁盘格式归宿主存储，UI 只持有快照（`EditorPanel::doc()`），不写存储、不改内存正文
// ——换行是保存时按 `FileFormat` 归一写盘的属性（与 VSCode 同口径）。

use editor_model::doc::{Encoding, FileFormat, Newline};
use gpui_kit::*;

use super::{EditorView, EditorViewEvent, HostCommandArgs};

impl EditorView {
    /// 状态栏行尾段选了另一项：交宿主改 `Doc.newline`（磁盘格式归宿主存储，UI 不写存储）
    ///
    /// 不改内存正文：换行是保存时按 `FileFormat` 归一写盘的属性（VSCode 同口径）。
    pub fn request_newline(&self, newline: Newline, window: &mut Window, cx: &mut Context<Self>) {
        self.fire_args(
            "doc.set-newline",
            Some(HostCommandArgs::Newline(newline)),
            window,
            cx,
        );
    }

    /// 状态栏编码段选了「用其他编码重新打开」：交宿主按该编码重读磁盘
    ///
    /// 重开等于丢弃未保存改动——是否提示由宿主判（脏文档宿主要拒绝或先确认，UI 不猜）。
    pub fn request_reopen_encoding(
        &self,
        encoding: Encoding,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.fire_args(
            "doc.reopen-encoding",
            Some(HostCommandArgs::Encoding(encoding)),
            window,
            cx,
        );
    }

    /// 状态栏编码段选了「以其他编码保存」：交宿主按该编码写给磁盘（正文不动）
    pub fn request_save_encoding(
        &self,
        encoding: Encoding,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.fire_args(
            "doc.save-encoding",
            Some(HostCommandArgs::Encoding(encoding)),
            window,
            cx,
        );
    }

    /// 磁盘格式（编码 + 换行）；`None` = 未命名草稿（状态栏不摆两格）
    pub fn format(&self) -> Option<FileFormat> {
        self.panel.doc().format()
    }

    /// 宿主改完磁盘格式后回写面板快照（状态栏编码 / 行尾两格同帧跟着变）
    pub fn set_doc_format(&mut self, format: FileFormat, cx: &mut Context<Self>) {
        self.panel.set_doc_format(format);
        cx.emit(EditorViewEvent::StatusChanged);
        cx.notify();
    }

    /// 宿主改写磁盘字节数后回写快照（重开 / 以指定编码保存后文件大小会变）
    pub fn set_doc_disk_bytes(&mut self, bytes: Option<u64>, cx: &mut Context<Self>) {
        self.panel.set_doc_disk_bytes(bytes);
        cx.notify();
    }
}
