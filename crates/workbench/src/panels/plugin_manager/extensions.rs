//! 「引擎扩展」区块：把三份各自独立的事实摊在一起
//!
//! 为什么在插件管理页但这个文件归 `engine`：入口同级（用户就在这里找「装了什么」），
//! 但扩展不是插件的一种——没有目录、没有清单、没有贡献点，装了就是进程内 dlopen。
//! 所以这里只**读** engine 给的清单，不复制一份数据模型。
//!
//! 只摊开「对不上」，并给「没登记过」这一类两条出口：登记 / 移出
//!
//! 其余三种偏差（登记有磁盘没 / 内核不一致 / DuckDB 没认出）不动手：它们各自需要
//! 先知道「用户本来想怎么办」，自动处理代价不对称。扩展目录里躺着一个没登记的文件
//! 才是真正要当场决断的那个——`autoload_known_extensions = true` 下它已经有执行权。

use shared::i18n::{tr, tr_fmt};
use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::link::Link;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{IconName, Sizable, Size, Theme};
use gpui_kit::*;

use engine::duckdb::extensions::{
    AbilityPolicyRow, ConnectionExtensionFile, ConnectionPolicyView, ExtensionAbility,
    ExtensionDrift, ExtensionEntry, ExtensionInventory, ExtensionState, ReconcileAction,
    allow_connection_extension, connection_extension_files, disable_project_ability,
    enable_project_ability, install_connection_extension, install_to_extensions_dir, inventory,
    load_connection_policy, project_policy_snapshot, reconcile_extension,
    reinstall_to_extensions_dir, revoke_connection_extension, set_connection_auto_load, verify,
};

use crate::ui;
use crate::panels::shared::EngineExtensionSummary;

/// 状态栏 chip 的摘要：跑一次 [`inventory`] 再折成四个数。
///
/// **只在后台线程调用**（`inventory()` 要开一条临时内存连接 + 扫扩展目录）。
/// 失败不返回 `Err`：chip 只需要「取到没取到」，错误文案归管理面。
pub(crate) fn summarize_engine_extensions() -> EngineExtensionSummary {
    let abilities = ExtensionAbility::ALL.len();
    match inventory() {
        Ok(found) => {
            // 就绪 = 内核认了（`installed = true`）且没有偏差。
            // 不能拿「名字出现在清单里」判断：`duckdb_extensions()` 会把 32 个官方扩展
            // **没装的也列出来**，那样 5 个能力永远是「全就绪」。
            let ready = ExtensionAbility::ALL
                .iter()
                .filter(|ability| {
                    found.entries.iter().any(|entry| {
                        entry.name == ability.extension()
                            && entry.is_installed()
                            && entry.drift.is_none()
                    })
                })
                .count();
            EngineExtensionSummary {
                abilities,
                ready,
                drift: found
                    .entries
                    .iter()
                    .filter(|entry| entry.drift.is_some())
                    .count(),
                probed: true,
            }
        }
        // 取失败也保持 `probed: false`：chip 显示 `扩展 ?`，不假装「0 处偏差」
        Err(_) => EngineExtensionSummary {
            abilities,
            ready: 0,
            drift: 0,
            probed: false,
        },
    }
}

/// 区块状态（事件路径写，`render` 只读）
#[derive(Default)]
pub(crate) struct ExtensionBoard {
    pub inventory: ExtensionInventory,
    pub error: Option<String>,
    pub loading: bool,
    /// 是否已经读过一次（决定「首次展开时自动读」）
    pub loaded: bool,
    /// 已经点过一次「移出」、等第二次确认的扩展名
    pub pending_discard: Option<String>,
    /// 正在处置中的扩展名（一次只放行一个，避免同一行被连点）
    pub busy: Option<String>,
    /// 最近一次处置结果（true = 成功）
    pub notice: Option<(bool, String)>,
    /// 本项目的能力开关（策略层）：上面那份清单答「本机有没有」，这份答「本项目允不允许」
    pub policy: Vec<AbilityPolicyRow>,
    /// 完整生效 allow 真名（含不在 6 个能力枚举里的项、手改后失效的项）；能力窗口标签区用。
    /// 与 [`Self::policy`] 来自同一次策略快照读盘。
    pub policy_allow: Vec<String>,
    /// policy 文件是否已落盘：`false` = 文件缺失、allow 是代码内默认白名单（尚未写入）。
    pub policy_persisted: bool,
    /// 策略读取失败的原话（修好之前按「全禁」显示）
    pub policy_error: Option<String>,
    /// 正在写策略的扩展名（一次只放行一个，避免同一行被连点）；用 String 以支持任意目录项
    pub policy_busy: Option<String>,
    /// 策略写入结果（true = 成功）
    pub policy_notice: Option<(bool, String)>,
    /// 用户连接侧的扩展策略（`connection_extensions.policy`）：不是引擎那份，
    /// 管的是「用户自己的 DuckDB 连接建连时自动加载什么」。无项目时为 `None`
    pub connection: Option<ConnectionPolicyView>,
    /// 连接侧策略读取失败的原话（修好之前按「全关」显示）
    pub connection_error: Option<String>,
    /// 正在写连接侧策略（开关写入期间禁点）
    pub connection_busy: bool,
    /// 连接侧策略写入结果（true = 成功）
    pub connection_notice: Option<(bool, String)>,
    /// 项目扩展目录里的文件（`*.duckdb_extension`）与它们在策略里的地位
    pub connection_files: Vec<ConnectionExtensionFile>,
    /// 正在允许 / 撤销的扩展名（一次只放行一个）
    pub connection_file_busy: Option<String>,
    /// 官方目录那一段是否展开（默认收起：32 项会把策略层挤到屏幕外）
    pub show_catalog: bool,
    /// 清单重读成功了几次（每次重读 +1）
    ///
    /// 「能力扩展」窗口靠它判断留痕要不要重读：每个动作结尾都会 `load_extensions`，
    /// 所以这个数变了就意味着动作可能刚落库。用计数器而不是比对清单内容——清单没变
    /// （比如校验失败但文件没动）时，留痕照样是新的。
    pub ops_version: u64,
}

/// 偏差的视觉等级（纯函数：具体颜色在 render 里取，这里只表达「多严重」）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DriftTone {
    /// 登记说能用、实际用不了
    Danger,
    /// 能用但可疑 / 需重装
    Warning,
}

pub(crate) fn drift_tone(drift: &ExtensionDrift) -> DriftTone {
    match drift {
        ExtensionDrift::RegisteredMissingOnDisk => DriftTone::Danger,
        _ => DriftTone::Warning,
    }
}

/// 扩展名 → 能力（`None` = 只是官方目录里的、RDS 不会调用）
///
/// 名字都已是真名（清单层归一过），所以直接比即可。
pub(crate) fn ability_of(name: &str) -> Option<ExtensionAbility> {
    ExtensionAbility::ALL
        .iter()
        .copied()
        .find(|ability| ability.extension() == name)
}

/// 清单分区（纯函数）：能力行 / 其它已装行 / 官方目录未装行
///
/// 前两组按偏差严重度排序（先看会坏的），目录组按名字排（当说明书读）。
/// 未安装的**能力**留在第一组——它要有「安装」按钮，掉进目录区就没法装了。
pub(crate) fn partition_entries(
    entries: &[ExtensionEntry],
) -> (
    Vec<&ExtensionEntry>,
    Vec<&ExtensionEntry>,
    Vec<&ExtensionEntry>,
) {
    let mut abilities = Vec::new();
    let mut live = Vec::new();
    let mut catalog = Vec::new();
    for entry in entries {
        if ability_of(&entry.name).is_some() {
            abilities.push(entry);
        } else if entry.state() == ExtensionState::NotInstalled {
            catalog.push(entry);
        } else {
            live.push(entry);
        }
    }
    let severity = |entry: &&ExtensionEntry| {
        entry
            .drift
            .as_ref()
            .map(|drift| drift.severity())
            .unwrap_or(u8::MAX)
    };
    abilities.sort_by_key(severity);
    live.sort_by_key(severity);
    catalog.sort_by(|a, b| a.name.cmp(&b.name));
    (abilities, live, catalog)
}

/// 标题行文案（纯函数）
///
/// 「清单里有 N 行」不再是句人话：`duckdb_extensions()` 把官方目录全列出来了，
/// 所以这里分开说「本机装了什么」和「目录里还有多少没装」。
pub(crate) fn summary_line(inventory: &ExtensionInventory) -> String {
    if inventory.entries.is_empty() {
        return "还没有任何 DuckDB 扩展".to_string();
    }
    let installed = inventory
        .entries
        .iter()
        .filter(|entry| entry.is_installed())
        .count();
    let catalog_only = inventory.entries.len() - installed;
    let drift = inventory.drift_count();
    let mut text = format!("本机已装 {installed} 个扩展");
    if catalog_only > 0 {
        text.push_str(&format!("；官方目录另有 {catalog_only} 项未装"));
    }
    if drift > 0 {
        text.push_str(&format!("，其中 {drift} 项对不上"));
    }
    text
}

/// 字节数的人类可读形式（纯函数；不四舍五入到「0 MB」那种骗人的精度）
pub(crate) fn format_size(bytes: Option<i64>) -> String {
    let Some(bytes) = bytes else {
        return "—".to_string();
    };
    let bytes = bytes.max(0) as f64;
    if bytes < 1024.0 {
        format!("{bytes:.0} B")
    } else if bytes < 1024.0 * 1024.0 {
        format!("{:.1} KB", bytes / 1024.0)
    } else {
        format!("{:.1} MB", bytes / (1024.0 * 1024.0))
    }
}

/// 来源文案（`official` / `community` / 磁盘捡到的 `unknown`）
pub(crate) fn source_label(source: &str) -> &'static str {
    match source {
        "official" => "官方",
        "community" => "社区",
        "local_file" => "本地文件",
        _ => "未登记",
    }
}

impl super::PluginManagerPanel {
    /// 展开 / 收起「引擎扩展」；首次展开顺带读一次
    pub(crate) fn toggle_extensions(&mut self, cx: &mut Context<Self>) {
        self.show_extensions = !self.show_extensions;
        if self.show_extensions && !self.extensions.borrow().loaded {
            self.load_extensions(cx);
        }
        cx.notify();
    }

    /// 重新读一遍清单（后台读，回主线程写状态）
    ///
    /// 读盘包含「开临时内存连接查 `duckdb_extensions()`」，必须在后台 executor 上做：
    /// 常驻 tab 的 render 不能碰 I/O。
    pub(crate) fn load_extensions(&self, cx: &mut Context<Self>) {
        let board: Rc<RefCell<ExtensionBoard>> = self.extensions.clone();
        if board.borrow().loading {
            return;
        }
        {
            let mut state = board.borrow_mut();
            state.loading = true;
            state.error = None;
        }
        cx.notify();

        cx.spawn(async move |this, cx| {
            let (loaded, policy_snapshot, connection, connection_files) = cx
                .background_executor()
                .spawn(async move {
                    let loaded = inventory();
                    // 项目根取「进程当前项目」：与引擎侧策略门同一个来源，界面不另判一套
                    let project = shared::duckdb_root::current_project();
                    // 一次读盘同时拿 6 能力投影与完整 allow（标签区），避免两次读文件不一致
                    let policy_snapshot = project_policy_snapshot(project.as_deref());
                    // 连接侧那份只在有项目时读：没有项目就没有策略文件可读
                    let connection = match project.as_deref() {
                        Some(root) => load_connection_policy(root).map(Some),
                        None => Ok(None),
                    };
                    let connection_files = match project.as_deref() {
                        Some(root) => connection_extension_files(root),
                        None => Ok(Vec::new()),
                    };
                    (loaded, policy_snapshot, connection, connection_files)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut state = this.extensions.borrow_mut();
                state.loading = false;
                state.loaded = true;
                // 重读完成即计数：窗口拿它判断「留痕可能刚变过」
                state.ops_version = state.ops_version.wrapping_add(1);
                match loaded {
                    Ok(inventory) => {
                        state.inventory = inventory;
                        state.error = None;
                    }
                    Err(error) => {
                        state.inventory = ExtensionInventory::default();
                        state.error = Some(error);
                    }
                }
                match policy_snapshot {
                    Ok(snapshot) => {
                        state.policy = snapshot.rows;
                        state.policy_allow = snapshot.allow;
                        state.policy_persisted = snapshot.persisted;
                        state.policy_error = None;
                    }
                    Err(error) => {
                        state.policy.clear();
                        state.policy_allow.clear();
                        state.policy_persisted = false;
                        state.policy_error = Some(error);
                    }
                }
                match connection {
                    Ok(view) => {
                        state.connection = view;
                        state.connection_error = None;
                    }
                    Err(error) => {
                        state.connection = None;
                        state.connection_error = Some(error);
                    }
                }
                match connection_files {
                    Ok(files) => {
                        state.connection_files = files;
                    }
                    Err(error) => {
                        state.connection_files.clear();
                        state.connection_error = Some(error);
                    }
                }
                drop(state);
                cx.notify();
            });
        }).detach();
    }

    pub(crate) fn show_extensions(&self) -> bool {
        self.show_extensions
    }

    /// 只读借出扩展板状态（「能力扩展」窗口取数用）。
    ///
    /// 不复制第二份状态：窗口只读，动作仍回调本模块的方法。调用方**不要**在持着这个
    /// `Ref` 的时候再去 `cx.listener(...)` —— 那是 `&mut Context`，会和这里的 `&self` 打架。
    pub(crate) fn extension_board(&self) -> std::cell::Ref<'_, ExtensionBoard> {
        self.extensions.borrow()
    }

    /// 切换本项目对某个引擎能力的许可（策略层唯一写入口就在这里）
    ///
    /// 写盘在后台、回主线程写状态、然后重读：开关的勾选值是**受控**的（`Switch` 只回报
    /// 用户想要的值，由这里写进策略文件、读回来才成为新状态），所以不提前乐观改 UI——
    /// 写失败时界面仍显示真实状态，不会出现「看着开了、其实没写进去」。
    pub(crate) fn set_ability(&self, extension: String, allowed: bool, cx: &mut Context<Self>) {
        let board: Rc<RefCell<ExtensionBoard>> = self.extensions.clone();
        {
            let mut state = board.borrow_mut();
            if state.policy_busy.is_some() {
                return;
            }
            state.policy_busy = Some(extension.clone());
            state.policy_notice = None;
        }
        cx.notify();

        // String 不能像 &'static str 那样 Copy：后台任务拿一份 clone，外层留着拼提示
        let extension_for_task = extension.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let project = shared::duckdb_root::current_project();
                    if allowed {
                        enable_project_ability(project.as_deref(), &extension_for_task)
                    } else {
                        disable_project_ability(project.as_deref(), &extension_for_task)
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut state = this.extensions.borrow_mut();
                state.policy_busy = None;
                state.policy_notice = Some(match result {
                    Ok(()) => (
                        true,
                        if allowed {
                            format!("本项目已允许 {extension}")
                        } else {
                            format!("本项目已停用 {extension}")
                        },
                    ),
                    Err(error) => (false, error),
                });
                drop(state);
                this.load_extensions(cx);
            });
        }).detach();
    }

    /// 开关「用户连接建连时自动加载本项目白名单里的扩展」
    ///
    /// 与 `set_ability` 同一个形状：写盘在后台、回主线程重读，开关是受控的。
    /// 只动 `auto_load`——白名单与指纹登记不在这个开关里，所以打开它不等于放行任意扩展。
    pub(crate) fn set_connection_auto_load(&self, enabled: bool, cx: &mut Context<Self>) {
        let board: Rc<RefCell<ExtensionBoard>> = self.extensions.clone();
        {
            let mut state = board.borrow_mut();
            if state.connection_busy {
                return;
            }
            state.connection_busy = true;
            state.connection_notice = None;
        }
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let project = shared::duckdb_root::current_project();
                    match project.as_deref() {
                        Some(root) => set_connection_auto_load(root, enabled),
                        None => Err("没有打开项目：连接侧策略属于项目".to_string()),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut state = this.extensions.borrow_mut();
                state.connection_busy = false;
                state.connection_notice = Some(match result {
                    Ok(_) => (
                        true,
                        if enabled {
                            "本项目已打开：建连时自动加载白名单内的扩展".to_string()
                        } else {
                            "本项目已关闭：建连时不再自动加载扩展".to_string()
                        },
                    ),
                    Err(error) => (false, error),
                });
                drop(state);
                this.load_extensions(cx);
            });
        }).detach();
    }

    /// 允许 / 撤销一个连接侧扩展（白名单 + 指纹一起动）
    ///
    /// 指纹由 engine 侧按**当下**字节算，界面不传：列表里那行显示的可能已经旧了，
    /// 而这份策略的全部意义就是「登记的就是现在这份字节」。
    pub(crate) fn set_connection_extension(&self, name: String, allow: bool, cx: &mut Context<Self>) {
        let board: Rc<RefCell<ExtensionBoard>> = self.extensions.clone();
        {
            let mut state = board.borrow_mut();
            if state.connection_file_busy.is_some() {
                return;
            }
            state.connection_file_busy = Some(name.clone());
            state.connection_notice = None;
        }
        cx.notify();

        // 结论文案要用名字，而名字要进后台闭包：留一份给回主线程那一侧
        let label = name.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let project = shared::duckdb_root::current_project();
                    let Some(root) = project.as_deref() else {
                        return Err("没有打开项目：连接侧策略属于项目".to_string());
                    };
                    if allow {
                        allow_connection_extension(root, &name)
                    } else {
                        revoke_connection_extension(root, &name)
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut state = this.extensions.borrow_mut();
                state.connection_file_busy = None;
                state.connection_notice = Some(match result {
                    Ok(_) => (
                        true,
                        if allow {
                            format!("已允许 {label}：指纹按当前文件登记")
                        } else {
                            format!("已撤销 {label}：名字与指纹都清掉了")
                        },
                    ),
                    Err(error) => (false, error),
                });
                drop(state);
                this.load_extensions(cx);
            });
        }).detach();
    }

    /// 装（或重装）一个连接侧扩展
    ///
    /// 只对清单里已经出现过的名字给按钮——这不是扩展市场，不接受任意包名。
    /// 装完不改策略：新字节与旧登记必然不一致，界面会变成「指纹不符」，
    /// 用户再点一次「允许」才真正放行。
    pub(crate) fn install_connection_file(&self, name: String, cx: &mut Context<Self>) {
        let board: Rc<RefCell<ExtensionBoard>> = self.extensions.clone();
        {
            let mut state = board.borrow_mut();
            if state.connection_file_busy.is_some() {
                return;
            }
            state.connection_file_busy = Some(name.clone());
            state.connection_notice = None;
        }
        cx.notify();

        let label = name.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let project = shared::duckdb_root::current_project();
                    let Some(root) = project.as_deref() else {
                        return Err("没有打开项目：连接侧扩展落在项目目录里".to_string());
                    };
                    install_connection_extension(root, &name)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut state = this.extensions.borrow_mut();
                state.connection_file_busy = None;
                state.connection_notice = Some(match result {
                    Ok(message) => (true, message),
                    Err(error) => (false, format!("{label}：{error}")),
                });
                drop(state);
                this.load_extensions(cx);
            });
        }).detach();
    }

    /// 装 / 重装一个引擎扩展（联网动作，只在用户点的时候跑）
    ///
    /// 走 engine 的公开入口，不在这里自己开 DuckDB 连接：临时连接的配置（系统作用域、
    /// 扩展目录、`autoinstall_known_extensions=false`）必须与引擎运行期一致。
    pub(crate) fn install_ability(
        &self,
        extension: &'static str,
        reinstall: bool,
        cx: &mut Context<Self>,
    ) {
        let board: Rc<RefCell<ExtensionBoard>> = self.extensions.clone();
        {
            let mut state = board.borrow_mut();
            if state.busy.is_some() {
                return;
            }
            state.busy = Some(extension.to_string());
            state.notice = None;
        }
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let ability = ExtensionAbility::ALL
                        .iter()
                        .copied()
                        .find(|ability| ability.extension() == extension)
                        .ok_or_else(|| format!("{extension} 不在能力清单里"))?;
                    if reinstall {
                        reinstall_to_extensions_dir(ability)
                    } else {
                        install_to_extensions_dir(ability)
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut state = this.extensions.borrow_mut();
                state.busy = None;
                state.notice = Some(match result {
                    Ok(message) => (true, message),
                    Err(error) => (false, error),
                });
                drop(state);
                this.load_extensions(cx);
            });
        }).detach();
    }

    /// 认领一个「没登记过」的扩展（登记进 `duckdb_extensions`，来源记本地文件）
    pub(crate) fn adopt_extension(&self, name: String, cx: &mut Context<Self>) {
        self.run_reconcile(ReconcileAction::Adopt, name, cx);
    }

    /// 校验一个已登记扩展：重算文件指纹，并与登记表里的值比对（不联网）
    ///
    /// 与装 / 移同一个壳：后台算（读整个文件、算 sha256），回主线程落 notice 再重读清单——
    /// 校验会把指纹按现状写回，所以清单里的「文件校验和」这一行必须跟着变。
    pub(crate) fn verify_extension(&self, name: String, cx: &mut Context<Self>) {
        let board: Rc<RefCell<ExtensionBoard>> = self.extensions.clone();
        {
            let mut state = board.borrow_mut();
            if state.busy.is_some() {
                return;
            }
            state.busy = Some(name.clone());
            state.notice = None;
            state.pending_discard = None;
        }
        cx.notify();

        cx.spawn(async move |this, cx| {
            let read_name = name.clone();
            let result = cx
                .background_executor()
                .spawn(async move { verify(&read_name) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut state = this.extensions.borrow_mut();
                state.busy = None;
                state.notice = Some(match result {
                    // 指纹变了不是错误，是一句要看清的话：用 `true` 只表示「动作做完了」
                    Ok(outcome) => (true, outcome.message),
                    Err(error) => (false, error),
                });
                drop(state);
                this.load_extensions(cx);
            });
        })
        .detach();
    }

    /// 第一次点「移出」：只置一个待确认标记，不动文件
    pub(crate) fn request_discard(&self, name: String, cx: &mut Context<Self>) {
        self.extensions.borrow_mut().pending_discard = Some(name);
        self.extensions.borrow_mut().notice = None;
        cx.notify();
    }

    /// 注销一条「登记在册、文件已经不在磁盘」的登记
    ///
    /// 走同一个 `run_reconcile` 壳：engine 侧会先重读清单确认偏差种类，再删那一行登记。
    /// 与「移出」的区别是它**不碰磁盘**——文件早就不在了，没有东西可删。
    pub(crate) fn forget_extension(&self, name: String, cx: &mut Context<Self>) {
        self.run_reconcile(ReconcileAction::Forget, name, cx);
    }

    /// 展开 / 收起「官方目录」那一段（纯界面状态，不重读清单）
    pub(crate) fn toggle_catalog(&self, cx: &mut Context<Self>) {
        let mut state = self.extensions.borrow_mut();
        state.show_catalog = !state.show_catalog;
        drop(state);
        cx.notify();
    }

    /// 第二次点「确认移出」：删掉磁盘上那个文件
    pub(crate) fn confirm_discard(&self, name: String, cx: &mut Context<Self>) {
        self.extensions.borrow_mut().pending_discard = None;
        self.run_reconcile(ReconcileAction::Discard, name, cx);
    }

    /// 处置动作统一入口：后台执行，回主线程写状态，然后立刻重读清单
    ///
    /// 三步都不能省：读盘 + 写库 + 删文件都在后台（`render` 不碰 I/O）；
    /// 结果落到 `notice` 让用户看得见；重读是因为登记和删除都会改变这一行的偏差。
    fn run_reconcile(&self, action: ReconcileAction, name: String, cx: &mut Context<Self>) {
        let board: Rc<RefCell<ExtensionBoard>> = self.extensions.clone();
        {
            let mut state = board.borrow_mut();
            if state.busy.is_some() {
                return;
            }
            state.busy = Some(name.clone());
            state.notice = None;
        }
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { reconcile_extension(action, &name) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut state = this.extensions.borrow_mut();
                state.busy = None;
                state.notice = Some(match result {
                    Ok(outcome) => (true, outcome.message),
                    Err(error) => (false, error),
                });
                drop(state);
                this.load_extensions(cx);
            });
        }).detach();
    }
}

/// 整块渲染（头部可折叠条 + 展开后的表）
///
/// 只吃 `&Theme` + `Entity`、不碰 `Context`：本页的 `detail` 元素已经把 `cx`
/// 可变借用捕获到返回类型里（edition 2024 的 `impl IntoElement` 捕获全部入参），
/// 再从这里借一次就会 E0502。
pub(super) fn render_extensions(
    this: &super::PluginManagerPanel,
    theme: &Theme,
    manager: Entity<super::PluginManagerPanel>,
) -> Div {
    let board = this.extensions.borrow();
    let count = board.inventory.entries.len();
    let shown = this.show_extensions();

    let mut header = div()
        .h_flex()
        .items_center()
        .gap_2()
        .px_4()
        .py_2()
        .border_b(ui::HAIRLINE)
        .border_color(theme.colors.border)
        .text_xs()
        .child(
            Button::new("plugin-manager-engine-extensions")
                .ghost()
                .label(SharedString::from(if shown {
                    tr("收起能力扩展").to_string()
                } else if count == 0 {
                    tr("能力扩展").to_string()
                } else {
                    tr_fmt("能力扩展（{}）", &[&count])
                }))
                .with_size(Size::XSmall)
                .tooltip(tr("分析引擎用的 DuckDB 扩展（不是连接里的 DuckDB 数据库）"))
                .on_click({
                    let manager = manager.clone();
                    move |_, _, app| {
                        manager.update(app, |this, cx| this.toggle_extensions(cx));
                    }
                }),
        )
        .child(
            div()
                .text_color(theme.colors.muted_foreground)
                .child(summary_line(&board.inventory))
        )
        .child(div().flex_1())
        .child(
            Button::new("plugin-manager-engine-extensions-refresh")
                .ghost()
                .icon(IconName::RefreshCw)
                .with_size(Size::XSmall)
                .tooltip(tr("重新对照：登记表 / DuckDB 自报 / 磁盘"))
                .on_click({
                    let manager = manager.clone();
                    move |_, _, app| {
                        manager.update(app, |this, cx| this.load_extensions(cx));
                    }
                }),
        );

    if board.loading {
        header = header.child(
            div()
                .text_color(theme.colors.muted_foreground)
                .child(tr("读取中…")),
        );
    }
    drop(board);

    let body = shown.then(|| render_extensions_body(this, theme, manager.clone()));

    div().v_flex().child(header).children(body)
}

/// 主体：清单（含偏差 / 处置结果）+ 未装能力 + 项目策略 + 连接策略。
///
/// 从 [`render_extensions`] 里抽出来，是为了让「引擎扩展」Sheet 复用同一份渲染，
/// 不必为独立管理面再写第二套（同一份数据、两种容器）。
///
/// 只吃 `&Theme` + `Entity`、不碰 `Context`：Sheet 的 builder 是 `Fn`（可能多次运行），
/// 这里必须便宜、无 I/O。
pub(crate) fn render_extensions_body(
    this: &super::PluginManagerPanel,
    theme: &Theme,
    manager: Entity<super::PluginManagerPanel>,
) -> Div {
    let board = this.extensions.borrow();
    let mut body = div()
            .v_flex()
            .gap_1()
            .px_4()
            .py_2()
            .border_b(ui::HAIRLINE)
            .border_color(theme.colors.border)
            .text_xs();

        if let Some(error) = board.error.clone() {
            body = body.child(
                div()
                    .text_color(theme.colors.danger)
                    .child(format!("引擎扩展清单读取失败：{error}")),
            );
        }
        // 处置结果：成功走 success，失败走 danger——不能都染成同一个颜色
        if let Some((ok, text)) = board.notice.clone() {
            body = body.child(
                div()
                    .text_color(if ok {
                        theme.colors.success
                    } else {
                        theme.colors.danger
                    })
                    .child(SharedString::from(text)),
            );
        }
        for note in board.inventory.notes.clone() {
            body = body.child(
                div()
                    .text_color(theme.colors.warning)
                    .child(note),
            );
        }

        if board.inventory.entries.is_empty() {
            body = body.child(
                div()
                    .text_color(theme.colors.muted_foreground)
                    .child(
                        "用到 XLSX 导出或 MySQL / PostgreSQL / SQLite / Oracle 联邦查询时，\
                         会自动装所需扩展并登记。",
                    ),
            );
        } else {
            let (abilities, live, catalog) = partition_entries(&board.inventory.entries);

            // ① 能力行：RDS 真会调用的那 5 个，三态都在这（内置 / 已装 / 未安装）
            if !abilities.is_empty() {
                body = body.child(section_label(theme, tr("能力扩展（RDS 直接调用）")));
                for entry in abilities {
                    let confirming = board.pending_discard.as_deref() == Some(entry.name.as_str());
                    let busy = board.busy.as_deref() == Some(entry.name.as_str());
                    body = body.child(render_extension_row(
                        entry,
                        theme,
                        &manager,
                        confirming,
                        busy,
                    ));
                }
            }

            // ② 其它已装的（含需要处理的偏差）：装了就摆出来，别藏在「目录」里
            if !live.is_empty() {
                body = body.child(section_label(theme, tr("其它已装扩展")));
                for entry in live {
                    let confirming = board.pending_discard.as_deref() == Some(entry.name.as_str());
                    let busy = board.busy.as_deref() == Some(entry.name.as_str());
                    body = body.child(render_extension_row(
                        entry,
                        theme,
                        &manager,
                        confirming,
                        busy,
                    ));
                }
            }

            // ③ 官方目录里还没装的：只是「引擎能做什么」的说明书，默认折叠
            //    （32 项全摊开会把策略层挤到屏幕外）
            if !catalog.is_empty() {
                let count = catalog.len();
                if board.show_catalog {
                    body = body.child(section_label(
                        theme,
                        tr_fmt("官方目录（未装 {} 项）", &[&count]),
                    ));
                    body = body.child(
                        div()
                            .text_color(theme.colors.muted_foreground)
                            .child(tr(
                                "这一区只是 DuckDB 自带的官方目录：RDS 只装配上面的 5 项能力，\
                                 其余装了也不会被加载（策略门只放行能力表）。",
                            )),
                    );
                    for entry in catalog {
                        body = body.child(render_catalog_row(entry, theme));
                    }
                } else {
                    let toggle_manager = manager.clone();
                    body = body.child(
                        Button::new("ext-catalog-toggle")
                            .ghost()
                            .label(SharedString::from(tr_fmt(
                                "展开官方目录（另有 {} 项未装）",
                                &[&count],
                            )))
                            .with_size(Size::XSmall)
                            .tooltip(tr("DuckDB 2.0.1 官方扩展清单；RDS 不接管这一批的装配"))
                            .on_click(move |_, _, app| {
                                toggle_manager.update(app, |this, cx| {
                                    this.toggle_catalog(cx);
                                });
                            }),
                    );
                }
            }
        }

        // 社区扩展：不抓目录、不逐项列出（476 个、无 JSON 索引），只把人送到官方社区页。
        // 能力表里的社区项（oracle_scanner）照样能装——安装按钮走 `INSTALL … FROM community`。
        body = body.child(
            div()
                .h_flex()
                .items_center()
                .gap_1()
                .mt_1()
                .flex_wrap()
                .text_color(theme.colors.muted_foreground)
                .child(tr(
                    "社区目录（476 个）不在这里全列；RDS 只放行能力表里的扩展。全部见",
                ))
                .child(
                    Link::new("ext-community-link")
                        .href("https://duckdb.org/community_extensions/")
                        .child(tr("duckdb.org/community_extensions")),
                ),
        );
        // 策略层（本项目允不允许）：与上面那份清单是**两个问题**，所以先分隔再说清
        body = body.child(
            div()
                .mt_2()
                .pt_2()
                .border_t(ui::HAIRLINE)
                .border_color(theme.colors.border)
                .v_flex()
                .gap_1()
                .child(
                    div()
                        .text_color(theme.colors.foreground)
                        .child(tr("本项目允许哪些能力")),
                )
                .child(
                    div()
                        .text_color(theme.colors.muted_foreground)
                        .child(tr(
                            "上面那份是「本机有没有」；这里是「本项目允不允许」。\
                             关掉的项即使装着也不会被加载，重新打开即可恢复。",
                        )),
                ),
        );

        if let Some(error) = board.policy_error.clone() {
            body = body.child(
                div()
                    .text_color(theme.colors.danger)
                    .child(SharedString::from(error)),
            );
        }
        if let Some((ok, text)) = board.policy_notice.clone() {
            body = body.child(
                div()
                    .text_color(if ok {
                        theme.colors.success
                    } else {
                        theme.colors.danger
                    })
                    .child(SharedString::from(text)),
            );
        }
        if board.policy.is_empty() && board.policy_error.is_none() {
            body = body.child(
                div()
                    .text_color(theme.colors.muted_foreground)
                    .child(tr("还没有打开项目：能力开关属于项目，不存在全局状态。")),
            );
        }
        for row in board.policy.iter() {
            let busy = board.policy_busy.as_deref() == Some(row.extension);
            body = body.child(render_ability_row(row, theme, &manager, busy));
        }

        // 连接侧（用户自己的 DuckDB 连接）：另一份 policy，与上面两份问题都不同——
        // 上面是「分析库能不能挂某个源」，这里是「用户连接建连时自动 LOAD 什么」。
        body = body.child(render_connection_policy(
            board.connection.as_ref(),
            &board.connection_files,
            board.connection_error.as_deref(),
            board.connection_notice.clone(),
            board.connection_busy,
            board.connection_file_busy.as_deref(),
            theme,
            &manager,
        ));
        body
}

/// 一行「本项目允许这个能力吗」：左侧能力文案 + 扩展名，右侧受控开关
///
/// 开关只回报用户想要的值（`Switch` 是受控组件），真正的写入由 `set_ability` 在事件路径
/// 完成并重读；因此这里不做乐观勾选。
fn render_ability_row(
    row: &AbilityPolicyRow,
    theme: &Theme,
    manager: &Entity<super::PluginManagerPanel>,
    busy: bool,
) -> impl IntoElement {
    let extension = row.extension;
    let allowed = row.allowed;
    let switch = Switch::new(SharedString::from(format!("engine-ability-{extension}")))
        .checked(allowed)
        .with_size(Size::XSmall)
        .disabled(busy);
    let switch = if busy {
        switch
    } else {
        switch.on_click({
            let manager = manager.clone();
            move |on, _, app| {
                let wanted = *on;
                manager.update(app, |this, cx| {
                    this.set_ability(extension.to_string(), wanted, cx);
                });
            }
        })
    };

    div()
        .h_flex()
        .items_center()
        .gap_2()
        .py_1()
        .child(
            div()
                .w_48()
                .flex_none()
                .text_ellipsis()
                .child(tr(row.label)),
        )
        .child(
            div()
                .w_40()
                .flex_none()
                .text_color(theme.colors.muted_foreground)
                .text_ellipsis()
                .child(SharedString::from(extension.to_string())),
        )
        .child(div().flex_1().min_w_0())
        .child(switch)
        .child(
            div()
                .w_16()
                .flex_none()
                .text_color(if allowed {
                    theme.colors.success
                } else {
                    theme.colors.muted_foreground
                })
                .child(if busy {
                    tr("写入中…")
                } else if allowed {
                    tr("已允许")
                } else {
                    tr("已停用")
                }),
        )
}

/// 「用户连接（DuckDB 扩展）」一节：本项目允许用户自己的 DuckDB 连接自动加载什么
///
/// 和上面两节的关系：清单答「本机有没有这个能力」，能力开关答「本项目允不允许分析库用」，
/// 这一节答「用户连接建连时自动 LOAD 什么」。三者互不替代——所以三节各自带说明，
/// 不靠标题让人猜。
fn render_connection_policy(
    view: Option<&ConnectionPolicyView>,
    files: &[ConnectionExtensionFile],
    error: Option<&str>,
    notice: Option<(bool, String)>,
    busy: bool,
    file_busy: Option<&str>,
    theme: &Theme,
    manager: &Entity<super::PluginManagerPanel>,
) -> impl IntoElement {
    let mut section = div()
        .mt_2()
        .pt_2()
        .border_t(ui::HAIRLINE)
        .border_color(theme.colors.border)
        .v_flex()
        .gap_1()
        .child(
            div()
                .text_color(theme.colors.foreground)
                .child(tr("用户连接（DuckDB 扩展）")),
        )
        .child(
            div()
                .text_color(theme.colors.muted_foreground)
                .child(tr(
                    "用户自己的 DuckDB 连接，扩展与凭据都落在本项目目录里。\
                     这里只控制「建连时自动加载什么」；默认关闭，且要求指纹已登记。",
                )),
        );

    if let Some(error) = error {
        return section.child(
            div()
                .text_color(theme.colors.danger)
                .child(SharedString::from(error.to_string())),
        );
    }
    if let Some((ok, text)) = notice {
        section = section.child(
            div()
                .text_color(if ok {
                    theme.colors.success
                } else {
                    theme.colors.danger
                })
                .child(SharedString::from(text)),
        );
    }
    let Some(view) = view else {
        return section.child(
            div()
                .text_color(theme.colors.muted_foreground)
                .child(tr("还没有打开项目：连接侧策略属于项目，不存在全局状态。")),
        );
    };

    let switch = Switch::new(SharedString::from("connection-extensions-auto-load"))
        .checked(view.auto_load)
        .with_size(Size::XSmall)
        .disabled(busy);
    let switch = if busy {
        switch
    } else {
        switch.on_click({
            let manager = manager.clone();
            move |on, _, app| {
                let wanted = *on;
                manager.update(app, |this, cx| {
                    this.set_connection_auto_load(wanted, cx);
                });
            }
        })
    };

    let allow_line = if view.allow.is_empty() {
        "白名单为空：即使打开开关也不会加载任何扩展".to_string()
    } else {
        format!("白名单：{}", view.allow.join("、"))
    };
    let fingerprint_line = if view.require_sha256 {
        format!(
            "已登记指纹 {} 个，指纹不符的一律不加载",
            view.registered
        )
    } else {
        format!("已登记指纹 {} 个，但指纹校验被关掉了", view.registered)
    };

    section
        .child(
            div()
                .h_flex()
                .items_center()
                .gap_2()
                .py_1()
                .child(
                    div()
                        .w_48()
                        .flex_none()
                        .text_ellipsis()
                        .child(tr("建连时自动加载扩展")),
                )
                .child(div().flex_1().min_w_0())
                .child(switch)
                .child(
                    div()
                        .w_16()
                        .flex_none()
                        .text_color(if view.auto_load {
                            theme.colors.success
                        } else {
                            theme.colors.muted_foreground
                        })
                        .child(if busy {
                            tr("写入中…")
                        } else if view.auto_load {
                            tr("已开启")
                        } else {
                            tr("已关闭")
                        }),
                ),
        )
        .child(
            div()
                .text_color(theme.colors.muted_foreground)
                .child(SharedString::from(allow_line)),
        )
        .child(
            div()
                .text_color(theme.colors.muted_foreground)
                .child(SharedString::from(fingerprint_line)),
        )
        .child(
            div()
                .text_color(theme.colors.muted_foreground)
                .child(if view.declared {
                    tr("策略已写入本项目（connection_extensions.policy）")
                } else {
                    tr("本项目还没有写过这份策略：显示的是默认值，动开关才落盘。")
                }),
        )
        .child(
            div()
                .mt_1()
                .text_color(theme.colors.muted_foreground)
                .child(tr(
                    "扩展目录里的文件（.RSmeta/duckdb/extensions）：允许 = 白名单 + 按当前字节登记指纹；\
                     字节一变指纹就对不上，加载前会被拦下。",
                )),
        )
        .children(if files.is_empty() {
            vec![div()
                .text_color(theme.colors.muted_foreground)
                .child(tr("还没有文件。用户连接里 INSTALL 一个扩展后，它会落在这个目录。"))
                .into_any_element()]
        } else {
            files
                .iter()
                .map(|file| {
                    render_connection_file_row(
                        file,
                        theme,
                        manager,
                        file_busy == Some(file.name.as_str()),
                    )
                    .into_any_element()
                })
                .collect()
        })
}

/// 一行连接侧扩展：名字 / 大小 / 指纹前缀 / 状态 / 允许或撤销
fn render_connection_file_row(
    file: &ConnectionExtensionFile,
    theme: &Theme,
    manager: &Entity<super::PluginManagerPanel>,
    busy: bool,
) -> impl IntoElement {
    let name = file.name.clone();
    let allow = !file.allowed;
    let button = Button::new(SharedString::from(format!(
        "connection-extension-{}",
        file.name
    )))
    .ghost()
    .label(SharedString::from(if allow { "允许" } else { "撤销" }))
    .with_size(Size::XSmall)
    .disabled(busy);
    let button = if busy {
        button
    } else {
        button.on_click({
            let manager = manager.clone();
            let name = name.clone();
            move |_, _, app| {
                let name = name.clone();
                manager.update(app, |this, cx| {
                    this.set_connection_extension(name.clone(), allow, cx);
                });
            }
        })
    };

    let fingerprint = if !file.present() {
        "—".to_string()
    } else if file.sha256.len() >= 12 {
        format!("{}…", &file.sha256[..12])
    } else {
        file.sha256.clone()
    };
    let (status, tone) = if busy {
        ("处理中…".to_string(), theme.colors.muted_foreground)
    } else if !file.present() {
        (
            "文件不在扩展目录".to_string(),
            theme.colors.warning,
        )
    } else if file.allowed && file.fingerprint_ok() {
        ("已允许（指纹一致）".to_string(), theme.colors.success)
    } else if file.allowed {
        (
            "已允许，但指纹不符".to_string(),
            theme.colors.warning,
        )
    } else {
        ("未允许".to_string(), theme.colors.muted_foreground)
    };

    // 安装 / 重装：只对清单里已有的名字，不接受任意包名（这不是扩展市场）
    let install_name = file.name.clone();
    let install_manager = manager.clone();
    let install_label = if file.present() { "重装" } else { "安装" };
    let install = Button::new(SharedString::from(format!(
        "connection-extension-install-{}",
        file.name
    )))
    .ghost()
    .label(tr(install_label))
    .with_size(Size::XSmall)
    .tooltip(tr("从 DuckDB 扩展仓库下载到本项目扩展目录（需要联网）；装完要重新「允许」"))
    .disabled(busy);
    let install = if busy {
        install
    } else {
        install.on_click(move |_, _, app| {
            let name = install_name.clone();
            install_manager.update(app, |this, cx| {
                this.install_connection_file(name.clone(), cx);
            });
        })
    };

    div()
        .h_flex()
        .items_center()
        .gap_2()
        .py_1()
        .child(
            div()
                .w_40()
                .flex_none()
                .text_ellipsis()
                .child(SharedString::from(file.name.clone())),
        )
        .child(
            div()
                .w_20()
                .flex_none()
                .text_color(theme.colors.muted_foreground)
                .child(SharedString::from(format_size(Some(file.size as i64)))),
        )
        .child(
            div()
                .w_40()
                .flex_none()
                .text_color(theme.colors.muted_foreground)
                .text_ellipsis()
                .child(SharedString::from(fingerprint)),
        )
        .child(div().flex_1().min_w_0())
        .child(
            div()
                .text_color(tone)
                .child(SharedString::from(status)),
        )
        .child(install)
        .child(button)
}

/// 「安装 / 重装」按钮（引擎扩展那一侧）：联网动作，tooltip 里直说
fn render_install_button(
    name: String,
    reinstall: bool,
    manager: &Entity<super::PluginManagerPanel>,
    busy: bool,
) -> impl IntoElement {
    let extension: &'static str = ExtensionAbility::ALL
        .iter()
        .copied()
        .find(|ability| ability.extension() == name)
        .map(|ability| ability.extension())
        .unwrap_or("");
    let button = Button::new(SharedString::from(format!(
        "ext-install-{name}"
    )))
    .ghost()
    .label(tr(if reinstall { "重装" } else { "安装" }))
    .with_size(Size::XSmall)
    .tooltip(tr(if reinstall {
        "重新从 DuckDB 扩展源下载这一份并覆盖旧文件（需要联网）"
    } else {
        "从 DuckDB 扩展源下载到扩展目录（需要联网）"
    }))
    .disabled(busy || extension.is_empty());
    if busy || extension.is_empty() {
        return button;
    }
    button.on_click({
        let manager = manager.clone();
        move |_, _, app| {
            manager.update(app, |this, cx| {
                this.install_ability(extension, reinstall, cx);
            });
        }
    })
}

/// 分区小标题（三块之间唯一的分隔手段：不加粗、不染彩，只靠留白和字色）
fn section_label(theme: &Theme, text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .mt_2()
        .pt_1()
        .text_color(theme.colors.muted_foreground)
        .child(text.into())
}

/// 官方目录里的「未装」行：只是说明书，没有任何动作
///
/// 描述来自 `duckdb_extensions().description`（英文，DuckDB 原文）；
/// 不做中文替换——它不是我们的文案，改了就成了二手信息。
fn render_catalog_row(entry: &ExtensionEntry, theme: &Theme) -> impl IntoElement {
    div()
        .h_flex()
        .items_center()
        .gap_2()
        .py_1()
        .child(
            div()
                .w_40()
                .flex_none()
                .text_ellipsis()
                .child(SharedString::from(entry.name.clone())),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_ellipsis()
                .text_color(theme.colors.muted_foreground)
                .child(SharedString::from(
                    entry.description.clone().unwrap_or_else(|| "—".to_string()),
                )),
        )
        .child(
            div()
                .flex_none()
                .text_color(theme.colors.muted_foreground)
                .child(tr("未安装")),
        )
}

fn render_extension_row(
    entry: &ExtensionEntry,
    theme: &Theme,
    manager: &Entity<super::PluginManagerPanel>,
    confirming: bool,
    busy: bool,
) -> impl IntoElement {
    let (status_text, status_color) = match (&entry.drift, entry.state()) {
        (Some(drift), _) => {
            let color = match drift_tone(drift) {
                DriftTone::Danger => theme.colors.danger,
                DriftTone::Warning => theme.colors.warning,
            };
            (drift.label(), color)
        }
        // 内置：DuckDB 编进内核的，没有文件可删、也没有东西可重装
        (None, ExtensionState::BuiltIn) => (
            tr("内置（静态链接，不可移出）").to_string(),
            theme.colors.muted_foreground,
        ),
        (None, ExtensionState::Installed) if entry.registered => {
            ("已登记，可用".to_string(), theme.colors.success)
        }
        (None, ExtensionState::Installed) => {
            ("能用，但没登记".to_string(), theme.colors.muted_foreground)
        }
        // 官方目录里有、本机没装：能力行才有安装按钮，其余只说明
        (None, _) => ("未安装".to_string(), theme.colors.muted_foreground),
    };

    let mut row = div()
        .h_flex()
        .items_center()
        .gap_2()
        .py_1()
        .child(
            div()
                .w_40()
                .flex_none()
                .text_ellipsis()
                .child(SharedString::from(entry.name.clone())),
        )
        .child(
            div()
                .w_16()
                .flex_none()
                .text_color(theme.colors.muted_foreground)
                .child(source_label(&entry.source)),
        )
        .child(
            div()
                .w_40()
                .flex_none()
                .text_color(theme.colors.muted_foreground)
                .child(SharedString::from(format!(
                    "{} / {}",
                    entry.kernel_version, entry.platform
                ))),
        )
        .child(
            div()
                .w_16()
                .flex_none()
                .text_color(theme.colors.muted_foreground)
                .child(SharedString::from(format_size(entry.size_bytes))),
        )
        .child(div().flex_1().min_w_0().text_color(status_color).text_ellipsis().child(
            SharedString::from(status_text),
        ));

    if let Some(error) = entry.last_error.clone() {
        row = row.child(
            div()
                .flex_none()
                .text_color(theme.colors.muted_foreground)
                .child(SharedString::from(error)),
        );
    }

    // 只有能力行的「安装」通道存在（`install_ability` 依赖 `&'static str` 的能力表）：
    // 内置项没有文件可覆盖；非能力项（icu / json 这类）装了也不归 RDS 管，不给按钮。
    if !entry.built_in && ability_of(&entry.name).is_some() {
        let reinstall = entry.on_disk || entry.is_installed();
        row = row.child(render_install_button(
            entry.name.clone(),
            reinstall,
            manager,
            busy,
        ));
    }

    // 只给「没登记过」的行装动作：别的偏差要按各自的原因处置，不是一个按钮能解决的
    if entry.drift.as_ref() == Some(&ExtensionDrift::UnregisteredOnDisk) {
        if busy {
            row = row.child(
                div()
                    .flex_none()
                    .text_color(theme.colors.muted_foreground)
                    .child(SharedString::from("处理中…".to_string())),
            );
        } else {
            let adopt_name = entry.name.clone();
            let adopt_manager = manager.clone();
            row = row.child(
                Button::new(SharedString::from(format!("ext-adopt-{}", entry.name)))
                    .ghost()
                    .label(tr("登记"))
                    .with_size(Size::XSmall)
                    .tooltip(tr("承认这个文件就是我要的：登记进表并记下指纹"))
                    .on_click(move |_, _, app| {
                        let name = adopt_name.clone();
                        adopt_manager.update(app, |this, cx| {
                            this.adopt_extension(name.clone(), cx)
                        });
                    }),
            );

            let discard_name = entry.name.clone();
            let discard_manager = manager.clone();
            row = row.child(
                Button::new(SharedString::from(format!("ext-discard-{}", entry.name)))
                    .ghost()
                    .label(if confirming { "确认移出" } else { "移出" })
                    .with_size(Size::XSmall)
                    .tooltip(if confirming {
                        "再点一次就删掉磁盘上的这个文件"
                    } else {
                        "删掉磁盘上的这个扩展文件（会要求再点一次确认）"
                    })
                    .on_click(move |_, _, app| {
                        let name = discard_name.clone();
                        discard_manager.update(app, |this, cx| {
                            // 两次点击分两个方法：第一次只置标记，第二次才删文件
                            let already_armed =
                                this.extensions.borrow().pending_discard.as_deref()
                                    == Some(name.as_str());
                            if already_armed {
                                this.confirm_discard(name.clone(), cx);
                            } else {
                                this.request_discard(name.clone(), cx);
                            }
                        });
                    }),
            );
        }
    }

    row
}

#[cfg(test)]
mod tests {
    use super::{
        DriftTone, ability_of, drift_tone, format_size, partition_entries, source_label,
        summary_line,
    };
    use engine::duckdb::extensions::{
        ExtensionDrift, ExtensionEntry, ExtensionInventory, ExtensionState,
    };

    fn entry(name: &str, drift: Option<ExtensionDrift>) -> ExtensionEntry {
        ExtensionEntry {
            name: name.to_string(),
            description: None,
            kernel_version: "v1.1.5".to_string(),
            platform: "windows_amd64".to_string(),
            source: "official".to_string(),
            install_path: None,
            size_bytes: None,
            sha256: None,
            registered: drift != Some(ExtensionDrift::UnregisteredOnDisk),
            reported: true,
            on_disk: drift != Some(ExtensionDrift::RegisteredMissingOnDisk),
            built_in: false,
            install_mode: Some("REPOSITORY".to_string()),
            installed_from: None,
            extension_version: None,
            signature_key_fingerprint: None,
            drift,
            last_error: None,
        }
    }

    /// 官方目录里列着、本机没装的一行
    fn catalog_entry(name: &str) -> ExtensionEntry {
        ExtensionEntry {
            reported: false,
            on_disk: false,
            registered: false,
            install_mode: Some("NOT_INSTALLED".to_string()),
            description: Some("Geospatial extension".to_string()),
            ..entry(name, None)
        }
    }

    #[test]
    fn missing_file_is_danger_the_rest_is_warning() {
        assert_eq!(
            drift_tone(&ExtensionDrift::RegisteredMissingOnDisk),
            DriftTone::Danger,
            "登记说能用、实际没有，用户会在用到时才发现，必须最醒目"
        );
        assert_eq!(
            drift_tone(&ExtensionDrift::KernelMismatch {
                registered: "v1.1.5".into(),
                running: "v1.1.6".into(),
            }),
            DriftTone::Warning
        );
        assert_eq!(
            drift_tone(&ExtensionDrift::UnregisteredOnDisk),
            DriftTone::Warning
        );
    }

    #[test]
    fn summary_line_counts_drift() {
        assert_eq!(
            summary_line(&ExtensionInventory::default()),
            "还没有任何 DuckDB 扩展"
        );
        let inventory = ExtensionInventory {
            entries: vec![
                entry("excel", None),
                entry(
                    "mysql_scanner",
                    Some(ExtensionDrift::RegisteredMissingOnDisk),
                ),
            ],
            notes: Vec::new(),
        };
        assert_eq!(
            summary_line(&inventory),
            "本机已装 2 个扩展，其中 1 项对不上"
        );
    }

    /// 目录行不能算进「已装」——这正是 2026-12-19 之前的错：chip 永远 5/5
    #[test]
    fn catalog_only_rows_are_not_counted_as_installed() {
        let inventory = ExtensionInventory {
            entries: vec![entry("excel", None), catalog_entry("spatial")],
            notes: Vec::new(),
        };
        assert_eq!(
            summary_line(&inventory),
            "本机已装 1 个扩展；官方目录另有 1 项未装"
        );
    }

    #[test]
    fn partition_keeps_uninstalled_abilities_in_the_actionable_group() {
        let entries = vec![
            catalog_entry("excel"),   // 能力，但没装 → 要留在能力区（否则没有安装按钮）
            catalog_entry("spatial"), // 非能力、没装 → 目录区
            entry("httpfs", None),    // 非能力、已装 → 其它已装区
            entry("mysql_scanner", Some(ExtensionDrift::UnregisteredOnDisk)),
        ];
        let (abilities, live, catalog) = partition_entries(&entries);
        let names = |rows: &[&ExtensionEntry]| {
            rows.iter().map(|e| e.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(names(&abilities), vec!["mysql_scanner", "excel"]);
        assert_eq!(names(&live), vec!["httpfs"]);
        assert_eq!(names(&catalog), vec!["spatial"]);
        assert_eq!(
            catalog[0].state(),
            ExtensionState::NotInstalled,
            "目录区只收「没装」的行"
        );
    }

    #[test]
    fn ability_lookup_only_knows_the_five() {
        assert!(ability_of("mysql_scanner").is_some(), "能力表用的是真名");
        assert!(ability_of("mysql").is_none(), "别名不该再出现在清单里");
        assert!(ability_of("spatial").is_none(), "官方目录里的其它项不是我们的能力");
    }

    #[test]
    fn size_is_formatted_without_lying_precision() {
        assert_eq!(format_size(None), "—");
        assert_eq!(format_size(Some(0)), "0 B");
        assert_eq!(format_size(Some(2048)), "2.0 KB");
        assert_eq!(format_size(Some(5 * 1024 * 1024)), "5.0 MB");
    }

    #[test]
    fn unknown_source_is_not_called_official() {
        assert_eq!(source_label("official"), "官方");
        assert_eq!(source_label("community"), "社区");
        assert_eq!(source_label("unknown"), "未登记");
    }
}
