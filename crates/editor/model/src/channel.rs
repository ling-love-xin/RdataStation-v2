// 责任: 把执行通道语义（定义在零依赖中立 crate `rds-exec-channel`）引出，供编辑器内部统一命名。
//
// 为什么定义不在模型层：`editor_model` 不能被编辑器外的 crate 直接依赖（门禁 ② 对外单一入口），
// 而 `crates/workbench_shell`（旧工作台 UI）也要读同一个枚举。定义放在中立 crate 里，
// 编辑器与工作台各引一次——**全仓仍然只有一份**，不会出现"菜单说可写、执行器说不可写"。
//
// 这里保留独立文件的理由：编辑器内部一律写 `editor_model::channel::ExecChannel`，
// 将来换层（例如并入会话模块）只改这一处出口，不改调用点。

pub use exec_channel::ExecChannel;
