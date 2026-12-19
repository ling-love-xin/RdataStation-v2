# DuckDB Secrets Manager 兼容性实测（2026-12-05）

> 目的：判断「我们的认证/凭据体系」能否与 DuckDB 2.0 的 secrets manager 融合。
> 方法：本地离线探针（自带假 Postgres / 假 MySQL 服务端），截获 `ATTACH` 时客户端实际发出的凭据。
> 探针：`crates/connection/tests/duckdb_secret_probe.rs`（6 个用例，均通过；逐个指定运行验证）。
> 复现：`cargo test -p rds-connection --test duckdb_secret_probe -- --nocapture --test-threads=1`

---

## 一、结论先行

| 问题 | 实测答案 |
|---|---|
| 本地这套 DLL 认不认 `CREATE SECRET ... IN connection` | **认**。`storage = connection`，`persistent = false` |
| 它是不是真的"按连接隔离" | **是**。同一实例下 A 建的密钥 B 看不见，B 还能建同名密钥不冲突 |
| 扫描器会不会**自动**从 Secret 取口令 | **不会**。mysql / postgres 都不自动匹配（按 host/port/scope 都不认） |
| 扫描器会不会在**显式 `SECRET`** 时取口令 | **会**，但两家形态不同（见下） |
| `PERSISTENT SECRET` 是不是明文 | **是**。文件里能直接读到口令原文（已在我们产品目录验证） |

**分驱动细节：**

| 驱动 | 隐式（自动匹配） | 显式 `SECRET <name>` | 备注 |
|---|---|---|---|
| mysql | ❌ 客户端握手时**不发口令**（0 B） | ✅ 生效，认证响应与"URL 带口令"逐字节一致 | `SECRET_NAME` 选项不存在：`Unrecognized option for MySQL attach: secret_name` |
| postgres | ❌ 要求明文口令时直接退出 | ⚠️ 只有 **conninfo 字符串**形式生效 | `postgres://` URI + `SECRET` 报 `invalid connection option "postgres://…?fallback_application_name"`（扩展自身 bug） |

**由此修正此前的判断**：早先"投影到 DuckDB secret 只有词汇价值、没有功能价值"**只说对了一半**。
自动匹配确实没有；但**显式引用是真生效的**，而且 `IN connection` 作用域正好对应我们"凭据只在本连接内有效"的边界。
结论从"不适合融合"改为：**可以融合，但形态必须锁死为「连接作用域 + ATTACH 时显式引用」，并且禁用 `PERSISTENT`。**

---

## 二、实测环境

- `SELECT version()` → **v2.0.1**（即 `Cargo.toml` 的 `duckdb = "=1.20001.0"`，DLL 也确为 2.0.1）
- 注意：`third_party/duckdb/2.0.1/duckdb.h:71-73` 的 `DUCKDB_API_VERSION_*` 仍写 `1 / 5 / 6`，与实际运行时不一致，属头文件陈旧，**不要用它判断版本**。
- 扩展：`mysql` / `postgres` 从本机缓存 `~/.duckdb/extensions/v2.0.1/windows_amd64/` **只读拷贝**到探针自己的目录后再 `LOAD`（`~/.duckdb` 只当来源，不写入），全程未联网。
- 全程不连真库：本机 `MySQL80`、`postgresql-x64-17/-18` 服务均处于 Stopped，且无可用口令；改用本进程内的假服务端。
- 隔离：`extension_directory` 与 `secret_directory` 都指向探针临时根（`<探针根>/extensions`、`<探针根>/secrets`），跑前跑后对 `~/.duckdb` 做全量快照比对，差异 0（见 §7.4）。

**假服务端怎么证明"口令从哪来"**

- Postgres：回 `AuthenticationCleartextPassword`，读客户端 `p` 消息里的明文口令 → 与 Secret 里的口令直接比对。
- MySQL：用**固定 20 字节盐**，读握手指包里的 20 字节认证响应 → 与"URL 里直接给同一口令"的对照组逐字节比对（同盐同口令 ⇒ 同响应，因此可判等）。
- 两个探针都带对照组（URL 里直接写口令），对照组必须截到口令，否则判探针失效——这条断言在代码里。

---

## 三、逐项结果

### 3.1 三种存储与 `storage` 值

| 写法 | `persistent` | `storage` | 落盘 |
|---|---|---|---|
| `CREATE SECRET` | false | `memory` | 否 |
| `CREATE SECRET ... IN connection` | false | `connection` | 否 |
| `CREATE PERSISTENT SECRET` | true | `local_file` | **是** |

`duckdb_secrets()` 本身会脱敏（`password=redacted`），但**磁盘上的文件不脱敏**。

### 3.2 持久化是明文（两条独立证据）

1. 探针内新建的密钥：`s_persist.duckdb_secret` 393 B，可打印字符占比 **0.415**，`windows()` 搜索能直接在字节流里命中口令原文。
2. 我们**真实产品目录** `C:\Users\sling\AppData\Roaming\RdataStation\system\secrets\` 已有 4 个文件，例如
   `g_real_pg.duckdb_secret`（782 B）提取可读串：
   `… key | value | password | postgresql | key | value | port | 5432 | key | value | user | postgres …`
   —— 口令字段的**值就是明文**。
   另有用户级残留 `~/.duckdb/stored_secrets/rds_probe_m1.duckdb_secret`（401 B）。

### 3.3 连接作用域确实隔离

同一 `duckdb_database` 句柄开两条连接（`ffi::duckdb_open` + `Connection::open_from_raw`）：

- A 建 `iso_a IN connection` → A 看得到（`storage=connection`），**B 看到的列表为空**；
- B 再建同名 `iso_a IN connection` → **成功**，不冲突。

### 3.4 自动匹配失败、显式引用成功（核心）

mysql 四组对照（认证响应字节数）：

| 组 | 认证响应 |
|---|---|
| 无 Secret、URL 无口令 | 0 B |
| **有 Secret、URL 无口令** | **0 B** ← 自动匹配没发生 |
| 无 Secret、URL 带口令（对照） | 20 B `74c824cf…` |
| 有 Secret + `(TYPE mysql, SECRET my_case)` | 20 B `74c824cf…` ← **与对照完全一致，Secret 被消费** |
| `IN connection` 作用域 + 显式 `SECRET` | 20 B `74c824cf…` ← **同样生效，且不落盘** |

postgres：显式 `SECRET` 在 URI 形式下报 `invalid connection option`，换成
`host=… port=… dbname=… user=…` 的 conninfo 形式后，假服务端截到 `Some("Zr7Qx-probe-2026")` —— 生效。

---

## 四、对我们现有代码的直接影响

### 4.1 现在这条路径"又危险又没用"

`crates/connection/src/secret.rs:131-148` `register()` 发的是：

```sql
CREATE OR REPLACE PERSISTENT SECRET <name> (... PASSWORD '<明文>' ...)
```

`:95-110` 还先 `SET secret_directory` 指到 `<RDS_HOME>/data/system/secrets`（`crates/store/src/persistence/global_paths.rs` 的 `get_secrets_dir()`）。

活动调用点 6 处：
`crates/connection_dialog/src/services/data_source_service.rs:927 / 958 / 1012 / 1061`、
`crates/connection_dialog/src/services/connection_service/runtime.rs:312 / 544`（经 `secret_integration.rs:258-302` 门控）。

问题叠加：

1. **落明文**，违反既定信息边界「认证信息只保存在全局数据库，项目只能引用」；
   我们的 vault 本来用 `auth_store::encrypt_auth_data`（`AES:` 前缀，三档密钥 machine / DPAPI / Argon2id）加密，这里等于把同一份口令又抄了一份明文到磁盘。
2. **没用**：实测扫描器不自动匹配 Secret，而这些注册出来的密钥**没有任何 `ATTACH` 显式引用它们**（`accel` 走的是 URL 内嵌凭据 + `scrub_credentials`）。
3. **"跨会话可用"是它唯一的卖点，而这个卖点我们用不上**：既然扫描器不自动匹配，跨会话留着也没人读；反而是"留得越久，明文躺得越久"。

### 4.2 一处需要纠正的旧口径

此前文档里写过"新实例看不到落盘密钥"。实测澄清：只要 `secret_directory` 与创建时**相同**，新实例重新 `SET` 后能读到（`crates/connection/src/secret.rs:299-331` 的 `test_persistent_secret_survives_reopen` 正是这么断言的，`storage == "local_file"`）。
探针里"新实例列表为空"是因为它指向了**另一个**临时目录，属预期行为，不能作为缺陷。
真正的代价不是"读不到"，而是**能读到——口令因此必须长期以明文躺在磁盘上**。

顺带：文档声称"持久化密钥在启动时自动加载"。在本机实测中，即便同目录也需要实例自己再 `SET secret_directory` 后才可见（与文档"自定义目录须在新实例重新设置"一致）。所以"自动加载"只在默认 `~/.duckdb/stored_secrets` 下成立，我们自定义目录的场景不适用。

---

## 五、建议改造（待批，未动手）

**A. 止血（1 处代码 + 1 次清理）**
- `register()` 由 `PERSISTENT` 改为 `... IN connection`（内存、随连接消亡），并下线 `SET secret_directory`；
- 清理存量：`%APPDATA%\RdataStation\system\secrets\*`（4 个，2026-09-13 旧布局残留）+ `~/.duckdb/stored_secrets/*`（1 个，`rds_probe_m1`，2026-11-26 探针残留）。

**B. 真正接入（若要用联邦加速的 Secret 通道）**
- 注册时机从「连接建立时」移到「ATTACH 挂载时」，生命周期跟连接走；
- mysql：`ATTACH 'mysql://user@host:port/db' AS x (TYPE mysql, READ_ONLY, SECRET s)` —— 一条即可；
- postgres：必须 conninfo 形式（URI 形式是扩展 bug），且 URL 里**不带口令**。

**C. 兜底**：直接删掉 secret 注册路径，凭据只走「URL 注入 + 错误文本脱敏」。功能上零损失（实测本来不生效），但少一套词汇。

倾向 **A 立即做，B 作为联邦加速的独立一刀**，C 不必要。

风险提示：A 会推翻 `crates/connection/src/secret.rs:299-331` 的 `test_persistent_secret_survives_reopen`（它断言的正是 `storage == "local_file"` 与跨会话保留），需要按新口径重写；同文件其余用例只依赖 `register()` 能否成功，改动后应仍通过。

---

## 六、未验证项（明确记账，不要当成已验证）

- **真库端到端**：本机 MySQL / Postgres 服务均 Stopped 且无口令，未做"真连一次"的对照；本报告的口令截获在协议层已经足够说明"发不发口令"，但"发出后能否登录成功"未验。
- **oracle 社区扩展 / sqlite scanner**：未测（本机无缓存扩展）。
- **`INSERT INTO … SELECT * FROM mysql_scan(...)` 表函数形态**是否也认 `SECRET`：未测，只测了 `ATTACH`。
- **postgres URI + SECRET 的 bug** 是否在更新的扩展版本里修掉：未测（当前用的是 v2.0.1 缓存）。

---

## 七、目录口径核查：全局信息是否真的只落在数据根

结论：**代码是这么写的，实现也对；但缺一条兜底设置，且现场有残留会让人误以为"写在了别处"。**

### 7.1 代码侧对照（以当前 `main` 为准）

| 项 | 落点 | 证据 |
| --- | --- | --- |
| 数据根 `RDS_HOME` | 开发构建 = 仓库 `.rds`；发布 = 安装目录 | `crates/paths/src/lib.rs:86-103`（`HomeOrigin::DevRepo`）、`:123` `home()` |
| 扩展目录 | `<RDS_HOME>/extensions` | `crates/paths/src/lib.rs:167`；连接上由 `crates/store/src/duckdb_config.rs:78` 下发 `SET extension_directory` |
| 密钥目录 | `<RDS_HOME>/data/system/secrets` | `crates/store/src/persistence/global_paths.rs:62-71`；`duckdb_config.rs:92-100` 下发 `SET secret_directory` |
| 扩展安装动作 | `INSTALL` 后落在 `paths::extensions_dir()` | `crates/engine/src/duckdb/extensions/mod.rs:131-142`（先 `LOAD`、缺文件才 `INSTALL`） |
| 溢写目录 | `<RDS_HOME>/temp` | `duckdb_config.rs:103-115` |

所以「扩展和 secrets 都进 `.rds`」这条约定，代码里是成立的——不是漏了。

### 7.2 现场三处偏差（这是"看起来没生效"的来源）

1. **`<RDS_HOME>/data/system/secrets` 目前是空的**，`<RDS_HOME>/extensions` 也是空的。
   说明本机**没有**在这套路径下走过一次真实注册/安装（或状态已被清空）。
2. **`%APPDATA%\RdataStation\system\secrets\` 有 4 个明文文件**（`g_real_pg` 等，782–792 B，时间戳 2026-09-13）。
   那是**旧布局**（当时数据根还在 APPDATA、且还没有 `data/system` 层级）留下的，当前代码不会往那儿写。
3. **`~/.duckdb/extensions/v2.0.1/`（mysql / postgres / sqlite scanner，2026-11-26）与 `~/.duckdb/stored_secrets/rds_probe_m1.duckdb_secret`（2026-11-26）存在**。
   按当前代码路径不该写在这里（见 7.1）；归因是推断的：要么是旧构建/探针（早于目录约定落地），要么是本机另有 DuckDB 工具在用。**未取证到具体进程**，不做断言。

### 7.3 缺的那一条：`home_directory` 没设

- 实测 `SELECT current_setting('home_directory')` 在本机返回**空字符串**，即未设置 → DuckDB 的一切"默认派生路径"（默认扩展目录、默认密钥目录、文件缓存等）都以 `%USERPROFILE%\.duckdb` 为根。
- 也就是说：**只要有一条连接没走 `configure_connection`，它就会落到 `~/.duckdb`**。目前靠"每处都记得显式设两个目录"来保证，属于约定而非强制。
- 实测 `SET home_directory = '<任意目录>'` **成功且立即生效**（探针 `probe_home_directory_setting`，`current_setting` 回读为所设路径）。
- 因此建议补一行 `SET home_directory = '<RDS_HOME>'` 进 `configure_connection`，把"漏网页"整体圈进数据根——这是**兜底**，不替代已有的两条显式设置。

### 7.4 扩展目录的真实分层（本轮实测修正，含一次自我纠错）

原始判断是"探针的 `LOAD` 是从 `~/.duckdb` 读扩展"。**这个判断错了**，实测把它推翻了：

- 现象：把 `home_directory` 与 `extension_directory` 都指向空目录后，`LOAD postgres` 依然成功（`Ok(())`）。
- 真相：它不是"从别处读到"，而是**自动联网装了一份**——`autoinstall_known_extensions` 默认 `true`，`LOAD` 找不到文件就自动 `INSTALL`。
- 证据：`duckdb_extensions()` 里 `postgres_scanner` 的 `install_path` 正是我们指定的那个目录：
  `<extension_directory>\v2.0.1\windows_amd64\postgres_scanner.duckdb_extension`（50.2 MB，4 秒内落地）。
- 对照：加上 `SET autoinstall_known_extensions = false` 后，同样的空目录立刻失败
  （`IO Error: Extension "...\<ext>\v2.0.1\windows_amd64\postgres_scanner.duckdb_extension" not found`）。
  这一次失败反过来证明：**`extension_directory` 确实完全主导查找与安装，没有偷偷回退到 `~/.duckdb`。**

由此得到两条可直接用于目录设计的硬事实：

1. **版本层和平台层是 DuckDB 自己追加的**：`<extension_directory>/<版本>/<平台>/<名>.duckdb_extension`（实测 `v2.0.1/windows_amd64`）。
2. 因此**我们自己不要再在路径里套一层版本**，否则会出现 `.../2.0.1/v2.0.1/windows_amd64/` 的双层版本。

探针本身的处置：`<探针根>/extensions` 与 `<探针根>/secrets` 都隔离在临时根下；跑前跑后对 `~/.duckdb` 做全量快照比对（52 个文件，含大小与 mtime），**差异 0**。本轮实验下载的 ~290 MB 临时扩展已清理。

### 7.5 目录布局：三种候选（**已拍板 → 采用 B，已实施**）

| 方案 | `extension_directory` 取值 | 实际落点 | 评价 |
|---|---|---|---|
| A 现状（旧） | `<RDS_HOME>/extensions` | `.rds/extensions/v2.0.1/windows_amd64/` | 零改动；名字不体现"第三方产物" |
| **B 归拢（已采用）** | `<RDS_HOME>/third_party/duckdb` | `.rds/third_party/duckdb/v2.0.1/windows_amd64/` | 与仓库 `third_party/duckdb/<版本>/`（dll/h/lib）同构；一处可整体清理/预置；**不要**自己再加版本层 |
| C 原样提案 | `<RDS_HOME>/third_party/duckdb/2.0.1` | `.../2.0.1/v2.0.1/windows_amd64/` | 版本双层冗余，升级时还得改路径常量，未采用 |

落地改动（本分支 `feat/duckdb-dir-layout`）：

- `crates/paths/src/lib.rs`：`extensions_dir()` → `<RDS_HOME>/third_party/duckdb`；`NEW_LAYOUT_DIRS` 增 `third_party`（9 项）。
- `crates/store/src/duckdb_config.rs`：`configure_connection` 增 `SET home_directory = '<RDS_HOME>'`，并新增断言
  `configure_pins_every_duckdb_path_under_the_data_root`（从连接**回读** `home_directory` / `extension_directory` / `temp_directory` 三个落点）。
- `crates/engine/src/duckdb/manager.rs`：扩展目录断言跟随新路径。
- 文档口径：`docs/architecture/plugin/plugin-architecture.md` §7/§7.1、`docs/architecture/runtime/data-paths.md` §2/§8.2、`docs/architecture/editor/editor-prototype-design.md`。

**遗留（未做，明确记账）**：升级到本版后，旧 `<RDS_HOME>/extensions` 若已有内容（`*.duckdb_extension`，单个 45–52 MB），
不会自动搬到新目录，会成为孤儿目录。处理方式二选一：下次用到时按需重新 `INSTALL`（联网一次），或由你确认后手工删除旧目录。
未加自动搬迁是有意的——搬迁 150 MB 二进制属于"一次性删文件"动作，不放进启动路径。

**以下三样不跟着进 `third_party/duckdb`：**

- **secrets**：凭据投影，版本无关。按版本分目录会导致"升级一次，凭据凭空消失"，也与「认证信息只存在全局库」的边界不符 —— 留在 `<RDS_HOME>/data/system/secrets`。
- **溢写临时文件**：留在 `<RDS_HOME>/tmp`（体积大、可随时丢弃）。
- **dll 本体**：随包只读资源，跟着安装包走，不写进数据根。

### 7.6 处置状态

| 项 | 状态 |
|---|---|
| **D1** `SET home_directory = '<RDS_HOME>'` | ✅ 已实施（本分支，`crates/store/src/duckdb_config.rs`） |
| **D2** 落点回归断言 | ✅ 已实施（`configure_pins_every_duckdb_path_under_the_data_root`，从连接回读三个目录）。CI 级"`~/.duckdb` 无新增"比对**未做**（现为手工快照法） |
| **D3** 存量明文清理 | ✅ 已执行（2026-12-05，永久删除不进回收站）：`%APPDATA%\RdataStation\system\secrets\` 的 `g_debug_pg`(783 B)、`gp_real_pg_20260912`(792 B)、`g_real_pg`(782 B)、`p_real_pg`(782 B)，以及 `~/.duckdb\stored_secrets\rds_probe_m1.duckdb_secret`(401 B)。删除前已核对：该 `%APPDATA%` 树是**旧布局**（缺 `data` 层，最新内容停在 2026-11-10），当前代码的 Secret 目录是 `<RDS_HOME>/data/system/secrets`，不会读它 |
| **D4** 方案 B 落地（扩展目录 + `NEW_LAYOUT_DIRS`） | ✅ 已实施（`crates/paths/src/lib.rs`、`crates/engine/src/duckdb/manager.rs` 断言、三份文档口径） |
| 旧 `<RDS_HOME>/extensions` 孤儿目录 | ⬜ 未搬迁（有意为之，见 §7.5 遗留） |
| **D5** 旧布局残留整树清理 | ✅ 已执行（2026-12-05）：删除 `%APPDATA%\RdataStation`（17 文件 / 3.4 MB）与 `%LOCALAPPDATA%\RdataStation`（`encryption-salt`、`machine-id`）。前置核对：`.migrated-from-legacy` 标记在位且逐项列出搬运记录（`migrate.rs` 规则即「复制不移动，确认无误后用户自行删除」）；密钥两份在 `.rds/data/` 仍在，旧库密文可解。**备份** `.rds/tmp/legacy-appdata-2026-12-05.zip`（0.12 MB）+ 连接清单 `.rds/tmp/legacy-appdata-connections-2026-12-05.md`。注意：旧库的 4 条真实连接（`G_real_mysql`/`G_real_pg`/`G_real_sqlite`/`G_real_duckdb`）从未并入当前 `global.db`，只存在于该备份里 |

---

## 附录：2026-12-19 复测（加源 v4 决策用）

复现：`cargo test -p rds-connection --test duckdb_secret_probe -- --nocapture --test-threads=1`
（6 例全过，45.8s，离线假服务端）

这次只为回答一个问题：**「库源凭据持久化 = 写 `PERSISTENT SECRET` + 无口令 ATTACH」这个方案成不成立？**

**不成立。** 证据：

| 场景 | 观察 |
|---|---|
| MySQL：无 Secret、URL 无口令 | `stub-rejected`，认证响应 0 B（客户端根本不发口令） |
| MySQL：有 Secret、URL 无口令 | 同上——**与"有 Secret"没有差别** |
| MySQL：无 Secret、URL 带口令（对照） | 假服务端截获到 `Zr7Qx-probe-2026`，响应非 0 B |
| MySQL：显式 `SECRET` 选项 | 仍是 `stub-rejected`（本机这套扩展不吃） |
| MySQL：`IN connection` 作用域 + 显式 `SECRET` | 同上 |
| PostgreSQL：Secret 有无 | 两种都 `截获口令 None` / `Some` 只在 URL 带口令时出现 |

即：**两个扫描器都不会在 `ATTACH` 时从 Secret 取口令**，口令必须出现在 URL / conninfo 里。
`PERSISTENT SECRET` 另外还有一条已记录的事实：落盘是**明文**（§ 一）。

**对加源 v4 的影响**：`docs/architecture/layout/add-source-spec.md` 里「凭据单独勾 `PERSISTENT`
或不勾，不勾就重开提示重填」这一句，前半截在当前 DuckDB 上做不到。可选出路只有三条，
都需要产品口径，不擅自定：

1. **只做"不落盘"**：口令只活在本次会话的 `ATTACH` 串里，重开项目探测失败 → 提示重填（现状口径）；
2. **落登记表**：口令进 `analysis_sources`（项目库），用现有库加密能力，风险面从 DuckDB 转到我们自己；
3. **OS 钥匙串**：Windows Credential Manager 存口令，`ATTACH` 时取出拼串；跨平台要各写一套。
