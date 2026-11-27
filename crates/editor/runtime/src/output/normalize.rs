// 责任: 内核富输出的"MIME 择优"——一套输出可能同时带 text/html、image/png、text/plain，
//       由这里按固定优先序挑一条给 ui；挑不到就退回纯文本。
//
// 边界：只做**选择**，不渲染、不解码（字节交给 ui 的 loader，文件交给 fs）；顺序是常量，
// 不随主题 / 语言变——同一份输出在任何地方挑出同一条，才谈得上"可复算"。
//
// 为什么不是"全部交给 ui 自己挑"：三处界面（结果卡 / 导出 / 历史预览）各挑一次，
// 迟早挑出不一致的结果；择优规则只能有一份。

use editor_model::result::{RichData, RichOutput};

/// 优先序：越靠前越"信息密度高且我们真能渲染"
///
/// - 自有的 notebook 富类型优先（以后接 widget 时插在最前）；
/// - HTML / SVG 能原样显示；
/// - PNG / JPEG 交给图片 loader；
/// - Markdown 比纯文本多一层结构；
/// - `text/plain` 永远垫底（任何内核都至少给这一条）。
pub const PREFERENCE: &[&str] = &[
    "text/html",
    "image/svg+xml",
    "image/png",
    "image/jpeg",
    "image/gif",
    "text/markdown",
    "application/json",
    "text/plain",
];

/// 在优先序里的位次（越小越优先）；不在表里返回 `None`
pub fn rank(mime: &str) -> Option<usize> {
    // MIME 参数（`text/html; charset=utf-8`）不影响选型
    let base = mime.split(';').next().unwrap_or(mime).trim();
    PREFERENCE.iter().position(|candidate| *candidate == base)
}

/// 从一组输出里挑一条
///
/// 同等位次取先到的那条（内核的排列顺序即它的偏好）；全都不在表里时退回第一条文本型，
/// 仍然没有就 `None`（调用方据此显示"无可展示输出"，而不是画一个空卡）。
pub fn pick(outputs: &[RichOutput]) -> Option<&RichOutput> {
    outputs
        .iter()
        .filter_map(|output| rank(output.mime()).map(|rank| (rank, output)))
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, output)| output)
        .or_else(|| {
            outputs
                .iter()
                .find(|output| matches!(output.data(), RichData::Text(_)))
        })
}

/// 挑一条并给出"是否能按原 MIME 渲染"的说明（ui 用来决定是否加"以文本显示"角标）
pub fn pick_with_note(outputs: &[RichOutput]) -> Option<(&RichOutput, bool)> {
    let picked = pick(outputs)?;
    let native = rank(picked.mime()).is_some();
    Some((picked, native))
}
