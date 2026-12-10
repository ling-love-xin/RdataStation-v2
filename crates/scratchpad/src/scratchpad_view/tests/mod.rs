//! 草稿箱面板单测（2026-12-10 刀55：由 1681 行单文件按主题拆成 `tests/` 目录）。
//!
//! 上半部分是纯函数语义；K10（2026-10-09）追加了**面板层窗口级测试**
//! （gpui 测试窗口 + 最小宿主）：渲染 / 选中 / 打开端口 / 只读拒绝可自动回归。
//! 真点击与真轮询仍见 `scratchpad-user-guide.md` §9 验收清单。
//!
//! 拆分为纯搬家：每个子模块保留原用例与断言，共享夹具集中在 `support.rs`；
//! 不使用 `use gpui_kit::*` 通配导入（会把 `test` 属性宏带入作用域，见 editor 同款注释）。

mod boundary;
mod ops;
mod panel;
mod pure;
mod refs;
mod search;
mod support;
mod toolbar;
mod tree;
