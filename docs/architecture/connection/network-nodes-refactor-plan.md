# 网络 Tab「节点编排」落地任务书

> 状态：待开工（版式原型已定稿并入库，提交 `a9a3b877`）
> 决策依据：`connection-dialog-architecture.md` 决策 #136
> 原则：原型只定「长什么样」；本文只解决「怎么落」。每一刀独立可编译、可回滚、单独提交。

## 1. 现状与证据

| 层 | 现状 | 证据 |
| --- | --- | --- |
| 对话框状态 | 单值引用，存**档案名** | `components/connection_dialog/state.rs:1520`（回读）、`:1712`（保存时名称→id 反查） |
| 领域模型 | 单值 `network_config_id` | `connection/src/model.rs:73`（`DataSource`）、`:115`（`DataSourceSaveInput`） |
| 项目库 | 单列 | `store/src/persistence/project_connection_store.rs:71`（DDL）、`:95`（`required_cols` 补列）、`:191`（INSERT 列） |
| 全局库 | 同构单列 | 需同步改（`global_connections`，与项目侧同结构） |
| 运行时解析 | 只吃单 id | `connection_dialog/src/services/connection_service/network.rs:10`；调用点 `runtime.rs:891`、`workbench/src/services/nav_runtime.rs:94`、`plugin_tunnel.rs:168` |
| 引用计数 | 只按单值 + 链 hop | `data_source_service.rs:471`、`:483-498`、`:536` |
| 两层模型 | 已支持「有序 hop 数组」 | `network.rs:104-121`（`two_layer_lookup`：先查 `chains` 再查 `net_resources`） |

结论：**顺序与「按 id 引用」在运行时层已经具备**（`chains.hops` 就是有序 id 数组，`expand_chain_config` 负责展开）。缺的是连接侧的表达与读写路径。

## 2. 目标数据形态

`connections.network_refs`（TEXT，JSON 数组，保序）：

```json
[{"node_id":"C_prod","enabled":true},{"node_id":"NR_proxy","enabled":false}]
```

- `node_id` 可以是 `chains.id`，也可以是 `net_resources.id`——两者同域，`two_layer_lookup` 已按 id 分流。
- 顺序即执行顺序；`enabled=false` 的行保留但不参与链路。
- 不存名称：改名不漂移，删除守卫可按 id 计数。
- **不做兼容**（用户 2026-12-03 拍板）：只认 `network_refs`，不回退 `network_config_id`、不双写；旧列保留不删，代码不再写入。存量连接没有 refs 即视为直连。

## 3. 分刀计划

### 刀 1｜模型与存储（无 UI、无行为变化）

- `connection/src/model.rs`：`DataSource`、`DataSourceSaveInput` 各加 `network_refs: Option<String>`（`#[serde(default)]`）。
- `store`：项目库与全局库的 DDL、`required_cols`、INSERT / SELECT 映射同步加列。
- 全仓 21 处结构体字面量补 `network_refs: None`（`DataSource` 11 处、`DataSourceSaveInput` 10 处，编译器会逐一列出）。
- 验证：`cargo check -p rds-connection -p rds-store` + `cargo test -p rds-store`。
- 完成判据：存量连接读回 `network_refs = None`，行为与改动前一致。

### 刀 2｜解析层（纯函数，可单测）

- `network.rs` 新增 `resolve_network_method_from_refs(refs_json, project_path)`：
  - 逐行按 id 查（沿用 `two_layer_lookup` / `project_query_two_layer`），展开为 `Vec<ChainHop>`；
  - `enabled=false` 跳过；
  - 拼成 `ConnectionMethod::Chain(hops)`；只有一跳且该行本身不是链时，返回该跳的原生方法（保留 SSH/代理语义）；
  - 任一行不可解析 → 返回错误，整链不可用（对齐现有 `missing_hop_makes_chain_unusable_not_partial` 的取舍，不静默跳过）；
  - `refs` 为空 → 调用方回落 `resolve_network_method_with_project`。
- 单测：顺序保持、启用过滤、缺资源报错、空 refs 回落。
- 验证：`cargo test -p rds-connection-dialog network`。

### 刀 3｜保存与回读接线

- `staging.rs:107` 一带：草稿增加 `network_refs`（有序行）。
- `state.rs:1712`：保存时只写 `network_refs`，`network_config_id` 写 `None`（不双写）。
- `state.rs:1520`：回读只读 `network_refs`；为空即直连，不回退单值。
- 完成判据：多行保存后重开对话框，顺序、启用位、类型、摘要与保存前一致。

### 刀 4｜删除守卫

- `data_source_service.rs:471` / `:536`：`ReferenceField::NetworkConfig` 分支同时扫 `network_refs` 里每个 `node_id`。
- 测试：一条节点被两处连接引用时计数为 2；停用行也计数（删除仍会改变行为）。
- 验证：`cargo test -p rds-connection-dialog`。

### 刀 5｜执行侧接线

- `runtime.rs:891`、`nav_runtime.rs:94`、`plugin_tunnel.rs:168` 三处：refs 非空时走新解析，空则维持原路径。
- `engine` 的 `ConnectRequest` 不动（仍收 `ConnectionMethod`）。
- 验收：需可达的 SSH / 代理环境，人工确认「启用行参与、停用行不参与、顺序生效」。

### 刀 6｜版式迁移（纯 UI）

- `network_tab.rs`（现 452 行）按原型重排：节点块（块头两入口）→ 行（序号 / 类型 / 标题 / 摘要 / 连接级开关 / `↑ ↓` / 更换 / 移除 / 展开）→ 只读子行 → TLS 行 → 出口路径派生 → 两级测试。
- 引用弹窗：只读，不允许增删跳；自建弹窗：可增删跳。
- 与刀 1–5 的接口以「行 = `node_id` + `enabled`」为唯一约定。

## 4. 已拍板（2026-12-03）

1. **新档案落域**：一律写**全局**库（`chains` / `net_resources`），项目侧只做引用，不在项目库复制档案。
2. **测试的真实性**：真建隧道。节点测试 = 按行序截断到该行（含其前所有启用行）实际建连握手；整链测试 = 全部启用行。复用 probe 的建连能力，带超时（沿用档案 `timeout_s`）与取消；失败要区分「握手超时」「认证失败」「目标不可达」，不能只给一个红叉。
3. **旧单值连接的呈现**：不做兼容——不伪造成一行，也不保留旧卡；只读 `network_refs`，为空即直连。

## 5. 提交与验收纪律

- 一刀一 commit，刀 1–4 以 `cargo check` / `cargo test` 为准；刀 5 需真环境；刀 6 出截图并与原型逐块对照。
- 刀 1–4 不改任何用户可见行为，可先合入；刀 5、6 需一起验收。
