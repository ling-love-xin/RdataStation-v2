# A1 panic 可达性审计

> 审计对象：`unwrap()` / `.expect()` / `panic!` / `unreachable!` 在**产品路径**上的可达性
> 结论口径：不做全量清零，只锁定「能被用户操作或外部数据触发」的三张表
> 状态：**已完成**（计数 + 抽样逐条核实；未做调用图证明，见 §7）
> 关联：`stability-and-capability-release-triage.md`（7 类崩溃归因）、`audit-program.md`（清单序号 A1）

## 0. 方法与两次失败的探针

先写静态分类器想把 3600 余处调用自动分成「UI 线程可达 / 外部数据解码 / 锁与借用」，两版都失败，记下来免得后人重踩：

| 尝试 | 做法 | 结果 | 失败原因 |
|---|---|---|---|
| v1 | 掩码注释与字符串后，按 `#[cfg(test)]` 标记行 → 下一个同缩进 `}` 推定测试区间 | total 从 1171 掉到 208 | `#[cfg(test)] use ...;` **没有花括号**，区间一路扫到文件末尾。最坏 `data_objects/mod.rs` 从 1841 行起吞 1306 行、`insight/model/mod.rs` 从 63 行起吞 1222 行；合计误删 **3415 处 / 74736 行** |
| v2 | 改为只排除 `#[test]` 标注的函数块 + `mod tests { }` 花括号块 | total 降到 138（比 v1 更差） | 「`#[test]` 标记 → 下一个 fn」的配对在属性堆叠与嵌套模块下仍错配，继续误伤生产代码 |
| 定案 | **放弃自动分类**，只保留原始计数 + 人读样本 | — | 分类器的边际价值低于它的误报成本；可达性本来就需要调用图，词法层面给不出证明 |

附带确认：**掩码不是元凶**。掩码后命中 3623 vs 未掩码 3448，掩码反而多数 175 处（`raw` 计数不含 `unreachable!` / `todo!` 等），说明注释与字符串里的示例代码被正确排除、没有吞代码。

所以本审计给出的数字是**标量计数**，语义是「有多少处在源码里存在 panic 能力」，**不是**「有多少处真的会崩」。

## 1. 总量（口径：`crates/` 下 1094 个 `.rs`，排除 `examples/`、`tests.rs`、`test_*.rs`、`*_test.rs`、`*probe*.rs`）

| 形态 | 数量 | 说明 |
|---|---|---|
| `unwrap()` | **1236** | 绝大多为 `is_some()` / `as_ref()` 后的自洽解包 |
| `.expect(...)` | **2184** | 一半以上附带中文不变量说明（见 §2 的正面样本） |
| `unwrap_or_else(...)` | 499 | **不 panic**，是正确写法，单列以示区分 |
| `panic!(...)` | **150** | 集中在 `store` / `engine` 的「不可能分支」 |
| `unreachable!(...)` | **22** | 全部带前置守卫，见 §2 |
| `todo!` / `unimplemented!` | **0 / 0** | 干净 |
| `assert!(...)` | 4301 | 生产代码里的 `assert` 多为夹具与校验，不单独审 |
| `.lock()` / `.borrow()` | 444 / 906 | 中毒与重入风险来源，见 §4 |
| `thread::sleep` | 30 | 与 A3 阻塞无关（均在非 UI 线程） |

会 panic 的四类合计 **3592**，按 crate 分布（前 10）：

| crate | 处数 | crate | 处数 |
|---|---|---|---|
| store | 705 | scratchpad | 152 |
| engine | 546 | workbench | 126 |
| plugin | 453 | driver | 119 |
| insight | 257 | shared | 82 |
| analytics_resource | 210 | result_panel | 78 |
| database | 198 | mock | 72 |

分布本身说明一件事：**panic 能力高度集中在非 UI 的后端层**（store/engine/plugin/insight 占 2061 / 57%），而 UI 层（workbench + result_panel + settings + connection_dialog）合计不到 300。也就是说绝大多数 `unwrap` 落在「异步作业里失败也只会让那个作业死掉」的位置——这正是历史上 45 条崩溃日志里 UI 崩溃只占少数的原因。

## 2. T1 —— UI 线程可达

抽样核实 9 处，按风险分三档：

| 位置 | 形态 | 风险 | 核实结论 |
|---|---|---|---|
| `workbench/src/panels/editor.rs:542-548` | `if notice.is_some() { .child(notice.unwrap()) }`，在 `render` 内 | **低但可消除** | 同函数自洽，行为安全；属「`Option` 已判空后又 `unwrap`」的纯风格债，改 `if let Some(n)` 即零成本 |
| `workbench/src/panels/property_panel/render.rs:68` | 渲染期 `self.filter_input.borrow().clone().unwrap()` | **低** | 上一行刚写入 `Some`，状态机自洽；风险仅在「未来有人在中间插入 early return」 |
| `workbench/src/panels/property_panel/render.rs:55` | 订阅回调内 `.as_ref().unwrap().read(cx)` | **低** | 执行期是 `InputEvent::Change`（事件路径，非渲染期）；`filter_input` 清除后事件仍可能到达，属理论可达 |
| `workbench/src/panels/property_panel/cells.rs:150` | `self.property_edit.borrow().clone().expect("编辑态已检查")` | **低** | 前置 `if` 已检查编辑态 |
| `result_panel/src/grid/text.rs:576` / `:586` | `GridSelection::Column { .. } => unreachable!("列选中在上面已返回")` | **零** | `:571` 已 `if let ... Column` 提前 `return`，两处 `unreachable!` 是**防御性断言**，非缺陷 |
| `settings/src/fields.rs:813` | `SettingKind::Composite => unreachable!("page_rows 保证页面只渲染标量行")` | **零（条件式）** | 由 `page_rows` 的类型不变量保证；一旦有人给 `page_rows` 加 Composite 行即成真 panic |
| `workbench/src/panels/resources.rs:805` / `:808` | `unreachable!("冲突回执已在前面转对话框处理")` 等 2 处 | **零（条件式）** | 同上：由前置分支分流保证，改分流即失效 |
| `crates/shared/src/i18n.rs:97` / `:103` | `serde_json::from_str(EN_JSON).expect(...)` | **中（启动期）** | `Lazy` 首次取用时解析；`locales/*.json` 若被手改成非法 JSON，**不是崩一个面板而是启动即崩**。仓库内两份 JSON 被测试当基线校验，实际风险取决于发布流程 |

**T1 结论**：没有找到「用户随手一操作就崩」的裸 `unwrap`。UI 层现存形态主要是 (a) 判空后再解包的风格债、(b) 由不变量守卫的 `unreachable!`、(c) 启动期资源解析。真正会崩的 UI 位置在**别处**——渲染期 ElementId 重复（`set_focus` / a11y，已由 triage 归因到 gpui debug 断言，见 `stability-and-capability-release-triage.md` §2），那不属于「panic 调用可达性」，属组件接线问题。

## 3. T2 —— 外部数据解码边界

| 位置 | 现状 | 结论 |
|---|---|---|
| `driver/src/native/postgres_native.rs:379-445` | 已是 `if let Ok(Some(v)) = row.try_get(..)` | **已修复**。45 条崩溃日志中的 8 条 PG `ColumnDecode` 来自旧写法，现路径不再 panic |
| `driver/src/native/mysql_native.rs:680` | 该行现为 `arrays.push(array)`，`no reactor running` 控件已随重写消失 | **已消解**。日志里 1 条来自旧实现 |
| `driver/src/native/{postgres,mysql,sqlite,duckdb}.rs` 其余 `expect` | 全部位于文件尾部 `#[cfg(test)] mod tests`（行号 1700+，生产代码在此之前结束） | **不在产品路径** |
| `settings/src/registry/mod.rs:760` | `serde_json::to_value(Settings::default()).expect("Settings 可序列化")` | 启动期常量级，等价于编译期断言，可接受 |

**T2 结论**：**外部数据解码这条线目前是干净的**，且这份干净是「改出来」而不是「本来就有」——PG 与 MySQL 两处都曾被真实崩溃打过脸并已重写。要守住的不是现存缺陷，而是**新增驱动别退回旧写法**（§6 的门禁）。

## 4. T3 —— 锁与借用

| 位置 | 形态 | 结论 |
|---|---|---|
| `plugin/src/runtime.rs:74` | `global_config().lock().expect("runtime 全局配置锁不应中毒")` | **唯一真正的进程级风险**：`RuntimeConfig` 写入点若 panic，锁永久中毒，此后每次读写配置都 panic，插件页永久失效。应改 `lock().unwrap_or_else(\|e\| e.into_inner())`（配置是 `Copy` 级数据，中毒后照旧可取） |
| `crates/**` 中 `RefCell already borrowed` 类 | triage 的 45 条日志里 5 条「实体重入」属 gpui 实体借用，不属 `RefCell::borrow()` 的 `panic!` | 归到组件接线问题，不在本表 |
| `.borrow()` 906 / `.lock()` 444 全量 | 抽样未见「先 `borrow` 再在闭包内 `borrow_mut`」的写法 | 无系统性问题；A3 已把「回调里 `borrow` 后 `notify`」的口径纠正过（授权 15 处回调均为事件期执行） |

## 5. 处置建议（分级，均未实施）

**P0 零成本清零（约 0.3 人日）**

1. `editor.rs:542-548` 改 `if let Some(n)`；`property_panel/render.rs:68` 改 `match`/`ok_or` 语义（或加 `debug_assert` 说明不变量来源）。
2. `plugin/src/runtime.rs:74` + `:80` 的 `current_runtime_config()` 读取侧一并改 `unwrap_or_else(PoisonError::into_inner)`。

**P1 门禁（约 1–1.5 人日，价值高于修存量）**

3. CI 对 UI 形态 crate（`workbench` / `result_panel` / `settings` / `connection_dialog`）启用 `clippy::unwrap_used` / `clippy::expect_used` 为 `warn` 起步，先只把这些 crate 的新增部分纳入；存量以 `#[allow]` 逐文件标注并计数，形成「只减不增」的棘轮。注意 CI 现状 `clippy-all` 不带 `-D warnings`（`.github/workflows/ci.yml:100`），要用 lint 必须先把这条打开。
4. 给 `driver/src/native/*` 加一条**内部约定**并写进 `AGENTS.md` 的第一铁律旁：解码侧只允许 `try_get` + `if let`，禁止 `expect`（现 PG/MySQL 已符合，落成条文防回退）。

**P2 不做的（明确记录）**

5. 全量清 3592 处 → **不做**。其中 2061 处位于异步作业层，panic 的后果是该作业终止而非进程退出；把它们改成 `Result` 会改动大量签名、风险高于收益。
6. 用 `catch_unwind` 兜 UI → **不做**。gpui 的渲染闭包跨 FFI 边界，`cannot unwind`（日志里 3 条）已证明这条兜底在 Windows 上不可靠。

## 6. 与既有归因的关系

triage 的 7 类崩溃归因里，本审计能对上号的是 **PG `ColumnDecode`（8 条，已修）** 与 **`no reactor running`（1 条，已消解）**；其余 5 类（a11y 重复 id 22 条、`set_focus` 4 条、实体重入 5 条、`cannot unwind` 3 条、`InvalidKeystrokeError` 2 条）**不是 panic 调用可达性**，而是 gpui 组件接线与 ElementId 构造错误，归属 A4（组件接线审计）与既有 triage 文档。

换句话说：**A1 的结论是「日志里的崩溃大头不在 A1 的射程内」**。这一点比 T1/T2/T3 的具体条目更重要——它意味着「清 unwrap」不是提升稳定性的抓手，接线才是。

## 7. 本审计的明确上限（未做项）

1. **没有做调用图证明**。T1 的「可达」是按函数形态（`render_*` / 事件回调）+ 人读样本判定的，不是从 `main` 出发的可达性分析；未验证的候选点仍可能有 3–5 倍的量。
2. **没有覆盖 `store` / `engine` 的 1251 处**。它们属异步作业层，本次只按「后果不致命」定性排除，未逐个核实「某个作业 panic 是否会让 UI 卡在 spinner」——后者是本轮的缺口，建议并入 A5（作业生命周期审计）。
3. **没有验证 debug vs release 差异**。`cannot unwind` 与 a11y 断言的行为随构建模式变化（a11y 在 release 会静默丢弃节点），本审计的定性不区分二者；用户看到的「闪退」究竟是哪种构建仍待确认（triage 未决项）。
4. **`unreachable!` 22 处只抽检 2 处**，其余按「同型守卫」推定，未逐行核实。
