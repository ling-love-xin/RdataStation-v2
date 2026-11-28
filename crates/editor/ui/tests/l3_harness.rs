// 责任: L3 测试基础设施的自检——headless App 能起、主题令牌可读（等宽字体族、字号、highlight
// keyword 样式），证明 M5 写窗口级视图断言之前这套 harness 已可用。本层不开窗：M4 全部模块只到
// 内容模型，没有 `Render` 类型可挂（见台账偏离「不实现 Render」）。

#[gpui_kit::test]
fn headless_app_exposes_theme_tokens(cx: &mut gpui_kit::TestAppContext) {
    cx.update(gpui_kit::init);
    let (mono, size, has_keyword) = cx.update(|cx| {
        use gpui_kit::component::ActiveTheme as _;
        let theme = cx.theme();
        (
            theme.mono_font_family.to_string(),
            theme.font_size,
            theme.highlight_theme.style("keyword").is_some(),
        )
    });
    assert!(!mono.is_empty(), "等宽字体族必须由主题解析出具体家族");
    assert!(size > gpui_kit::px(0.0), "字号必须大于 0");
    assert!(has_keyword, "主题必须带 keyword 样式（body 着色走它）");
}
