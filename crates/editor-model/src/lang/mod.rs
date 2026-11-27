// 责任: 定义语言档案 LangProfile（高亮 / 缩进 / 补全 / LSP 策略 / 可运行项 / 注释 / 折叠）。

// 状态: M0 骨架，仅占位；实现见开发计划 M1-7。
// 预算 320 行（设计文档 §7）。判据：LspPolicy 三态可关（Off / On{launch,autostart}），
// 默认 Off 不是异常值。
pub mod quick_open;
pub mod registry;
