# RDS beta 0.2.21

> 相对 `RDS-beta-0.2.20` 的 28 个提交。
> 主线一件事：**「加源」从三档拼装收成「一行 = 一条 ATTACH 原文，一份凭据 = 一条临时 secret」**。
> 登记表答「挂什么」（别名 / 接入类型 / AS 前 / AS 后 / 归属凭据），凭据表答「拿什么挂」，旧 `analysis_sources` 整条通路退役。

## 加源：两个页签取代六步向导

- 「加源」窗口的默认页从向导换成 **「登记表 / 凭据」两页签**。登记行上的别名、接入类型、AS 前原文、AS 后选项、归属凭据都能就地改，挂载 / 卸载 / 停用 / 删除也都在行上，不再一页一页往下点。
- 六步向导没有删，但降级成**文件源入口**：文件源要扫目录、看 schema、写 DDL，那一套多步流程仍然合适；数据库源的登记就是一张表单。
- 接入类型只有五种：`duckdb` / `sqlite` / `postgres` / `mysql` / `oracle`，另有一个「连接 / 库文件」的 `conn_kind` 区分它取连接串还是取本地路径。
- 别名闸口：保留字（`order` / `temp` 一类）、撞内置名、撞已有别名，保存前就拦下，不会等到 `ATTACH` 报错。
- ATTACH 参数权重定死成四层：**AS 后选项 > AS 前连接串 > SECRET > 内置默认**。`TYPE` 与 `SECRET` 由接入类型和所属凭据派生，不允许在 AS 后重复写一遍——避免两处真相。

## 凭据：一张表，一条临时 secret

- 新增**凭据页**，13 类密钥共用一张表：postgres / mysql / oracle 一类走库登录，s3 / r2 / gcs / azure / http / huggingface 一类走云与远端。按类型只出必填键，口令一类显示 `***`，云类不写 `SCOPE` 就存不了。
- **口令只有一处密文**（`analysis_credentials.keys_enc`），不再往 DuckDB 写持久 secret：进程启动即 `SET allow_persistent_secrets = false`，用时由应用层解密、拼 `CREATE OR REPLACE TEMPORARY SECRET`；卸载时 `DETACH` + `DROP SECRET`，关掉引擎随内存消失。
- **云凭据不做引用关系**：不进登记表、不被任何行引用，会话里存在就按 `SCOPE` 命中。加一条 S3 凭据后，文件源直接读 `s3://` 路径即可，不用重挂任何行，也不用给文件源加 `cred_id`。
- 改了某条凭据，引用它的行会自己标「需重挂」；删一条被引用的数据库凭据会被拒，并说明被几个源引用。
- 允许多行引用同一条凭据；也允许完全不用凭据，直接 `ATTACH`——凭据是可选件，不是必经环节。

## 连接与分析源打通

- 连接信息表加「加速档」标识（`connections.analysis_alias`）：连接一旦写入分析源这一列就有值，面板与编辑器通道据此认「已写入」。
- 内置连接与手工加源**同一套规则**：AS 前就是连接串（host / port / 用户 / 库名），alias 默认取连接 id，没有为「内置」另立字段。SSH 之类的网络配置不在这张表里处理，能否挂载由当场挂载验证。
- 进项目时按登记表逐行重放：每行独立成败，失败只写自己那行的 `last_error`，不挡进项目；重开项目不再出现重复 secret、重复 ATTACH。

## 退役

- `analysis_sources` 旧表**物理退役**：迁移 052 先改名为 `analysis_legacy_sources`（不能直接删——`secret_enc` 是历史补建的密文列，迁移先于导入跑，直接删会让从 047 之前一步升上来的项目丢口令），旧密文逐行搬到新两表，搬完即 `DROP`。
- `mount_kind` 与 `AnalysisMountKind` 整条通路删除；`analysis_sources.rs` 改写成登记表投影（`analysis_attach_sources ⟕ connections`），调用点全部改判「登记表里有没有这一行」。
- 文件源补 `enabled`；云根缺凭据时错误文案点名缺哪个协议，不再静默失败。

## 本版验证

- `cargo check --workspace --all-targets`：通过，无错误。
- 全量测试：`rds-store` 247 项、`rds-engine` 532 项、`rds-workbench --lib` 354 项、`rds-app` 111 项（lib）与全部集成用例，全绿。
- 迁移重放用例覆盖「051 之前形状的旧库 → 047–052 全跑 → 旧名消失、搬家表存在」，重启探针走新的登记表写入路径。

## 待验收（发布前必须真机过一遍）

1. 新增 Postgres 行 → 自动挂载，`duckdb_databases` 出现该 alias；
2. 新增 duckdb 文件库（无凭据）→ 直接可查；
3. 新增 S3 凭据 → 不重挂任何行，文件源读 `s3://` 即通；
4. 删被引用的数据库凭据 → 被拒并说明被几个源引用；
5. 删云凭据 → 后续云路径读取报「缺云凭据」；
6. 别名填 `order` / `temp` → 保存被拦；
7. 关掉 `enabled` → 重启后不挂载、面板不出该节点；
8. 改数据库凭据 → 该行标「需重挂」，重挂后生效。

## 已知问题

- beta 只出 Windows 包；Linux / macOS 需要等定版标签。
- 未签名、未公证：Windows SmartScreen 会拦一次。
- `iceberg` / `ducklake` / `quack` 三类密钥先只校验非空，必填项随后续版本收紧。
- 两条云凭据 `SCOPE` 重叠（同一桶两套密钥）时按 DuckDB 自身选取规则生效，我们只在保存时提示重叠，不做仲裁。
- `DETACH` / `DROP SECRET IF EXISTS` 尚未在真库上逐条验证，验收第 1、8 条会覆盖到。

**完整对比**：https://github.com/ling-love-xin/RdataStation-v2/compare/RDS-beta-0.2.20...RDS-beta-0.2.21
