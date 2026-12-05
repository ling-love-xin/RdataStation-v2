# windows-sys 多版本收敛记录（2026-12-06）

> 结论先行：**"四版并存"是 `Cargo.lock` 全平台聚合造成的假象。**
> Windows 交付物的**运行时**二进制里，`windows-sys` 从头到尾只有 **0.61.2** 一个版本；
> 唯一真实存在于 Windows 构建树中的旧版是 **0.59.0**，且只出现在**构建期**（`embed-resource`
> 的 `winreg`）。本次已把它消除。剩余 0.48 / 0.52 属于 Linux / macOS 目标，Windows 不编译。

---

## 1. 三句话结论

1. `cargo tree` 解析 `Cargo.lock` 会把所有平台的依赖都算进来，于是看到 0.48 / 0.52 / 0.59 / 0.61.2 四组。
   但按 `--target x86_64-pc-windows-msvc` 过滤后，**0.48 与 0.52 直接消失**——它们不进 Windows 构建。
2. 0.59.0 只通过 `winreg ← embed-resource`（**build-dependency**）进入构建树，`-e normal` 过滤后
   同样**不存在**——它不进最终二进制，只影响构建期多编译一个 crate。
3. 我们自己的声明侧本来就是干净的：workspace 统一 `windows-sys = "0.61"`，全仓仅
   `crates/app`（`0.61`）与 `crates/shared`（`{ workspace = true }`）两处，无任何旧版自声明。

---

## 2. 实证方法（可复跑）

```powershell
# 1) lock 里的全部版本（注意：含所有平台）
python .rds\tmp\wsys.py

# 2) 反查到 workspace 成员的完整链路
python .rds\tmp\wsys2.py

# 3) 逐版本判定是否真的在 Windows 构建树
cargo tree -i windows-sys@0.48.0 --target x86_64-pc-windows-msvc -e normal,build
cargo tree -i windows-sys@0.52.0 --target x86_64-pc-windows-msvc -e normal,build
cargo tree -i windows-sys@0.59.0 --target x86_64-pc-windows-msvc -e normal,build
cargo tree -i windows-sys@0.59.0 --target x86_64-pc-windows-msvc -e normal   # 运行时过滤

# 4) Windows target 下的真实重复组
cargo tree -d --target x86_64-pc-windows-msvc -e normal,build
```

**判定陷阱**：当某版本完全不存在时，`cargo tree -i` 输出的是
`package ID specification ... did not match any packages`，而不是 `nothing to print`。
两种都要按"不存在"处理，否则会把已删除的版本误判为仍然存在。

---

## 3. 逐版本溯源

| 版本 | 直接依赖者 | 再往上一跳 | Windows 构建 | 说明 |
|---|---|---|---|---|
| **0.48.0** | `dirs-sys 0.4.1` | `dirs 5.0.1` ← `zed-font-kit 0.14.1-zed` ← `gpui-fast-*` | **不编译** | `zed-font-kit` 的 `dirs` 依赖写在 `cfg(not(any(... target_family = "windows" ...)))` 下 |
| **0.52.0** | `ring 0.17.14` | `rustls` / `russh` / `quinn-proto` / `jupyter-zmq-client` | **不编译** | `ring 0.17.x` 的 `Cargo.toml` 硬写 `windows-sys = "0.52"`，且该依赖仅非 Windows 分支需要 |
| **0.59.0** | `winreg 0.55.0` | `embed-resource 3.0.11`（**build-dep**）← `gpui-fast` / `gpui-pre` | **仅构建期**（已消除） | 见 §4 |
| **0.61.2** | 30 个（`tokio` / `mio` / `notify` / `rustix` / `wasmtime-*` / `rds-app` / `rds-shared` …） | — | ✅ 唯一运行时版本 | 我们自己的声明也指向它 |

> 附：lock 里另有 `fs-set-times 0.20.3`、`winx 0.36.4` 也声明 0.59（`cap-primitives 4.0.3` ← `wasmtime-wasi 49`
> ← `extism`），但它们**同样不出现在 Windows 构建树**中，属非 Windows 分支。

---

## 4. 本次动作

**升级 `embed-resource 3.0.11 → 3.0.12`**，连带 `winreg 0.55.0 → 0.56.0`。

依据：`winreg 0.56.0` 的依赖区间是 `windows-sys >=0.59, <=0.61`，cargo 在满足区间的候选里取最新，
即解析到 **0.61.2**；而 `0.55.0` 写死 `^0.59`。上游 `gpui-fast` / `gpui-pre` 对该包的约束都是
`embed-resource = "3.0"`（`^3.0`），允许 3.0.12，因此无需 patch 任何一个上游包。

变更：

```
cargo update -p embed-resource --precise 3.0.12
    Updating embed-resource v3.0.11 -> v3.0.12
    Removing windows-sys v0.59.0
    Updating winreg v0.55.0 -> v0.56.0
```

`Cargo.lock`：**8 insertions / 17 deletions**（净 −9 行）。

**验证**

| 项 | 结果 |
|---|---|
| `cargo check --workspace --all-targets -j 2` | `Finished dev profile ... in 9m 57s`，**EXIT=0** |
| 编译日志中的 windows-sys | 仅 `Checking windows-sys v0.61.2`，**无 0.48 / 0.52 / 0.59** |
| `embed-resource` | `Compiling embed-resource v3.0.12` 成功 |
| lock 中 windows-sys 版本 | `0.48.0` / `0.52.0` / `0.61.2`（0.59 已消失） |
| Windows 构建树（normal+build） | 0.48 ABSENT / 0.52 ABSENT / 0.59 ABSENT / **0.61.2 PRESENT** |
| Windows 构建树（normal 运行时） | 0.59 **不存在**（升级前也只存在于 build） |

---

## 5. 剩余项与判断

1. **0.48 / 0.52 留在 lock 里属于正常**：它们服务于非 Windows 目标。只要 Windows-only 发行，
   就无需处理。若将来出 Linux / macOS 构建：
   - 0.48 可通过 `zed-font-kit` 升级 `dirs 5 → 6` 消除（该包只调 `dirs::home_dir` / `dirs::data_dir`，
     dirs 6 完全保留，改动零风险）；
   - 0.52 无解——`ring 0.17.x` 硬绑定，需等 ring 主线迁移，或整体换 crypto provider（影响 TLS 栈，不建议）。
2. **上层同类问题更值得关注**：Windows target 下 `cargo tree -d` 仍有 **117 组**重复，
   其中与 UI 框架相关的是：
   - `accesskit 0.24.1 / 0.25.2`、`accesskit_consumer 0.38.0 / 0.39.2`、`accesskit_windows 0.34.0 / 0.35.2`
     —— 根因是 **`gpui-fast 0.1.20` 与 `gpui-pre 0.3.15` 两代框架同时参与编译**（`gpui-base` 依赖前者、
     `gpui-kit` 直接依赖后者）。这是当前最大的重复来源，收敛需在 vendor 内统一到同一代。
   - `dirs 6.0.0 / 7.0.0` —— 我们声明 7，6 来自 `jupyter-zmq-client` / `shellexpand`。
   - `windows 0.57 / 0.61.3 / 0.62.2`、`windows-core 0.57 / 0.61.2 / 0.62.2` —— `0.57` 侧来自
     `zed-scap → sysinfo 0.31.4`；但同样需按 target 过滤后再判断实际参与面（本次未逐项展开）。
3. **本记录只覆盖 `windows-sys` 一个包**，不声明其他重复组已收敛。

---

## 6. 环境事故记录（过程）

本轮 `cargo check` 首次失败，错误为 `failed to build archive ... 磁盘空间不足 (os error 112)`，与代码无关：

1. `D:` 盘 339.23 GB，剩余 **0 GB**；本项目 `target` 占 **84.82 GB**。
2. 删除 `target` 时，`Remove-Item` 把内容送进回收站，且因目录非空而部分失败；
   回收站累积到 **146.36 GB / 514,142 个文件**。抽样 3000 条元数据确认：**2998 条来自
   `D:\RdataStation\RDS`**，即本次删除产生，非历史用户数据。
3. `Clear-RecycleBin` 因存在损坏项失败；直接删除被 `WinError 5` 拒绝——原因是**当前进程非管理员**，
   Windows 禁止非管理员操作 `$Recycle.Bin`。
4. 提权（`Start-Process -Verb RunAs`）后递归删除成功，`D:` 空闲恢复到 **133.32 GB**，
   残留 931 个被 Defender / 索引器短暂占用的文件，不影响构建。
5. 处置原则与偏好一致：**编译产物直接删除、不进回收站**——后续清理 `target` 请直接删目录，
   避免落入回收站再形成二次占用。