# 插件与数据库接入：当前状态裁决

> **状态**：2026-12-26 现状页（只读代码核查 + 当日产品裁决）
> **定位**：本文件只回答「现在有什么、边界怎么划、哪些决策还悬着」。历史设计推演见
> [`plugin-dev-plan.md`](./plugin-dev-plan.md)、[`plugin-architecture.md`](./plugin-architecture.md)，
> 模块入口见 [`README.md`](./README.md)；这些长文档保留为决策档案，不作为「当前是否已实现」的唯一依据。
> **证据口径**：行号会随后续提交漂移，优先按符号/模块名回溯；标注「此前核查」的条目来自 2026-12-05
> 全量阅读，2026-12-26 仅对关键结论做了抽样复核。

---

## 1. 一句话结论

真正闭环运营的只有 **sidecar 数据库驱动轨**：清单契约、stdio 分帧、进程生命周期、Arrow 数据面、
安装校验、热插拔、卸载、驱动注册均有实现和测试。

其余名义上的轨（前端 UI 扩展、QuickJS 扩展宿主、wasm 计算轨、项目级插件启用）
要么只有预留 schema / 测试，要么当前构建不可用，**不应在 UI 与文档中被表述为已具备能力**。
sidecar 的信任与凭据模型已有明确设计且部分闭环（见 §4），缺口是安装同意、直传审计与 UI 注入，
而不是再发明一套权限模型。

---

## 2. 概念地图：两个平面，DuckDB 有两个角色

2026-12-26 产品裁决：

### 2.1 数据源平面（用户「连库、浏览、查询」）

- 内置一等驱动**只做四个**：**PostgreSQL、MySQL、SQLite、DuckDB**。
- 其他数据库（已实装的 SQL Server、Oracle、Python 版 PostgreSQL，以及未来的驱动）走
  **sidecar 插件轨**，以独立子进程 + Arrow 数据面接入，不再新增编译进主程序的内置数据库驱动。
- 连接对话框、导航树、SQL 工作台、驱动注册表只承认这一层的驱动身份。

### 2.2 分析引擎平面（内嵌 DuckDB 计算内核）

- `excel`、`httpfs` 等是**分析引擎自身能力**，入口是状态栏「能力」chip 与引擎扩展管理窗，
  真值在 DuckDB 系统表与 `duckdb_extensions` / `extension_operations` 两张登记表。
- **scanner 扩展（`mysql_scanner` / `postgres_scanner` / `sqlite_scanner` / `oracle_scanner`）
  保留，但定性为分析引擎内部的联邦查询 / 加速实现**，只服务于
  `crates/engine/src/duckdb/federation/` 与 `duckdb/accel.rs` 的 `ATTACH ... TYPE ..._scanner` 路径，
  受「项目策略启用 + 本机已安装 + 不联网强装」约束。
- scanner **不是数据源驱动**：不进连接管理的驱动类型列表、不进导航树连接注册、不进插件市场，
  也不与 sidecar 驱动争夺「谁支持 PostgreSQL」的表述。
- **联邦配置暂不与主连接档案统一（2026-12-26 裁决）**：主数据源连接链与分析引擎联邦 attach 源
  维持各自的配置 / 凭据读取方式；联邦侧已基本完善，当前不做连接档案合并、复用或统一 UI 改造。
  本页早先提出的「一个连接档案 + 是否允许联邦开关」属于未来可选收敛方向，**不是当前待办**。

### 2.3 DuckDB 的双重身份

| 角色 | 含义 | 主要代码 |
| --- | --- | --- |
| 数据源 | 用户主动连接 / 附加的 `.duckdb` 文件，与 pg/mysql 同级的连接体验 | 数据源驱动与连接层 |
| 分析引擎 | 应用内部计算内核：文件视图、联邦、加速、扩展、操作审计 | `crates/engine/src/duckdb/` |

二者是同一引擎的两种使用方式，不是重复的驱动建设；命名与配置存储上应持续区分「用户连接的库文件」
与「引擎自身的实例 / 缓存 / 加速库」。

---

## 3. 插件三轨的真实状态

| 轨道 | 设计文档口径 | 2026-12-26 代码现状 | 裁决 / 建议 |
| --- | --- | --- | --- |
| **sidecar 驱动** | D1：原生子进程承载数据库驱动 | **运营中**。协议、生命周期、Arrow、安装校验、热插拔、卸载、驱动双注册面均落地，有真进程集成测试与 conformance 套件 | 作为唯一正式插件产品形态继续投入 |
| **前端 UI 扩展** | D1 / 贡献点模型：panels/commands/settings | **未运行却显示激活**：`PluginManager::activate_plugin` 中 `PluginKind::Frontend => Ok(())`（`manager.rs:1092`），随后写 Active；停用分支同样基本为空操作。`contributes` 注册表只提供「贡献 N」计数，无宿主消费方 | 不应显示为已激活能力。方向需在「声明式宿主视图白名单（Zed 模式）」与「独立脚本宿主」之间正式二选一（见 §6） |
| **QuickJS 扩展宿主** | D6：内置 `rquickjs`，独立扩展宿主进程 | 本仓自有 crate 的 `Cargo.toml` 未发现 `rquickjs` 依赖；`commands.rs` / `host.rs` / `model.rs` / `plugin_view.rs` 仍为占位规模。注意：`vendor/gpui-kit-1.1.0/crates/shell` 自带 `quickjs` feature（`quickjs-jit`），**是否可复用尚未评估**，不能直接视为本项目扩展宿主已存在 | 要么补可行性评估与排期，要么在文档中标记为未启动 / 已搁置 |
| **wasm 计算轨** | Q10：曾建议「冻结为可选性能轨」；render-document 第一刀与 `manifest.capabilities.wasm` 已落地 | **依赖当前被移出解析图，`wasm` feature 打开即构建失败**：根 `Cargo.toml:381-389` 记录 extism 1.42.0 的 build-dep 钉 `cbindgen=0.29.3`，与 gpui-kit 1.1.0 引入的 `cbindgen ^0.29.4` 不交，`extism = "1.41.0"` 被注释。`manager.rs` 仍保留 Wasm 分类与未编译错误分支（约 `769/780/1090`） | 三选一后再恢复文档表述：fork/vendor 放宽冲突、换 wasmtime/wasmi 等后端、或独立子 crate 隔离依赖；若短期不做，应明确标记「构建阻断 / 移除中」，而非「冻结」 |

---

## 4. 权限、凭据与信任链：哪些真生效

### 4.1 已生效的门控

- **宿主反向 API 方法级权限**：`sidecar/host.rs` 的 `HostApiHandler` 对 `host.*` 请求做 glob 匹配
  （`permission_for` / `glob_match` / `allowed` 列表），未声明的方法不放行。
- **驱动方法安装期白名单**：清单声明的 sidecar 方法在安装 / 注册阶段校验，运行时能力以
  `driver.describe` 返回为准（设计原则：「清单可以撒谎，跑起来的进程没法撒谎」）。
- **完整性校验**：`checksums.rs` 做逐资源 SHA-256 与加载期复核；安装采用 stage 目录整体换入与失败回滚。
  `checksums.rs` 明确**不负责** `signature.json`，即当前无包签名。
- **SSH 隧道设施**：app 启动通过 `workbench::services::plugin_tunnel::install_shared` 注入共享隧道
  （`crates/app/src/main.rs` 约 733-735 行），插件与宿主连接侧可复用同一条隧道。
- **存储侧凭据加密（独立于插件授权）**：auth/network 配置、连接口令、分析凭据走项目级 DEK 分层加密；
  分析引擎联邦侧的 `credentials` 也经 `decode_keys_for_conn` 解密
  （`engine/src/duckdb/federation/attach_mount.rs`、`bootstrap.rs`）。

### 4.2 sidecar 权限不是沙箱：这是旧设计明确选择，不是漏做

`plugin-dev-plan.md` §4.6「权限与信任」把两条轨的语义明确分开：

| | wasm 轨 | sidecar 原生进程轨 |
| --- | --- | --- |
| 强制边界 | 无 host function 即无能力；路径只开 `plugin-data/<id>` / `plugin-cache/<id>` | 原生进程权限等同宿主，**不能靠清单键做 OS 级沙箱** |
| `permissions` 语义 | 门控（`PermissionType::is_gating()` 只覆盖 Frontend/Wasm） | **声明、展示、安装时信任告知与审计，不是运行时拦截器** |
| 信任来源 | 沙箱 + 清单声明 ∩ 宿主授予 | 安装时显式信任动作 + 来源标注（未来可有包签名） |

因此，`permissions.sidecar` 的 `spawn.child_process` / `net.connect` / `fs.*` / `env.inherit`
没有运行时执行器，与 `sidecar/process.rs`「注入环境变量是事实交代，不是限制」的注释一致：
**不能把这些键理解成已经生效的系统调用拦截规则。** 若未来要真正限制文件/网络/子进程，需要 OS 级机制
（作业对象、容器、最小权限账户、代理网络等），而不是在 Rust 方法分发层做 glob。

`permission.rs` 的 `PermissionManager` 与 `plugin_bridge.rs` 的 `PluginBridge`
目前仍无宿主生产调用方，主要是模块内测试与全局单例；`plugin_bridge.rs:104-105` 自己注明二者是
历史并存的两套体系。它们的去留应按「安装信任记录 + host API glob 闸」的真实模型清理，
而不是误当成 sidecar 沙箱管理器去补执行器。

### 4.3 凭据交付：设计分两条通道，实现进度不同

旧设计（`plugin-dev-plan.md` §4.2.2.0 与 §4.6.3）已经确定 sidecar「必然自己连库」，因此不追求
「凭据不出宿主进程」，而是：

1. **建连配置直传通道（当前驱动主路径）**
   - `session.open` 的 `params` 原样携带 `DriverConnectionConfig`（主机/端口/用户/口令/选项等），
     不做有损中间翻译（§4.2.1 决策表）。
   - 配套口径是：清单 `permissions.credentials = "database"` 明示；安装页单独告知
     「该插件会收到数据库密码，仅用于建立连接」；要求插件不落盘；日志/审计记录凭据交付事实。
   - 已实现的 UI 告知位于插件详情：`plugin_manager/widgets.rs` 的凭据判定与 `detail.rs`
     约 `483` 行「会接收数据库密码（仅用于建立连接）」。
   - **尚未闭合/需复核**：未发现安装或启用时的强制同意动作（现有告知在详情页，不等于安装授权）；
     也未检索到 `session.open` 直传口令的专门交付审计事件（对比：按需 `secret.resolve` 有审计）。
     「要求插件不落盘」目前是协议与文档约束，宿主无法强制第三方进程。

2. **按需引用解析通道（`host.secret.resolve`，已接线）**
   - 协议只传 `SecretRef`，插件调用时才换取一次性字节值；方法级权限由 `sidecar/host.rs` 的
     glob 闸控制（`secrets.read`，`save_as` 另需 `secrets.write`）。
   - 生产后端为 `AuthConfigSecretStore`（manager 初始化时注入，解析 `kss://auth/<id>/<field>` 等引用）。
   - 每次成功解析写 `tracing` 审计目标 `plugin_secret`：插件 id、引用、字节数，**不记值**
     （`sidecar/host_provider.rs` `resolve_secret`；审计读取侧 `engine/src/services/audit_read.rs`
     与插件管理审计视图可识别该事件）。
   - SSH 隧道 `host.ssh.open_tunnel` 也已由 `workbench::services::plugin_tunnel` 注入并带宿主侧审计。

3. **仍缺宿主设施的反向方法**
   - `host.request_credential` 与 `host.notify` 的协议、参数校验、provider trait、审计日志和测试已存在，
     但本次未发现 app/workbench 的生产注入（`with_credential_prompt` / `with_notifier`
     只在 runtime 装配代码与测试中出现）；未注入时按设计返回 `Unsupported`，而不是假成功。

### 4.4 其他信任与恢复项

- 无插件包签名 / 发布者身份体系（P5 未开始）。本地竞品 Zed 同样不做包签名，而是依赖 registry 审核与
  HTTPS；签名可后置，**安装时知情同意、来源可追溯、凭据解析审计更贴近当前模型**。
- 崩溃后的显式恢复动作未接到插件管理 UI：supervisor/manager 具备内部重启能力
  （如 `manual_restart` / `restart_plugin`），但用户侧主要只能停用后重新启用。

> 一句话：sidecar 的安全模型不是「沙箱隔离」，而是「用户显式信任该原生进程 + 最小化按需取凭据 +
> 取密/隧道/存储留审计」。当前短板不是给 `spawn/net/fs` 清单键补一个假执行器，而是
> **安装/启用同意动作、建连口令直传的交付审计、`request_credential` 的 UI 注入**这三件旧设计里
> 尚未完全落地的事。

---

## 5. 项目级插件与贡献点：已建表，但无产品消费

- `PluginService` 存在全局方法与项目级 6 个方法（`plugin_service.rs:76`、
  `enable_plugin_in_project` 约 `:319`），但生产代码未发现调用方；调用仅见于 `tests/`。
- `project_used_plugins` / `project_plugin_config` 两张表没有对应的项目启用 UI 或业务读取链。
- 旧决策 Q1 提出迁到统一的 `project_resources(kind, id, ...)` 资源表；**本次在 `crates/` 下未检索到
  `project_resources` 实现**，迁移尚未发生，Q1 仍悬空。
- `contributes`（commands / panels / settings）有清单校验、冲突检测、`ContributionRegistry`
  和面板「贡献 N」展示，但 `PanelRegistry` / `CommandRegistry` 未接宿主布局与命令系统。
- 这与 dev-plan 自己的 non-goal（插件不直接绘制 GPUI，只产出声明与数据；webview 路线被否）存在张力：
  现有 `panels.location=left/right/center` 模型更接近「插件自带视图」的旧 VS Code 形态，
  而新口径需要的是「宿主已知视图 + 参数」的声明式贡献。

---

## 6. 仍需拍板的边界

1. **~~同一外部数据库两条访问链是否统一配置~~（2026-12-26 已裁决：暂不统一）**：
   主数据源连接链与分析引擎联邦 attach 源维持两套配置与凭据读取；联邦侧已基本完善，
   不做连接档案合并、SSH/TLS/指纹/策略复用改造。未来若出现强需求，再评估
   「一个连接档案 + 是否允许引擎联邦」的映射层。
2. **内置四驱动的打包形态**：`docs/architecture/plugin/sqlx-driver-extraction-plan.md`
   提出的 sqlx 驱动外抽是否仍执行；若执行，外抽产物与 sidecar 插件轨是同一协议还是仅编译期 feature，
   需要与「内置只做四个」的口径对齐。
3. **sidecar 官方驱动的支持边界**：`tools/plugin-drivers/` 下 mssql / oracle / postgres-py 的
   发布、版本兼容、运行时依赖（Python / JDBC）与自动更新策略；第三方驱动安装时的信任告知与来源标注。
4. **插件信任与凭据交付的剩余落地项**：不把 sidecar 的 `spawn/net/fs` 清单键补成假沙箱执行器；
   按 §4.2–4.3 的既有设计，优先补：① 安装 / 启用时对「接收数据库密码、原生进程具备本机用户权限」的
   显式同意与信任记录；② `session.open` 直传凭据的交付审计（不记口令值）；
   ③ `host.request_credential` / `host.notify` 的生产 UI 设施注入；
   ④ 清理或合并 `PermissionManager` 与 `PluginBridge` 两套历史实现。
   若未来要做真正的进程能力限制，应单独立项 OS 级沙箱，而不是扩展 glob 权限表。
5. **UI 扩展形态**：正式选择「声明式宿主视图 / 命令 / 设置贡献（白名单视图 id + 参数）」还是
   「独立脚本扩展宿主」；若选后者，再评估 gpui-kit vendor 内 quickjs 能力可否复用。
   在决策前，`Frontend => Ok(())` 的假激活应改为明确的不支持状态，贡献计数应标注为「清单预留」。
6. **wasm 轨去留**：恢复依赖（fork / 换后端 / 独立子 crate）并补真实资产与宿主调用，
   还是移除 feature、manifest 段与 `render.rs` 的产品表述；不保留「打开即失败」的 feature。
7. **项目级插件模型**：Q1 二选一——迁移到统一 `project_resources` 并接项目启用 UI，
   或删除无生产调用的项目级方法与两张表，避免继续维持「已建待接」的预期。
8. **策略入口的关系**：分析引擎扩展的项目策略（是否允许联网安装 / 联邦）、主连接的连接策略与指纹、
   未来插件授权，是否在同一「项目安全策略」面呈现；底层可分模块，但用户需要能在一处看懂
   「这个项目允许什么」。
9. **插件崩溃恢复 UX**：是否在插件管理详情中提供显式「重启」动作，接已有内部重启能力。
10. **文档治理**：本页作为当前状态入口；`README.md` 的进度日志停在 2026-12-06，
    `engine-extensions.md` 文首仍写「设计稿 / 未实现」，但其 §1.3 与 12 月更新记录显示
    inventory / verify / reconcile 已接线，需要回写状态，避免读者把已实现部分误判为纯设计。

---

## 7. 已验证的关键代码索引（2026-12-26）

- 插件分类与激活：`crates/plugin/src/manager.rs`
  - Wasm 分类 / 未编译分支：约 `769`、`780`；激活分派约 `1090`；Frontend 空成功：`1092`。
- wasm 依赖阻断：根 `Cargo.toml:381-389`（extism / cbindgen 冲突说明与注释掉的依赖）。
- 宿主反向 API 权限闸：`crates/plugin/src/sidecar/host.rs`（`permission_for`、`glob_match`、`HostApiHandler`）。
- 凭据引用解析 / 审计 / SSH 与提示设施：`crates/plugin/src/sidecar/host_provider.rs`
  （`resolve_secret` 写 `plugin_secret` 审计目标）、`sidecar/secret_store.rs`、
  `sidecar/runtime.rs`（设施注入装配）。
- 权限历史实现：`crates/plugin/src/permission.rs`、`crates/plugin/src/plugin_bridge.rs`。
- 原始权限与凭据决策：[`plugin-dev-plan.md`](./plugin-dev-plan.md) §4.2.2.0（Host API）、
  §4.6（双轨权限语义与「凭据交给 sidecar 且要求不落盘」）。
- 凭据告知 UI：`crates/workbench/src/panels/plugin_manager/widgets.rs`
  （`credentials == "database"` 判定）、`detail.rs` 权限详情区。
- 项目级服务：`crates/plugin/src/plugin_service.rs`（`PluginService::new`、`enable_plugin_in_project`）；
  生产调用方未发现，测试位于 `crates/plugin/tests/`。
- SSH 隧道注入：`crates/app/src/main.rs`（`plugin_tunnel::install_shared`）、
  `crates/workbench/src/services/plugin_tunnel.rs`。
- 引擎扩展真值与联邦凭据：
  `crates/engine/src/duckdb/extensions/`、
  `crates/engine/src/duckdb/federation/`、
  `crates/engine/src/duckdb/accel.rs`。
- 引擎扩展设计与实现记录：[`engine-extensions.md`](./engine-extensions.md)
  （注意文首状态与后文更新记录存在时间差）。
- 历史阶段与决策：[`plugin-dev-plan.md`](./plugin-dev-plan.md)
  （D1/D6、Q1/Q4/Q6/Q10/Q11、P0–P5 进度表）、[`plugin-architecture.md`](./plugin-architecture.md)。

---

## 8. 本页不做的事

- 不判定 sidecar 协议需要重写；现有分帧、生命周期、Arrow 直灌、安装换入与测试体系是项目资产。
- 不把 scanner 联邦从分析引擎中删除（2026-12-26 裁决：保留为引擎内部能力）。
- 不代表已批准任何代码改造；上述条目是现状与待决策清单，实施需另行确认范围。
