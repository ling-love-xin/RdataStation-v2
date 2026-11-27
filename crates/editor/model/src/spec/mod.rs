// 责任: 定义文档形态 Shape 与两轴规格 DocSpec 的构造器与不变量断言。

// 状态: M0 骨架，仅占位；实现见开发计划 M1-2。
// 预算 260 行（设计文档 §10.2 / §3.1）。判据：DocSpec 只有 shape + lang 两轴，
// 执行器与呈现不得出现在这里（那是 session::SessionBind）。
pub mod preset;
