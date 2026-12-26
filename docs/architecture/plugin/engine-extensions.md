# 引擎扩展（DuckDB）· 管理面设计稿

> **状态**：设计稿 v1 · 2026-12-05 · **未实现**
> **上位决策**：`plugin-architecture.md` §7.1 / §7.2（心智统一、物理分开；**不建镜像表**；项目引用归 P3-g）
> **落点裁决**：方案 B —— 独立管理面（用户 2026-12-05 裁决），**不**塞进「分析引擎」Sheet
> **入口**：系统状态栏「引擎能力」chip
> **原型**：`prototype/engine-extensions.html`（`node check-prototypes.mjs` 里本文件 ✓；同目录 `plugin-manager-preview.html` 缺探针是**既有**状态，与本次改动无关）
> **前置验证**：`crates/engine/tests/extension_registry_probe.rs`（已实跑通过，见 §1.4）

---

## §0 一句话

后端已经有「准入 / 登记 / 校验 / 处置」四段（`crates/engine/src/duckdb/extensions/`，2026-11-14）却**零 UI 消费者**；这扇窗口只做一件事——把「这台机器上，哪个引擎能力真的能用、凭什么、谁动过」摊开，并且把两个已经实现的处置动作（认领 / 移出）安全地接出去。

---

## §1 现状台账

### 1.1 能力清单是白名单，不是扩展市场

`ExtensionAbility`（`mod.rs:46-98`）只有 5 个：

| 能力 | 扩展名 | 仓库 | 消费者 | 用不上时的表现 |
|---|---|---|---|---|
| Excel 读写 | `excel` | official | XLSX 导入 / 导出（`services/execution_service.rs:508`） | 导出 xlsx 直接失败，只有一句文案 |
| MySQL 联邦扫描 | `mysql` | official | 联邦查询 / 直连扫描（`duckdb/accel.rs:112`） | 联邦查询报错 |
| PostgreSQL 联邦扫描 | `postgres` | official | 同上 | 同上 |
| SQLite 联邦扫描 | `sqlite` | official | 同上 | 同上 |
| Oracle 联邦扫描 | `oracle_scanner` | **community** | 同上 | 同上；且来源是社区源 |

`ability.repository()` 决定 `INSTALL … FROM community` 与否，`ability.source()` 就是登记表的 `source` 列。**因此管理面天然是一张 5 行的表**，不做搜索、不做任意包名安装——这一点必须在界面上写出来，否则用户会当成扩展市场。

### 1.2 数据模型：真值在引擎，我们只记「做过什么」

表在 `crates/store/migrations/global/031_duckdb_extensions.sql`（2026-11-14 引入，提交 `65e439d3`）：

- `duckdb_extensions`：主键 `(extension_name, kernel_version, platform)`，列 `source / file_path / sha256 / size_bytes / state / last_error / installed_at / verified_at`；
- `extension_operations`：`scope / actor / action / result / reason / before_json / after_json`，action ∈ `install|load|verify|import|remove|forget|missing`，actor ∈ `ui|runtime|migration|cli`，3 个索引（`idx_ext_ops_time` / `idx_ext_ops_extension` / `idx_ext_ops_action`）。其中 `missing` 只是取值表预留，**全仓没有写入点**（§16.12.4）；`forget` 是 2026-12-19 新增的「注销登记」（§16.12.4）。

口径是 plugin-architecture §7.2 定的：**不建引擎扩展的镜像表**，真值永远取 `duckdb_extensions()`；登记表只回答「我们记得装过什么、指纹是多少、上次为什么失败」。

### 1.3 后端已有的四段

| 模块 | 能力 | 是否被调用（2026-12-19 复核） |
|---|---|---|
| `mod.rs` | `ensure(conn, ability)` 先 `LOAD` 后 `INSTALL`；`record_best_effort` 写两张表；sha256 | 业务路径有调用（2 处） |
| `inventory.rs` | 三方对照（登记 ↔ 磁盘 ↔ 引擎报告）+ 4 种偏差 + `notes` | 已接线：`ExtensionBoard::load_extensions`（后台线程）、状态栏 chip 计数、`verify` / `reconcile` 内部 |
| `verify.rs` | 重算指纹比对，`Matched / Changed / Seeded` | 已接线：能力扩展窗口的「校验」（§16.13；此前确为死代码） |
| `reconcile.rs` | 只处置 `UnregisteredOnDisk`：`Adopt(import)` / `Discard(remove)` | 已接线：窗口的「登记为已装」/「移出」 |

> 下表原是设计稿写下的**历史快照**（当时三块都还没人调）：`inventory` / `verify` / `reconcile`
> 现在的调用点见上表；`inventory()` 仍只允许在后台线程调用（临时内存连接 + 扫目录），`render` 里不许碰。

### 1.4 前置验证：两张表在真机上是 0 行，为什么

只读查证（2026-12-05）：

| 数据根 | `duckdb_extensions` | `extension_operations` | 备注 |
|---|---|---|---|
| `target/debug/data/system/global.db`（679,936 B，12-05 00:18） | 0 行 | 0 行 | 迁移 031 已应用 |
| `.rds/data/system/global.db`（65.8 MB，12-04 04:48） | 0 行 | 0 行 | 同上 |

同时 `paths::extensions_dir()`（`<RDS_HOME>/third_party/duckdb`）在两个数据根下**都不存在**；历史扩展全在旧默认位置 `~/.duckdb/extensions/v1.5.x`（钉死 `extension_directory` 之前装的）。

问题于是分成两种解释：① 从没跑过；② 跑了但写失败。**已用探针把 ② 排除**：

```text
cargo test -p rds-engine -j 2 --test extension_registry_probe -- --nocapture --test-threads=1

[probe] 登记行：probe_ext / v2.0.1 / windows_amd64 / source=official / state=installed
        / size=Some(24) / sha256=Some("0d595a86")
[probe] 留痕行：2026-12-05 00:02:28 install ok by probe
test result: ok. 1 passed
```

探针（`crates/engine/tests/extension_registry_probe.rs`）做的事：隔离数据根里 `initialize_global_system()` → 造一个假扩展文件 → `record_best_effort("probe", &LoadedExtension{…})` → 轮询回读两张表，断言 `sha256`（64 位）与 `size_bytes`（真文件长度）、`source`、`state`、以及 `install/ok/scope=global` 的留痕行。

**结论**：写链路是通的，0 行 = 这条路径从没成功跑过（扩展目录都不存在）。管理器不是「给已有数据做界面」，而是**给一条从没被走通的路径装上仪表**——首屏天然是 5 行「未安装 / 未登记」。

> 探针要 `#[tokio::test]`，而 `crates/engine` 的 `[dev-dependencies]` 原本只有 `paths`；本次加了一行 `tokio.workspace = true`（集成测试是独立 crate，拿不到普通依赖）。

### 1.5 已确认的洞：失败不留痕

`record_best_effort` 只在 `ensure()` **返回 Ok 之后**被调用：`execution_service.rs:508-513`（xlsx 导出）、`accel.rs:528-531`（加速 / 联邦），actor 都写 `"runtime"`。`ensure()` 失败直接 `Err(String)`，**一行都不写**。`write_records` 里虽然有 `ExtensionOperation::fail` 分支，但只用于「拿不到 `install_path`」这一种不完整情形。

于是用户最常遇到的那件事——「扩展装不上 / 内网装不了」——在审计表里是零痕迹。这条对下面 §5「失败必须留痕」是硬约束。

`record_best_effort` 还有三重静默（`mod.rs:220-240`）：拿不到 tokio handle → `tracing::debug` 跳过；`get_global_db_manager()` 为 `None` → 只 `warn`；`table_exists` 失败 → 只返回 Err 字符串。三者都不会让调用方失败，**也都不会出现在 UI 上**——窗口只能用 `notes` 和空态把这件事说出来，不能假装审计是完整的。

---

## §2 缺口

| 编号 | 缺口 | 现在的用户体感 |
|---|---|---|
| G1 | **没有入口**：扩展是什么、装没装、为什么 xlsx 导出失败，全无界面 | 「导出按钮点了没反应」 |
| G2 | **失败不留痕**（§1.5） | 装不上等于没发生过，也没法复盘 |
| G3 | **4 种偏差无处置面**，`reconcile` 只处理 1 种，且无人调用 | 磁盘上那个来路不明的 `.duckdb_extension` 永远在那 |
| G4 | ~~**没有「安装」动作**：`ensure` 只被业务路径被动触发~~ **已补**（2026-12-11，`1373820d` 后端 + `66cd35ad` 界面） | 想主动装 / 想在离线前预装，没有办法 → 现在有「安装 / 重装」与「还没装的能力」两处落点 |
| G5 | **指纹无巡检**：`verify` 零调用 | 文件被替换、被截断，看不出来 |
| G6 | **引擎没启动时看不到**：`inventory()` 用的是临时内存连接（就是为常驻页设计的），但 UI 没接 | —— |
| G7 | **审计无 UI**：3 个索引白建 | 谁在什么时候动过扩展，查不到 |

---

## §3 口径（硬约束）

1. **白名单，不是市场**：只列 5 个能力；安装按「能力」走，不按包名走；不提供任意 URL / 任意包名安装。
2. **真值在引擎**：清单以 `duckdb_extensions()` 报告为准；登记表只做「我们记得的」；两边不一致就是偏差，不自动对齐、不自动抹平。
3. **失败必须留痕**：所有动作（含 UI 动作层捕获到的失败）都要落 `extension_operations`，`result=fail` 且**必须带 reason**（`ExtensionOperation::fail` 的构造器就强制这一点）。
4. **代价不对称，所以要分开确认**：删文件影响下一个进程；DuckDB 没有 unload 接口，**已加载的扩展不会被卸载**。凡是这一类动作都走独立确认条，不复用「确认/取消」的轻确认。
5. **联网语义要写在按钮上**：安装 / 重装 = 联网（社区源另标）；校验 / 认领 / 移出 / 打开目录 = 纯本地。
6. **不进项目作用域**：扩展**字节**是全局资源（scope=`global`），项目只读（`read_only`）不影响管理；项目级引用（`project_resources(kind='engine_extension')`）是 P3-g，本稿不做。
   项目侧**只持有开关**（`engine_extensions.policy`），见 §7.5——开关不是引用，不复制字节。

---

## §4 信息架构

### 4.1 状态栏入口

位置：`crates/workbench/src/view/actions.rs` 的 `render_status_bar`，插在 `engine_chip` **左侧**（两者都是「引擎」语义，相邻才读得懂）：

```text
mock_chip → cap_chip（新） → engine_chip（分析引擎） → lsp_item → notification_bell
         → dashboard_chip → lock_toggle → right_toggle → version_chip
```

形态与 `engine_chip` 完全同款（`h_flex + gap_1 + px_1 + rounded_sm + text_color(primary_foreground) + hover(primary_active)`，图标 `size_3p5`），文案按摘要四态：

| 摘要 | 文案 | 色 |
|---|---|---|
| 还没取到 / 取失败 | `扩展 ?` | 保留前景色，hover 提示「尚未取到扩展状态」 |
| 全就绪、无偏差 | `扩展 5/5` | 前景色 |
| 有偏差 N 处 | `扩展 · N 处偏差` | 前景色 + 前置 `amber` 圆点（主题 token，不硬编码） |
| 有未安装 K 个 | `扩展 4/5` | 前景色 |

**不许在 `render` 里跑 I/O**（`render` 去 I/O 是既有约束）：摘要缓存进 `Shared`（`crates/workbench/src/panels/shared.rs:299`，一个 `Copy` 的小结构），由三处刷新——① 启动后后台跑一次 `inventory()`；② 窗口动作完成后回写；③ 窗口关闭前再回写。chip 只读缓存。

点击 → `open_engine_extensions_window(window, cx)`。

### 4.2 窗口骨架

与「解释查询 / 血缘 / 方言转换」同一套真窗口骨架（`crates/app/src/sql_explain_window.rs:56-78` 是范式）：`TitleBar::window_options()` + `window_min_size(900×560)` + `apply_window_settings` + `Root::new(view)`，多实例不封顶。

版式（自上而下）：`TitleBar` → `PanelToolbar`（左：图标 + 「引擎扩展」+ 内核版本徽标 + 摘要；右：筛选段 / 刷新 / 打开目录 / 明暗）→ 主体两栏（左：① 清单 + ② 偏差；右：③ 动作 + ④ 审计 + 危险动作清单）→ 状态栏（扩展目录 · 偏差数 · 上次刷新）。

落点建议：`crates/workbench/src/components/engine_extensions/`（`mod.rs` / `view.rs` / `format.rs`），与 `engine_health/` 同构；`workbench` 已经能自己 `open_window`（`view/actions.rs:273-289` 先例），依赖 `engine` 也现成。

### 4.3 四块

**① 清单**（主栏，一行一个能力）

| 列 | 内容 | 说明 |
|---|---|---|
| 能力 | 状态点 + `ability.label()`（如「MySQL 联邦扫描」） | 中文名一律取后端常量，不在前端另写一套 |
| 扩展名 | `ability.extension()` | 等宽字体 |
| 来源 | `official` / `community` 徽标 | community 用 amber 描边 |
| 状态 | 就绪 / 未安装 / 文件缺失 / 内核不匹配 / 未登记 / 引擎未报告 | 颜色：绿 / 灰 / 红 / amber / amber / amber |
| 体积 | `size_bytes` → 人话（复用 `engine_health::format::human_bytes`） | 没有就 `—` |
| 指纹 | `sha256` 前 8 位 | 完整值只在详情与留痕里 |

表底一行固定说明：`共 N 项 · 离线可用 M/N。清单只列能力，不列任意扩展名。`

**非白名单行**：`inventory()` 扫的是目录，磁盘上可能出现不在 5 个能力里的扩展（历史上装过的 `icu` / `json` / `httpfs`…）。这类行照样列出来（否则等于把「有执行权的东西」藏起来），但：

- 能力列显示扩展原名 + `不在白名单` 徽标（amber 描边）；
- 状态列只会是「未登记 / 引擎未报告」；
- **动作只给「移出」+「打开目录」**，不给「认领」——把白名单之外的二进制写进登记表，等于我们替它背书。

**② 偏差**（主栏，按 `severity()` 排序，最严重的在最上）

四种偏差**全部**列，中文文案直接用 `ExtensionDrift::label()`（`inventory.rs:47-65` 的现成原文，不重写）：

| kind | severity | label（后端原文，逐字） |
|---|---|---|
| `RegisteredMissingOnDisk` | 1 | 登记有、磁盘上没有文件——这个能力现在不可用 |
| `KernelMismatch{registered, running}` | 2 | 登记的是 {registered}，现在是 {running}——升级后需要重装 |
| `NotReportedByDuckdb` | 3 | 文件在，但 DuckDB 没认出它（目录或版本不匹配） |
| `UnregisteredOnDisk` | 4 | 从没登记过，却已经在扩展目录里（等于拿到了执行权） |

每条偏差给：能力名 + label + 一句「这意味着什么」+ 跳转到该能力（点整条 = 选中）。零偏差时空态写「三方一致，没有偏差」，并保留 `NotReportedByDuckdb 本机 0 处` 这类计数行——空态不冒充「一切都好」。

**③ 动作**（右栏，随选中项）

按钮按状态收口（原型里的 `actions()` 就是这个表）：

| 状态 | 可做 | 不可做（置灰并给原因） |
|---|---|---|
| 就绪（已登记 + 在盘） | 校验指纹 / 重装 / 打开目录 | —— |
| 内核不匹配 | 校验指纹（结论会标注「旧内核，不可信」）/ 重装 / 打开目录 | —— |
| 未登记但在盘（白名单内） | **认领** / **移出** / 打开目录 | 校验（没有可比对对象，`verify()` 会直接 Err） |
| 未登记但在盘（白名单外） | **移出** / 打开目录 | 认领（不替来路不明的二进制背书） |
| 登记了但文件缺失 | 安装（联网）/ 打开目录 | 校验（文件不在） |
| 未安装 | 安装（联网）/ 打开目录 | 校验 |

动作区下方一行小字写明当前状态的语义（原型的 `note` 字段）：例如「就绪：LOAD 走离线路径，不联网」「文件在扩展目录里，我们没登记它——一旦被 SQL 用到就拿到执行权」。

**④ 审计**（右栏下半，随选中项的 `extension_operations` 时间线）

每行：`时间` / `action` / `result`（ok 绿 / fail 红）/ `actor`（ui / runtime / migration / cli）/ `reason`。默认 `limit=50`，按 `occurred_at DESC`（`list_operations` 已带 `idx_ext_ops_time`）。

固定尾注（不可省）：`失败动作当前不留痕（K4 补）——ensure() 报错时没有任何一行`。这条尾注是诚实的边界声明（§1.5），不是装饰。

**页脚**（窗口状态栏）

左：`扩展目录 <extensions_dir()>`（等宽、可点「打开目录」）；中：`偏差 N 处 · 离线可用 M/N`；右：`上次刷新 HH:MM:SS`（`format::clock_text` 现成）。

---

## §5 动作集与危险动作清单

### 5.1 动作集

| 动作 | 后端入口 | 联网 | 写留痕 | 本次范围 |
|---|---|---|---|---|
| 刷新清单 | `inventory()`（临时内存连接） | 否 | 否 | 有 |
| 打开目录 | `paths::extensions_dir()` + 平台打开 | 否 | 否 | 有 |
| 复制路径 / 复制指纹 | 纯界面 | 否 | 否 | 有 |
| 校验指纹 | `verify(name)` → `Matched/Changed/Seeded` | 否 | 是（`verify`） | 有 |
| 认领 | `reconcile_extension(Adopt, name)` → `import` | 否 | 是（`import`） | 有（后端已实现） |
| 移出 | `reconcile_extension(Discard, name)` → `remove` | 否 | 是（`remove`） | 有（后端已实现） |
| 安装 | `install_to_extensions_dir(ability)`（内存连接 + `System` 作用域 + `ensure` + 留痕） | **是** | 是（`install`） | 有（已接 UI，见下） |
| 重装 | `reinstall_to_extensions_dir(ability)`（不先 LOAD，直接 `INSTALL`（社区源带 `FROM community`）覆盖 + `LOAD`） | **是** | 是（`install`） | 有（已接 UI，见下） |

> 安装口径要说清：`ensure()` 在**临时内存连接**上 `INSTALL … ; LOAD …`，它能证明「文件已落到 `extensions_dir` 并被当前进程加载」，**不等于**项目引擎已经拿到该扩展——项目引擎要等它下一次 `ensure` 才 `LOAD`。界面文案按这个说法写，不许写成「已启用」。

> **安装 / 重装的界面口径（2026-12-11 落地，`66cd35ad`）**：
> - 按钮出现在**两处**，都绑同一个方法：① 清单每一行按 drift 判动作——`RegisteredMissingOnDisk` 给「安装」，其余（就绪 / 内核不匹配 / 未登记）给「重装」；② 清单末尾的「还没装的能力」段——`ExtensionAbility::ALL` 减掉 `inventory` 已列名字，每行一个「安装」。后者是 §7 K3 首屏 5 行的替代落点：没装过的能力在 `duckdb_extensions()` 里根本不存在，只靠清单永远没有安装入口。
> - 重装**不先移出**：`reinstall_to_extensions_dir` 直接 `INSTALL` 覆盖同一路径，少一步「删完没装上」的中间态。指纹会变，装完要点「校验」确认新指纹。
> - 装 / 重装只刷新清单，**不改任何一种 policy**：能力有没有 ≠ 项目用不用；要不要用仍由引擎扩展 policy 的开关决定。
> - 失败怎么办：`install_ability` 把 `Err` 原样放进 `notice`，红色显示在清单上方（离线就是这里的报错），不弹窗、不重试、不自动降级。
> - 联网动作没有单测：这两条路径的真实行为只做过 `cargo check` 与 `cargo test -p rds-workbench --lib`（329 全绿），**没在真机点过按钮**；要验就得断网 / 联网各点一次，看 `extensions_dir` 落文件与 `audit` 里的 `install` 记录。
>
> **K3 的前置（已核过代码，别踩）**：
> 1. 那条临时连接必须过 `DuckDBManager::configure_connection()`（`manager.rs:493` → `rds_store::duckdb_config`），它把 `extension_directory` 钉到 `paths::extensions_dir()`、`home_directory` 钉到 `paths::home()`；不过这一步，`INSTALL` 会落回 `~/.duckdb`——正是我们要避免的那个坑。`inventory::query_reported`（`inventory.rs:151-154`）就是这个写法，照抄即可；
> 2. `configure_connection` 同时设了 `autoinstall_known_extensions = false`。它只管「用函数时是否**自动**装」，**不挡显式 `INSTALL`**，所以 `ensure()` 的安装路径仍然可用；但这也意味着「用户什么都不点，扩展永远不会自己装」是既定行为，界面不要暗示会自愈；
> 3. 该函数是 `pub(crate)`，`workbench` 调不到。所以 K3 要在 engine 侧加一个公开入口（建议 `extensions::install_to_extensions_dir(ability)`：开内存连接 → `configure_connection` → `ensure` → `record_best_effort("ui", …)`），workbench 只调这个入口，**不自己开 DuckDB 连接**。

### 5.2 危险动作清单

| 编号 | 动作 | 后果 | 可逆？ | 确认方式 | 留痕 action |
|---|---|---|---|---|---|
| **D1** | **移出目录**（Discard） | 删除 `extensions_dir` 下的 `.duckdb_extension`；已加载的**不会** unload，**下一个进程才失效** | 只能重新联网安装换回，指纹会变 | 专用确认条：写明绝对路径 + 「不 unload / 下个进程失效」 | `remove` |
| **D2** | **安装社区扩展**（oracle_scanner） | 从 community 源下载并执行第三方代码 | 可移出，但已执行过 | 确认条标 `community` 来源 + 写明写入目录 | `install` |
| **D3** | **认领未登记文件**（Adopt） | 把来路不明的二进制纳入可信范围；它一旦被 SQL 用到就以用户权限执行 | 可再移出，但「已认领」这件事进审计 | 确认条要求先确认来源：「文件来源你是否清楚」 | `import` |
| **D4** | **重装** | 先移出再联网安装，覆盖现有文件；离线必失败 | 同 D1 + 再装一次 | 确认条写明「覆盖 / 指纹重算」 | `remove` + `install` 两条 |
| **D5** | **安装（官方源，首次）** | 联网下载，写入全局扩展目录 | 可移出 | 轻确认（只说明联网与落点） | `install` |

**明确不做**（写进界面文档，也写进代码注释）：

- 不做「卸载已加载扩展」——DuckDB 没这个接口；
- 不改 `allow_community_extensions` / `autoload_known_extensions`（关掉它们是连接侧的安全策略，`federation/mod.rs:30-31` 已接管，不由窗口改）；
- 不递归删空目录、不清理 `~/.duckdb`（那是历史位置，不是我们的目录）；
- 不做批量动作：「全部校验」可以，**「全部移出 / 全部重装」永远不做**。

---

## §6 数据通路与时序

**开窗**：立即 `inventory()`（`inventory.rs:151-158` 用临时内存连接，不依赖项目引擎是否启动），拿 `entries + notes`；`notes` 原样显示在清单表底（它是后端对「读不全」的自我说明）。

**动作**（除刷新外全部在后台执行器，UI 不阻塞）：

```text
用户点动作
  → 需要确认的先进确认条（D1–D5）
  → 后台：先重读 inventory()（不信任界面快照；reconcile::apply 内部也这么做）
  → 调后端（verify / reconcile_extension / ensure）
  → 写留痕（后端已写的部分不重复写；UI 捕获到的失败补 fail 行）
  → 重新 inventory() → 回写 Shared 摘要 → 刷新详情 + 列表 + 审计
  → 页脚更新「上次刷新」
```

**刷新策略**：手动刷新 + 动作后刷新 + 窗口获得焦点时刷新（**不做** 2 秒轮询——这与「分析引擎」Sheet 的 2 秒轮询不同：那里看的是实时内存曲线，这里看的是磁盘与登记表，变化只在动作后发生）。

**线程与租约**：`inventory()` 会开一条临时内存 DuckDB 连接（代价：进程内建库 + 查 `duckdb_extensions()` + 读目录）；安装同样用临时连接（同样过 `configure_connection`，见 §5.1）。窗口关闭时不留连接、不留线程。

---

## §7 落地四刀

| 刀 | 内容 | 触碰文件 | 依赖 |
|---|---|---|---|
| **K1** | 入口 + 只读：状态栏 chip（四态 + 缓存摘要）+ 窗口骨架 + ① 清单 + ② 偏差 + 页脚 | `workbench/src/view/actions.rs`（插 chip）、`workbench/src/components/engine_extensions/{mod,view,format}.rs`、`workbench/src/panels/shared.rs`（摘要字段） | `inventory()` 现成 |
| **K2** | ③ 动作（本地部分）+ 确认条：校验 / 打开目录 / 复制 / 认领 / 移出 | 同上；`reconcile_extension` / `verify` 现成 | 无网络 |
| **K3** ✅ | 安装 / 重装（联网语义 + 临时连接 + UI 层失败留痕） | `extensions/mod.rs` 的 `install_to_extensions_dir` / `reinstall_to_extensions_dir`；UI 在 `workbench/src/panels/plugin_manager/extensions.rs`（不是早期设想的 `components/engine_extensions/`，管理面最终落在插件管理页） | 需要 `paths::extensions_dir()` 可建；离线要能优雅报错 |
| **K4** | ④ 审计时间线 + **失败留痕打通** | 窗口 + `execution_service.rs:508-513` / `accel.rs:528-531`（`ensure` 失败补 fail 行） | 这两处会被并行会话碰，**单独一刀、单独提交** |

K4 的后端改动最小形态：在 `ensure()` 的 `Err` 分支前，由**调用点**补 `record_operation(ExtensionOperation::fail(actor, "install", reason).extension(name).build(kernel, platform))`——不动 `ensure` 的签名，不引入新的错误类型。

---

## §7.5 三层模型与策略门（2026-12-11 落地）

用户口径（本轮拍板）：**扩展引擎 = 能力层 / policy = 项目级开关 / 数据对象 = 源层**。

| 层 | 回答的问题 | 真值来源 | 落盘 |
|---|---|---|---|
| 能力层 | 本机有没有这个能力？ | 引擎 `duckdb_extensions()` + 扩展目录文件 | `<RDS_HOME>/third_party/duckdb`（编译测试期可直接指 `third_party/duckdb`） |
| 策略层 | **这个项目**启没启用？ | 项目 `.RSmeta/duckdb/engine_extensions.policy` | 文本策略（`allow` / `pin`），不含字节 |
| 源层 | 项目用能力挂了哪些源？ | 项目库 `analysis_sources` / 会话 catalog | 项目库 |

策略门语义（`engine::duckdb::extensions`）：

- `project_gate_by_extension(project_root, extension, label)`：解析不出项目根 → **不拦**（没有策略可问，debug 留痕）；policy 文件缺失 → 跟随 `DEFAULT_ENGINE_ALLOW`（mysql / postgres / sqlite，随包分发）；文件解析失败 → **拒绝**。
- 拒绝返回 `ProjectGateDenied{extension,label,policy_path,detail}`，`message()` 把「项目未启用」与「本机没装」**分开说**，并指出该改哪个文件。
- `accel::ensure_extension` 先过门再走能力层：被拒写 `EXTENSION_FAILURES` + `warn`，**不联网 INSTALL**。`INSTALL` 是能力层本职，不收。

写入口只有一处：`store::duckdb_policy::enable_engine(path, extension)`（幂等、非法名不落盘、保留 `pin`），`engine::duckdb::extensions::enable_project_ability(root, extension)` 只负责路径推导。它的对称面 `disable_project_ability(root, extension)` 从完整白名单里摘掉一项（本来没开就幂等返回；没有项目根同样报错，不留「落全局」的退路）。

**策略编辑的界面入口**（2026-12-11）：插件管理页「引擎扩展」区展开后，清单一节下面接一节
「本项目允许哪些能力」——五项能力逐行一个受控 `Switch`（`AbilityPolicyRow` ←
`project_ability_rows(root)`，项目根取 `duckdb_root::current_project()`，与策略门同一个来源）。
清单答「本机有没有」，这一节答「本项目允不允许」，两者在同一页但分开陈述，不许合并成一句
「可用 / 不可用」。写入在后台 executor、回主线程再重读，所以写失败时开关仍显示真实状态。
没有打开项目时不显示任何开关，明说「能力开关属于项目，不存在全局状态」。

界面闭环（「拦一下但给一键启用」）：数据对象面板挂源 → 按 `db_type` 查 `AccelKind::federable_ability_of` → 过策略门 → 被拦时弹「项目未启用「X」」，主按钮**启用并继续**（写 policy 后立刻重走挂载），次按钮**先不启用**（什么都不写）。DuckDB 文件源无对应扩展能力，不进这道门。

源行也带这条信息（`ConnRow::ability`，`collect` 期算、`objects()` 保持纯函数）：没挂上且缺能力 → 行状态写「能力不可用：<引擎原话>」；缺开关 → 「项目未启用「X」· 挂载时可一键启用」。两层都来自已有账本——能力层是内存里的 `accel::extension_state`（不联网、不 INSTALL），策略层是项目 policy 的一次文件读；render 期一律不查。

### 7.5.1 用户连接侧是**另一份** policy，别混

上面讲的是**分析引擎**那条线（`engine_extensions.policy`，管「项目能不能把某个源挂到分析库」）。
用户自己的 DuckDB 连接是另一个身份——**一个连接一个独立实例**，它也有扩展概念，
但开关和字节都不该跟分析引擎共用：

| | 分析引擎 | 用户 DuckDB 连接 |
|---|---|---|
| 实例 | 进程内后台库，根＝`<项目>/.RSmeta/analytics.duckdb` + `ATTACH ':memory:' AS memory` | 一次连接一个实例，`duckdb://<file>` 或 `:memory:` |
| 策略文件 | `.RSmeta/duckdb/engine_extensions.policy` | `.RSmeta/duckdb/connection_extensions.policy` |
| 扩展字节 | `<RDS_HOME>/third_party/duckdb`（系统级共用） | 项目侧 `extension_directory`（建连时注入，不下 C 盘） |
| 凭据 | `.RSmeta/secrets/engine` | `.RSmeta/secrets/connections/<conn_id>` |

`connection_extensions.policy` 的**唯一生产读取点**在建连路径：
`connection_dialog::services::connection_service::runtime::load_project_extensions`
（Secret 注册之后、指纹登记之前）。三条边界写死在代码里：

1. 只对 `db_type` 以 `duckdb` 开头的连接做，别的驱动没有扩展概念；
2. 文件缺失 = **未表态** → 什么都不做；`auto_load = false`（默认值）→ 什么都不做。
   默认不自动装的原因：项目目录里的扩展字节可能是他人带进来的；
3. 放行条件是**真比对过指纹**：`engine::duckdb::extensions::plan_connection_extensions`
   给出 `ConnectionLoadPlan{load, skipped}`，`skipped` 带原因——
   未登记指纹 / 文件不在扩展目录 / **指纹与登记不符（文件被替换过）**。
   `LOAD` 失败**只告警不阻断建连**——策略表达的是「允许」，不是「必须装得上」。

`permits()` 只回答「允许 + 指纹登记过」，它看不到磁盘；所以建连路径不再用它做最终决定。
这条差异曾经是真的漏洞：界面写着「指纹不符一律不加载」，代码却照样 `LOAD`
（2026-12-11 查出来并修掉，`bf7c3a6e`）。`extensions_to_load` 那份纯策略过滤已删除——
不允许同一个判断在界面、engine、建连三处各写一遍。

两份 policy 分开是有意的：分析引擎的开关是「项目能力」，用户连接的开关是
「我这个连接要不要自动带扩展」，语义、生命周期、失败后果都不同，合在一张表里
会让「关掉分析引擎的 postgres」顺手把用户的 pg 连接也改掉。

**写入口（2026-12-11 补齐）**：`engine::duckdb::extensions::{load_connection_policy,
set_connection_auto_load}`（`duckdb/extensions/connection.rs`），界面在同一页「引擎扩展」区的
第三节「用户连接（DuckDB 扩展）」。三个要点：

- `ConnectionPolicyView.declared` 区分「文件不存在」与「文件写明全关」：两者显示同一组默认值，
  但只有后者算表过态；没写过文件时说「显示的是默认值，动开关才落盘」。
- 开关**只改 `auto_load`**，白名单与指纹登记原样保留——否则「打开开关」会被理解成
  「放行任意扩展」；这条有单测盯着（`toggling_auto_load_keeps_allow_and_fingerprints`）。
- 读不懂的策略文件**不覆盖**：`load` 报错、`set` 也报错，原文件不动
  （`broken_file_is_not_overwritten`），免得把用户手写一半的内容冲成默认值。

至此三节各答一个问题，不许合并成一句「可用 / 不可用」：
清单 = 本机有没有；能力开关 = 本项目允不允许**分析库**用；连接开关 = 用户连接建连时自动 `LOAD` 什么。

**白名单与指纹的编辑**（2026-12-11，同一节下半）：

| 动作 | 入口 | 写什么 |
|---|---|---|
| 列文件 | `connection_extension_files(project)` | 只读：扫 `.RSmeta/duckdb/extensions/*.duckdb_extension`，逐条对上 `allowed` / `registered_sha256` / `fingerprint_ok` |
| 允许 | `allow_connection_extension(project, name)` | `allow` 追加名字 + `files[name] = 当下字节的 sha256` |
| 撤销 | `revoke_connection_extension(project, name)` | 名字与指纹**一起**摘掉 |

三条边界：

1. **指纹由 engine 侧自己算**，不收界面传进来的值。界面那行显示的是上一次读取的结果，
   若允许调用方传 sha，就会出现「用户看到的字节」与「被登记的字节」不是同一份（TOCTOU），
   而这份策略的全部意义正是「字节没变过」。
2. **文件不在就报错且不落盘**（`allow_on_missing_file_errors_and_writes_nothing`）：
   绝不为一个不存在的文件登记指纹，否则那份策略永远「看起来放行了」。
3. **换字节不动白名单、只让指纹对不上**（`allow_records_the_bytes_it_actually_read`）：
   界面状态因此是三态——已允许（指纹一致）/ 已允许但指纹不符 / 未允许，不合并成「可用」。

目录不存在（还没连过任何 DuckDB 连接）返回空表而不是错误：没有扩展是常态，不是故障。
`duckdb_extensions()` 那份系统清单不参与这里——连接侧扩展目录归用户连接自己管。

**安装 / 重装**（2026-12-11，`install_connection_extension`）：

| 项 | 口径 |
|---|---|
| 谁能装 | 只对**清单里已经出现过的名字**给按钮（清单 = 磁盘文件 ∪ 白名单点名）。不接受任意包名 / URL，所以它不构成扩展市场 |
| 怎么装 | 临时内存连接 → `SET extension_directory` 指向项目扩展目录 → `INSTALL <name>`。名字先过白名单字符校验（小写字母 / 数字 / 下划线），因为要拼进 SQL |
| 联网语义 | 需要访问 DuckDB 官方扩展仓库；失败返回仓库原话，界面直接展示，不包装成「未知错误」 |
| 装完改策略吗 | **不改**。新字节与旧登记必然不一致，界面会变成「已允许，但指纹不符」，用户点一次「允许」才放行——静默纳入信任等于把指纹作废 |
| 文件被删了 | 白名单点名的名字仍占一行（`missing = true`），状态写「文件不在扩展目录」，按钮是「安装」 |

注意范围：这里做的是**用户连接侧**的安装，落点是项目扩展目录、名字只能从清单里选。引擎扩展那 5 个能力的「安装 / 重装」是另一条路径（`install_to_extensions_dir` / `reinstall_to_extensions_dir`，落全局扩展目录、按能力走、`ensure()` 临时连接 + `record_best_effort("ui", …)` 留痕），2026-12-11 已接进同一页的引擎扩展区（§5.1 界面口径、§7 K3）。

---

## §8 非目标

- **不做扩展市场**：无搜索、无任意包名 / 任意 URL 安装、无「社区精选」。
- **不做版本管理**：不并存多内核版本的同一扩展（主键里带 `kernel_version` 只是登记口径，不是界面能力）。
- **不做项目级字节分发**：`project_resources(kind='engine_extension')` 属 P3-g；项目侧只有开关（§7.5），不复制扩展文件（否则 N 个项目各一份 141MB）。
- **不做自动更新 / 自动巡检**：指纹校验只在用户点、或后续单独排期。
- **不建镜像表**、不缓存引擎报告到 sqlite。
- **不改连接侧安全策略**（`autoload_known_extensions` 等）。

---

## §9 已定 / 待点头

**已定**（本稿按此写）

1. 落点 = 独立窗口，不进「分析引擎」Sheet；
2. 白名单 5 项，不做市场；
3. 清单真值取引擎报告，登记表只记「做过什么」；
4. 危险动作必走专用确认条，且「不 unload 已加载扩展」必须写在确认文案里。

**待点头**（4 条，建议都按「建议」走）

| # | 问题 | 建议 |
|---|---|---|
| 1 | chip 文案：`扩展 4/5` 还是 `引擎能力`？ | 建议 `扩展 4/5`（短、有信息量、和右侧「分析引擎」不重名）；hover 再给全称 |
| 2 | 本轮是否只做 K1（只读）？ | 建议 **K1 + K2 一起**：没有动作的清单只是读数，用户第一次打开就会想「那我能干嘛」 |
| 3 | 「重装」是否本轮给？ | **已给**（2026-12-11，`66cd35ad`）：清单行按 drift 给「安装 / 重装」，另加「还没装的能力」段的「安装」；重装走 `reinstall_to_extensions_dir`（直接 INSTALL 覆盖 + LOAD），不先移出 |
| 4 | 分析引擎 Sheet 是否加一行只读「扩展：4/5 就绪」并跳转本窗口？ | 建议加（一行 + 一个链接），Sheet 不做任何动作 |

---

## §10 与其它能力的关系

- **分析引擎 Sheet**（`docs/architecture/ui/status-bar-analysis-engine.md`）：只放一行只读状态 + 跳转；内存 / 会话 / 限制仍归它。两扇窗口共用同一套「引擎」语义，但一个看运行时，一个看磁盘与登记。
- **插件管理页**（`plugin-manager`，workbench 常驻 tab）：物理分开、心智统一（§7.1）。插件是 RDS 自有 manifest / 权限 / 沙箱；引擎扩展是 DuckDB 的原生 `.duckdb_extension`。两者**互不注册**，但入口互相链一下（插件页「相关：引擎扩展」一行文字链）。
- **联邦 / XLSX 导出**：`ensure()` 失败文案里已经有扩展目录路径；建议把那句文案补一个「查看引擎能力」的入口（后续小改）。
- **项目**：扩展**字节**是全局资源，切换项目不改变清单；项目侧只有两件事——`engine_extensions.policy` 里的启用开关（§7.5），以及 P3-g 的「引用」。

---

## §11 验证记录

| 项 | 方式 | 结果 |
|---|---|---|
| 写链路真的会写行 | `crates/engine/tests/extension_registry_probe.rs`（`#[tokio::test]`，隔离数据根） | **通过**：登记行 + `install ok` 留痕各 1 行 |
| 两张表真机 0 行 | 只读 sqlite 查两个数据根 | 确认（§1.4） |
| 扩展目录不存在 | `Test-Path` 两个数据根 | 确认 |
| 原型语法 / 加载 / 交互 | `node docs/architecture/plugin/prototype/check-prototypes.mjs` | `✓ engine-extensions.html`（**2026-12-18 v2 探针，见 §14.6**：分组计数、搜索、筛选、确认条、策略联动、连接开关、拖动宽）。同目录 `plugin-manager-preview.html` 报「没有探针」——HEAD 版脚本里本就没有它的探针，属既有状态，本次未动 |
| 原型色值 | 与 `assets/themes/rds-theme.json` 对表 | 暗/明两套 token 逐项取自 RDS Dark / RDS Light（`primary` `#E8846F`/`#BC5340`、`border` `#3C3C3C`/`#D4D4D4`、`warning` `#E3B341`、`danger` `#F14C4C`、`success` `#89D185`…），青色取 `chart.2 #0891B2`，未自造颜色 |
| 原型视觉 | —— | **未验证**：本机不允许擅自开窗口截图，需人工过一眼 |
| 窗口实机 | —— | 未实现 |

## §12 落点裁决更新（2026-12-11）：真窗口 → 右侧 Sheet

> **本节已被 §13 取代（同日）**：用户要求「这两个 sheet 从按钮处弹出，不要为了铺满而铺满」，
> 右侧整高 Sheet 改为贴状态栏 chip 的浮层。下文保留为改判过程记录，**现行形态只看 §13**。

### 12.1 改了什么

§4.1 / §4.2 写的是「状态栏 `cap_chip` → `open_engine_extensions_window`（独立真窗口 900×560）」。
2026-12-11 用户裁决改为：

| 项 | 原口径（§4） | 现口径（本节） |
|---|---|---|
| 入口 | 状态栏 `cap_chip`（与 `engine_chip` 并列） | **分析引擎浮层页脚一行按钮「引擎扩展」**（`engine-health-open-extensions`），与「打开设置 · 洞察」同排 |
| 承载 | 独立真窗口（`TitleBar` + `window_min_size(900×560)` + `Root::new`） | **右侧 Sheet**（`window.open_sheet`，默认 `Placement::Right`，宽 42 rem） |
| 内容 | 自己的两栏页面（清单 / 偏差 / 动作 / 审计） | **复用插件管理页的扩展区那一份渲染**（`render_extensions_body`），同一份数据两种容器 |
| 打开顺序 | —— | 先 `expand_extensions`（让插件页区块与 Sheet 状态一致），再 `open_sheet` |

理由（按用户原话）：
1. 「请加一个入口吧」——分析引擎浮层里只放「扩展 N/M + 跳转」，完整管理面不挤进浮层（§7 原本就这么建议）；
2. 「他的弹出窗口也是 sheet」——管理面用 Sheet 承载，不另开真窗口。

### 12.2 落点

| 文件 | 职责 |
|---|---|
| `crates/workbench/src/components/engine_extensions.rs`（新） | 现行：`engine_extensions_popover(manager, trigger, on_open, window, cx)`（§13）；本节时期的 `open_engine_extensions_sheet` 已删。`EngineExtensionsView` 两份形态共用（订阅 `PluginManagerPanel`，面板 `cx.notify()` 后自动重绘，避免停在「读取中…」） |
| `crates/workbench/src/components/engine_health/sections.rs` | 页脚「引擎扩展」按钮：本节先 `popover.dismiss` 再开 Sheet；§13 后改走 `shared.show_engine_extensions`（去中央插件页，不再弹层） |
| `crates/workbench/src/panels/shared.rs` | `open_engine_extensions`：本节时期弹 Sheet；§13 后改为「打开插件管理页 + 展开扩展区」。另加 `engine_extensions_popover` 端口给状态栏 chip 挂浮层 |
| `crates/workbench/src/view/workspace.rs` | 绑定回调（在插件管理页同一 `if let Some(panel)` 块里，复用同一实体） |
| `crates/workbench/src/panels/plugin_manager/extensions.rs` | `render_extensions` 拆出 `render_extensions_body`（`pub(crate)`），加 `expand_extensions`（幂等展开，区别于 `toggle_extensions` 的开关语义） |

### 12.3 状态栏 chip（`cap_chip`）：同日第二批补齐

§4.1 的四态 chip 按原方案落地：

| 项 | 实现 |
|---|---|
| 位置 | `render_status_bar` 里 `.children(mock_chip).child(cap_chip).child(engine_chip)`——紧挨 `engine_chip` 左侧 |
| 文案 | `engine_extensions::chip_text(summary)`，四态：`扩展 ?` / `扩展 · N 处偏差` / `扩展 N/M`；有偏差时偏差优先，不显示计数 |
| 警示点 | 有偏差时前置 `size_1p5` 圆点，色取 `theme.colors.warning`（主题 token，不硬编码） |
| 取数 | `summarize_engine_extensions()` 跑 `engine::duckdb::extensions::inventory()` 折四个数（`abilities` / `ready` / `drift` / `probed`）；**只在后台线程跑** |
| 缓存 | `Shared.engine_extensions`（`EngineExtensionProbe`：`Cell<summary>` + `Cell<requested>`） |
| 首帧触发 | `render_status_bar` 里 `claim_engine_extensions_probe()` 领一次 → `cx.defer_in` → `cx.spawn` + `cx.background_spawn` 取数 → `set_engine_extension_summary` + `notify_host` |
| 再取时机 | 打开管理面时 `invalidate_engine_extensions()`（把 `requested` 置回，下一帧重取）。**不做动作级联动**：装 / 移除都发生在管理面里，关掉之后状态栏那一帧总能拿到新数；正在看管理面时 chip 落后一次是可接受的（它只是概览，权威读数在管理面）。**调用点必须在事件路径**（浮层的 `on_open_change`），不能在装配函数里——装配跑在 `render`，置位会变成重绘→取数→notify→重绘的循环（§13.3） |
| 取失败 | `probed: false` → 显示 `扩展 ?`，**不假装**「0 处偏差」 |

仍未做：§4.3 的独立「审计」时间线视图（插件管理页那一份已有动作与留痕，Sheet 复用后同样具备，但没有单独时间线）。

### 12.4 验证

| 项 | 方式 | 结果 |
|---|---|---|
| 类型检查 | `cargo check -p rds-workbench -j 1` | 通过 |
| 单测 | `cargo test -p rds-workbench --lib -j 1` | **333 passed / 0 failed**（含 chip 四态 4 条） |
| Shared 字段白名单 | `cargo test -p rds-workbench --test ui_contract` 的 `shared_fields_are_whitelisted` | 通过（白名单按字母序补 `engine_extensions`——**插错位置会红**，比较的是排序后的整表） |
| 尺寸契约 | 同上 `view_layer_has_no_raw_size_literals` | 当时 **1 条历史红**：`database/nav_view/editors.rs:252 .w(px(300.))`（他人提交 `25bbac35`）。**§13 同批已修**：收成 `ui::NAV_GROUP_DIALOG_WIDTH`（`Pixels = px(300.)`），该测试现 10/10 全过 |
| 真机点验 | —— | **未验证**：本机不允许擅自开窗口截图，需人工点一次「分析引擎 → 引擎扩展」与状态栏 `扩展 …` chip |

## §13 再改判（2026-12-11 同日第三批）：右侧整高 Sheet → 贴 chip 浮层

> **本节 = 2026-12-18 之前的现行代码形态，仍是"现状"。§14 已把目标形态改判为独立窗口，代码尚未跟进。**
> 落地前请这样读：**现状看 §13，目标看 §14**。

### 13.1 用户原话与范围

> 「这两个 sheet，请你从按钮处弹出，另外样式请进行优化统一，不要为了铺满而铺满」

用 `interaction_ask` 确认「这两个」= **引擎扩展 + 分析引擎**（`ext_and_engine`）。改判三条：

1. **形态**：从"占满右缘 / 铺满整条底栏"的 Sheet，改成**贴在触发按钮上的浮层**（`Anchor::BottomLeft`：向上开、与按钮左沿对齐）；
2. **尺寸**：取消"铺满感"，两个面板收进**同一组常量**；
3. **外壳**：标题行（标题 + muted 副标题）+ `Separator::horizontal()` + 主体，两个面板长得一样。

### 13.2 尺寸收口（一份常量，两处共用）

`crates/workbench/src/components/engine_health/ui.rs`（`mod ui;` → `pub(crate) mod ui;`，供引擎扩展侧引用）：

| 常量 | 旧值 | 现值 | 含义 |
|---|---|---|---|
| `PANEL_WIDTH` | 38.0 rem | **32.0 rem**（512px） | 浮层宽 |
| `PANEL_MAX_HEIGHT` | 34.0 rem | **28.0 rem**（448px） | 浮层高上限 |
| `PANEL_BODY_MAX_HEIGHT` | 29.0 rem | **23.0 rem**（368px） | 滚动主体高上限 |

用 `max_h` 而不是 `h`：内容短时浮层跟着变矮，避免"空着一大片"。主体 `overflow_y_scrollbar` 兜住超长。

### 13.3 关键工程约束：`Popover` 不能嵌套

内层浮层的 trigger 位于外层浮层内容里。点内层 trigger 时，外层的 `overlay_closable` 判定"点了外部" → 关外层 → 内层 trigger 被卸载 → 内层浮层跟着消失，**一次点击连消两层**。

所以「引擎扩展」的**两个入口分流**：

| 入口 | 形态 | 落点 |
|---|---|---|
| 状态栏 `扩展 …` chip | 贴按钮浮层 | `engine_extensions_popover(...)` —— 唯一浮层形态 |
| 分析引擎浮层页脚的「引擎扩展」按钮 | **不弹内层浮层** | `shared.show_engine_extensions` → 打开中央「插件管理」页 + `expand_extensions`（信息更全：策略层 / 连接侧 / 审计） |

### 13.4 `render` 纯净：副作用只在 `on_open_change`

两个坑都出在"装配函数跑在 render 路径上"：

| 坑 | 症状 | 修法 |
|---|---|---|
| 装配时置 `EngineExtensionProbe::requested` | 重绘 → 置位 → 后台取数 → `notify_host` → 重绘，**自激循环** | 宿主端口签名带一个 `on_open: Rc<dyn Fn(&mut App)>`，由浮层在 `on_open_change(true)` 里调 |
| 装配时 `expand_extensions()` | 同上（`cx.notify()` + 排队读盘） | 一并挪进 `on_open_change(true)` |
| 实体存在闭包里 | `Popover::content` 是 `Fn`、每帧重跑 → 每帧新建实体 | `window.use_keyed_state("engine-extensions-slot")`（与分析引擎 `engine-health-slot` 同一写法） |

### 13.5 落点

| 文件 | 职责 |
|---|---|
| `crates/workbench/src/components/engine_extensions.rs` | `chip_text` 四态不变；新增 `engine_extensions_popover(manager, trigger, on_open, window, cx)` + `panel(entity, cx)` 外壳；`EngineExtensionsView` 保留；`open_engine_extensions_sheet` / `SHEET_WIDTH_REMS` **已删** |
| `crates/workbench/src/components/engine_health/ui.rs` | 三个尺寸常量改值（13.2） |
| `crates/workbench/src/components/engine_health/mod.rs` | `pub(crate) mod ui;` |
| `crates/workbench/src/panels/shared.rs` | 端口 `engine_extensions_popover: Rc<RefCell<Option<Rc<dyn Fn(Button, Rc<dyn Fn(&mut App)>, &mut Window, &mut App) -> AnyElement>>>>` + `mount_engine_extensions_popover`（宿主未绑定则原样返回按钮，不静默吞掉）；`show_engine_extensions` 文档改写为"这条路径不再弹层" |
| `crates/workbench/src/view/workspace.rs` | 绑定浮层端口（只装配，不置位）；`open_engine_extensions` 改为「打开插件管理页 + 展开扩展区」 |
| `crates/workbench/src/view/actions.rs` | `cap_chip` 去掉 `on_click`，改 `.child(shared.mount_engine_extensions_popover(chip, window, cx))` |
| `crates/workbench/tests/ui_contract.rs` | Shared 白名单按字母序加 `engine_extensions_popover` |
| `crates/workbench_shell/src/ui.rs` | 新增 `NAV_GROUP_DIALOG_WIDTH: Pixels = px(300.)`（顺手清门禁红项，见 13.6） |
| `crates/database/src/nav_view/editors.rs` | `.w(px(300.))` → `.w(ui::NAV_GROUP_DIALOG_WIDTH)` |

### 13.6 验证

| 项 | 方式 | 结果 |
|---|---|---|
| 类型检查 | `cargo check -p rds-workbench -j 2` | 通过，无 warning |
| 单测 | `cargo test -p rds-workbench --lib -j 2` | **333 passed / 0 failed** |
| UI 契约 | `cargo test -p rds-workbench --test ui_contract -j 2` | **10 passed / 0 failed**（历史红项 `editors.rs` 裸 `px(300.)` 同批修掉，门禁首次全绿） |
| 真机点验 | —— | **未验证**：本机不允许擅自开窗口截图。需人工确认三件事：① 状态栏 `扩展 …` 点开是从 chip 上方长出、宽 512px、不再占满右缘；② 「分析引擎」浮层同样贴 chip、两块外壳视觉一致；③ 关掉再开，内容不是空白（keyed slot 复用） |

仍未做：§4.3 的独立「审计」时间线视图（插件管理页那一份已有动作与留痕，浮层复用后同样具备，但没有单独时间线）。

---

## §14 三改判（2026-12-18）：浮层 → **独立窗口**，与插件系统解耦，四行版式

> 本节取代 §13 的**目标形态**。§13 描述的浮层仍是当前代码现状（见本节 §14.7）；§14 描述的是待落地的窗口形态。
> 原型：`docs/architecture/plugin/prototype/engine-extensions.html`（v2，已重写）；探针：同目录 `check-prototypes.mjs`。

### 14.1 用户原话与三条裁定

> 「1、要是宽度的话，默认五分之三把，可以左右拖动
> 2、对应对二行我我想做的是 将 官方扩展和社区扩展都放进去，方便大家理解它有哪些能力
> 3、承载形态改为独立窗口，并且不要和插件系统连接，我们的分析引擎弹出的引擎扩展改为能力扩展，跳转该」

| 项 | 旧口径（§13） | 现口径（本节） |
|---|---|---|
| 承载 | 贴状态栏 chip 的 `Popover`；另一条入口跳插件管理页 | **独立窗口**（真窗口，不是 Sheet、不是 Popover） |
| 与插件系统的关系 | 内容复用插件管理页 `render_extensions_body`，同一实体两份容器 | **解耦**：不读 `PluginManagerPanel`、不展开插件页区块、不复用它的渲染 |
| 左栏宽度 | 整宽浮层 32 rem | **3/5（默认 60%）**，`40%~78%` 夹紧，**可左右拖动** |
| 清单范围 | 5 项能力（白名单） | 同 5 项，但**按来源分组**：官方 4 / 社区 1 |
| 状态栏 chip 文案 | `扩展 N/M` | **`能力 N/M`** |
| 分析引擎浮层入口 | 「引擎扩展」→ 打开插件管理页 | **「能力扩展」→ 打开本窗口** |

命名口径：界面上一律叫**「能力」**（这个功能给人看的是"这个引擎能干什么"），代码与文档里的 `engine_extensions` / `.duckdb_extension` 是**实现名**，不改。

### 14.2 四行版式

```
┌ 标题栏 36px ───────────────────────── 能力 · 引擎扩展（DuckDB）   × ┐
├ 工具行 44px ─  全部 / 已安装 / 有偏差 N / 未安装 ──────  刷新 ────────┤
├ 搜索行 42px ─  [ 搜索能力 / 扩展名 / 用途 ] ──────────────────────────┤
│                                                                       │
│  清单（左，60%，可拖）        ║   详情（右，flex:1）                  │
│  ┌ 官方扩展 4 ─────────────┐ ║   文件（绝对路径） / 内核 / 平台 /     │
│  │ excel  mysql  postgres  │ ║   体积 / 指纹 / 上次校验 / 项目策略 /  │
│  │ sqlite                  │ ║   偏差 / 上次错误                      │
│  ├ 社区扩展 1 ─────────────┤ ║   ────────────────────────────────     │
│  │ oracle_scanner          │ ║   动作：安装 / 重装 / 校验 / 认领 /    │
│  └─────────────────────────┘ ║        移出 / 打开目录                 │
│                              ║   最近留痕（4 条）                     │
├ 策略行 ─ allow: … / pin: — / 来源：项目 .RSmeta ──────────────────────┤
├ 连接行 ─ 建连时自动加载扩展 [开关]   白名单 0 / 指纹 0 / 默认值 / 路径  │
├ 确认条（仅危险动作时出现，占位常驻不跳动）────────────────────────────┤
└ 状态栏 26px ─────────────────────────────────────────────────────────┘
```

- **第一行搜索**：一个输入框，匹配"能力名 / 扩展名 / 用途"，实时过滤两个分组，组头计数跟着变（`官方扩展 N`）；无命中时只换脚注文案"没有匹配的能力"，**不插占位行**（会破坏分组计数的语义）。
- **第二行 = 清单**（用户口径里的"第二行"，实际是主体左栏）：官方 / 社区**两个分组容器**，行内四列信息 + 两个控件：`安装`（按钮）与`应用与项目`（小开关）。
- **第三行 = 项目策略层**：`allow:`（本项目允许哪些能力）/ `pin:`（钉住的版本）/ 来源文件。这一层**只读展示 + 可撤销**，写入靠行内"应用"开关。
- **第四行 = 用户连接**：只剩一个开关「建连时自动加载扩展」。**说明文字全部收进 `title` 提示**，正文只留四个短语（白名单 / 已登记指纹 / 默认值或已落盘 / 策略目录）——这是对 §13 时期"五段文字铺满"的直接修正。

### 14.3 为什么与插件系统解耦（而不是复用那一份渲染）

三条硬理由，都来自代码现状：

1. **数据源不同**：插件是 RDS 自有 manifest / 权限 / 沙箱；引擎扩展是 DuckDB 原生 `.duckdb_extension` 文件。真值来自 `duckdb_extensions()`（§1.2），插件页那份渲染只是为了省一次实现而复用，并非同一模型。
2. **容器约束不同**：插件页是常驻 tab，区块默认折叠、靠 `expand_extensions` 幂等展开；独立窗口不需要折叠语义，也不该被插件页的折叠状态影响。
3. **入口语义不同**：`能力 N/M` 是"引擎能力概览"，点它要看到完整管理面；跳一趟插件页会把"能力"重新混进"插件"这个词里，和 §7.1"物理分开、心智统一"的边界正好相反。

代价（要认）：`render_extensions_body` 这一份渲染不能再给两处用，独立窗口需要自己的一套视图代码；`PluginManagerPanel` 里那块扩展区**保留**（它是插件页的一部分，用户可能从那里进），但两份视图**共用一个数据层**（`engine::duckdb::extensions` 的 `inventory` / `verify` / 动作函数），不允许各自读盘。

### 14.4 危险动作：确认条必须有绝对路径 + 后果

移出（D1）的确认条原型文案：

> 会删除 `D:\…\third_party\duckdb\<平台>\<扩展>.duckdb_extension`。DuckDB 没有 unload 接口：已加载的扩展不会被卸载，下一个进程才失效；要装回来得联网重新下载。

四要素固定：**绝对路径** / **不可逆说明** / **失效时机**（下个进程）/ **恢复代价**（联网重下）。社区源安装（D3）额外标注**来源**（社区源 vs 官方源），这是 §5.2 的要求，原型里已按此给确认条。

### 14.5 原型实现要点（给做真窗口的人省一遍坑）

| 点 | 做法 |
|---|---|
| 左栏宽度 | `.pane-list{width:60%}` + 6px 分隔条 + `.detail{flex:1}`；拖动时按窗口内容宽换算百分比，`40%~78%` 夹紧 |
| 行网格 | `grid-template-columns: 1.5fr .82fr 1fr .86fr auto auto`（名称 / 扩展名 / 用途 / 状态 / 安装 / 应用） |
| 开关 | 一个 `.sw` 组件，`应用与项目` 与 `建连自动加载` 共用，避免两套视觉 |
| 分组显隐 | 分组容器 `display:none` 而不是删 DOM，保证计数与顺序稳定 |
| 确认条 | 常驻占位（`min-height`），出现时不把主体顶跳 |
| 留痕 | 详情栏"最近活动"默认 6 条，**真有第 7 条**才给"查看全部（最近 200 条）"（同栏展开，不新开窗）；不做成跨扩展时间线（§4.3 的独立审计视图仍未做）。窗口实现见 §16.12 |

### 14.6 验证

| 项 | 方式 | 结果 |
|---|---|---|
| 原型语法 / 加载 / 交互 | `node docs/architecture/plugin/prototype/check-prototypes.mjs` | **`✓ engine-extensions.html`**。探针覆盖：官方 4 / 社区 1 分组计数、详情含绝对路径 `third_party`、策略行含 `allow:`、连接默认"已关闭"、搜索 `oracle` → 官方 0 / 社区 1 且清空复原、`有偏差` 3 条 / `全部` 5 条、未登记项给"认领 / 移出"、移出确认条含路径与 unload 后果、确认后留痕多一条 `remove` 且确认条收起、`应用 excel` 后策略行变化、社区安装确认条标"社区源"且装完内核版本变 `v1.5.5`、连接开关可切换、拖动后左栏 `62.5%` |
| 同目录其余原型 | 同上 | 6 个 `✓`；`plugin-manager-preview.html` 报"没有探针"——**HEAD 版脚本里本就没有它的探针，属既有状态**，本次未动 |
| 编码 | `git show HEAD:…check-prototypes.mjs \| Select-String` | 已确认 HEAD 无 `plugin-manager-preview` 探针，排除"是我改红的" |
| 原型视觉 | —— | **未验证**：本机不允许擅自开窗口截图，需用户自己开浏览器看 |
| 窗口实机 | —— | **未实现**（本节只到原型 + 文档） |

### 14.7 代码侧尚未跟进（本批 0 行 `.rs` 改动）

| 项 | 现状 | 目标 |
|---|---|---|
| 承载 | `engine_extensions_popover`（贴 chip 浮层） | 独立窗口；`Popover` 形态退场或只保留"概览"极简版 |
| 入口文案 | `chip_text` → `扩展 N/M` | `能力 N/M`（四态不变：`能力 ?` / `能力 · N 处偏差` / `能力 N/M`） |
| 分析引擎浮层页脚 | 「引擎扩展」→ `show_engine_extensions`（跳插件管理页） | 「能力扩展」→ 开本窗口 |
| 数据耦合 | `EngineExtensionsView` 订阅 `PluginManagerPanel` | 独立 `Entity`，只订阅数据层 |
| 视图 | 复用 `plugin_manager/extensions.rs::render_extensions_body` | 窗口自有视图；插件页那块保留、共用数据层 |

### 14.8 未决

1. **窗口尺寸档**：原型是 1360×900 的演示画幅；真窗口建议 `1000×620`（`min` `860×520`），需与 `rds-layout` 的窗口档对齐后定。
2. **要不要列"磁盘上有但不在白名单里的扩展文件"**：原型当前只列 5 个能力，脚注写"清单只列能力，不列任意扩展名"。若用户希望"看见 icu / json 这类历史残留"，得给一个独立的"其它文件"分组，而不是混进能力清单。
3. **详情栏的"最近留痕"是否越界**：用户四行口径没提审计；原型保留了 4 条留痕（成本低、排障值高）。若嫌杂，可收进折叠。
4. **"应用与项目"开关的默认值**：新项目 policy 为空时，是"全不应用"还是"已装即应用"，需要在 §7.5 的策略层语义里定死。

## §15 四改判（2026-12-19）：清单只列**官方**，社区只给**链接**；名字一律归一真名

> 本节取代 §14.2 的"官方 4 / 社区 1 两分组"，并把"清单从哪来"写死。
> §15 的代码已落地（`crates/store` + `crates/engine` + `crates/workbench`），原型升到 v3。
> 提交位置：`main` 分支 `b8c6ed2d`（先在 `upgrade/gpui-kit-1.0.0` 预演分支上写并验证，随后迁到 main 复核；预演分支已回退到 `68028441`）。

### 15.1 用户原话与裁定

> 「duckdb的官方扩展可以在 duckdb_extensions() 这个结果集中查询，那么我们只看官方的，对于其他的社区，给一个连接按钮即可，你认为呢？」
> 「我完全认可你说的这个方向」

三条落定：

| 项 | 口径 |
|---|---|
| 官方目录 | **`duckdb_extensions()` 全量**（DuckDB 2.0.1 是 32 项，内核里硬编码，装没装都列） |
| 社区目录 | **不抓取、不列清单**；给一个 `https://duckdb.org/community_extensions/` 的链接按钮 |
| 社区扩展的安装 | 界面**只放行能力表里的**（当前仅 `oracle_scanner` 走 `INSTALL … FROM community`）；其余社区扩展要接代码白名单 |

为什么社区不能列：DuckDB **没有**"列出社区仓库内容"的 SQL（`duckdb_extension_repositories()` 只列仓库本身）；社区目录在 GitHub `duckdb/community-extensions/extensions/` 下是 **476 个目录**，站点没有 JSON 索引（`extensions.json` 实测 404）。抓它等于自己维护一份会漂的镜像，还得逐条读 `description.yml` 才知道真名——不值。

### 15.2 先修的真 bug：别名 ≠ 真名

内核里 `mysql` / `postgres` / `sqlite` 是**别名**（`src/main/extension/extension_alias.cpp:5-15`），真名是 `mysql_scanner` / `postgres_scanner` / `sqlite_scanner`；`INSTALL` 时内核自己就换成真名（`extension_install_dynamic.cpp:412`），所以磁盘文件名、`duckdb_extensions()` 行名、`.info` 名**全是真名**。

旧代码用别名登记 → 后果三条：

1. 清单里出现**两行**（`mysql` 一行登记、`mysql_scanner` 一行磁盘），登记那行被判 `RegisteredMissingOnDisk` —— **假报警"这个能力现在不可用"**；
2. `install_path_of()`（`WHERE extension_name = ?`）永远查空 → 登记行没路径没指纹，`校验` 无从谈起；
3. chip 的 `ready` 跟着受影响。

修法（已落地）：

| 落点 | 内容 |
|---|---|
| `crates/store/src/duckdb_names.rs`（新） | `ALIASES` 10 条（逐项对应 `extension_alias.cpp`）+ `canonical()` / `same()`；单测覆盖"真名不得同时是别名"（防链式） |
| `crates/store/src/duckdb_policy.rs` | `DEFAULT_ENGINE_ALLOW` 改真名；引擎侧 `allows()` 两边 canonical 比较；`save_engine` 落盘前归一；**用户连接侧同一套**：`ConnectionExtensionsPolicy::allows/permits` 按真名比较（含 `files` 指纹键的查找）、`save_connection` 把 `allow` 与 `files` 键一起归一；新增 `legacy_alias_policy_reads_as_canonical` / `connection_policy_matches_aliases_and_writes_real_names` / `policy_dedupes_trims_and_canonicalizes_allow_list`（原「按别名去重」的旧断言随语义更新） |
| `crates/engine/.../extensions/mod.rs` | `ExtensionAbility::extension()` 全返回真名；新增 `ability_names_are_canonical` |
| `crates/engine/.../extensions/inventory.rs` | 三份来源（内核自报 / 磁盘 / 登记表）**合并键统一 canonical**；`read_registered` 读出来先归一，老行也能合到同一行 |

### 15.3 第二个 bug：`ready` 用"名字在不在清单里"判断

`duckdb_extensions()` 会把 **32 项官方扩展连没装的都列出来**（`installed=false`）。旧 `summarize_engine_extensions` 拿"能力名出现在 `entries` 里"当作已装 → **`ready` 恒为 5**，面板也会把未装的官方项显示成"能用，但没登记"。

修法：`ExtensionEntry` 新增 `reported` / `built_in` / `install_mode` / `installed_from` / `extension_version` / `signature_key_fingerprint` / `description`，并给 `is_installed()`（`reported || built_in`）与 `state()`（`BuiltIn` / `Installed` / `Drift` / `NotInstalled` 四态）。`ready` 改为"名字对得上 **且** `is_installed()` **且** 无偏差"。

`aliases` 这一列**没取**：它是 `LIST(VARCHAR)`，而 `duckdb` crate 只给 `Vec<u8>` 实现了 `FromSql`（`duckdb-1.20001.0/src/types/from_sql.rs:278`），读不出 `Vec<String>`；别名表我们自己有，不为它把 SQL 改成 `CAST(... AS VARCHAR)` 再手写解析。所以是 **8 列而不是 9 列**。

### 15.4 界面的三段分区（插件管理页「能力扩展」区）

```
能力扩展（RDS 直接调用）      ← 永远 5 行；内置 / 已装 / 未装 / 偏差都在这一区
  excel / mysql_scanner / postgres_scanner / sqlite_scanner / oracle_scanner
其它已装扩展                  ← 非能力、但本机有的（含"内置"）；不参与筛选口径
官方目录（未装 N 项）          ← 默认折叠；只是说明书，没有任何动作按钮
  [展开官方目录（另有 N 项未装）]
社区目录（476 个）不在这里全列；RDS 只放行能力表里的扩展。全部见 duckdb.org/community_extensions
```

规则：

- **未安装的能力留在第一区**（不能掉进目录区），否则"安装"按钮就没地方放了；
- 内置项（`install_mode = STATICALLY_LINKED`，`install_path = (BUILT-IN)`）**不给任何按钮**：没有文件可删、也没有东西可重装；
- 目录行的描述直接透传 `duckdb_extensions().description`（英文原文），不做中译——它不是我们的文案；
- 目录默认折叠：32 项全摊开会把策略层挤出屏幕；折叠状态是纯界面状态（`ExtensionBoard::show_catalog`），不重读清单；
- 社区那行是 `Link`（`gpui_kit::component::link::Link`，内部 `cx.open_url`），不是自己搓的点击。

### 15.5 文案与命名

| 位置 | 旧 | 新 |
|---|---|---|
| 状态栏 chip | `扩展 ?` / `扩展 · N 处偏差` / `扩展 N/M` | `能力 ?` / `能力 · N 处偏差` / `能力 N/M` |
| 浮层标题 | 引擎扩展 / 分析引擎的 DuckDB 扩展 | 能力扩展 / 分析引擎的 DuckDB 能力扩展 |
| 分析引擎浮层页脚 | 「引擎扩展」 | 「能力扩展」 |
| 插件页区块 | 「引擎扩展（N）」 | 「能力扩展（N）」 |

代码里的 `engine_extensions` / `.duckdb_extension` 是实现名，不改。

### 15.6 验证

| 项 | 方式 | 结果 |
|---|---|---|
| 编译（main，gpui-kit 0.13.0） | `cargo check -p rds-app`（连带 store / engine / workbench / connection-dialog） | 通过，**0 warning**；`gpui-component v0.13.0` 参与编译，`Link` 等组件可用性在真实 vendor 下确认 |
| 全量单测（main） | `cargo test -p rds-store -p rds-engine -p rds-workbench -p rds-shared --lib` | **1132 项全绿**：引擎 464 / shared 102 / store 228 / workbench 338 |
| 全量单测（gpui-kit 1.0.0 预演分支，迁走前） | 同上 | 1129 项全绿（引擎 463 / workbench 336）；两分支差异来自 main 上 `data-objects` 的新用例 |
| 扩展相关单测 | `cargo test -p rds-engine -p rds-workbench --lib -- extensions` | 引擎 40 项、工作台 11 项全通过 |
| 新增用例 | `alias_registration_merges_into_the_real_name_row` / `catalog_only_row_is_not_installed` / `built_in_row_is_built_in_and_needs_no_actions` / `source_falls_back_to_installed_from` / `catalog_only_rows_are_not_counted_as_installed` / `partition_keeps_uninstalled_abilities_in_the_actionable_group` / `ability_lookup_only_knows_the_five` | 通过 |
| 原型 | `node docs/architecture/plugin/prototype/check-prototypes.mjs` | **`✓ engine-extensions.html`**（v3 探针：能力 5 / 其它已装 5 / 目录 0→23 且无动作按钮 / 搜 `oracle` 只筛能力组 / 偏差 3 / 移出确认条四要素 / 应用写策略 / 社区源标注 / 连接开关 / 拖动 62.5%） |
| 同目录其余原型 | 同上 | 7 个 `✓`；`plugin-manager-preview.html` 仍报"没有探针"，**已用 `git show HEAD:` 核实为既有红**，本次未动 |
| 真机点验 | —— | **未做**（需用户自己开界面看；本机不允许擅自截图） |

### 15.7 仍未做

1. **独立窗口还没落地**：§14 的窗口形态仍只是原型；现在改的是插件管理页里那一块 + chip 文案 + 入口文案。
2. **"其它已装扩展"里的非能力项没有动作**：`install_ability` 只认能力表（`&'static str`），所以那里**不给安装/重装按钮**（按名字安装要先放宽策略门，未定）；这类项只显示状态。
3. **§14.8 的 1/3/4 仍未决**（窗口尺寸档 / 留痕是否折叠 / 新项目开关默认值）。
4. **文件级校验没接 UI**：`verify` 的入口在原型有，真界面的"校验指纹"仍未接（`signature_key_fingerprint` 是签名公钥指纹，不是文件校验和，两者别混）。


## §16 改判：能力扩展升级为独立窗口（2026-12-18 实施）

§14 / §15 讨论的都是"在一个小容器里塞多少"和"文案叫什么"。用户第三次反馈（"弹窗很小很小 / 引擎扩展入口没了"）之后，结论变成：**这个面本来就不该是小容器**。32 项清单 + 详情 + 项目策略 + 连接策略是「一个管理面」，把它挤进贴按钮的浮层，任何排布都只能顾一头。

### 16.1 形态：独立窗口，不是 Sheet / 不是 Popover

| | 旧 | 新 |
|---|---|---|
| 状态栏 chip | → 贴按钮 `Popover`（`engine_extensions_popover`） | → **「能力扩展」独立窗口** |
| 分析引擎浮层页脚 | → 中央「插件管理」页 + 展开扩展区 | → **同一个窗口**（先收起浮层，再开窗） |
| 插件管理页区块 | 保留 | 保留（治理视角仍在，见 16.6） |

窗口实现：`crates/workbench/src/components/engine_capabilities.rs`
- `TitleBar::window_options()` + `cx.open_window`，窗口根 `gpui_kit::base::Root`；
- 材质走 `settings::SettingsService::apply_window_material`（与设置窗、解锁窗同一口径）；
- **单实例**：`(AnyWindowHandle, WeakEntity<...>)` 存在宿主闭包里，再点入口只 `activate_window()`，不重开——两份窗口会互相看不见对方的策略写入；
- 开窗失败 `eprintln!`（此刻没有可承载通知的窗口），与设置窗 / 解锁窗同口径。

### 16.2 版式（四行，用户口径）

```text
标题栏   能力扩展 · DuckDB 引擎扩展 · 官方目录
工具行   [全部 n][已安装 n][有偏差 n][未安装 n]   ……   搜索框   刷新
主体     左：清单（默认 60%，可拖 40%~78%）    右：详情（事实 / 偏差 / 动作 / 确认条）
状态栏   本机已装 x / 目录 y 项   ……   本项目允许 x/5   用户连接：已开/已关 [开关]
```

- 左 60% 是**用户点名的默认值**，不是 px 常量：`list_width()` 取 `viewport * 0.60`，范围 `0.40..0.78`（`h_resizable` + `resizable_panel().size()/size_range()`，原生组件，无自绘分隔条）；
- 详情用 `DescriptionList`（`label_width = 7.5rem`）：状态 / 用途 / 来源 / 内核版本 / 平台 / 扩展版本 / 安装方式 / 安装来源 / 大小 / 路径 / 文件校验和 / 签名公钥指纹；
- 连接的说明文字**不进版面**：收进开关的 tooltip（沿用 §13 的决定），状态栏只留「已开 / 已关」；
- 详情分两段滚：**事实区**（状态 / 用途 / 版本 / 路径 / 指纹 + 偏差 + 读取错误）占满剩余高度自己滚；**底部动作区**（动作行 + 移出确认条）钉在底部、`max_h 9rem` 自己滚。第一版把两段塞进同一个 `max_h 9rem` 的滚动条里，620px 高的窗口里事实清单只剩 144px 一条缝——已修（2026-12-18）。
- 搜索是 `InputState` + `Input`（插件页没有搜索框，这里是新加的一处，走原生输入控件）。

### 16.3 选区与过滤（纯函数，进单测）

- 四档过滤 = 四态：`全部` / `已安装`（`Installed`，**不含内置**）/ `有偏差`（`drift.is_some()`）/ `未安装`；
- 搜索词与过滤档是「与」关系，命中名字 / 官方描述 / 能力文案，大小写不敏感；
- 选中项被过滤掉时自动落到可见清单第一项，不出现「右边还挂着左边看不见的项」。

### 16.4 详情里的动作

| 动作 | 条件 | 落到 |
|---|---|---|
| 安装 / 重新安装 | 是 5 项能力之一，且不是内置 | `PluginManagerPanel::install_ability(ext, reinstall)` |
| 登记为已装 | 偏差是 `UnregisteredOnDisk` | `adopt_extension(name)` |
| 移出 | 文件在盘上且不是内置 | 先在窗口里亮确认条，二次确认才 `confirm_discard(name)` |
| 应用与项目 | 是 5 项能力且有策略行 | `set_ability(ext, bool)`（受控开关，写盘后重读） |

**「移出」的二次确认**放在窗口里（`EngineCapabilitiesWindow::pending_discard`），不借用插件页那块 `ExtensionBoard::pending_discard`：两个界面同时开着时，一边点「移出」不该让另一边的行变成确认态。确认条按 §14.4 四要素写全：绝对路径 / 不进回收站 / 下一次 LOAD 或建连才失效 / 要重新下载并登记指纹。

### 16.5 数据来源与"只读"

窗口**不持第二份状态**：`Snapshot::read(&PluginManagerPanel)` 把 `ExtensionBoard` 里渲染要用的字段克隆一份（清单 / 策略 / 连接 / notice），动作一律回 `PluginManagerPanel` 的方法。为什么克隆：`render` 里要调 `cx.listener(...)`（`&mut Context`），而板子的 `Ref` 借自 `cx`，两者不能同时活（E0502）。

### 16.6 为什么插件页那块不删、也不共用行渲染

- **不删**：插件页是"治理视角"——一次摊开所有能力、策略、连接、目录，适合从头核对；窗口是"选择视角"——先选一项，再看它。两者入口不同、阅读顺序不同。
- **不共用行渲染**：插件页的行是四列网格 + 行内安装按钮 + 行内策略开关；塞进 600px 的左清单会挤成两行字。窗口的左清单只保留「名字 / 非官方来源 / 状态」三格，动作全部收进右详情。共用的是**数据模型和动作方法**，不是元素树。

### 16.7 验证

| 项 | 方式 | 结果 |
|---|---|---|
| 编译 | `cargo check -p rds-app`（连带 workbench） | 见 §16.9（实测记录） |
| 单测 | `cargo test -p rds-workbench --lib -- engine_capabilities` | 见 §16.9 |
| 契约测试 | `crates/workbench/tests/ui_contract.rs`：白名单 2026-12-11 起就有 `open_engine_extensions`，本轮只改语义注释（首次编辑误插了一条重复项，契约报错后已删） | 已改，10 项全绿 |
| 真机点验 | —— | **未做**（需用户自己开窗口看；本机不擅自启动 GUI / 截图） |

### 16.8 仍未做（承接 §14.8）

1. ~~**留痕（最近 4 条）没有数据模型**~~ —— **该判断有误**：`extension_operations`（迁移 031）一直在写
   `install` / `load` / `verify` / `import` / `remove`，缺的是**读取端**。已于 2026-12-19 接上，见 §16.12。
2. **文件级校验入口仍未接**：`signature_key_fingerprint` 是签名公钥指纹，不等于这份字节的校验和（后者是 `sha256`）；真要做"校验这份文件"，得先有官方仓库的期望值来源。
3. **非能力项（icu / json 这类）按名字安装仍不开放**：策略门只放行能力表 5 项。
4. **新项目策略为空的默认值**（"全不应用"vs"已装即应用"）仍未定：窗口在 `policy` 为空时只是不给「应用与项目」开关，不替用户表态。
### 16.9 实测记录（2026-12-18）

```text
cargo check -p rds-app                      exit 0，0 warning
cargo test -p rds-workbench -p rds-shared --lib
  rds-shared    : ok. 102 passed; 0 failed; 1 ignored
  rds-workbench : ok. 341 passed; 0 failed; 0 ignored
其中 engine_capabilities::tests 7 项全过：
  filters_follow_the_four_states
  search_hits_name_and_ignores_case
  list_starts_at_sixty_percent_and_drags_within_bounds
  state_labels_are_translated
  chip_shows_counts_when_clean / chip_puts_drift_before_ready_count / chip_shows_question_mark_when_not_probed
```

编译期踩过并已修的点（留档，避免后来者重踩）：

| 症状 | 原因 | 处理 |
|---|---|---|
| `Theme` 不在作用域 | 只引了 `gpui_kit::prelude::*` | 从 `gpui_kit::component::Theme` 引 |
| `.when` / `.when_some` 不存在 | `FluentBuilder` 不是默认 prelude | `use gpui_kit::prelude::FluentBuilder as _;` |
| `Div` 没有 `.tooltip()` | tooltip 在控件上，不在容器上 | 挂 `Switch::tooltip(SharedString)` |
| `Notification::error` 参数不匹配、无 `.push` | 单参 `into`，且必须挂在窗口上 | 开窗失败改 `eprintln!`（同设置窗 / 解锁窗） |
| E0502：借板子 `Ref` 时又 `cx.listener` | `Ref` 借自 `cx` | `Snapshot::read` 先克隆，再在 render 里用 |

**未提交**：本轮改动仍在工作区，`data_objects*` 三个文件的改动属于并行会话，不随本轮提交。
### 16.10 补回用户点名的第三行（2026-12-18 二次补做）

用户当时给的版式是四行：① 搜索定位 ② 清单（3/5 可拖）+ 详情 ③ **项目策略层** ④ 连接开关。
第一版实现把 ③ 折成了「详情里逐项开关 + 状态栏一句 `本项目允许 x/5`」——功能没丢，但**那一行没了**，
用户也看不到策略文件在哪。原型 `prototype/engine-extensions.html` 里 `#policy` 那一块本来就是只读解释条
（"从哪来、解析成什么"），与实现不一致。

补回的形状（`render_policy_band`，夹在主体与状态栏之间一条）：

```text
项目策略   本项目允许 3/5   策略文件：<项目>\.RSmeta\duckdb\engine_extensions.policy   ……   读取/写入失败原文
```

- 只读：逐项开关仍在 ② 的详情里改，这一条不重复放一排开关（与原型 §③ 的口径一致）；
- 状态栏右端因此只留「用户连接」开关，不再重复 `本项目允许 x/5`；
- 读失败与写失败都露在这里：`policy_error`（修好前清单按全禁显示，不说清会像功能坏了）、
  以及 `policy_notice`（写盘回执，成功绿 / 失败红）——第一版窗口把 `policy_notice` 整个略过了，
  开关写失败时界面只会"没反应"；
- 路径按当前项目现算（`duckdb_root::current_project()` + `ProjectPaths::engine_extensions_policy()`），
  不从板子另存一份，避免切项目后指向旧目录；路径过长走 ellipsis，不换行撑高这一条。

### 16.11 §16 期间的返工记录（同一轮内）

| 现象 | 成因 | 处理 |
|---|---|---|
| 详情栏只有一条 144px 的缝能看信息 | 事实清单 + 动作 + 确认条被整体塞进 `max_h 9rem` 的滚动条 | 拆两段：事实区 `flex_1` 自己滚，动作区钉底并单独限高 |
| 契约测试 `shared_fields_are_whitelisted` 红 | 白名单里 2026-12-11 就有 `open_engine_extensions`，本轮又在字母序位置插了一条重复项 | 删重复项、只留原有那条并更新语义注释 |
| `（清单里没有记路径）` 显示成键名 | 该 `tr()` 键只在代码里出现，词表没加 | zh/en 补键；用脚本把文件里 57 个 `tr/tr_fmt` 键与两份 JSON 交叉核对，缺失归零 |

### 16.12 留痕接上读取端（2026-12-19）

用户最初认可的「清单 / 偏差 / 动作 / 审计」四块，第四块一直是空的。本轮把它补上，**没有新建数据模型**——
§16.8.1 当时判断「仓库没有扩展安装/移出的历史表」，这条是错的：

```text
crates/store/migrations/global/031_duckdb_extensions.sql
  duckdb_extensions      —— 终态（现在磁盘上是什么）
  extension_operations   —— 历史（什么时候、被谁、改成了什么）
```

写入早就分散在三条路径上，只是从来没人读（`list_operations` 只出现在测试里）：

| 动作 | 写入点 | action |
|---|---|---|
| 装 / 重装 / 建连 LOAD | `record_best_effort` → `write_records`（`install` 靠 `freshly_installed` 区分） | `install` / `load` |
| 文件校验 | `verify.rs`（指纹不符记 `fail` + 前后 sha256） | `verify` |
| 认领磁盘上的无名文件 | `reconcile.rs`（`ReconcileAction::Adopt`） | `import` |
| 移出 | `reconcile.rs`（`ReconcileAction::Discard`） | `remove` |
| **项目开关** | **此前没有**：`enable/disable_project_ability` 改了 policy 文件，表里一行都没有 | `policy_on` / `policy_off`（本轮补） |

#### 16.12.1 为什么用 `extension_operations` 而不是 `app_logs` 审计通道

`app_logs`（`audit.conn` / `audit.sql`，读侧 `audit_read.rs`）记的是**运行期事件流**：fire-and-forget、
每 100 条或 1 秒批量提交、按保留期滚动、还会受日志级别影响。扩展的装 / 移 / 校验是**状态变更**，
必须与 `duckdb_extensions` 同库同事务口径、且要能答「这个文件现在是什么指纹」。两种问题两种表，不混。

另一个决定性原因：装 / 移 / 改策略都跑在 `background_executor` 上，**没有 tokio 上下文**；
`app_logs` 的直写通道要求 `Handle::try_current()`，在这里会静默丢事件（`policy_guard::audit_sql`
就是这个形状）。`acquire_sync` 自建短命 runtime，后台线程里可用——`inventory()` 已经这么干了。

#### 16.12.2 读侧：`engine::duckdb::extensions::activity`

```rust
pub struct ExtensionActivity { at, action, actor, result, reason }
pub fn recent_activity(extension: &str, limit: usize) -> Result<Vec<ExtensionActivity>, String>
pub fn record_policy_change(project_root: &Path, extension: &str, allowed: bool)  // best-effort
```

- **名字过滤在 Rust 侧**做：老登记行写过别名（`mysql`），SQL 里按真名精确等会漏掉同一扩展的历史；
  所以 `limit * 8` 多取、按 `duckdb_names::canonical` 归一后再筛再截断。
- 未知 `action` **不折成「其它」**：界面 `activity_action_label` 对未知动作原样露出动作本名
  （将来加动作时至少看得见差异，而不是一排「其它」）。
- `before_json` / `after_json` **不进界面**：当前版式里两个 JSON 串只会挤掉「动作 + 结果 + 原因」；
  它们是留给将来差异视图的。
- `record_policy_change` 是 best-effort：策略文件此时已经写成功，留痕失败只 `warn!`，
  不把成功说成失败（与 `record_best_effort` 同一条口径）。成功路径才记（`enable` 用 `?` 提前返回）。

#### 16.12.2.1 顺手修掉的静默点：无 tokio 时「安装」不放留痕

`record_best_effort` 原本是 `tokio::spawn` 写库，无 tokio 上下文只 `debug!` 一句就返回。
而窗口的「安装 / 重装」跑的正是 gpui 的 `background_executor`（**没有** tokio 上下文）——
也就是说：**用户点了安装，`extension_operations` 里一行都不会有**。之前没被发现，是因为没人读这张表。

处理（`activity::record_action_best_effort`）：

- 无 tokio → **同步**落一条**动作行**（`install` / `load` / 失败带 reason），走 `acquire_sync`；
- **不**顺手写 `duckdb_extensions`：终态那半张表要算 sha256、还要沿用「长度没变就不重算」的判定，
  同步复制一份必然与异步那份漂移。终态由下一次 LOAD / 校验补齐；
- 有 tokio（引擎运行期路径）保持原样，不双重记账。

代价写在明处：窗口里刚点完「安装」，详情里的「文件校验和」可能还是空的，等下一次 LOAD 或校验才出现；
但「我点了安装、成功了没有」这一刻就有答案——这正是留痕要回答的问题。

#### 16.12.3 窗口侧：谁触发读、怎么不串项

- **render 不碰 I/O**（老规矩）：`sync_activity` 在三个事件里被调用——选中行点击、过滤档切换、
  搜索词变化；外加 `cx.observe(&manager)` 每次面板 notify；外加**窗口重新激活**
  （`cx.observe_window_activation`，只认 `is_window_active()`）。
  激活时刷的是**清单**而不是留痕：两个表是同一个瞬间的两个面，只刷留痕会出现
  「留痕说刚装上、左栏还写未安装」的自相矛盾；重读清单会 +1 `ops_version`，留痕自动跟上。
- 去重靠两个键：`activity_for`（当前留痕属于哪个扩展）+ `activity_ops`（读的是清单第几次重读）。
  `ExtensionBoard` 新增 `ops_version: u64`，`load_extensions` 完成时 +1——**每个动作结尾都会
  `load_extensions`**，所以装 / 移 / 认领 / 校验 / 策略开关做完留痕自动跟上，不用在四个动作里各挂一次。
- **选中判定与 render 一字不差**：`sync_activity` 也走 `Snapshot::visible(filter, needle)` 再落第一项；
  否则「搜索把选中项筛掉」时会出现详情显示 A、留痕读 B。
- 迟到结果丢弃：回主线程时若 `activity_for` 已不是这一项，直接 return（不覆盖新选中项的留痕）。
- 版式：留痕在**事实区**里（跟着一起滚），不占底部动作区——动作区只放动作与四要素确认条。
  一行四列：`MM-DD HH:MM`（`short_time`，19 字符会把原因挤没）· 动作 · 成功/失败 · 原因（缺省回落 actor）。
- 默认 6 条（`ACTIVITY_ROWS`）；**真的还有第 7 条**才在末尾给一个 ghost 按钮「查看全部（最近 200 条）」，
  同一栏展开到 `ACTIVITY_ALL = 200`，**不新开窗口、不做分页**：留痕要回答的是「刚刚那次成没成」，
  翻页会把这个回答变成一次操作。换选中项自动收回（`activity_limit` 归位 `ACTIVITY_ROWS`）；
  去重键因此是三个：`activity_for` + `activity_ops` + `activity_asked`（这批行是按几条读回来的）。
  判定抽成纯函数 `clip_activity`，可断言（`activity_more_only_when_there_is_one_more_row`）。
  注意读的时候要**多要一条**：`recent_activity` 自己按 ask 截断，只用条数等于上限判断「还有」，
  会让「恰好 6 条」也摆出一个点下去毫无变化的按钮——空按钮比没有按钮更糟（2026-12-19 修）。

#### 16.12.3.1 失败也留痕：只记成功的审计等于没有审计

原型 §K4 那句「`ensure()` 失败当前不写行——装不上在留痕里是零痕迹」在实现时**仍然成立**，
只是原来只有一条会消失的 `notice`。本轮补在三个 choke point（都在 engine 侧，不依赖界面）：

| 入口 | 失败时记的行 |
| --- | --- |
| `install_to_extensions_dir` / `reinstall_to_extensions_dir` | `install` + `fail` + 错误原文（`reason`） |
| `reconcile::apply`（认领 / 移出） | `import` / `remove` + `fail` + 原因（含「拒绝删除非扩展文件」这种**拒绝**） |

两处都**只包外壳**：成功路径原本就在 `adopt` / `discard` / `record_best_effort` 里写自己的行
（含指纹、来源、`freshly_installed` 判定），外壳不重复记账。失败时拿不到可信内核/平台，如实写
`unknown`——不猜。

为什么这算必修而不是「再加一个功能」：审计块的全部价值是回答「为什么没成」。缺了失败行，
它会在最需要它的时候给出一个空列表，比没有这块更误导。

#### 16.12.4 验证

```text
cargo check -p rds-app                        exit 0，0 warning
cargo test -p rds-engine --lib extensions::activity         ok. 2 passed
cargo test -p rds-engine --lib extensions                   ok. 42 passed
cargo test -p rds-workbench --lib engine_capabilities       ok. 10 passed  （新增 3）
cargo test -p rds-workbench --test ui_contract              ok. 10 passed
cargo test -p rds-workbench -p rds-shared --lib             rds-workbench 344 / rds-shared 102 全绿
cargo test -p rds-engine --test extension_activity_read     ok. 1 passed   （真库端到端，5 段断言）
node docs/architecture/plugin/prototype/check-prototypes.mjs  engine-extensions.html ✓
```

`extension_activity_read` 是**真库**探针（不走内存 mock），验五件单测答不了的事：连的是 `global.db`、
别名行（`mysql`）在查真名（`mysql_scanner`）时能读回、无 tokio 时 `record_best_effort` 仍留下 `install` 行、
`reconcile` 失败留下 `remove`+`fail` 行、不存在的扩展读回空而不是报错。
注意它必须是 `#[test]` 而不是 `#[tokio::test]`：库层有守卫「同步存储调用不许出现在 tokio 上下文」，
在 `#[tokio::test]` 里跑 `acquire_sync` 会直接报 `sync storage call inside a tokio runtime`。

新增单测：`activity_actions_have_readable_labels`（含未知动作原样露出）、
`activity_time_drops_year_and_seconds_but_stays_readable`（非落库形状原样返回）、
`policy_operation_names_the_project_and_the_file`（`policy_on/off` 两动作 + reason 指向策略文件）、
`activity_more_only_when_the_page_is_full`（6 条恰好是全部时不摆按钮）。

**仍未做**：窗口里没有跨扩展的「全量时间线」——这一条**有意不做**，理由写在这里免得下次又捡起来：
RDS 只放行 5 项能力，同一时间内出事的扩展点五行就找得到；另开一栏 / 另开一窗是没被要求的版面，
而「跨扩展时间线」真正的位置是 §4.3 的独立审计视图（`panels::audit_view`），该在那里做，不在这个窗口做。
`missing` 动作名保留在取值表里，但**全仓没有写入点**（2026-12-19 用 `rg '"missing"' crates/` 核实过）：
reconcile 只处置 `UnregisteredOnDisk`，登记有而文件不在的那条偏差（`RegisteredMissingOnDisk`）目前
只体现在清单里，不进留痕。它保留是为了将来若做「偏差检测写留痕」时不用再动词表；读回未知动作时
界面按原文露出（`activity_action_label` 的兜底），不会因为缺文案而消失。
装上之后详情里的「文件校验和」要等下一次 LOAD / 校验才出现（降级路径只写动作行，不写终态指纹，
理由见 §16.12.2.1）。

**死胡同已关闭：「注销登记」（`forget`，2026-12-19）**。某扩展登记在册、文件已从磁盘消失
（`RegisteredMissingOnDisk`）时，此前界面上没有任何可点的出口——不能装（非能力项过不了策略门）、
不能校验（无文件）、不能移出（`on_disk = false`）、不能认领（偏差种类不符）。现在给第三种处置动作：

| 项 | 口径 |
|---|---|
| 什么时候出现 | `drift == RegisteredMissingOnDisk` 且 `!on_disk`；条件写在 `ReconcileAction::requires()` 里（一个动作一个偏差，错配由编译器兜着） |
| 做什么 | 只 `DELETE FROM duckdb_extensions WHERE extension_name = ?`（**跨内核版本全部**），磁盘一个字节都不动 |
| 留什么痕 | `action = forget`，`reason` 记「原登记路径 X 已不在磁盘，注销这条登记（磁盘未改动）」 |
| 怎么回来 | 下次安装或建连 `LOAD` 会重新登记；历史（`extension_operations`）一行不删 |
| 为什么不用「移出」的名字 | 移出删文件、注销删记录。同一栏里两个名字混用，会让用户以为文件被删了 |
| 为什么不二次确认 | 删的是一行已经描述不了任何真实文件的记录，且可逆（重装即回到登记态）；破坏性动作（移出）才要四要素确认条 |

实现落在 `reconcile.rs`（`ReconcileAction::Forget` + `forget()`），store 层新增
`extension_store::delete_extension`（返回删掉的行数，0 表示本来就没有）；窗口按钮是 ghost
「注销登记」，与「校验」「登记为已装」同一条动作行。

### 16.13 「校验」此前是死代码：现在接上了

**证据（不是猜）**：`rg "extensions::verify" crates/workbench/src` → 0 命中。也就是说 engine 有
`verify()`、原型有 `data-act="verify"`、留痕里有 `verify` 的动作文案，但**界面上没有任何一个入口能发起它**。
用户能在「最近活动」里看到历史上的 `verify` 行，却不能对当下这份文件再校验一次——这是本轮
「失败留痕」做完之后露出来的同一个洞。

接线（最小改动，不加新面）：

| 层 | 改动 |
| --- | --- |
| window `engine_capabilities.rs` | 详情动作区加 `校验`（ghost、`XSmall`），条件：`entry.registered`；`!entry.on_disk` 时置灰并换 tooltip 说明「没有可校验的内容」 |
| panel `plugin_manager/extensions.rs` | 新增 `verify_extension(name)`：后台 `verify()` → 回主线程写 `notice` → `load_extensions`（校验会把指纹按现状写回，详情里的「文件校验和」必须跟着变） |
| engine `verify.rs` | `verify` 拆成「壳 + `verify_impl`」，失败记 `verify` + `fail`（与 install / reconcile 同一口径） |

两个刻意的选择：

1. **指纹变了不算失败**：`VerifyVerdict::Changed` 时 notice 仍是成功色调——「同名重新编译」也会这样，
   该说的话在 message 里（登记值 → 现值），不把它渲染成错误。真正的 fail 只给「校验不了」。
2. **插件管理页那一行不加入口**：那一行是摘要（名字/偏差/状态 + 安装）。每行都挂一个「校验」
   会把表变成按钮墙，而用户要校验时本来就会进详情。「最小设计」在这里就是「只放一处」。

新增词条 2 条（zh/en）：校验的 tooltip、文件不在盘上的 tooltip。真库探针补第 ⑥ 段：
`verify("不存在")` 必须失败且留下 `verify` + `fail` 行。

```text
cargo check -p rds-app                        exit 0，0 warning
cargo test -p rds-engine --lib extensions                   ok. 42 passed
cargo test -p rds-engine --test extension_activity_read     ok. 1 passed（6 段断言）
cargo test -p rds-workbench -p rds-shared --lib             ok. 344 / 102
cargo test -p rds-workbench --test ui_contract              ok. 10 passed
```
### 16.14 官方/社区双 Tab、动作两层与项目策略标签区（2026-12-26，提交 `dbd1985c`）

本节对应「能力扩展」窗口在 §16.1–16.13 之后的一次信息架构调整，代码以 `engine_capabilities.rs` / `plugin_manager/extensions.rs` 为准。

**来源主 Tab（`SourceTab`，`engine_capabilities.rs:241`）**

- `官方`：数据来自 `duckdb_extensions()`（实测 32 项），Tab 标题带条目数；下方保留五档状态筛选、搜索、刷新（后两者只对官方目录有意义）。
- `社区`：**不抓社区全量目录**（没有权威的离线清单），只给两类内容：
  1. 已核实外链：DuckDB 社区扩展清单 `https://www.duckdb.org/community_extensions/list_of_extensions` 与仓库 `https://github.com/duckdb/community-extensions`；
  2. 官方快照里 `source == "community"` 的已知项（如 `oracle_scanner`），卡片可「在官方目录中查看」（切回官方 Tab、清筛选并选中该项，见 `reveal_community_entry` 一类入口）。
- 社区说明明确：社区扩展由社区成员贡献、与 DuckDB 同权限运行，仅在信任来源时安装；安装语法 `INSTALL <名> FROM community`，装后回官方 Tab 刷新。DuckDB 2.0 对 Intel Mac（`osx_amd64`）社区构建标 Deprecated 是**平台构建降级，不是机制下线**，文案不得写成「2.0 已废弃社区扩展」。

**动作两层**

- 清单行内只放最常用的快捷动作（如安装），完整动作（安装/重装、认领、校验、移出确认、应用与项目）收在右侧详情区，避免左栏变成按钮墙；所有动作仍回调 `PluginManagerPanel`，窗口不持第二份状态（沿用 §16.5）。

**项目策略标签区（`render_policy_chips`，`engine_capabilities.rs:1491`）**

- 已允许的能力以标签（chip）列出，可删除（等价 `set_ability(name, false)`）；空态提示「点右侧『添加』从官方目录选择」。
- 「+ 添加」Popover（`:1628`）搜索官方目录、点选即加入策略，可连续添加；已在 allow 中的项不重复出现。
- 策略真值仍是项目文件 `<项目>\.RSmeta\duckdb\engine_extensions.policy`（见 §16.10），标签区只是它的可视化编辑面，不另存状态。

### 16.15 标题栏「SQL 入口」：A 方案已接线（2026-12-26，未提交）

标题栏右侧（`WindowTitleBar::right`，实现 `render_sql_entry`，行号随编辑漂移、以符号为准）挂了一个 `Popover`（`capabilities-sql-popover`，右上锚定、宽 34rem）：上方说明、中间多行 `Textarea`（`sql_query: Entity<TextareaState>`，预填 `SELECT * FROM duckdb_extensions();` 示例）、下方「应用」「用 SQL 编辑器打开」两个按钮，本地反馈用 `SqlNotice::{Info,Error}`。

> 现状：两个按钮**已按下方 A 方案接通**（管理类映射图形动作、其余跳 SQL 编辑器），不再是原型；改动随工作树未提交（与 §16.16 的修复在同一文件），真机点验与提交待用户确认。

已认可的 **A 方案**（后端接线时照此实现，勿裸送 SQL 给引擎）：

1. **`INSTALL` / `LOAD` / `UNLOAD` 等管理类语句不直接执行**：现状闸门 `rds_sql::guard::write_report` 是**归档快照（`rds_archive`）写范围判定**，但它的命令分类把 `LOAD` / `INSTALL`（含 `INSTALL ... FROM community`）归入 `unclassifiable`（`guard.rs:162-171`，测试 `unclassifiable_commands_are_denied` :308-317 明确「用户 SQL 里出现这两个词就是绕 policy，一律拒」），由分析会话调用方按角色拒绝；能力窗这里不依赖该归档闸门，而是自己做**词法首关键字识别**后映射到既有图形动作：
   - `INSTALL <name> [FROM community]` → `PluginManagerPanel::install_ability(&'static str, reinstall, cx)`；该方法只在 `ExtensionAbility::ALL`（6 项：`excel` / `encodings` / `mysql_scanner` / `postgres_scanner` / `sqlite_scanner` / `oracle_scanner`）里按真名匹配，`repository()` 决定官方 / `community`（`oracle_scanner` 走 community）。其余官方目录项（`avro`、`json` 等）仍不开放图形化安装，引导走 SQL 编辑器。
   - `LOAD <name>` / `UNLOAD <name>` → `set_ability(name, allowed, cx)` 写项目策略（任意合法名，`policy_busy` 串行；注意 busy 时当前是静默 return，快速连点会吞第二次，属已知小缺陷）。
2. **语义不等价，文案必须讲清**：DuckDB 的 `LOAD` 是**当前连接会话级**加载；`set_ability` 写的是**项目策略白名单**（配合「用户连接建连自动加载」开关，在建连时按白名单 LOAD，见 §7.5.1）。把 `LOAD x` 映射成「允许 x」不等于在当前会话立即加载，notice 要说明落点。
3. **只读查询（`SELECT` / `PRAGMA` 等）不在小 Popover 内出结果**（没有结果集区域）：统一走「用 SQL 编辑器打开」，预填 SQL 并跳到主 SQL 编辑器、**不自动执行**，由用户在编辑器里运行并看结果集。
4. **编辑器跳转走现成的 `EditorGateway::open_query`**（`editor_seam.rs:282`，签名 `open_query(sql: &str, run: bool, conn: Option<&str>, window: &mut Window, cx: &mut App) -> Result<DocKey, String>`；`run=false` 即预填但不自动执行）。插座是 `Shared` 持有的 `GatewaySlot`（`editor_seam.rs:499`，装配期由 `rds-app` 注入实现，实现见 `crates/app/src/editor_gateway.rs:2390` 与 `editor_adapter.rs:1063`）。`EditorBridge`（`panels/shared.rs:63`、`panels/mod.rs:657`）只管连接对话框两个闭包，**不要**往那里加 SQL 跳转；`EditorPanel`（`panels/editor.rs`）只是连接对话框 / 分析表的薄面板，不持有 SQL 编辑体。能力窗当前只注入了 `manager: Entity<PluginManagerPanel>`（`engine_capabilities.rs:364`，而 `PluginManagerPanel` 结构体不持 `Shared`）；但 `Shared` 已提供 `editor_gateway()` / `install_editor_gateway()`（`editor_seam.rs:1059-1080` 测试，`workspace.rs`、`lifecycle.rs` 多处调用），所以只需在 `open()` / `EngineCapabilitiesWindow::new` 增注入一份可 Clone 的 `Shared`（由 `workspace.rs` 开窗闭包传入），再 `shared.editor_gateway()` 取口，不必新增槽位。注意 `open_query` 注释明确 `conn=None` 是「未绑定，文档只读」；能力窗属项目级引擎上下文，落地前需确认是传当前连接 id 还是接受未绑定只读（见待决策）。
5. 解析方式：`INSTALL/LOAD/UNLOAD` 只需首关键字 + 名字，优先**零依赖词法前缀分类**（`trim_start` + `split_whitespace`，纯函数 + 单测），与 `guard.rs` 的 `classify_command` 同思路；若以后要支持多语句逐条分流，再评估引入 `rds-sql` 的 `split_statements`（`crates/workbench/Cargo.toml` 当前只依赖 `engine`，直接用需加 `sql.workspace = true`）。不要手写完整 SQL 解析器。

**落地实现（2026-12-26，代码以磁盘为准）**

- 依赖注入：`engine_capabilities::open(manager, shared, main_window, slot, window, cx)` 与 `EngineCapabilitiesWindow::new(manager, shared, main_window, ..)` 注入一份可 Clone 的 `Shared` 与一个主窗 `AnyWindowHandle`；`view/workspace.rs` 在 `init_workspace` 装配期用 `let main_window_handle = window.window_handle();` 捕获主窗句柄，与 `shared_for_ext = shared.clone()` 一并 move 进开窗闭包。未新增网关槽位，直接用 `Shared::editor_gateway()`。
- 纯函数分类器：`SqlEntryAction::{Install{name}, SetPolicy{name,allowed}, OpenInEditor}` + `classify_sql_entry(&str)` / `normalize_extension_name(&str)`（与 `SqlNotice` 同区）。规则：空串 / 多语句（按 `;` 分段 >1）/ 非管理首关键字 / 缺名字的 `INSTALL` 一律 `OpenInEditor`；`INSTALL [IF NOT EXISTS] <name> [FROM repo]` 取名字（跳过 `IF/NOT/EXISTS`，遇 `FROM` 停，去引号）；`LOAD` / `UNLOAD <name>` 映射策略开 / 关。
- 「应用」分流（按钮回调在 `target.update` 内只取 SQL、分类并克隆上下文，副作用放 update 外——`open_query` 需 `&mut Window`，且避免在同一实体 update 闭包内重入）：
  - `Install`：先在 `ExtensionAbility::ALL` 按 `extension()` 匹配，命中则 `manager.update` 调 `install_ability(ability.extension(), false, cx)`；未命中（如 `avro` / `json` 等非 6 项）回错误 notice 引导走编辑器，不裸送 `INSTALL`。
  - `SetPolicy`：`manager.update` 调 `set_ability(name, allowed, cx)`；notice 明确「项目策略白名单 / 建连 auto-load ≠ 当前会话立即 LOAD」，停用也说明不卸载文件、不断开当前会话。
  - `OpenInEditor`：与「用 SQL 编辑器打开」共用出口 `open_sql_in_editor`（小 Popover 不执行任何 SQL，故非管理语句统一跳转，而不仅是 SELECT）。
- 编辑器跳转（**跨窗投递**）：`open_sql_in_editor(shared, main_window, sql, conn, target, app)` 先取网关，再经 `main_window.update(app, |_root, main_window, cx| gateway.open_query(sql, false, conn, main_window, cx))` 把调用投回**主窗口**执行（与 `view/workspace.rs::wire_project_home` 同一模式：编辑器内核 `EditorView::new` / `EditorResultHost::new` 与主窗 DockArea 的 `add_panel_view` / `select_panel` 都吃传入的 `&mut Window`，若把能力窗的 `Window` 直接传入会挂错宿主 / 面板不前置）。能力窗是独立窗口，其按钮回调里的 `window` 不用于网关调用；`main_window.update` 外层 `Err`（主窗已关闭）与内层 `Err`（`open_query` 业务失败）分别给中文 notice。`conn` 取 `Shared::selected_connection().map(|c| c.id)`，**取不到时传 `None`**（`open_query` 语义 = 未绑定只读文档）并在 notice 提示「未选中连接、文档只读」；网关未装配也有中文 notice。
- 反馈与 i18n：新增 8 条 notice 模板（`tr_fmt` 的 `{}` 顺序槽）+ 1 条顶部说明，删除两个「UI 原型」键；`zh.json` / `en.json` 各 1994 键、键集合与 `{}` 占位数量对齐。
- 验证：`cargo check -p rds-workbench` 零 warning / 零 error；`cargo test -p rds-workbench --lib engine_capabilities` 13 passed（含新增 `sql_entry_classifies_management_keywords` / `sql_entry_routes_other_sql_to_editor` / `extension_name_is_trimmed_of_quotes_and_space` 3 例）；`cargo test -p rds-shared --lib i18n` ok。跨窗投递修正后复检：`cargo check -p rds-workbench` 仍零 warning / error（`.rds/tmp/check-crosswindow.txt`），`engine_capabilities` 13 passed（`.rds/tmp/test-crosswindow.txt`）。真机点验（安装 / 策略 / 跳转后编辑器是否在**主窗**正确挂载并前置 / 未绑定只读 / 关窗重开）与提交待用户确认；当前工作树混有并行会话的 store / insight WIP，未做 `git add -A`。
- 待确认口径：`conn` 默认「当前选中连接，取不到则 `None` + 只读提示」是实现方采用的兜底（上文第 4 点的待决策项）；若产品上希望能力窗始终绑定分析引擎连接，再改连接来源。

### 16.16 关窗后再点「能力」卡死：`RefCell already borrowed`（2026-12-26，未提交修复）

**现象（用户后台 cmd 截图）**：关闭「能力扩展」窗口后再点状态栏 chip，主线程 panic：

```text
thread 'rds-app-main' panicked at crates/workbench/src/components/engine_capabilities.rs:129:15:
RefCell already borrowed
panic in a function that cannot unwind
```

随后在 cannot-unwind 边界 abort，表现为窗口 / 主界面「卡死」；其他同构独立窗口（密钥、加源）正常。截图列号 `15` 对应 `slot.borrow_mut()` 调用点（行号与当前 HEAD 差 3 行，是构建版本注释漂移，列一致）。

**根因（以代码 + 最小复现为准）**：`open()` 原写法把 `slot.borrow().clone()` 直接放在 `if let` scrutinee：

```rust
if let Some((handle, view)) = slot.borrow().clone() { // `Ref` 临时借用延长到整个 if 块
    // ...
    *slot.borrow_mut() = None;                       // 块内再可变借用 → panic
}
```

`if let` scrutinee 中 `borrow()` 产生的 `Ref` 临时值生命周期被延长到整个块；而窗口关闭时 slot **没有主动清理**（无 `Drop`、无 `App::on_window_closed`），关窗后再点时旧 `(handle, weak)` 仍在、视图已 drop，探活 `alive=false` 必走清理分支的 `borrow_mut()`，与仍存活的共享借用冲突。panic 落在点击事件的窗口过程边界，跨 FFI 不能 unwind → abort。

**框架侧排除**：gpui-fast 0.1.22（本地 registry 源码）`App::update_window_erased`（`app.rs:3552`）在同一次 `cx.update` 内取出窗口、执行回调并在 `trail` 中对 `removed` 窗口执行 `windows.remove` + 触发关闭回调 + drop 视图；窗口已删后 `AnyWindowHandle::update` 经 `update_window_id` 返回 `Err("window not found")`（`app.rs:2638`），**不 panic、不阻塞**。因此不是框架死锁，是应用层借用问题。

**修复**：先把槽位内容取成 owned 值再进 `if let`，与 `cred_manager.rs:42`、`add_source/window.rs:76` 的正确写法一致：

```rust
let existing = slot.borrow().clone();
if let Some((handle, view)) = existing {
    // ...
}
```

验证：最小 Rust 复现（`if let ... = cell.borrow().clone()` 内 `borrow_mut`）运行时 `panicked ... RefCell already borrowed`（exit 101），先 `let existing` 版本 exit 0；`cargo check -p rds-workbench` 增量 `Finished`、`EXIT=0`，该文件零告警。真机开关 / 连点复验待用户进行。

**遗留加固（本次未做，待点头）**：

1. 关窗时按 `WindowId` 主动清 slot（视图 `Drop` 或全局 `App::on_window_closed`；采用前确认 `SingleSubscriberSet::insert` 不会顶替他人订阅），不再只靠下次点击惰性探活；
2. 开窗加 opening 占位 / 防重入，避免快速连点或「开窗在途即关窗」时两个 `cx.open_window` 任务竞争写同一 slot（当前为双重 spawn：`open_window` 自身一个 Task，外层再 `spawn` 等 `open.await` 回写）。
