# GPUI 单引擎收敛：关闭 gpui-pre，只保留 gpui-fast（2026-12-06）

## 1. 结论

1. `gpui-pre` 与 `gpui-fast` **不是两代框架**，而是 `gpui-kit` 设计的**二选一引擎**：
   `vendor/gpui-base/src/lib.rs:7-12` 的 `compile_error!` 文案写的是
   "enable the `gpui-pre` feature (the default) **or** `gpui-fast`"，并用
   `extern crate gpui_fast as gpui;` 顶替 crate 名。
2. 此前两项**同时**参与编译，只是因为我们没有关闭 `default`：
   `gpui-kit` 的 `default = ["gpui-pre", "component", "assets", "x11", "web-threads"]`。
   直接后果是两个 Windows 平台层各带一套无障碍实现——
   `gpui-fast-windows` 用 `accesskit 0.24.1`、`gpui-pre-windows` 用 `accesskit 0.25.2`。
3. 本次关闭 `default`、显式补回除 `gpui-pre` 外的四个 feature，Windows 构建树
   `accesskit` 由两代收敛为一代（`0.24.1`），`gpui-pre` 全族（含 platform / windows /
   reqwest）退出构建；exe manifest 改由 `crates/app/build.rs` 以资源 ID=1 自行嵌入。

## 2. 修改前的实证（双引擎）

Windows target（`x86_64-pc-windows-msvc`）、`-e normal,build` 下：

```
accesskit 0.24.1 ← accesskit_consumer 0.38.0 ← accesskit_windows 0.34.0
                 ← gpui-fast-windows 0.1.20 ← gpui-fast-platform 0.1.20 ← gpui-kit 0.12.0

accesskit 0.25.2 ← accesskit_consumer 0.39.2 ← accesskit_windows 0.35.2
                 ← gpui-pre-windows 0.3.15 ← gpui-pre-platform 0.3.15 ← gpui-kit 0.12.0
```

`gpui-pre` 的引入方：`gpui-base`（`default = ["gpui-pre"]`）、`gpui-component`
（`default = ["gpui-pre"]`）、`gpui-kit`（`default` 含 `gpui-pre`）。
`gpui-kit 0.12.0` 对 `gpui-base` / `gpui-component` / `gpui-kit-assets` 均已声明
`default-features = false`，因此**唯一需要关闭默认的地方是根 `Cargo.toml` 的 `gpui-kit` 声明**。

代码层对 `gpui-pre` 无真实依赖：`crates/` 下 18 处 `gpui_pre` 匹配全部位于注释
（引用 `gpui-pre-0.3.11/src/style.rs` 行号等），没有 `use gpui_pre::` 调用。

## 3. 改动清单

| 文件 | 改动 |
|---|---|
| `Cargo.toml` | `gpui-kit` 增加 `default-features = false`，显式补回 `component` / `assets` / `x11` / `web-threads`（保留原有 `gpui-fast` 与四个 tree-sitter feature） |
| `crates/app/build.rs` | ~~新增 `set_manifest_file(assets/windows/app.manifest)`~~ **已于 2026-12-26 撤回（见下方勘误）**；注释改写为单引擎口径 |
| `assets/windows/app.manifest` | 新增。内容逐字取自 `gpui-pre 0.3.15` 的 `resources/windows/gpui.manifest.xml` |

### 勘误（2026-12-26，gpui-kit 1.1.0）

本节下面"清单必须由宿主提供"的结论**在当前 vendor 下不成立**，`build.rs` 的
`set_manifest_file` 已撤回，宿主只嵌 icon。实测：

- `vendor/gpui-kit-1.1.0/crates/kit/Cargo.toml` 里只有 `gpui-pre` feature 转发
  `gpui-fast-platform?/windows-manifest-provided-by-host`，**`gpui-fast` feature 不转发**；
  上游根 manifest 注释（`vendor/gpui-kit-1.1.0/Cargo.toml:40-42`）也明写"只靠 Fast 的应用应由 Fast 自己嵌清单"。
- 于是 `gpui-fast-windows 0.1.24` 在 `windows-manifest` 下自嵌 `MANIFEST/1`，与宿主那份同名同 id
  → 链接期 `CVTRES: fatal error CVT1100` + `LINK: fatal error LNK1123`（`cargo build` 与
  `cargo test --no-run` 全炸）。
- 处置与真链接验证证据见
  [`gpui-kit-1.1.0-upgrade-report.md`](gpui-kit-1.1.0-upgrade-report.md) §10。

下面这段留作 2026-12-06 当时的事实记录。

清单必须由宿主提供的原因：`gpui-kit` 的 `gpui-fast` feature 给 `gpui-fast` 开的是
`windows-manifest-provided-by-host`，`gpui-fast` 因此不自嵌清单；原先清单由
`gpui-pre` 的 build.rs 用 `embed-resource` 编 `resources/windows/gpui.rc`（ID=1）提供，
关闭 `gpui-pre` 后这条来源消失。

`winresource 0.1.34` 的 `FILETYPE` 默认值为 `1`，生成 `1 24 "app.manifest"`，
与原先 `gpui.rc` 的 `1 RT_MANIFEST` 等价，资源 ID 不变（`lib.rs:228`、`lib.rs:578-588`）。

## 4. 验证

| 检查 | 方法 | 结果 |
|---|---|---|
| `gpui-pre` 退出构建树 | `cargo tree -i gpui-pre --target x86_64-pc-windows-msvc -e normal,build` | `nothing to print`（ABSENT） |
| `gpui-pre-platform` / `gpui-pre-windows` | 同上逐包 | 均 ABSENT |
| `accesskit` 收敛 | `cargo tree -i accesskit@0.25.2` | ABSENT；`0.24.1` PRESENT |
| `accesskit_windows` 收敛 | `cargo tree -i accesskit_windows@0.35.2` | ABSENT；`0.34.0` PRESENT |
| `gpui-fast` 仍在 | `cargo tree -i gpui-fast` | PRESENT（经 `gpui-base`） |
| 全工作区编译 | `cargo check --workspace --all-targets -j 2` | `Finished` in 2m56s，0 error / 0 warning |
| 链接 | `cargo build -p rds-app -j 2` | EXIT=0，`target/debug/rds-app.exe`（179 MB） |
| 清单已嵌入且唯一 | 在 exe 中检索 `PerMonitorV2` / `SegmentHeap` / `8e0f7a12` / `asInvoker` / `Microsoft.Windows.Common-Controls` / `6595b64144ccf1df` | 6 项各 count=1，`<assembly xmlns="urn:schemas-microsoft-com:asm.v1"` 命中 |
| 清单未重复 | 链接未出现 `CVTRES CVT1100` / `LNK1123` | 通过 |
| 真实启动目视 | 启动 `target/debug/rds-app.exe`：高 DPI 缩放、任务栏/窗口图标、gpui-fast 独占渲染路径（输入框/下拉/弹窗/右键菜单/表格滚动/tooltip） | 2026-12-06 目视确认无异常 |

全量测试：`cargo test --workspace -j 2 --no-fail-fast` → 312 个测试块、
**6265 passed / 3 failed / 42 ignored**。三个失败均与本次改动无关，已逐项定性：

| 失败用例 | 原因 | 定性依据 |
|---|---|---|
| `export_without_a_picker_reports_it_instead_of_writing` | `component window state is missing; call gpui_component::init before gpui_kit::open_window`（`vendor/gpui-component/src/root.rs:153`） | **对照实验**：临时回退本次三处改动、保留用户 WIP 后单跑该用例，双引擎下报错完全相同 → 既有问题 |
| `no_new_hardcoded_color_or_pixel` | `crates/app/src/editor_result_view.rs`、`crates/app/src/sql_explain_window.rs` 各 1 处裸 px 未登记 BASELINE | 该用例是纯源码扫描（`crates/ui_guard/tests/workspace_ui_contract.rs:311`），不依赖编译特性；两文件于 2026-12-05 新增 |
| `shared_constants_do_not_diverge` | `MAX_ITEMS` 取值分叉：`crates/app/src/sql_completion.rs` = 60，`crates/editor/ui/src/body/completion.rs` = 12 | 同上，纯源码扫描（`workspace_ui_contract.rs:530`），由 12-05 新 completion 模块引入 |

以上三项失败均已于 2026-12-06 当日后继提交修复，修复后全量测试为 312 块 /
**6268 passed / 0 failed / 42 ignored**；根因与修法见 `docs/reports/test-debt-2026-12-06.md`。

`Cargo.lock` 净变化仅 −1 行（`gpui-component` 依赖表中的 `gpui-pre` 边）。
锁里仍有 `gpui-pre*` 的包条目，来源是上游 `[dev-dependencies]`
（`gpui-kit` 的 `[dev-dependencies.gpui] package = "gpui-pre"`），不参与我们的构建。

## 5. 影响与回滚

- 运行时渲染路径：**不变**。此前 `gpui-base` 内部已是 `extern crate gpui_fast as gpui;`
  优先，`gpui-pre` 的 crate 虽被编译但符号未被使用；本次只是不再编译它。
- 清单来源：由 `gpui-pre` 改为本仓 `build.rs`，内容逐字一致，DPI / SegmentHeap /
  comctl32 v6 行为预期不变；已于 2026-12-06 真实启动目视确认无异常。
- 回滚：删除 `Cargo.toml` 的 `default-features = false` 与补回的四个 feature 即恢复双引擎；
  `build.rs` 的 `set_manifest_file` 必须同时移除，否则会与 `gpui-pre` 的清单冲突
  （`CVT1100` 资源重复）。

## 6. 遗留

- 高 DPI 与任务栏图标已于 2026-12-06 目视确认无异常（记录保留：`cargo check`
  与二进制检索均无法替代该结论）。
- `gpui-pre-*` 的 util 类子 crate（`gpui-pre-collections` / `util` / `sum-tree` 等）
  仍由 `gpui-fast` 自身依赖，属正常，不在本次收敛范围。
- `Cargo.lock` 中 `gpui-pre` 条目因上游 dev-dependencies 保留，无法通过本仓声明消除。