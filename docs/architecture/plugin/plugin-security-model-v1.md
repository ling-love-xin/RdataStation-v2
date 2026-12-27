# 插件 v1 安全模型设计稿

> 状态：**设计稿（2026-12-27，backlog #19）· 部分实现**——H1（解压预算）、H2（拒链接条目）、
> H3（复制阶段拒绝符号链接）、H6（路径只走 `layout` + 全字段回归用例）已落地（2026-12-27），
> 其余 H4 / H5 仍是纸面规则。
> 关联：`plugin-architecture.md`（四轨与后端）、`plugin-layout.md` §3/§7（目录与清单白名单）、
> `plugin-dev-plan.md` §4.6.1（四轨权限语义）、`permission.rs` 模块注释。
>
> 本文只做一件事：把「装进来的字节是谁发的、里面有没有诡计、装完之后还能不能被改写」
> 这三问拆成可验证的规则。**不是**通用安全白皮书。

## 1. 先认清一个前提：沙箱只覆盖一半

四轨里只有 `Frontend` / `Wasm` 能强制沙箱（无 host function 即无能力）；`Sidecar` / `Script`
是**原生子进程**，权限等同宿主进程——`permission.rs` 模块注释已经把这条写死：

| 轨 | 能否强制沙箱 | `permissions` 字段的作用 |
| --- | --- | --- |
| `Frontend` / `Wasm` | ✅ | **门控**（清单声明 ∩ 宿主授予） |
| `Sidecar` / `Script` | ❌ | **仅展示与告警** |

所以 v1 的安全重心不在运行时，而在**安装这道闸门**：解开压缩包、验字节、决定信不信。
一旦装进来，sidecar 想读什么宿主都拦不住——这一点必须在 UI 上说清，而不是靠权限列表让人误以为有沙箱。

## 2. 现状：已有的五道防线

| # | 防线 | 实现位置 | 拦住什么 |
| --- | --- | --- | --- |
| 1 | zip 条目路径用 `enclosed_name()` | `installer.rs:238` | 条目带 `../` / 绝对路径 / 盘符前缀 → 拒整包 |
| 2 | tar 用 `Archive::unpack` | `installer.rs:290` | tar-rs 内部 `validate_inside_dst`（`entry.rs:924-948`）拦「经链接往 dst 外写」 |
| 3 | 清单路径白名单（相对、无 `..`、无盘符） | `layout.rs` | `entry = "../../x.wasm"` 这类越界读取 |
| 4 | `checksums.json` 覆盖率 + 逐文件 SHA-256 | `checksums.rs:78`、`installer.rs:369` | 改字节、删一行哈希（覆盖不全时） |
| 5 | 开发残留不复制 | `layout::DEV_RESIDUE_DIRS`、`installer.rs:473` | 把 `.git` / `target` / `node_modules` 带进安装目录 |

这五道是**真的**，但都有边界。下面写边界在哪。

## 3. 缺口（2026-12-27 实测，附证据位置）

### G1 tar 的符号链接会被创建，复制阶段还会跟随读取（**高**）→ 已修（H2 + H3，2026-12-27）

- tar-rs 0.4.46 的 `unpack_in` 只拦「**经** symlink 往 dst 外写」：写文件前 `canonicalize` 父目录，
  不 starts_with dst 就报错（`entry.rs:924-948`）。它**不拦 symlink 本身指向外部**——链接条目照建
  （`entry.rs:510-570`，`fs::symlink`）。
- 我们复制目录时 `entry.file_type()` 拿到的是**链接自身**（不是目录 → 走 `else` 分支），
  但 `std::fs::copy` 会**跟随源链接读**（`installer.rs:456-486`）。
- 结果：包内 `evil -> C:\Users\<me>\.ssh\id_rsa` 会把目标文件内容复制进插件目录。
  这条路不需要任何漏洞，只需要用户装一个恶意 tar.gz。
- **zip 侧反而安全**：我们只 `File::create` + `io::copy`，不还原链接标志（`installer.rs:258-269`）。
  将来别"改进"成还原符号链接，那会把 zip 也拖进来。

### G2 没有解压上限（**中**）→ 已修（H1，2026-12-27）

`extract_zip` 逐条目写盘，条目数、单文件大小、解压总量都没有预算（`installer.rs:228-271`）；
tar 走 `unpack` 同样没有。一个几百 KB 的压缩包就能在写入阶段把磁盘写满（temp 落在 `%TEMP%` 或 `.rds/tmp`），
失败时只清 `dest`，不会限制写入过程中已经占的空间。

### G3 `checksums.json` 缺失即放行（**中**）

`checksums.rs:78-82`：文件不存在直接 `return Ok(())`。设计意图是兼容老包与开发目录，
副作用是**删掉整个文件就绕过了完整性校验**（覆盖率检查只在文件存在时才跑）。

### G4 没有签名、没有来源绑定（**高**，P5 才做）

`checksums.json` 只能证明"字节没被改"，不能证明"是谁发的"——它跟着包一起走，改包的人顺手重算即可。
插件 `code` 唯一，但重装同名插件不校验来源：用户以为在升级同一个插件，实际可能换了一份字节。

### G5 sidecar 的权限列表没有强制力，但没有把这句话暴露给用户

`permission.rs` 写的是"仅展示与告警"。安装对话框若只列权限项、不说"这些拦不住"，
用户会按沙箱的直觉去理解——这是设计层面的误导，不是代码 bug。

## 4. v1 目标模型：六条硬规则

| # | 规则 | 落地位置 | 验收用例（§6） |
| --- | --- | --- | --- |
| **H1** ✅ | **解压预算**：条目 ≤ 4096、单文件 ≤ 64 MiB、解压总量 ≤ 256 MiB。超限**整体拒绝**，不做部分安装 | 已落地：`ExtractLimits`（默认值，测试可注入小值）。zip 在**实际写入侧**用 `Read::take` 截断并计数——`entry.size()` 来自 central directory 可撒谎；tar 按头 `size` 累计（头 size 决定解析读取量，撒谎只会错位失败） | C3 |
| **H2** ✅ | **链接条目一律拒绝**：tar 的 `Symlink` / `Link`（硬链接）/ 设备与 FIFO 条目 → 拒整包并给出条目名。理由见 G1，而不是"少支持一种格式" | 已落地：`installer::extract_tar_gz` 改为逐条目 `entries()` + `unpack_in`，只收 `is_file()` / `is_dir()` | C1、C2 |
| **H3** ✅ | **复制阶段双保险**：`copy_dir` 用 `symlink_metadata()` 判类型，遇到链接直接报错中止（不只依赖 H2；热插拔"直接拷进 plugins 目录"的路径没有压缩包这一层） | 已落地：`installer::copy_dir` 用 `DirEntry::file_type().is_symlink()` 先拒 | C1 |
| **H4** | **完整性分档**：有 `checksums.json` 则**必须**通过（现状）；缺失时安装**可以**继续，但插件标记 `trust_level = untrusted`，UI 在每个入口显式提示，且 untrusted 插件默认不随项目打开而自动启动 | `checksums.rs`（新增 `integrity` 判定）、`Plugin` 表新增列（迁移） | C4、C5 |
| **H5** | **信任动作显式化**：安装对话框必须同时显示「字节是否校验通过」「来源（本地文件路径 / 未来的签名者）」与一句明确说明「sidecar 插件运行时拥有与宿主相同的权限，下列权限项仅作提示」 | `plugin_manager_ui` 安装页 | 目视（`ui-todo.md` 加一条） |
| **H6** ✅ | **路径读取只走 `layout`**：任何新清单字段只要会读文件，先过 `layout` 的同一套白名单，禁止在别处 `join` 后直接打开 | 已落地形态：`manifest::validate_asset_paths` 把「指文件」的五个字段（`plugin.icon` / `capabilities.wasm.entry` / `capabilities.frontend.entry` / `contributes.drivers[].connection_schema` / `backend.executable`）统一过 `layout::validate_relative_path`；回归用例 `every_manifest_path_field_rejects_escaping_the_plugin_dir` 逐字段填 `../` 断言被拒且报错带字段名。**新增路径字段时把该字段加进这张用例表** | C6（回归） |

**H1 的数值是默认值，不是信仰**：可在设置里放宽，但放宽必须逐次确认（不做"永久允许任意大小"的开关）。

## 5. 威胁模型表

| 攻击者能做到 | 典型手法 | 现状 | v1 补充 |
| --- | --- | --- | --- |
| 提供恶意插件包 | tar 里放 symlink 指向宿主敏感文件 | 链接被创建，`fs::copy` 跟随读取（G1） | H2 + H3 |
| 提供恶意插件包 | zip / tar 炸弹写满磁盘 | 无上限（G2） | H1 |
| 改包后重算哈希 | 删 `checksums.json` 绕过校验 | 缺文件即放行（G3） | H4 |
| 冒充"同一插件的升级" | 同名 code 换一份字节 | 无来源校验（G4） | H5（显示来源）+ P5 签名 |
| 诱导用户授予全权 | 权限列表让人以为有沙箱 | 文案未揭示（G5） | H5 |
| 装进来之后 | 子进程读任意文件 / 连任意网络 | **拦不住**（原生进程） | **不拦**，靠信任闸门 + 卸载 |

## 6. 验收用例（实现时必须逐条有测试）

| 编号 | 用例 | 通过判据 |
| --- | --- | --- |
| C1 ✅ | tar.gz 含 `evil -> ../../outside.txt` 符号链接 | 安装失败，错误里带条目名；安装根目录**无新增条目**。测试：`tar_symlink_entry_is_rejected` |
| C2 ✅（硬链接）| tar.gz 含硬链接与 FIFO 条目 | 同上。测试：`tar_hard_link_entry_is_rejected`（FIFO 走同一条 `!is_file() && !is_dir()` 分支，未单独立用例） |
| C3 ✅ | zip 声明 10 GB（高压缩比嵌套） | 在写入 256 MiB 前中止，temp 目录被清理。测试用小预算覆盖同一路径：`zip_with_too_many_entries_is_rejected`、`zip_entry_over_budget_is_rejected`、`tar_over_budget_is_rejected` |
| C4 | 缺 `checksums.json` 的包 | 装成功、`trust_level = untrusted`、UI 有提示 |
| C5 | `checksums.json` 漏列入口文件 / 哈希对不上 | 拒装（现状已拒，用作回归） |
| C6 ✅ | 清单 `entry = "../x.wasm"` | 拒装（现状已拒，用作回归）。测试：`crates/plugin/src/manifest.rs::every_manifest_path_field_rejects_escaping_the_plugin_dir`（同时覆盖 `plugin.icon` / `frontend.entry` / `drivers[].connection_schema`）+ `backend_executable_may_not_escape_the_plugin_dir` |

## 7. 明确不做（以及为什么）

| 不做 | 原因 |
| --- | --- |
| sidecar 的文件系统 / 网络沙箱 | 原生子进程要真隔离就得引入 OS 级容器（Windows Job Object + 过滤驱动 / Linux namespace），成本远超收益；v1 的答案是「装之前看清楚，装之后可卸载」 |
| CPU / 内存 / 句柄限额 | 属 supervisor 预算问题（`sidecar/supervisor.rs` 已有健康检查），与"装进来的字节是否可信"是两件事，另开条目 |
| 签名与公证 | P5（`plugin-dev-plan.md`），需要密钥管理与发布流程配合，v1 只做"可验证的字节 + 显式的信任" |
| 自动更新 | 没有签名之前做自动更新等于把 G4 放大成供应链问题 |

## 8. 与 Plinth `plinth-ext` 的关系

借的是**校验层的形状**：入口唯一、覆盖率强制、校验与安装同一步完成。
不借代码——`plinth-ext` 是 GPL，本产品不换协议（`NOTICE` §4、`backlog.md` §2 D3）。
