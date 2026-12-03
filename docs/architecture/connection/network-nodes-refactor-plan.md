# 网络 Tab「节点编排」落地任务书

> 状态：**六刀已全部落地**（刀 1 `4f201bc1` → 刀 6c `7f953927`，`origin/main` 已同步）；仅剩真机验收（需可达 SSH / 代理环境，人工执行）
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
- **落地 `4f201bc1`**：迁移 `store/migrations/global/045_add_network_refs.sql`、`project_meta/041_add_network_refs.sql`；`SaveGlobalConnectionInput` / `ConnectRequest` / `ProbeConfigInput` 全链透传。坑：`include_dir!` 不追踪新增 SQL，需 touch `crates/store/src/lib.rs` 强制重编，否则测试报 `no such column`。

### 刀 2｜解析层（纯函数，可单测）

- `network.rs` 新增 `resolve_network_method_from_refs(refs_json, project_path)`：
  - 逐行按 id 查（沿用 `two_layer_lookup` / `project_query_two_layer`），展开为 `Vec<ChainHop>`；
  - `enabled=false` 跳过；
  - 拼成 `ConnectionMethod::Chain(hops)`；只有一跳且该行本身不是链时，返回该跳的原生方法（保留 SSH/代理语义）；
  - 任一行不可解析 → 返回错误，整链不可用（对齐现有 `missing_hop_makes_chain_unusable_not_partial` 的取舍，不静默跳过）；
  - `refs` 为空 → 调用方回落 `resolve_network_method_with_project`。
- 单测：顺序保持、启用过滤、缺资源报错、空 refs 回落。
- 验证：`cargo test -p rds-connection-dialog network`。
- **落地 `342dd12d`**：另有 `NetworkRef`、`parse_network_refs`（坏 JSON / 缺 `node_id` 报错，不静默降级为直连）、`method_to_hops` / `hops_to_method`（0 跳 → `None`，1 跳 → 原生变体保语义，n 跳 → `Chain`）；4 个单测。

### 刀 3｜保存与回读接线

- `staging.rs:107` 一带：草稿增加 `network_refs`（有序行）。
- `state.rs:1712`：保存时只写 `network_refs`，`network_config_id` 写 `None`（不双写）。
- `state.rs:1520`：回读只读 `network_refs`；为空即直连，不回退单值。
- 完成判据：多行保存后重开对话框，顺序、启用位、类型、摘要与保存前一致。
- **落地 `3fa72c6c`**：`ConnectionDraft.network_refs: Vec<DraftNetRef>`；`state.network_refs` 为唯一权威副本，`collect()` / `draft_to_save_input()` 只写 `network_refs_json`、`network_config_id: None`。

### 刀 4｜删除守卫

- `data_source_service.rs:471` / `:536`：`ReferenceField::NetworkConfig` 分支同时扫 `network_refs` 里每个 `node_id`。
- 测试：一条节点被两处连接引用时计数为 2；停用行也计数（删除仍会改变行为）。
- 验证：`cargo test -p rds-connection-dialog`。
- **落地 `fb453cf7`**：私有 `network_nodes_of` 自己解析、**不过滤 `enabled=false`**；坑：初版复用 `parse_network_refs` 导致停用行漏计（测试 `left: 1, right: 2`），改独立解析后通过。新增真实临时全局库测试 `count_references_counts_ordered_network_refs`。

### 刀 5｜执行侧接线

- `runtime.rs:891`、`nav_runtime.rs:94`、`plugin_tunnel.rs:168` 三处：refs 非空时走新解析，空则维持原路径。
- `engine` 的 `ConnectRequest` 不动（仍收 `ConnectionMethod`）。
- 验收：需可达的 SSH / 代理环境，人工确认「启用行参与、停用行不参与、顺序生效」。
- **落地 `175c0bb2`**：`build_probe_config` 与 `nav_runtime` 走 `resolve_network_method_from_refs`（`Ok(None)` → 直连）；旧 A2 硬门禁测试改写为 `legacy_single_network_id_is_no_longer_hard_gated`；`plugin_tunnel::SshConfigSource::resolve` 保持单值入参并加注释划界（入参是单个 SSH 档案 id，不是 refs 串）。

### 刀 6｜版式迁移（纯 UI，拆三小步）

- **6a `a7e4e8b1`｜行视图 + 节点行列表**：`helpers/net_summary.rs` 加 `NetRowView { id, name, enabled, route }`、`NetRowView::is_chain()`、`net_rows_chain()`（只取启用行、按行序拼 hops；缺档案 / 解析失败返回原因，不退化成直连）；`state.network_route` → `network_rows`；`network_tab.rs` 全量重排：出口路径派生 + 节点入口（`＋ 引用已有节点` / 管理网络档案）+ 行（序号 / 类型 / 名称 / 摘要 / 开关 / `↑↓` / 移除 / 展开）+ TLS 行；3 个单测。
- **6b `1c963423`｜两级测试真建隧道**：`network.rs` 加 `NetworkTestOutcome` / `test_network_refs`（`resolve` → `apply_network_method_endpoint_with_tls` → 解析 endpoint → `TcpStream::connect`，8s 超时，测后立即释放隧道，不做数据库握手）；节点测试按 key 截断 `network_refs[..=ix]`；`invalidate_net_tests()` 在增删 / 改序 / 停用后作废结果。
- **6c `7f953927`｜自建链就地增删跳**：`NetRowView` 加 `imported`（`source_id` / `snapshot_at` 存在即引用或快照 → 只读）与 `hop_ids`；`state` 加 `add/remove/move_chain_hop`（改写 `chains.hops` → 写全局库 → 作废测试 → 刷新）；`data_source_service` 加 `list_net_resource_summaries`（不带 `props`）/ `chain_hop_ids` / `set_chain_hops`（缺链报错，不建空链）；展开区自建链显示 `↑↓×` 与「＋ 添加跳」，引用链显示「引用链 · 别人存的，只读」。
- 引用弹窗只读、自建弹窗可增删跳；与刀 1–5 的接口以「行 = `node_id` + `enabled`」为唯一约定。

## 4. 已拍板（2026-12-03）

1. **新档案落域**：一律写**全局**库（`chains` / `net_resources`），项目侧只做引用，不在项目库复制档案。
2. **测试的真实性**：真建隧道。节点测试 = 按行序截断到该行（含其前所有启用行）实际建连握手；整链测试 = 全部启用行。复用 probe 的建连能力，带超时（沿用档案 `timeout_s`）与取消；失败要区分「握手超时」「认证失败」「目标不可达」，不能只给一个红叉。
3. **旧单值连接的呈现**：不做兼容——不伪造成一行，也不保留旧卡；只读 `network_refs`，为空即直连。

## 5. 提交与验收纪律

- 一刀一 commit，刀 1–4 以 `cargo check` / `cargo test` 为准；刀 5 需真环境；刀 6 出截图并与原型逐块对照。
- 刀 1–4 不改任何用户可见行为，可先合入；刀 5、6 需一起验收。

## 6. 落地后状态（2026-12-03）

- 编译 / 单测：`cargo test -p rds-connection-dialog --lib` **140 passed**；`cargo check -p rds-workbench --all-targets` 0 错 0 警。
- 提交序列：`a9a3b877`（原型）→ `73b4cf5a`（本任务书）→ `4f201bc1` → `342dd12d` → `3fa72c6c` → `fb453cf7` → `175c0bb2` → `a7e4e8b1` → `1c963423` → `7f953927`；`HEAD = origin/main`。
- **未做**：真机端到端验收（打开对话框看增删跳是否即时生效、引用链按钮是否隐藏、两级测试是否真拨号）——需要可达的 SSH / 代理环境，且按用户要求不擅自启动验证，由用户手动执行。

## 7. 人工验收清单（真机，逐条记 pass / fail + 证据）

前置：① 一条可用的 SSH 档案（或代理档案）；② 一个不可达端口做负例（如 `127.0.0.1:1`）；③ 目标库地址真实可连。

### A. 版式（对照原型 `net_nodes_preview.rs`）
| # | 操作 | 期望 |
| --- | --- | --- |
| A1 | 新建连接 → 网络 | 三块自上而下：出口路径 / 网络节点 / TLS；无旧「单值下拉」卡 |
| A2 | 不加任何节点 | 路径显示「直连：本机 → 目标数据库」；整链测试按钮禁用 |
| A3 | 加 1 条 SSH | 路径显示 `本机 → SSH → 目标`；行内序号 1、类型 chip、名称、摘要、连接级开关、↑↓、移除、展开 |

### B. 有序引用
| # | 操作 | 期望 |
| --- | --- | --- |
| B1 | 引用 SSH + 代理两行，点第 2 行 `↑` | 行、序号、路径 hop 顺序同时变化；重开对话框顺序保持（已落库） |
| B2 | 关掉第 2 行的开关 | 行变灰、路径少一跳；再打开恢复 |
| B3 | 点「移除」 | 只删这条连接上的引用；配置中心里档案仍在 |
| B4 | 「管理网络档案」 | 跳到配置中心网络域（不是旧内层弹窗） |

### C. 两级测试（真拨号）
| # | 操作 | 期望 |
| --- | --- | --- |
| C1 | 整链测试（地址可达） | 「✔ 整链通：… ms」；耗时符合真实握手而非 0 ms |
| C2 | 整链测试（地址 `127.0.0.1:1`） | 「✘ 整链不通：N s 内目标端口未响应 / 隧道端点连接失败」，不是笼统红叉 |
| C3 | 第 2 行展开 →「测试此节点」 | 只验到该行为止；第 1 行单测通、第 2 行不通时两级结论不同 |
| C4 | 改顺序 / 开关 / 增删跳后 | 两级结果自动回「未测」，不残留旧结论 |

### D. 自建链增删跳（6c）
| # | 操作 | 期望 |
| --- | --- | --- |
| D1 | 配置中心新建一条链 → 回来引用 → 展开 | 跳行右侧有 `↑ ↓ ×`，底部有「＋ 添加跳」 |
| D2 | 「＋ 添加跳」选一个资源 | 跳即时追加；路径与摘要同步；重开对话框仍在（已写 `chains.hops`） |
| D3 | 跳行 `↑` / `↓` / `×` | 顺序与数量即时变化并落库；最后一跳删空后整条链按空链处理（直连语义由解析层判） |
| D4 | 展开一条**引用 / 快照**链（`source_id` 或 `snapshot_at` 非空） | 只见跳行 + 「引用链 · 别人存的，只读」，**没有** ↑↓× 与「＋ 添加跳」 |
| D5 | 断网或锁库时改跳 | 行内红字「改跳失败：…」，不静默吞掉 |

### E. 回归
| # | 操作 | 期望 |
| --- | --- | --- |
| E1 | 打开一条 `network_config_id` 有值、`network_refs` 为空的旧连接 | 视为直连，不建隧道、不报错 |
| E2 | 文件型连接（SQLite 等） | 不出现「网络」Tab |
| E3 | 保存后重开 | 顺序、启用位、类型、摘要一致；`network_config_id` 仍为空 |

判据：全部 pass 才算刀 6 验收完成；任一 fail 需记「操作 / 期望 / 实际 / 截图」，回到对应刀的提交修。
