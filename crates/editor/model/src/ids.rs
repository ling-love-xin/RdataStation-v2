// 责任: 定义编辑器的强类型标识（DocumentId / PanelId / LangId / CommandId / ConnRef / KernelRef / RunSpec）。

// 状态: M0 骨架，仅占位；实现见开发计划 M1-1（含 store / doc 同批）。
// 预算 160 行（设计文档 §10.2）。判据：所有标识互不可混用，且不需要 `String` 兜底。
