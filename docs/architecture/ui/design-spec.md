# RdataStation 设计规范

> 本文档是 RdataStation-v2 的 UI 设计权威规范。技术实现细节见 `gpui-kit-dev` skill，布局结构见 `rds-layout` skill。

---

## 一、设计原则

### 1.1 克制原则

- **一屏之内视觉焦点不超过 2 个**：当前任务 + 当前选中项
- **颜色不超过 3 种主色**：品牌色 + 成功/警告/错误语义色
- **动效只用于解释变化**：不做常驻装饰性动画

### 1.2 一致性原则

- 同类组件样式统一（所有工具栏高度一致、所有 Tab 样式一致）
- 同类间距统一（4px 网格，不允许 6px、10px）
- 同类交互反馈统一（hover/选中/disabled 态的视觉变化幅度一致）

### 1.3 层级原则

视觉层级从高到低：

1. **激活/选中**：品牌色背景或左侧 2px 高亮条
2. **可交互**：hover 时背景色变化 10-15%
3. **静态信息**：普通对比度
4. **辅助/弱化**：`muted_foreground` 颜色

---

## 二、间距系统（4px 网格）

所有间距必须是 4 的倍数：

| 常量 | Tailwind 类 | 值 | 用途 |
|---|---|---|---|
| `GAP_SM` | `gap_1` | 4px | 最小间距（icon 与文字、紧凑列表） |
| `GAP_MD` | `gap_2` | 8px | 标准间距（控件之间、表单字段） |
| `GAP_LG` | `gap_3` | 12px | 中等间距（分组之间、卡片内边距） |
| — | `gap_4` | 16px | 大间距（区块之间、对话框内边距） |
| — | `gap_6` | 24px | 超大间距（页面级分隔） |

**禁止**：`gap_1p5`（6px）、`gap_2p5`（10px）等非 4 倍数。

**换算规则**：
- `gap_1p5` → `gap_1`（4px）或 `gap_2`（8px）
- `gap_2p5` → `gap_2`（8px）或 `gap_3`（12px）

---

## 三、字号层级

| 层级 | 字号 | 字重 | 颜色 | 用途 |
|---|---|---|---|---|
| 标题 | 14px | Semibold | `foreground` | 面板标题、对话框标题 |
| 正文 | 13px | Regular | `foreground` | 主要内容、列表项 |
| 辅助 | 12px | Regular | `muted_foreground` | 说明文字、次要信息 |
| 状态栏 | 11px | Regular | `muted_foreground` | 状态栏、徽标文字 |

---

## 四、组件尺寸规范

### 4.1 五段布局尺寸

| 区域 | 尺寸 | 常量 |
|---|---|---|
| 标题栏高度 | 44px | `TITLE_BAR_HEIGHT` |
| 活动栏宽度 | 48px | `ACTIVITY_BAR_WIDTH` |
| 左 Dock 宽度 | 288px | `LEFT_DOCK_WIDTH`（18rem） |
| 右 Dock 宽度 | 288px | `RIGHT_DOCK_WIDTH`（18rem） |
| 状态栏高度 | 28px | — |

### 4.2 组件尺寸

| 组件 | 尺寸 | 说明 |
|---|---|---|
| 工具栏高度 | 36px | `PANEL_HEADER_HEIGHT` |
| 按钮高度（标准） | 32px | `CONTROL_HEIGHT_MD` |
| 按钮高度（小） | 26px | `CONTROL_HEIGHT_SM` |
| 输入框高度 | 32px | 与标准按钮一致 |
| Tab 高度 | 28px | `TAB_HEIGHT` |
| 列表行高 | 24px | `ROW_HEIGHT` |
| 紧凑行高 | 22px | `ROW_HEIGHT_COMPACT` |
| 面板内边距 | 12px | `PANEL_PADDING` |
| 活动栏图标尺寸 | 28px | `ACTIVITY_ICON_SIZE` |

### 4.3 Quick Open 尺寸

| 元素 | 尺寸 |
|---|---|
| 入口宽度 | 320px |
| 入口高度 | 28px |
| 弹层宽度 | 560px |
| 弹层最大高度 | 420px |

---

## 五、交互反馈规范

### 5.1 状态视觉变化

| 状态 | 视觉变化 | 说明 |
|---|---|---|
| hover | 背景色变化 10-15% | 可点击元素才有 |
| 选中 | 背景色变化 20-25% + 左侧 2px 高亮条 | 当前激活项 |
| disabled | 透明度 50% + 禁止点击 | 不可用状态 |
| focus | 1px 外边框（主题色） | 键盘焦点 |
| pressed | 背景色加深 5% | 按压反馈 |

### 5.2 动效规范

**原则**：动效只用于解释变化，不做常驻装饰性动画。

| 场景 | 时长 | 缓动函数 | 说明 |
|---|---|---|---|
| 对话框弹出 | 200ms | ease_out | 淡入 + 轻微上移 |
| 面板展开/收起 | 300ms | ease_in_out | 弹簧效果 |
| 通知弹出 | 150ms | ease_out | 从右侧滑入 |
| 通知消失 | 200ms | ease_in | 淡出 |
| 连接中徽标呼吸 | 1500ms 循环 | bounce | 仅暂态（建连/预热中） |

**禁止**：
- 常驻循环动画（已完成状态还在呼吸）
- 手搓 `request_animation_frame`（用 gpui-kit 的 `Animation` / `with_animation`）
- 超过 300ms 的入场动画（会让用户觉得慢）

#### 5.2.1 系统「减少动态效果」降级（强制）

用户开了系统级「减少动画」（Windows：设置 → 无障碍 → 视觉效果 → 动画效果；macOS：辅助功能 → 显示 →
减少动态效果；Linux：XDG portal `org.freedesktop.appearance` 的 `reduced-motion`），
则**一切动效必须静止**，且不得继续排帧（省电、防晕动）。

**已自动继承，不要自己探测**：`gpui_kit::init(cx)` → `gpui_base::init(cx)`
（`vendor/gpui-kit-1.1.0/crates/component/src/lib.rs:148-154`；平台探测在
`vendor/gpui-kit-1.1.0/crates/base/src/reduce_motion.rs`，Windows 走 `SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION)`）
读系统偏好并写入 `cx.reduce_motion()`。`crates/app/src/main.rs` 已调 `gpui_kit::init(cx)`，
**不要在业务层再调 `set_reduce_motion`**。

**降级行为由框架给，但语义要你自己设计**。依据是上游 gpui crate（`Cargo.lock` 锁 `gpui 0.3.0`，
不在 vendor 内，源码在 `%CARGO_HOME%/registry/src/*/gpui-0.3.0/src/elements/animation.rs:433-440`）：

| 你的动画 | `reduce_motion` 下拿到的 `delta` | 结果 |
| --- | --- | --- |
| `Animation::new(d)`（一次性 / oneshot） | **1.0**，并 `done = true` | 直接呈现终态，无需处理 |
| `.repeat()`（循环） | **0.0**，并 `done = true` | **停在 `delta = 0` 的那一帧**，且不再排帧 |

所以 `.repeat()` 的取值函数**必须让 `delta = 0` 就是「正常静止态」**。反例：
`|el, d| el.opacity(0.3 + d * 0.7)` —— 降级后整个元素停在 30% 透明，看起来像禁用；
正确写法 `|el, d| el.opacity(1.0 - d * 0.5)`（`delta = 0` → 1.0）。

需要「非 0 才是稳态」时，显式短路，别指望框架：

```rust
let still = cx.reduce_motion();
with_animation("id", Animation::new(ms).repeat(), move |el, d| {
    el.opacity(if still { 1.0 } else { 0.3 + d * 0.7 })
})
```

**现役 4 处自建动效的降级落点**（改它们时对照这张表，别破坏）：

| 落点 | 类型 | 降级方式 |
| --- | --- | --- |
| `crates/database/src/nav_view/rows.rs:685` | 连接徽标呼吸（`.repeat()` + bounce） | 依赖 `delta = 0`，bounce 首尾同值 → 落在全不透明 |
| `crates/database/src/nav_view/rows.rs:1321` | 同上（另一处徽标） | 同上 |
| `crates/mock/src/mock_view/progress.rs:122` | sheen 扫光（`.repeat()`） | 显式 `!cx.reduce_motion()` 关掉（`:99` / `:157`） |
| `crates/insight/src/workspace/helpers.rs:301` | 取样呼吸圆点（`.repeat()`） | 依赖 `delta = 0`，`1.0 - d * 0.5` → 1.0 |

**验收**：Windows 上把「动画效果」关闭后，重连数据库 / 打开 Mock 生成 / 发起画像取样，
三段动效应全部静止在正常外观，且任务管理器里 CPU 不出现后台忙转（无排帧）。

---

## 六、设计审计 Checklist

提交 UI 改动前，逐项检查：

### 间距
- [ ] 所有间距都是 4 的倍数？（没有 6px、10px）
- [ ] 卡片内边距统一（12px 或 16px）？
- [ ] 控件之间间距统一（8px）？

### 字号
- [ ] 标题/正文/辅助文字层级正确？
- [ ] 没有字号混乱（如 11px 正文、14px 辅助）？

### 视觉层级
- [ ] 一屏之内视觉焦点不超过 2 个？
- [ ] 选中态和 hover 态有明显区分？
- [ ] 辅助文字用 `muted_foreground`？

### 组件统一
- [ ] 工具栏高度统一（36px）？
- [ ] Tab 样式统一（字体大小、padding、关闭按钮位置）？
- [ ] 空态用 `empty::Empty` 组件？
- [ ] 状态徽标用 `badge::Badge` 组件？

### 交互反馈
- [ ] 可点击元素有 hover 反馈？
- [ ] 选中态有明确视觉标识？
- [ ] disabled 态有明确视觉变化？

### 视觉基线（§8.1 / §17 / §5.2.1 / §十八）
- [ ] `python tools/theme_audit.py` 跑过，0 个 FAIL？（碰了 muted / table.head / background 要贴前后数字）
- [ ] 圆角全用语义档？嵌套处报了 `R_outer / padding / R_inner` 三个数？
- [ ] 关掉系统「动画效果」后，本次动效静止在正常外观且不再排帧？
- [ ] Light / Dark 双主题各看过一次？
- [ ] 窗口拖到很窄（见 §十八 第 5 步）无裁切、无多余横向滚动条？

### 文案归属（§11.1）
- [ ] 本次新增的每一句解释性文字，都落在六个允许载体之一（空态 / tooltip / 设置 hint / 错误消息 / 一次性引导 / 帮助文档）？
- [ ] 没有把整句塞进 `label`、没有用 placeholder 代替标签、没有在面板里加常驻说明行？

---

## 七、常见反模式（禁止）

1. **手搓间距**：`div().p(7px)` 这种魔法数字，必须用标准 `gap_2` / `gap_3`
2. **字号混乱**：同一个页面出现 4 种以上字号
3. **视觉噪声**：一屏之内 5 个以上"高亮"元素，不知道该看哪个
4. **交互反馈缺失**：列表项 hover 没反应，选中态和普通态一样
5. **组件不一致**：同样是"工具栏"，左边 32px 右边 36px
6. **圆角写死**：`rounded(px(6.))` / `rounded(rems(0.25))` 这类裸值；想跟主题就用
   `rounded(theme.radius_tokens().sm|md|lg)`，想用 Tailwind 固定档就直接 `.rounded_md()` 并注明，见 §17.1

---

## 八、可访问性规范

### 8.1 对比度（分级：AA 底线 / AAA 目标）

不是所有文字都追 AAA，但**任何文字不得低于 AA**。分级的判据是「这段文字用户要不要连续读」，
不是「字号大小」（字号只决定 AA 的门槛是 4.5 还是 3.0）。

| 级 | 用途 | 门槛 | 现役落点 |
| --- | --- | --- | --- |
| **AAA（目标）** | 长时间连续阅读的正文：结果网格单元格、编辑器正文、详细说明段落 | **≥ 7:1** | `foreground` on `background`：RDS Light **12.63** / RDS Dark **10.26**；`popover.foreground` on `popover.background`：**12.63** / **10.15** |
| **AA（底线，不可破）** | 次要但必须可读：`muted_foreground` 辅助文字、表头、`group_box` 标题、`description_list` 标签 | **≥ 4.5:1** | `muted.foreground` on `background`：**5.10** / **4.77**；`table.head.foreground`：**5.83** / **4.73**；`sidebar.foreground`：**5.83** / **11.06** |
| **AA 大文字** | ≥18px 或 ≥14px Semibold 的标题 | ≥ 3:1 | 标题走 `foreground`，实际远超 |
| **非文本** | 边框、图标、focus ring、图表轴线 | ≥ 3:1 | 现役最低一对 **3.11**（`editor.line_number` on `editor.background`，按非文本门槛 3.0 判） |

**为什么 AAA 只给正文**：现役 186 对实测里 86 对低于 7:1，其中绝大多数是按钮/徽标的有色底
（语义色底本来就该在 4.5 附近，压到 7 就得把品牌色改深，得不偿失）。把 AAA 只压给正文，
规则才是「现在满足、以后能守」的；一刀切 7:1 会立刻产出一张没人处理的失败表。

**余量警告（改动前必读）**：全口径 186 对里余量最小的几对（`python tools/theme_audit.py --stats` 实测）：

| 对 | 值 | 余量 |
| --- | --- | --- |
| `syntax enum / type / variant` on `editor.background`（Light） | 4.59 | **+0.09** |
| `muted.foreground` on `status_bar.background`（Light） | 4.60 | **+0.10** |
| `table.head.foreground` on `table.head.background`（Dark） | 4.73 | +0.23 |
| `muted.foreground` on `background`（Dark） | 4.77 | +0.27 |

任何调整 `muted_foreground` / `table.head.*` / `status_bar.background` / 语法配色 / `background`
的改动，**必须重跑审计并贴出改动前后的数字**，不许靠肉眼判断——上述四对的余量都在 0.3 以内，
一次「顺手调浅一点」就能跌破 AA。

**检查方法**（唯一口径，别另写脚本）：

```powershell
python tools/theme_audit.py            # 报告模式：逐对打印比值 + 不达标汇总
python tools/theme_audit.py --stats    # 追加全口径分布（对数 / min / max / <7:1 对数 / 余量最小的 5 对）
python tools/theme_audit.py --strict   # 有任一 < AA 时退出码 1（CI 用）
python tools/theme_audit.py --theme assets/themes/packs/qinghua/theme.json   # 审主题包
```

- 本文引用的所有比值都出自 `--stats` 这一次跑，口径 = 主题字段 PAIRS + 产品角色 + 语法着色（2026-12-26 实测
  **186** 对，Light / Dark 各 93）。

- 脚本从 `vendor/*/crates/component/src/theme/schema.rs` 取合法键（vendor 目录名带版本，探测而非写死；
  1.1.0 升级后它曾因写死旧路径直接崩掉一轮，同 `ui_guard` 守卫那次的成因，见
  [`dependencies/gpui-kit-1.1.0-upgrade-report.md`](../dependencies/gpui-kit-1.1.0-upgrade-report.md) §9）。
- 产品语义 token（`assets/themes/product-tokens.json` 的 12 个角色）不在 schema 的 143 键内，
  脚本单独校验，别漏。
- 新加一对要校验的颜色组合，**加进脚本的 `PAIRS`**，写着色代码注释里不算检查。

### 8.2 键盘可达性

- 所有可点击元素必须可通过 Tab 键聚焦
- Enter/Space 可激活
- 优先用标准组件（`Button` / `Tab` / `ListItem`），自带键盘可达性
- 禁止用自绘 `div().on_click()` 替代 `Button`

### 8.3 屏幕阅读器

- 图标按钮要有 `label` 描述
- 纯装饰元素要标记为 `aria-hidden`
- 状态变化要通知屏幕阅读器（如"已连接"）

---

## 九、文案规范（ux-writing）

### 9.1 按钮文案

| 场景 | 推荐 | 避免 |
|---|---|---|
| 主操作 | 「保存」「连接」「执行」 | 「确认」「好」「OK」 |
| 取消操作 | 「取消」 | 「算了」「不」 |
| 危险操作 | 「删除」「断开」 | 「确定删除？」 |
| 辅助操作 | 「应用」「重置」 | 「应用并保存」（太长） |

**原则**：
- 动词开头，说清楚做什么
- 不要用模糊词（「确认」「好」）
- 危险操作要明确（「删除」而不是「确定」）

### 9.2 错误消息

**坏例子**：
```
连接失败：E0061
```

**好例子**：
```
连接失败：无法连接到 localhost:5432，请检查 PostgreSQL 是否运行
```

**原则**：
- 告诉用户发生了什么（人话）
- 告诉用户怎么解决（下一步）
- 技术细节放在详情里（折叠）

### 9.3 空态文案

**坏例子**：
```
暂无数据
```

**好例子**：
```
还没有连接。点击「新建连接」开始。
```

**原则**：
- 说清楚为什么空
- 引导用户下一步做什么
- 给一个按钮（主操作）

### 9.4 通知文案

| 类型 | 语气 | 例子 |
|---|---|---|
| Success | 简洁、正向 | 「已连接到 PostgreSQL」 |
| Warning | 提醒、不恐慌 | 「连接已超时，将在 3 秒后重试」 |
| Error | 明确、给解决方向 | 「连接失败：密码错误」 |
| Info | 中性、说明 | 「正在加载 100 条数据...」 |

---

## 十、字体系统（typography）

### 10.1 字体选择

- **UI 字体**：系统默认（San Francisco on macOS / Segoe UI on Windows / Roboto on Linux）
- **代码字体**：等宽字体（JetBrains Mono / Fira Code / Cascadia Code）

**避免**：
- Inter（AI 生成的 UI 最爱）
- Arial（太老）
- 花体/装饰性字体（不可读）

### 10.2 字重层级

| 字重 | 用途 |
|---|---|
| Regular（400） | 正文、列表项 |
| Medium（500） | 标题、按钮文字、强调 |
| Semibold（600） | 面板标题、对话框标题 |

**避免**：
- 正文用 Semibold（太重）
- 标题用 Regular（太轻）

### 10.3 行高

| 场景 | 行高 |
|---|---|
| 正文 | 1.5 |
| 标题 | 1.25 |
| 列表项 | 1.4 |

---

## 十一、AI UI 反模式（额外禁止）

impeccable 专门检测 AI 生成的 UI 特征，我们也加进去：

1. **紫色渐变**——AI 最爱，不要用
2. **卡片嵌套卡片**——所有东西都包卡片，没有层级
3. **bounce/elastic 缓动**——过时，用 ease_out
4. **彩色背景上的灰色文字**——对比度不够
5. **纯黑/纯灰**——应该带色调（偏冷或偏暖）
6. **所有东西都包卡片**——用间距分组，不要用卡片
7. **过度阴影**——用边框区分，不要用大阴影
8. **面板里的说明性文字**——解释性句子不许常驻渲染在业务面板里（见 §11.1）

### 11.1 说明性文字不许直接写进渲染面板

这是 AI 生成 UI 最典型的痕迹：每块面板顶部先来一段「此面板用于…」「你可以在这里…」「支持排序、筛选、复制」，
把文档搬进了界面。**面板只承载操作与数据，不承载解释。**

**判断一句话能不能进面板**，只问一个问题：它回答的是「用户此刻要做的这件事怎么完成」，还是
「这个功能是什么 / 为什么存在」？后者一律不进面板。

**允许的说明载体（白名单，只有这六处）**：

| 载体 | 用在哪 | 项目里的 API |
| --- | --- | --- |
| 空态 | 无数据时告诉用户下一步做什么（这里是唯一允许「长句」的地方） | `empty::Empty` → `EmptyHeader`（`EmptyTitle` 一句状态 + `EmptyDescription` 一句动作引导），例：`crates/workbench/src/components/empty.rs:68`。**现状多数空态只有 title + description，没有动作按钮**（同文件 `:113` 就是只有标题），能一句话说清下一步时补 `Button` 更好，但补按钮属体验改进，不是本条的硬要求 |
| tooltip | 单个控件 / 图标的作用 | 交互控件的 `.tooltip("…")`：`Button`（`vendor/gpui-kit-1.1.0/crates/component/src/button.rs:428`）、`Checkbox`（`checkbox.rs:74`）、`Radio`（`radio.rs:64`）、`Switch`（`switch.rs:129`）、`Clipboard`（`clipboard.rs:60`）、`Attachment`（`attachment.rs:307`），另有 `.tooltip_show_delay(Duration)`。**注意 `Icon` 没有 `tooltip` 方法**（`icon.rs` 公开面只有 `new/path/data/view/transform/rotate/empty`），图标要带说明就包成按钮再挂 tooltip |
| 设置项 hint | 设置页里解释某一项的取舍 | `crates/settings/src/registry/entries/*.rs` 里 spec 的 `hint` 字段，由 `crates/settings/src/fields.rs:100` 统一渲染（`hint_inline` 决定行内还是悬浮）——**不是**在页面里手拼一段 div |
| 错误 / 警告消息 | 只说「发生了什么 + 怎么办」，一句话 | 通知 / 提示条 / 内联错误 |
| 一次性引导 | 首次进入的新功能说明，可关闭、不重复出现 | 引导卡（带「知道了」） |
| 帮助 / 文档 | 完整解释、教程、示例 | 帮助对话框、`docs/` |

**禁止**：

- 在面板头、工具栏、表格上方、卡片内部用 `div().child("…")` 常驻渲染解释性句子
- 把解释塞进字段 `label`（`label` 是名词短语，例如「编码」，不是「自动检测文件编码（非 UTF-8 时猜测）」）
- 用占位文字（placeholder）代替标签——placeholder 一输入就消失，用户回头看不到这个字段是什么
- 给每个区块都加一句小字说明「以上为…」；信息密度靠布局分层，不靠文字解释

**正反例**（反例是 2026-12-26 现查到的真实写法，2026-12-27 两处已按「正确做法」改造完，留档以免回退）：

| 反例（原样） | 问题 | 改造后（2026-12-27） |
| --- | --- | --- |
| `workbench/src/components/object_mask_dialog.rs` 对话框正文底部一行 `text_xs` + `muted_foreground` 的「规则只作用于对象名（表 / 视图 / 例程 / 序列 / 触发器），不影响库 / schema 层级。」 | 常驻解释句，占一行高度；老用户每次都要看 | 常驻行删除；glob / 正则两档语法 + 作用范围压进「按正则匹配」`Switch` 的 `.tooltip()`——只在悬停那一刻出现 |
| `mock/src/mock_view/panel/dialogs.rs`:215 把「场景名同时是落库时的 schema 名：不能为空、不能与别的场景重名。注释只存在项目库里——DuckDB 不支持给 schema 加注释…」整段塞进面板 | 一句话里混了三件事（命名约束 / 落库语义 / 单引擎限制），用户只想填个名字 | 常驻行删除。命名约束与落库语义**本来就在错误消息里**（`scenes.rs:291,298` 已写「场景名不能为空：它就是落库时的 schema 名」「已经有叫「x」的场景：场景名同时是 schema 名，不能重名」），常驻那句纯冗余；引擎限制进 [`mock-user-guide.md`](../mock/mock-user-guide.md) §4.4 |
| 雪崩式小字：每个字段下面加一行灰字解释含义，6 个字段 = 6 行说明 | 信息密度靠解释堆出来，面板被文字淹没 | 字段名足够自解释；确有歧义的只给控件 `.tooltip(…)` |

| 合规（现存，作为范式） | 为什么对 |
| --- | --- |
| `add_source/dialog.rs:1542`：「还没有连接：先在左侧连接对话框里建一条（或连一次让它被记住）。」 | 在**空态**里，且第二半句是动作引导——唯一允许长句的位置 |
| `editor/ui/src/chrome/toolbar_right.rs:246,256`：下拉菜单里给「还没有连接：先在导航里新建一条」而不是禁用的灰按钮 | 说明只出现在用户主动展开的那一刻，不常驻；同处注释写明「比一颗点不动的灰按钮有用」 |
| `database/src/property_panel.rs:551` / `property_providers/gates.rs:35`：置灰分区的**原因文案要写到「驱动 / 通道给不出什么」层面，不许写成「暂无数据」** | 同样是「说明文字要说到点上」的既有原则：一次一句、说清原因，不铺陈 |

**唯一的例外**：安全/破坏性操作的后果说明（例如「删除后不可恢复」）必须常驻在操作旁边——
这类文字回答的就是「用户此刻要做的这件事会造成什么」，属于操作的一部分，不是解释。

---

## 十二、设计审计工作流

参考 impeccable 的 23 个命令，我们建立简化版：

### 12.1 audit（审计）

提交 UI 改动前，跑一遍 Checklist：

- [ ] 间距都是 4 的倍数？
- [ ] 字号层级正确？
- [ ] 颜色用语义 token？
- [ ] 组件用标准组件（Toolbar / ListItem / TabBar）？
- [ ] hover/选中态有反馈？
- [ ] 文案清晰、用户能看懂？

### 12.2 critique（评审）

新功能或大改动时，评审：

- [ ] 视觉层级清晰吗？一屏之内焦点不超过 2 个？
- [ ] 交互反馈明确吗？用户知道点了什么？
- [ ] 空态有引导吗？
- [ ] 错误消息有解决方向吗？

### 12.3 polish（打磨）

发布前最后一遍（口径见 §十八，这里是抽查清单）：

- [ ] 所有间距统一？
- [ ] 所有组件样式统一？
- [ ] 动效一致，且关掉系统「动画效果」后静止态正常（§5.2.1）？
- [ ] 对比度跑了 `python tools/theme_audit.py` 且 0 FAIL（§8.1）？
- [ ] 圆角全走语义档、嵌套满足 `R_inner = max(0, R_outer − padding)`（§17）？

### 12.4 harden（加固）

边界情况检查：

- [ ] 空数据有提示吗？
- [ ] 加载中有反馈吗？
- [ ] 失败有重试吗？
- [ ] 长文本有截断吗？

---

## 十三、图标系统规范

### 13.1 图标库

- **图标库**：Lucide Icons（gpui-kit 自带，开源）
- **图标数量**：3000+ 个（完整目录见 `gpui_kit_assets::IconName`）
- **使用方式**：`Icon::new(IconName::Plus).size(px(20.))`

### 13.2 图标尺寸档位

| 档位 | 尺寸 | 用途 | 示例 |
|---|---|---|---|
| XSmall | 12px（`size_3`） | 行内小图标、徽标内图标 | 列表行尾操作 |
| Small | 14px（`size_3p5`） | 工具栏小按钮、状态栏图标 | 状态栏连接状态 |
| Medium | 16px（`size_4`） | 标准按钮图标、列表行内图标 | 工具栏按钮 |
| Large | 24px（`size_6`） | 面板标题图标、空态图标 | 空态大图标 |

### 13.3 图标使用规则

- **图标与文字间距**：4px（`gap_1`）
- **图标颜色**：默认跟随文字色（`foreground`）
- **辅助图标**：用 `muted_foreground`
- **状态图标**：用语义色
  - 成功：`success`（绿色）
  - 警告：`warning`（黄色）
  - 错误：`danger`（红色）
  - 信息：`info`（蓝色）

### 13.4 按类别整理的常用图标

#### 数据库类型
| 数据库 | 图标 |
|---|---|
| MySQL / PostgreSQL / Oracle | `Database` |
| SQLite | `HardDrive` |
| DuckDB / ClickHouse | `DatabaseZap` |
| MongoDB | `Braces` |
| Redis | `MemoryStick` |
| NoSQL 通用 | `Boxes` |

#### 操作按钮
| 操作 | 图标 |
|---|---|
| 新建 / 添加 | `Plus` |
| 删除 | `Delete` |
| 关闭 | `Close` |
| 确认 / 勾选 | `Check` |
| 替换 | `Replace` |
| 刷新 | `RotateCw` / `RefreshCw` |

#### 导航
| 操作 | 图标 |
|---|---|
| 下拉展开 | `ChevronDown` |
| 右箭头 | `ChevronRight` |
| 左箭头 | `ChevronLeft` |
| 查看 / 预览 | `Eye` |
| 外部链接 | `ExternalLink` |

#### 状态提示
| 状态 | 图标 |
|---|---|
| 信息 | `Info` |
| 成功 | `CircleCheck` |
| 警告 | `TriangleAlert` |
| 错误 | `CircleX` |
| 加载中 | `Loader` |

#### 文件/数据
| 类型 | 图标 |
|---|---|
| 文件 | `FileText` |
| 表格 | `Table` |

### 13.5 禁止

- **手搓 SVG 图标**（用 `IconName` 枚举）
- **图标尺寸混用**（同一工具栏 16px，活动栏 20px）
- **图标颜色混乱**（一会儿 `foreground`，一会儿 `muted_foreground`，一会儿自己造色）

---

## 十四、数据可视化规范

### 14.1 图表颜色顺序

按顺序使用：
1. `chart_1`（主色）
2. `chart_2`
3. `chart_3`
4. `chart_4`
5. `chart_5`

### 14.2 特殊场景

| 场景 | 颜色 |
|---|---|
| 上涨 | `chart_bullish`（绿色） |
| 下跌 | `chart_bearish`（红色） |
| 网格线 | `chart_grid` |

### 14.3 图例

- 位置：图表下方或右侧
- 样式：小圆点 + 文字，间距 8px
- 文字色：`muted_foreground`

---

## 十五、窗口缩放适配

### 15.1 最小尺寸

| 区域 | 最小值 |
|---|---|
| 左 Dock | 200px |
| 右 Dock | 200px |
| 活动栏 | 48px（不可再缩） |
| 主窗口 | **未设** `window_min_size`（`crates/app` / `crates/workbench` 主窗均未调；仅设置窗 760×520、SQL 翻译窗 760×560 等子窗设了）。实际下限由上面三项推导：200 + 200 + 48 + 中央内容 |

### 15.2 缩小时的行为

- 窗口宽度 < 800px：右 Dock 自动收起
- Dock 宽度 < 200px：Dock 内文字标签隐藏，只显示图标
- 活动栏：永远显示图标，不显示文字标签

---

## 十六、错误状态视觉设计

### 16.1 空态

用 `empty::Empty` 组件：
- 大图标（32px）
- 标题（14px Semibold）
- 描述（12px muted）
- 主操作按钮

### 16.2 加载中

用 `skeleton::Skeleton` 骨架屏：
- 灰色占位块
- 呼吸动画（1.5s 循环）

### 16.3 加载失败

- 错误图标（红色）
- 错误消息（人话）
- 重试按钮

### 16.4 连接失败提示条

- 红色背景（`danger` 10% 透明度）
- 左侧红色竖条
- 错误消息 + 「重试」按钮

---

## 十七、圆角与同心圆角

### 17.1 两套圆角来源，别混用

仓库里能拿到圆角的方法有**两套**，长得几乎一样，语义完全不同：

| 来源 | API | 值 | 跟主题 `radius` 走？ |
| --- | --- | --- | --- |
| **A. Tailwind 固定档**（gpui 宏） | `.rounded_sm()` / `.rounded_md()` / `.rounded_lg()` / `.rounded_xl()` / `.rounded_2xl()` / `.rounded_3xl()` / `.rounded_full()` | 写死 **4 / 6 / 8 / 12 / 16 / 24 / 9999 px**（`gpui-macros 0.3.0` `src/styles.rs:1240-1274`，`rems(0.25/0.375/0.5/0.75/1/1.5)` + `px(9999.)`） | **不跟** |
| **B. 主题语义档**（gpui-kit） | `theme.radius_tokens()` 取 `none/sm/md/lg/xl/full` 后 `.rounded(r)`；另有 `theme.radius_2xl()/3xl()/4xl()` 方法 | `none 0 / sm radius/2 / md radius / lg radius.lg / xl radius*2 / full 9999`（`vendor/gpui-kit-1.1.0/crates/component/src/theme/mod.rs:606-614`；默认 `radius = 6`、`radius.lg = 8`） | **跟**（`radius` 为 0 时 `full` 归 0） |

**默认值恰好相同**（`rounded_md` 6px = `radius` 6、`rounded_lg` 8px = `radius.lg` 8），所以肉眼与截图都看不出差别——
这正是最容易踩的坑：**你以为在跟主题，其实写死了。**

**选法**：

1. **优先用组件库组件**（`Button` / `Input` / `Dialog` / `List` / `Tab`…）——它们内部已按主题取圆角，不需要你碰。
2. 自建元素确需圆角且**希望跟随主题**（面板、卡片、浮层外壳）→ 用 **B**：
   ```rust
   let r = theme.radius_tokens().lg;    // Pixels，随 radius.lg
   div().rounded(r)
   ```
3. 只是要一个「标准小圆角」且**不在乎主题联动**（一次性的 chip、色块）→ 可以用 **A**，
   但要在代码里写清是固定档，别当成语义档。
4. **禁止** `rounded(px(3.))` / `rounded(rems(0.125))` 这类裸数字——换单位也是写死，且不在上表任何一档里。

**为什么强调 B**：主题里把 `radius` 调小（或设 0）本该让整仓一起收方，A 这套完全不动，会留下
一批「圆得很固执」的元素。项目现在 6 处自定义圆角全是裸值（见 §17.3），主题联动实际是断的。

### 17.2 同心圆角公式

嵌套容器（外层有 `padding`，内层有圆角）必须满足：

```
R_inner = max(0, R_outer − padding)
```

即**内角永远不大于外角减去间距**。违反时内层圆角会「鼓」出外层轮廓，
视觉上像两块错位贴片——肉眼能看出但很难说清，所以按数值判。

| 情形 | 判定 |
| --- | --- |
| `R_outer = 8`，`padding = 12` | `R_inner` 应为 `max(0, 8 − 12) = 0`；内层若还带 6 的圆角即违规，改贴边或缩小 padding |
| `R_outer = 8`，`padding = 4`，`R_inner = 6` | **违规**：`6 > 8 − 4 = 4`，内角鼓出外层，应为 4 |
| `R_outer = 12`，`padding = 4`，`R_inner = 8` | 合法：`8 = 12 − 4`，完全同心 |
| `R_outer = 8`，`padding = 0`，`R_inner = 8` | 合法：同半径无缝，视作单一轮廓 |
| `R_outer = 8`，`padding = 4`，`R_inner = 0` | 合法：内层无圆角永远安全 |

**注意**：组件库内部的 `Input` / `List` 行自带 `theme.radius`，所以外层若用 `lg` + 小 padding，
容易算出「内角比外角大」的反例。**交付时把 `R_outer / padding / R_inner` 三个数写进 PR 描述**，
不写数值的「看着还行」不算通过。

### 17.3 收口记录（2026-12-27 全部改完）

全仓自定义圆角 6 处已统一换 `theme.radius_tokens().sm`，`rounded_lg` 1 处判定无违规、保留。
**注意单位**：`rems(x)` × 16 = px，裸 `px()` 直接是 px——这是当初数值写成魔法数字的根源。

| 落点（真实路径） | 原代码 | 原值 | 现状 |
| --- | --- | --- | --- |
| `crates/connection_dialog/src/components/connection_dialog/pages/identity.rs:301` | `rounded(rems(GAP_SM))` | 4px | ✅ `rounded(theme.radius_tokens().sm)` → 3px |
| `.../connection_dialog/header.rs:46` | 同上 | 4px | ✅ 同上 |
| `.../connection_dialog/header.rs:118` | 同上 | 4px | ✅ 同上 |
| `.../connection_dialog/draft_list.rs:210` | `rounded(rems(crate::ui::DIALOG_CHIP_RADIUS))` | 2px | ✅ `rounded(cx.theme().radius_tokens().sm)` → 3px；`workbench_shell/src/ui.rs` 的 `DIALOG_CHIP_RADIUS` 已无引用，一并删除 |
| `crates/mock/src/mock_view/style.rs:106` | `rounded(px(PICK_BOX_RADIUS))` | 2px | ✅ `rounded(theme.radius_tokens().sm)` → 3px；`PICK_BOX_RADIUS` 常量删除（`pick_box` 本来就有 `theme` 形参） |
| `crates/mock/src/mock_view/style.rs:258` | `rounded(px(3.))` | 3px | ✅ 零视觉变化；`chip()` 新增 `theme: &Theme` 形参（两个调用方都已有 theme） |
| `crates/workbench/src/quick_open/palette/render.rs:151` | `.rounded_lg()` + `.p_3()`(12px) | 8px（A 套固定档） | **保留**：内层 `input_row` 自身无圆角，`List` 行圆角 6px ≤ 外框 8px，无嵌套违规。外层用 A 套，主题改 `radius.lg` 它不跟——登记为已知，不在本次范围 |

**视觉差账**：4px → 3px（−1px）3 处、2px → 3px（+1px）2 处、3px → 3px（不变）1 处。收益是**主题调 `radius` 时这 6 处跟着变**。

**API 事实（本次核过）**：`Theme::radius_tokens()` 是 gpui-kit 的 **pub** 方法
（`vendor/gpui-kit-1.1.0/crates/component/src/theme/mod.rs:606`），返回 `RadiusTokens`
（`vendor/.../crates/base/src/theme_tokens.rs:112`）；`sm = self.radius / 2.`（默认 `radius = 6px` → `sm = 3px`）。
此前全仓一次也没调用过它——`radius` / `radius_lg` 用得多，`radius_tokens()` 从没接头。

> 注意别顺手换成 `.rounded_sm()`：那是 A 套固定 4px（`rems(0.25)`），**不跟主题**，换完仍是一条断链（§17.1）。
> 也别用 `rounded(rems(0.25))` 去「凑」——那是把魔法数字换成另一种单位表达。

### 17.4 为什么不做自动化守卫（明确豁免）

判「同心」必须重建 DOM 嵌套树并求 padding 累加，而 padding 来自 `p_3` / `px(12.)` / 主题 token / 父级 `gap`
四种来源，静态扫字符串误报率远超收益；再加上 §17.1 的两套圆角来源只能靠 API 名区分语义，
守卫还得判定「这个 `rounded` 到底想不想跟主题」，无法只靠字面值。

**结论：规范 + 交付时报三个数 + 目视承担**，不引入易误报的门禁。
这是**明确豁免**（登记在此，不是遗漏）；若将来出现真实的同心违规事故，再考虑只在
「新增 `rounded_lg()` 外壳 + 内层自定义圆角」这一窄场景做定点检查。

---

## 十八、交付前视觉自检流程

UI 改动声称「完成」前，按顺序跑完 5 步，**每步的产出要贴进 PR / 提交说明**：

1. **算对比度**：`python tools/theme_audit.py`，确认 0 个 FAIL；若碰了 `muted_foreground` /
   `table.head.*` / `status_bar.background` / 语法配色 / `background`，贴出改动前后的数字
   （最紧一对余量只有 **+0.09**，见 §8.1 余量表）。
2. **报圆角三个数**：`R_outer / padding / R_inner`，按 §17.2 判一次。
3. **关系统动画再走一遍**：Windows 设置 → 无障碍 → 视觉效果 → 关闭「动画效果」，
   重放本次涉及的所有动效，确认静止态是正常外观且不再排帧（§5.2.1）。
   自建 `.repeat()` 动效若为新增，必须在这一步实测。
4. **双主题过一遍**：RDS Light / RDS Dark 各看一次本次改动的界面
   （右下角主题切换，或设置 → 外观）。标注「只看了 Dark」不算通过。
5. **最小窗口过一遍**：把窗口拖到很窄很矮（例如 900×600）。主窗口没有设 `window_min_size`（§15.1 末行），
   真实下限由左 Dock 200 + 右 Dock 200 + 活动栏 48 + 中央内容推导。确认该尺寸下
   左右 Dock 收在自己的下限、活动栏不变 48px、没有出现不该有的横向滚动条。

任一步做不到（例如无 Light 主题截图环境），在交付说明里**写明未做与原因**，
不许沉默通过。
