# 项目级凭据钥匙（Project-Scoped Vault）

状态：已批准方向（2026-12-26），分刀实施中
决策：**A 方案——每个项目一把自包含随机钥匙，不做主密码封装**

## 1. 背景与问题

0.2.21 release 包打开旧项目时，连接全部报解密失败，且界面无持久提示，只能从命令行/日志看到。

根因（已核实，非推测）：

- 应用层密文（连接口令、认证档案、网络配置、分析凭据）统一由 `shared::crypto` 加解密，
  密钥派生自**数据根** `<RDS_HOME>/data/encryption-salt` + `machine-id`
  （另有 `os` / `master` 两档，见 `shared/src/vault_source.rs`）。
- release 构建的数据根是 **exe 所在目录**（`paths/src/lib.rs` 的 `HomeOrigin::ExecutableDir`），
  与开发期 `cargo run` 使用的仓库 `.rds/`（`DevRepo` / `RDS_HOME`）是两套盐。
- 项目目录（`.RSmeta/project.db`）里只有**密文**，没有解密钥匙；换包目录、换 `RDS_HOME`、
  换机只拷项目，都会得到：
  - 盐缺失：`无法解密连接密码：当前数据根缺少可用的 .../encryption-salt`；
  - 盐存在但不匹配：`Decryption failed with all available keys (machine/os/master/legacy)`。
- 失败出口是 `Shared::say()` 的状态栏一次性回执（`workbench/src/panels/shared.rs`），
  不进通知中心；启动自动重放时多条错误互相覆盖。成功连接反而写了 `notification_history.json`，
  成败通道不对称。

## 2. 目标 / 非目标

### 目标

1. **项目自包含**：项目库内的凭据用项目自己的钥匙加解密；拷贝/备份/同步整个项目目录后，
   在另一数据根或另一台机器上（同一项目目录）仍可解密，不再依赖安装目录的盐。
2. **分析引擎同域**：`analysis_credentials`、`attach_sources`、网络/认证档案等项目域密文
   使用同一把项目钥匙；DuckDB 原生 secret 目录继续随项目走。
3. **失败可见、可处置**：解密/连接/ATTACH/扩展加载失败进入持久通知中心，并提供
   「重新输入密码」「从旧数据根导入钥匙」动作；打开项目时做一次可解性预检并汇总。
4. **存量可迁移**：旧全局钥匙加密的条目在打开项目后能懒迁移到项目钥匙；确实解不开的条目
   不阻塞打开项目，标记为需重新输入。

### 非目标（本期不做）

- 不做项目主密码 / Argon2id 封装 / 多人协作密钥协商（用户明确选 A，不引入口令）。
- 不改变全局连接（不属于任何项目的 `global.db` 行）的全局钥匙体系。
- 不做密钥托管、云同步、HSM/DPAPI 绑定；不加密项目库文件本身（SQLCipher 不在本期）。
- 不处理 DuckDB 扩展二进制加载失败（`*_scanner.duckdb_extension` IO Error）——那是独立的
  打包/杀软/下载完整性问题，仅在通知口径上与凭据失败分开呈现。

## 3. 威胁模型（A 方案的明确取舍）

项目钥匙文件与 `project.db` 同处 `.RSmeta/`，因此：

- 能读到完整项目目录的人（本机其他用户、磁盘泄露、网盘/备份外泄、拷贝给他人）
  **可以解密全部项目凭据**。这与「把密码保存在项目内」的 DBeaver 类工具同档，
  比「盐留在本机安装目录、只拷项目」的可移植性好，但不提升目录泄露下的保密性。
- `.RSmeta/` 是点号开头的机器私有目录（资源管理器默认隐藏），但**不是安全边界**；
  不得在文档、导出包、日志、诊断压缩包里遗漏说明：分享项目时若不希望凭据可被还原，
  应先移除 `.RSmeta/secrets/project.key` 与库内密文（或不分享 `.RSmeta/`）。
- 日志、错误、通知、导出仍遵守既有约束：只允许出现连接名 / `display_name` / `secret_type`，
  不得出现明文密码、连接串口令、钥匙字节。

## 4. 密钥布局

```text
<项目根>/.RSmeta/
├── project.db
├── analytics.duckdb
└── secrets/
    ├── project.key                 # 新增：项目 DEK，32 字节裸随机
    ├── engine/                     # 既有：DuckDB 引擎 secret_directory
    └── connections/<conn_id>/      # 既有：DuckDB 用户连接 secret_directory
```

- 文件名常量 `PROJECT_KEY_FILE = "project.key"`，路径由
  `ProjectPaths::project_key()` 唯一给出（`paths/src/project.rs`），其他 crate 不得手写。
- 内容：`rand::SysRng` 生成的 32 字节，与现有 `encryption-salt` 的裸字节形态一致；
  不存 JSON 头、不存版本派生参数（DEK 本身即 AES-256 密钥）。若未来需要算法升级，
  另起 `project.key.v2` 并在本文件补版本协商，不在裸文件里塞格式。
- 文件写入用「不存在才创建」（`create_new`）+ 同目录临时文件原子 rename，避免并发/半截写。
  项目已有 `project.lock` 单实例锁，跨进程并发不是主要威胁，但创建原语仍需幂等安全。

### 读写分离（沿用盐文件的教训）

- `read_project_key(root) -> Result<Option<[u8;32]>, CoreError>`
  - `Ok(None)`：文件不存在（**不生成、不落盘**）；
  - `Ok(Some(k))`：长度恰为 32；
  - `Err`：文件存在但不可读 / 长度非法（可能是损坏或被截断）。
- `ensure_project_key(root) -> Result<[u8;32], CoreError>`（仅加密/迁移落库路径调用）
  - 不存在 → 生成并原子落盘；
  - 合法 → 返回；
  - 损坏 → **直接报错，绝不覆盖**（覆盖会把「还能从备份恢复的钥匙」变成永久不可解）。

## 5. Scope 边界：哪些密文用哪把钥匙

| 域 | 存储（现状） | 钥匙 |
|---|---|---|
| 项目连接口令 | 项目库 `connections`（`store/.../project_connection_store.rs`；口令可能内嵌 URL，见 `connection/src/url.rs`） | 项目 DEK |
| 项目认证档案 | 项目库 `auth_configs.auth_data`（`auth_store.rs`） | 项目 DEK |
| 项目网络/代理等档案 | 项目库 `network_configs.config`、`net_resources.props`（`vault_switch.rs` 已列） | 项目 DEK |
| 分析引擎凭据 | 项目库 `analysis_credentials.keys_enc`（`credentials.rs`） | 项目 DEK |
| ATTACH / 联邦源密文 | 项目库 `analysis_attach_sources` 等（`attach_sources.rs`，第 3 刀核实实际密文列） | 项目 DEK |
| DuckDB 原生 secret | `.RSmeta/secrets/{engine,connections}/`（DuckDB 自管文件） | 不做应用层二次加密 |
| 全局连接/档案 | `<RDS_HOME>/data/system/global.db`（`global_db.rs`、`connection_store.rs`） | 现有全局钥（machine/os/master/legacy） |
| 无项目上下文的调用 | 启动页、全局网络配置、示例库写入前 | 现有全局钥 |

判定原则：**解密函数必须能拿到显式的钥匙集合或 `project_root`**；不再允许项目域解密在
无 root 时隐式回落到全局盐并把它当成「唯一正确钥匙」。全局域与项目域的函数签名分开，
避免一个 `decrypt_password(&str)` 在错误的库上静默用错钥。

> 待第 2/3 刀以代码核实并回填：`connections` 表口令列的确切位置（独立密码列还是 URL 内）、
> `analysis_attach_sources` 是否存密文、SSH 私钥口令（`connection/src/connector/ssh.rs`）
> 与网络两层档案（`network_two_layer.rs`）的归属库。本文不把未核实的列名当成事实。

## 6. 解密钥集与懒迁移

### 6.1 钥集

项目域解密时按以下顺序尝试（命中即返回）：

1. 项目 DEK（若存在且合法）；
2. 全局当前钥与历史兼容钥：`vault_source::candidates()`（machine/os/master）
   + 旧固定盐派生钥（`crypto` 内 legacy）。

全局域解密维持现状（不含项目 DEK）。

`shared` 提供纯钥集组装与显式钥加解密，便于单测：

- `project_vault::decryption_keys(root) -> Vec<[u8;32]>`（只读，不生成项目钥）；
- `crypto::decrypt_password_with_keys(keys, enc)`（已存在）；
- `crypto::encrypt_password_with_key(key, plain)`（已存在）。

### 6.2 懒重加密（读一条，迁一条）

不做启动期全库批量迁移（避免开项目卡顿、在旧钥不全时产生半迁移状态）。

当一条项目密文：

- 被某个**非项目 DEK** 的旧钥成功解开，且
- 当前项目 DEK 可用（必要时由本次「保存/连接/迁移」显式 `ensure`），

则由对应 store 在同一事务/同一更新路径上用项目 DEK 重新加密并写回该行。
解密与落库更新必须在各 store 内完成；`shared` 不依赖 rusqlite、不直接改业务表。

已有批量重加密实现 `store/src/persistence/vault_switch.rs`
（`reencrypt_project_with_keys` / `reencrypt_table`，覆盖 `auth_configs`、
`network_configs`、`net_resources`）可作为：

- 显式「迁移本项目全部凭据」动作的编排基础；
- 但需补齐 `connections` 口令列与 `analysis_credentials.keys_enc`（及第 3 刀核实的其他表），
  并把「未知旧钥」从整批失败改为**逐行报告失败 id**（懒迁移路径不能因一条坏数据拖垮全部）。

### 6.3 解不开的条目

项目 DEK 与全部旧钥都失败时：

- 不阻塞打开项目、不阻塞其他连接；
- 该连接/凭据进入「需重新输入密码」状态（UI 与通知按 conn/cred 聚合）；
- 错误文案不得再把全局盐路径（`...\dist\...\data\encryption-salt`）当成唯一解释——
  项目域应提示：项目钥匙缺失/不匹配、可尝试「从旧数据根导入钥匙」或直接重新输入密码。

## 7. 从旧数据根导入钥匙

针对「换 release 目录 / 换 `RDS_HOME`」但旧 `<OLD_RDS_HOME>/data` 仍在的场景：

- 提供显式动作：选择旧数据根（其 `data/encryption-salt`、`machine-id`，必要时
  `vault-os-key` / `vault-master-key`）。
- 导入只把旧钥作为**迁移解密钥**加入本次/本项目的迁移钥集，**不覆盖**目标项目的
  `project.key`，也不把旧盐拷进项目目录（项目终态只认项目 DEK）。
- 若旧档是 `master` 且未解锁，需要用户输入旧主密码后在内存派生；不持久化旧 KEK/口令。
- 导入后对可解条目执行 §6.2 的（批量或懒）重加密；不可解条目进入重输清单。

## 8. 分析引擎边界

- `analysis_credentials.keys_enc` 是应用层 AES-GCM 密文，纳入项目 DEK。
- DuckDB 连接/引擎的 `secret_directory`（`.RSmeta/secrets/engine`、
  `.RSmeta/secrets/connections/<id>`）存放 DuckDB 自身 secret 文件，由 DuckDB 管理，
  保持目录隔离（引擎目录与连接目录不能混层，DuckDB 会自动加载目录下直接存放的 secret）。
- 引擎 ATTACH / 联邦重放失败（如 `postgres_scanner` 扩展 IO 错误）属于运行时/扩展问题，
  通知中与「凭据解密失败」分类展示，不混为一个「解密报错」。

## 9. 通知与打开项目预检

- 凭据/连接类失败不再只走 `Shared::say()` 状态栏瞬时回执：
  - 进入既有持久通知中心（`notification_history.json` 同一通道；成功连接已在发，
    失败补齐对称通道），级别为 Error/Warning，按 `conn_id`/`cred_id` 聚合去重；
  - 通知动作：`重新输入密码`（打开对应连接/凭据编辑）、`从旧数据根导入钥匙`、
    （引擎类）`查看扩展/日志`。
- 打开项目后执行一次**只读可解性预检**（不生成钥匙、不写库）：
  - 扫描项目内密文条目，用 §6.1 钥集试解（或先只判断「项目钥匙是否存在 + 是否有
    非项目格式密文」，避免开项目即跑大量 Argon2/解密）；
  - 产出汇总：可懒迁移 N 条、需重输 M 条、缺项目钥匙但存在旧全局钥 K 条；
  - 以通知中心汇总项或非阻断对话框呈现，提供「立即迁移 / 导入旧钥匙 / 稍后逐条处理」。
- 具体 GPUI 组件（Dialog/Notification/List）在第 4 刀按 `gpui-kit-dev`（0.13.0）规范与
  `rds-ui-spec` 尺寸常量实现，禁止手搓已有组件；本稿不预先钉死视觉。

## 10. 分刀与验收

1. **KeyRing 基础**：`ProjectPaths::project_key()`；`shared::project_vault`
   （只读/确保/钥集组装）；显式钥加解密复用；纯函数单测。
   - 验收：缺钥只读不建文件；损坏钥不被覆盖；项目钥往返；旧钥密文在组合钥集可解；
     钥集去重与顺序确定。`rds-paths`、`rds-shared` 全测绿。
2. **连接 / 认证 / 网络**：项目域按 root 取钥，懒重加密；全局域不变；失败条目标记。
   - 验收：项目库连接在「无全局盐的新数据根」下用项目钥可解；旧全局密文首次读取后
     落库变为项目钥密文；全局连接测试不被项目钥污染。
3. **分析引擎凭据**：`analysis_credentials`、`attach_sources` 等接入；补齐
   `vault_switch` 未覆盖的项目密文表；引擎 secret 目录行为不变。
4. **通知与预检**：持久错误通知 + 动作；打开项目预检汇总；导入旧数据根钥匙入口。
   - 验收：断网/错密码/缺钥三类失败在通知中心可见且可行动；不再只能翻日志。

每刀独立提交、独立过 `cargo check/test`（`-j 1`，日志落 `.rds/tmp/`），不 `git add -A`。

## 11. 兼容性

- 旧项目首次被新版本打开时不主动破坏：没有 `project.key` 时仍可用全局钥读，
  只有在「需要用项目钥加密（保存/迁移）」时才生成钥匙。
- 一旦某条目懒迁移为项目钥密文，旧版本程序将无法解密该条目（旧版不认 `project.key`）；
  本期不提供回写全局钥的降级开关（与「彻底抛弃旧版本兼容包袱」的既定口径一致），
  但在发布说明中写明：迁移后的项目建议不要回退到 0.2.21 之前版本。
- 全局库 `global.db` 不迁移到项目钥；同一台机器上的无项目连接行为不变。
