# third_party —— 外部预编译产物

本目录只放**不进 git、由脚本可取**的外部二进制。

| 子目录 | 内容 | 取法 | 文档 |
| --- | --- | --- | --- |
| `duckdb/<版本>/` | DuckDB 预编译库（`duckdb.dll` / `duckdb.lib` / `duckdb.h`） | `tools/fetch-duckdb.sh` | `docs/architecture/dependencies/duckdb-linking.md` |
| `duckdb/v<版本>/<平台>/` | **运行时扩展**（`*.duckdb_extension`；DuckDB 自己在 `extension_directory` 下按 `v<版本>/<平台>/` 找） | 开发期从 `~/.duckdb/extensions/` 拷入，或让 `INSTALL` 写到这里 | 本文件 §扩展 |

约定：

1. **不要手改这里的文件**：内容由脚本从官方 release 取得，版本目录名即版本号；
2. **路径被构建配置引用**：`.cargo/config.toml` 的 `DUCKDB_LIB_DIR` 指向具体版本目录，
   换版本要同时改那一行（步骤见上述文档 §5）；
3. 新增其它预编译产物前先想清楚：能不能走 crates.io / 系统包？只有「构建期联网不可控 + 体积大 + 与 crate 版本强绑定」
   这三条同时成立时，才值得在这里开一个目录。

## 扩展（`v<版本>/<平台>/`）

**开发构建（debug）的 DuckDB 扩展目录就是本目录**：`paths::extensions_dir()` 在 debug 下
从可执行文件路径推出仓库根，返回 `<repo>/third_party/duckdb`；`cargo clean`、删 `.rds`
都不带走它，也不写用户家目录。发布构建仍用 `<RDS_HOME>/third_party/duckdb`
（随安装目录 / 数据根走），两种形态由 `paths::extensions_dir()` 一处决定。

- 目录布局是 `v<版本>/<平台>/<扩展名>.duckdb_extension`（DuckDB 自己追加，我们不包一层）；
- 当前开发机预置：`v2.0.1/windows_amd64/`（`mysql_scanner` / `postgres_scanner` / `sqlite_scanner`）；
- `autoinstall_known_extensions = false`（见 `crates/store/src/duckdb_config.rs`），所以**这里没有的扩展不会被静默下载**，
  缺了会在挂载时报"扩展不可用"——要补就按上一行布局放进来；
- 想临时指到别处：`RDS_EXTENSIONS_DIR=<绝对路径>`。
