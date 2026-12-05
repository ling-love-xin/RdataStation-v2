# 依赖重复收敛记录（2026-12-06）

承接 `gpui-single-engine-2026-12-06.md`。这里逐步把 Windows 构建树（`--target
x86_64-pc-windows-msvc -e normal,build`）里的多版本依赖收掉，逐项记「成因 / 结论 /
能不能消」。判定一律以 `cargo tree`（带 target 与 kind 过滤）为准，`Cargo.lock` 全平台
聚合条目不算数——lock 会包含当前目标根本编译不到的包。

## 1. `windows-sys`（已闭环，`8e9cce2e`）

运行时只有 0.61.2；构建期 0.59.0 由 `embed-resource 3.0.11` 与 `winreg 0.55` 带进来。
升级到 `embed-resource 3.0.12` / `winreg 0.56` 后消除。`--all-features` 下不回归。

## 2. `windows` 三版并存 —— 不成立

`cargo tree -i windows` 报 ambiguous，列出 0.57.0 / 0.61.3 / 0.62.2，看似严重。
逐版本查证后：

| 版本 | Windows 构建树 | 说明 |
|---|---|---|
| `0.57.0` | **nothing to print** | 只在 lock 里（非本目标链），不参与编译 |
| `0.61.3` | **nothing to print** | 同上 |
| `0.62.2` | PRESENT | 唯一实际使用：`accesskit_windows 0.34.0 ← gpui-fast-windows` |

`cargo tree -d` 也确实没列出 `windows` 重复——它按实际构建树算，不按 lock。
**结论：无需处理**，此前「windows 0.57 是问题」的提法作废。

## 3. `dirs` 6 / 7 并存（本轮处理）

**成因**：我们自己声明 `dirs = "7.0.0"`，而两个上游只接受 6：

| 依赖方 | 约束 | 链 |
|---|---|---|
| `shellexpand 3.1.2` | `>=4, <7` | ← `rust-embed-impl` ← `rust-embed` ← `gpui-kit-assets` |
| `jupyter-zmq-client 3.0.1` | `>=5, <7` | ← `rds-kernel` |

**关键事实**：`dirs 6.0.0` 与 `7.0.0` 的 `src/lib.rs` **逐行完全相同**（`Compare-Object`
零差异），依赖同为 `dirs-sys 0.5.0`——7.0.0 是纯重发布，不存在行为或 API 差异。我们只用到
`home_dir` / `data_dir` / `data_local_dir`，两版签名都是 `fn() -> Option<PathBuf>`。

**处理**：根 `Cargo.toml` 的 `dirs` 由 `7.0.0` 改为 `6.0.0`，零代码改动。

**结果**：
- Windows 构建树 `dirs` 只剩 `6.0.0`（`cargo tree -d` 不再列 dirs）
- lock 里 `dirs 7.0.0` 条目已移除
- 全量 `cargo check --workspace --all-targets` 通过

**未闭环（记录在案）**：lock 仍剩 `dirs 5.0.1`，来源是 `zed-font-kit 0.14.1-zed ←
gpui-fast-wgpu ← gpui-fast-linux`，即 **Linux 平台链**，Windows 目标下
`cargo tree -i dirs@5.0.1` 为 `nothing to print`。上游锁定，本仓无法干净消除；出 Linux
包时该目标仍会有 5 / 6 两版（无运行时冲突，仅多一份几百行的 crate）。

将来上游把 `shellexpand` / `jupyter-zmq-client` 的约束放宽到 7 时，可一并升回 7。

## 判定口径备忘

- `cargo tree -i <pkg>` 不带版本会 ambiguous，必须 `-i <pkg>@<ver>`
- ABSENT 要同时认 `nothing to print` 与 `did not match any packages`
- 判断「是否真的多版本并存」一律加 `--target <三元组> -e normal,build`；`Cargo.lock`
  里的同一条目可能是另一个平台的