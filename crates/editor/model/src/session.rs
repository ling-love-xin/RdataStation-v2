// 责任: 定义会话级绑定 SessionBind（执行器 ExecTarget + 呈现 Presentation）与合法组合判据。

// 状态: M0 骨架，仅占位；实现见开发计划 M1-3。
// 预算 340 行（设计文档 §3.2 / §6）。判据：
//   - exec = None 是默认（新建/打开 .py 不跑任何东西，对齐"Zed 可关 LSP、新建 py 不必执行"）；
//   - ExecTarget 四种：None / Connection / Kernel / Process；
//   - 非法呈现组合在构造期返回 Err，而不是运行时静默降级。
