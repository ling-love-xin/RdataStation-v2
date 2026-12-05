# extism 1.41.0 升级报告（2026-12-06）

## 1. 结论

`extism 1.30.0 → 1.41.0` 完成。**零代码改动**：`crates/plugin/src/wasm/extism.rs` 使用的全部 Extism API 在 1.41 中签名未变。

wasmtime 底座随之从 **43.0.2 跳到 49.0.7**（跨 6 个大版本）。因为 extism 在 `crates/plugin` 里是 `optional = true`、由 `wasm` feature 启用，**默认构建图完全不受影响**——这一点由 `cargo check --workspace --all-targets` 全绿直接验证。

## 2. 版本事实

| 包 | 升级前 | 升级后 |
| --- | --- | --- |
| `extism` | 1.30.0 | **1.41.0** |
| `extism-convert` | 1.30.0 | 1.41.0 |
| `extism-convert-macros` | 1.30.0 | 1.41.0 |
| `extism-manifest` | 1.30.0 | 1.41.0 |
| `wasmtime`（及其 internal 包） | 43.0.2 | **49.0.7** |
| `wasmtime-wasi` / `wasmtime-wasi-io` | — | 新增 49.0.7 |
| `wasmparser` / `wasm-encoder` | 0.245.1 / 0.258.0 | 0.258.3 / 0.264.0 |
| `cbindgen`（extism build-dep） | 0.29.4 | 0.29.3（见 §5） |

索引入口只有一处：根 `Cargo.toml` `[workspace.dependencies]` 的 `extism = "1.41.0"`，`crates/plugin/Cargo.toml` 通过 `workspace = true` 继承，无第二处声明。

## 3. API 兼容性核查

`crates/plugin/src/wasm/extism.rs` 实际用到的符号，逐项核对（编译期已验证）：

| 用法 | 1.41 状态 |
| --- | --- |
| `use extism::{Function, Manifest, Plugin, UserData, ValType, Wasm}` | 全部仍在，路径未变 |
| `Function::new(name, [ValType::I64], [], UserData::new(()), closure)` | 签名未变 |
| `.with_namespace("extism:host/user")` | 未变 |
| `Manifest::new([Wasm::data(bytes)])` | 未变 |
| `manifest.with_config(iter)` | 未变 |
| `Plugin::new(&manifest, [host_fn], true /* with_wasi */)` | 未变 |
| `plugin.call(name, &[u8])` | 未变 |

结论：1.30 → 1.41 的 breaking change 集中在与 WASI 配置、HTTP host、并行调用等我们**没有使用**的表面。

## 4. Cargo.lock 置换

`cargo update -p extism --precise 1.41.0` 实测：

- **Updating 46 条**（extism 四件套 + wasmtime 全家族 + cranelift 全家族 + object / cpp_demangle / wat / wast / wiggle 等）
- **Adding 9 条**：`wasmtime-wasi`、`wasmtime-wasi-io`、`io-lifetimes 3.0.2`、`wasm-metadata`、`wit-component`、`wasm-encoder` 0.258.3 / 0.264.0、`wasmparser` 0.258.3 / 0.264.0
- **Removing 23 条**：`wasi-common 43`、`wasmtime-internal-winch`、`winch-codegen`、`cap-std` 家族（`cap-fs-ext` / `cap-rand` / `cap-time-ext` / `system-interface` / `fd-lock`）、`serde_yaml`、`unsafe-libyaml`、`im-rc`、`sized-chunks`、`bitmaps`、`rand_xoshiro`、`rustix 0.38`、`linux-raw-sys 0.4`、`mach2`、`unicode-xid` 等
- **Downgrading 1 条**：`cbindgen 0.29.4 → 0.29.3`

方向性读法（重要，避免误判）：

- wasmtime 49 **移除了 Winch 后端**（`wasmtime-internal-winch` / `winch-codegen`）——对我们是净减。
- `serde_yaml` / `unsafe-libyaml` 的移除意味着 wasmtime 配置层不再走 YAML 解析。
- `cap-std` 家族被 `wasmtime-wasi-io` 的 io-lifetimes 体系替代。
- wasmparser / wasm-encoder 出现两个版本（0.258.3 与 0.264.0），是 wasmtime 49 内部两代工具并存，属上游结构，不是我方重复声明。

## 5. `cbindgen 0.29.4 → 0.29.3` 的成因

不是回归，也不是我方声明：`extism 1.41.0` 把 `cbindgen` 作为 **build-dependency** 并精确要求 `=0.29.3`；1.30.0 的时代要求的是 0.29.4。

补充事实：`Cargo.lock` 里同时存在 `cbindgen 0.28.0`，其引入者是 `gpui-fast-apple` / `gpui-pre-apple`（macOS / iOS 的 build-dep），Windows 目标下不在图上（`cargo tree -i cbindgen` 在 host target 下报 `nothing to print`，加 `--target all` 才可见）。

因此：两个 `cbindgen` 版本分属不同平台 / 不同 build-dep 链，且都只在各自 feature 下参与，**不需要收敛**。

## 6. 验证记录

| 项 | 命令 | 结果 |
| --- | --- | --- |
| wasm 轨编译 | `cargo check -p rds-plugin --features wasm -j 2` | **exit 0**，2m38s，0 error / 0 warning |
| wasm 轨全目标（含测试代码） | `cargo check -p rds-plugin --features wasm --all-targets -j 2` | **exit 0**，32s，0 error |
| 默认构建全工作区 | `cargo check --workspace --all-targets -j 2` | **exit 0**，1m27s，0 error；4 条 warning 全部是既有环境项（incremental session lock os error 2、3 个测试 target 的既存 warning） |
| `rds-plugin` 测试（默认 feature） | `cargo test -p rds-plugin -j 2` | **399 passed / 0 failed / 1 ignored** |

注意：`-j 2` 是本机强制项（16GB 物理内存下默认并行度会让 Windows 提交内存耗尽，rustc 报 `0xc0000409`）。

## 7. 影响面与门控

- 默认构建（`cargo build/check/run`、发布流水线 `-p rds-app`）**不编译 extism / wasmtime**，与升级前一致。
- 需要 wasm 轨时：`cargo build -p rds-app --features rds-plugin/wasm`。
- CI 无 `--all-features`，因此 CI 不会因为这次升级多编译 wasmtime；wasm 轨的编译正确性由上面的 `--features wasm` 两级 check 保证。
- 二进制体积：extism + wasmtime 只在 wasm feature 下进入产物，默认包体不变。

## 8. 同步更新的文档与注释

| 文件 | 改动 |
| --- | --- |
| 根 `Cargo.toml` | `extism = "1.41.0"`；注释中「1.30 强绑定 wasmtime v43」改为「强绑定 wasmtime，无 wasmi/wasm3 后端」 |
| `crates/plugin/Cargo.toml` | 注释「extism 1.30 强绑定 wasmtime v43」→「extism 1.41 强绑定 wasmtime v49」 |
| `README.md` / `README.en.md` | 技术栈表按 `Cargo.lock` 实测整体校正：GPUI-kit 0.12.0、sqlglot-rust 0.11.4、tokio 1.54、notify 9、extism 1.41；删除已不存在的 `reqwest`、`sqlx`（内核侧）、`x509-parser`，驱动行改为「内核 4 条官方驱动 + sqlx 轨已剥离为 sidecar 插件」 |
| `docs/architecture/plugin/README.md` | Q10 中 `wasmtime v43` → `v49` |
| `docs/architecture/runtime/data-paths.md` | 「wasm（extism 1.30 → wasmtime）」→「extism 1.41 → wasmtime 49」；WASM 运行时行同步 |
| `docs/architecture/dependencies/gpui-kit-0.12.0-upgrade-report.md` | §13 遗留项 2 标记为已完成并指向本报告 |

## 9. 回滚

```powershell
# 回到 1.30.0
# 1) 根 Cargo.toml 的 extism 改回 "1.30.0"
cargo update -p extism --precise 1.30.0
cargo check -p rds-plugin --features wasm -j 2
```

wasmtime 43 ↔ 49 的差异全部封装在 extism 内部，我方代码零改动，回滚不需要改任何 `.rs`。

## 10. 遗留

- `extism-pdk`（插件侧、编到 wasm32 的那一端）不在本仓库；若将来写自己的 wasm 插件，PDK 版本需与宿主 1.41 配对后再做一次运行期冒烟。
- wasm 轨功能本身仍处「已冻结为可选性能轨」状态（`docs/architecture/plugin/README.md` Q10），本次升级不改变该口径。