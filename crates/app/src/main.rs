//! RdataStation v2 应用入口（App Shell）。
//!
//! 按 GPUI-kit 编码规范「初始化与 Root 所有权」：
//! 1. `gpui_kit::application().run` 启动；
//! 2. `app.run` 回调内先 `gpui_kit::init(cx)`，再加载设置 / 主题 / 快捷键；
//! 3. `open_window` 后，窗口第一层必须是 `Root::new(workspace, window, cx)`；
//! 4. App Shell 只组合 Feature crate 装配窗口，不承载业务逻辑；
//! 5. 工作台视图由 `rds-workbench::WorkbenchView` 提供。
//!
//! 启动装配顺序（与 `docs/architecture/settings/settings-crate-design.md` 对齐）：
//!   运行时数据根（TEMP 重定向 + 旧布局迁移）→ 全局系统库初始化 + 日志接线 →
//!   SettingsService::init → 主题目录 watch → 应用已保存主题模式 → 快捷键绑定。
//!
//! 数据根位置见 `docs/architecture/runtime/data-paths.md`：默认 = 可执行文件所在目录
//! （安装目录），`RDS_HOME` 可覆盖；日志见 `docs/architecture/runtime/logging.md`。

use std::collections::HashSet;

use analytics_resource::commands::{
    CheckoutSelected, ClearSearch, DeleteSelected, FocusSearch, OpenSelected, RenameSelected,
    RequestArchive, SelectAllRows,
};
use editor::commands::{
    CloseDocument, CopyGridSelection, ExecuteAll, ExecuteSql, FormatDocument, FunctionManual,
    NextBookmark, OpenDocument, PrevBookmark, SaveDocument, SaveDocumentAs, SignatureHelp,
    ToggleBookmark, ToggleComment, TriggerCompletion,
};
use gpui_kit::component::{Root, Theme, ThemeRegistry, TitleBar};
use gpui_kit::*;
use insight::commands::InsightRefresh;
use settings::commands::{CloseSettings, FocusSettingsSearch, OpenSettings, ToggleThemeMode};
use settings::model::AppearanceMode;
use settings::SettingsService;
use workbench::commands::{
    CloseProject, DraftNext, DraftPrev, FocusNavSearch, GenerateMock, NavClearSearch, NavCollapse,
    NavCommitStaged, NavDeleteToStaged, NavDown, NavEnd, NavExpand, NavHome, NavOpenProperties,
    NavPageDown, NavPageUp, NavRename, NavReorderDown, NavReorderUp, NavRevertAllStaged, NavUp,
    QuickOpenLocate, SaveConnection, ScratchpadCancelEdit, ScratchpadDelete, ScratchpadDown,
    ScratchpadNewFile, ScratchpadOpen, ScratchpadPaste, ScratchpadRename, ScratchpadSelectAll,
    ScratchpadUp, SwitchProject, TestConnection, ToggleQuickGoto, ToggleQuickOpen,
};
use workbench::WorkbenchView;

mod assets;
mod theme_pack;

/// 应用标识（系统通知的身份）
///
/// Windows 上没有这一步，`Notification::in_app_and_system()` 的系统通知会被**静默丢弃**
/// （gpui 文档：必须在开窗前、首次推送通知前调用一次）。macOS 侧需要打包成 .app 才生效。
const APP_IDENTIFIER: &str = "com.rdatastation.rds";
/// 系统通知里显示的应用名
const APP_NAME: &str = "RdataStation";

fn main() {
    // 0. Windows 控制台输出代码页切到 UTF-8（cp65001）：tracing stderr / eprintln! 的
    //    中文日志不再按系统 ANSI（cp936）渲染成乱码（文件与库层本就是 UTF-8，不受影响）。
    //    仅影响交互式控制台显示；重定向到文件 / 管道时 Rust 直接写 UTF-8 字节，无副作用。
    set_console_utf8();
    // 0. panic 落盘：真机 GUI 崩溃（尤其 `0xc0000409` 这类 fastfail）在终端之外什么都不留，
    //    事后只能靠“点了就没了”发梦。先装钩子，后面任何 panic 都有消息 + 回溯可查。
    install_panic_logger();
    // 0. 运行时数据根（设计见 docs/architecture/runtime/data-paths.md）：
    //    把进程的 TEMP / TMP / TMPDIR 指到 <RDS_HOME>/tmp。只改这一处，
    //    所有 `std::env::temp_dir()` 调用点（DuckDB spill / 联邦临时库 / 各处 scratch）
    //    自动落到数据根下，不必逐个改代码。
    //    必须在任何线程 / 运行时启动前调用，所以放在 main 的第一条语句。
    if let Err(e) = paths::install_process_temp_dir() {
        eprintln!("[startup] 临时目录重定向失败，继续用系统临时目录: {e}");
        // 治理（2026-10-30）：接线前的启动错误进缓冲，`init_logging` 成功后重放三层。
        engine::logging::startup::record(
            tracing::Level::WARN,
            format!("临时目录重定向失败，继续用系统临时目录: {e}"),
        );
    }
    if let Err(e) = paths::ensure_dirs() {
        eprintln!("[startup] 数据目录创建失败: {e}");
        engine::logging::startup::record(tracing::Level::ERROR, format!("数据目录创建失败: {e}"));
    }
    // 0b. 旧布局（%APPDATA%/RdataStation、%LOCALAPPDATA%/RdataStation、~/.rdatastation）
    //     的数据一次性搬进数据根：只补不盖，一次过（含密钥库，否则存量连接密码解不开）。
    let migration = paths::migrate_legacy_layout();
    if !migration.is_empty() {
        eprintln!("[startup] {}", migration.summary());
        engine::logging::startup::record(tracing::Level::INFO, migration.summary());
    }
    eprintln!(
        "[startup] 数据根 {}（来源：{}）",
        paths::home().display(),
        paths::home_origin().label()
    );
    // 0c. 元数据缓存指纹的族解析：同族的第二个驱动实现（如某一族的 SQLx 版）不在
    //     硬编码表里，不注入就会按实现 id 进指纹 → 同一物理库换一套实现即换一个缓存
    //     文件，展开退回实时内省。解析器**在调用时才查注册表**，所以放这里早于驱动
    //     注册也无妨。表内命中的历史映射不经过它（否则会把已修好的缓存再作废一次）。
    engine::persistence::metadata_identity::install_family_resolver(|impl_id| {
        engine::driver::DriverRegistry::get(impl_id)
            .and_then(|factory| factory.descriptor().target_database)
    });
    engine::logging::startup::record(
        tracing::Level::INFO,
        format!(
            "数据根 {}（来源：{}）",
            paths::home().display(),
            paths::home_origin().label()
        ),
    );

    // Windows 主线程默认 1 MiB 栈，而 GPUI 的视图树构建 / 布局 / 事件派发在 debug
    // 构建下递归较深，会在运行期以 `thread 'main' has overflowed its stack` 崩溃
    // （窗口短暂出现后消失／点入口无反应）。把应用主循环放到专用大栈线程执行。
    //
    // `RDS_UI_STACK_MB` 可覆盖（诊断用）：真机“点一下就崩”时，先用它验证
    // “是不是栈不够”（调大就好 = 深度问题；调大照样崩 = 递归/其它原因），
    // 改一行环境变量即可，不必重编。
    let stack_mb = std::env::var("RDS_UI_STACK_MB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|mb| *mb >= 16)
        .unwrap_or(64);
    let handle = std::thread::Builder::new()
        .name("rds-app-main".to_string())
        .stack_size(stack_mb * 1024 * 1024)
        .spawn(run_app)
        .expect("failed to spawn app main thread");
    if let Err(e) = handle.join() {
        eprintln!("[startup] 应用主线程异常退出: {e:?}");
        std::process::exit(1);
    }
}

/// 把 panic 消息 + 回溯落到 `<RDS_HOME>/logs/panic-<unix时间>.log`。
///
/// 为何需要：GUI 进程被点着把窗口关掉时，终端里那一屏 panic 很容易随会话一起丢；
/// 而 `0xc0000409`（fastfail）连“进程退出原因”都不给。落一份磁盘日志，
/// 用户只要复现一次，开发者就能直接拿到栈（本仓已有这个口径：真机报错要能附日志）。
///
/// 失败不阻断（best-effort）：写日志本身出错时只往 stderr 说一句，不能因为写日志
/// 而把原本的 panic 信息也弄丢。
fn install_panic_logger() {
    // 保留默认输出（stderr）：终端里仍然能看到熟悉的 panic 段。
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default_hook(info);
        let dir = paths::home().join("logs");
        let body = format!(
            "thread: {}\n{info}\n\n{}",
            std::thread::current().name().unwrap_or("<unnamed>"),
            std::backtrace::Backtrace::force_capture(),
        );
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            eprintln!("[panic] 建日志目录失败（只走 stderr）: {e}");
            return;
        }
        if let Err(e) = std::fs::write(dir.join(format!("panic-{secs}.log")), body) {
            eprintln!("[panic] 写 panic 日志失败（只走 stderr）: {e}");
        }
    }));
}

/// 应用主循环（运行于大栈线程，见 `main`）。
fn run_app() {
    // 注册资产源：gpui-kit 组件与 IconName 的 SVG 均从 AssetSource 加载，
    // 未注册时所有图标静默渲染为空（元素在但看不到）。
    // 本仓的 [`assets::AppAssets`] 在内置资产前多查一层**运行时品牌包**
    // （`<RDS_HOME>/icons/db/<type_id>.svg`）：数据库品牌标是厂商注册商标、不随包发布，
    // 用户丢文件即生效，没放就回落到内置通用图标（见 `docs/architecture/ui/db-icons.md`）。
    gpui_kit::application()
        .with_assets(assets::AppAssets)
        .run(move |cx| {
            // 日志级别变更的出口：设置层与 engine 互不依赖（依赖只向下），装配点在这里。
            // 设置页改级别 → 落盘 + 调这个 sink → 日志系统 reload（即时生效，不用重启）。
            settings::install_log_level_sink(|level| {
                if let Err(e) = engine::reload_log_level(level.as_str()) {
                    eprintln!("[startup] 日志级别切换失败: {e}");
                }
            });
            // 洞察内存上限变更的出口：设置页改上限 → 落盘 + 调这个 sink →
            // 分析引擎连接级设置即时生效（不重启；进入洞察时装配还会兜底对齐一次）。
            settings::install_insight_memory_limit_sink(
                engine::duckdb::DuckDBManager::apply_memory_limit_mb,
            );
            // 语句超时变更的出口：设置页改超时 → 落盘 + 调这个 sink → 分析实例换默认超时
            // （只影响之后开始的语句；进入洞察时装配还会兜底对齐一次）。
            settings::install_insight_statement_timeout_sink(|ms| {
                if let Err(e) = engine::services::duckdb_service::DuckDbService::apply_statement_timeout_ms(
                    ms.max(0) as u64,
                ) {
                    eprintln!("[startup] 语句超时应用失败: {e}");
                }
            });
            // SQL 分析三开关的出口：设置页改开关 → 落盘 + 调这个 sink →
            // `rds_sql::analysis` 的进程内偏好即时生效（语言服务读侧无锁，下一帧就换口径）。
            settings::install_sql_analysis_sink(
                |semantic_diagnostics, predicate_pushdown, hover_scope| {
                    engine::sql::set_prefs(engine::sql::AnalysisPrefs {
                        semantic_diagnostics,
                        predicate_pushdown,
                        hover_scope,
                    });
                },
            );
            // SQL 格式化设置页实时预览的出口（2026-11-19）：settings 不依赖 engine /
            // editor，格式化计算在这里桥接——设置页改旋钮 → 重渲 → 回调重算，预览
            // 即时变化。映射与编辑器格式化共用同一份纯函数（口径永远一致）。
            settings::install_sql_format_preview(|prefs| {
                let options = editor::support::format::options_from_settings(prefs);
                engine::sql::SqlEngine::format_report(
                    editor::support::format::PREVIEW_SAMPLE_SQL,
                    engine::sql::SqlDialect::Ansi,
                    options,
                )
                .text
            });
            // 退出前把最后一批日志落库：库侧是"每 100 条或每 1 秒"批量提交，
            // 不等这一下，关窗口前最后 1 秒的记录就没了。
            // `Subscription` **一 drop 就退订**（gpui 语义），所以必须 forget —— 钩子要活到进程结束。
            std::mem::forget(cx.on_app_quit(|_cx| async {
                // 通知历史是节流落盘的（空闲 500ms 才写），退出时补一次，
                // 否则最后一批通知会随进程一起丢掉。
                notification::flush_now();
                let _ = engine::flush_logs().await;
            }));

            // 0. 全局系统库（global.db / analytics.duckdb）：M3 连接、M4 元数据
            //    与工作台列表的共同持久化根，必须在任何 Feature 读取前完成初始化。
            init_global_system();

            gpui_kit::init(cx);

            // 系统通知身份：必须早于任何窗口与任何通知推送（Windows 上缺它 = 系统通知静默失效）。
            cx.set_app_identity(APP_IDENTIFIER, APP_NAME);

            // 1. 设置：加载 <RDS_HOME>/config/settings.json 为 global。
            SettingsService::init(cx);
            // 1a. 主题方案（包）变更出口：设置页改「外观 → 主题方案」后由它即时重装
            //     （主题 + 产品 token 必须成对换；只换一半会残留上一包的语义色）。
            settings::install_theme_pack_sink(apply_theme_pack_state);
            // 1b. 把落盘的 SQL 分析三开关推给 `rds_sql::analysis`（sink 只管后续变更，
            //     首帧要的是"启动即按设置生效"，不能等用户进设置页改一次才对准）。
            {
                let prefs = SettingsService::sql_analysis(cx);
                engine::sql::set_prefs(engine::sql::AnalysisPrefs {
                    semantic_diagnostics: prefs.semantic_diagnostics,
                    predicate_pushdown: prefs.predicate_pushdown,
                    hover_scope: prefs.hover_scope,
                });
            }

            // 2. 主题资产：先同步加载目录内主题并接入 `Theme`，保证首帧即为 RDS 配色。
            //    （`watch_dir` 为异步加载，若仅依赖它，窗口创建早于加载完成时会停留在
            //    gpui-kit 默认主题，表现为全局颜色与设计不符。）
            // 目录取值见 `paths::assets_dir()`：发布包取**可执行文件同级** `assets/`，
            // 开发期回退仓库的 `assets/`（编译期路径在用户机上不存在，不能只认它）。
            let themes_dir = paths::assets_dir().join("themes");
            load_theme_assets(&themes_dir, cx);
            attach_rds_theme(&themes_dir, cx);
            // 2b. 产品语义 token（gpui-kit 固定语义面之外的角色）。
            attach_product_tokens(&themes_dir, cx);

            // 3. 主题目录监听（热更新）：文件变更后重新接入并刷新窗口。
            //    注意：`set_theme_mode` 会从主题配置重载 `font_size`（资产声明 16px），
            //    因此这里必须**重应用设置里的字号**，否则热更新会把用户的字号档位打回默认。
            let _ = ThemeRegistry::watch_dir(themes_dir, cx, move |cx| {
                // 热更新与「设置页换主题方案」走同一条重装路径（避免两处口径漂移）。
                apply_theme_pack_state(cx);
                cx.refresh_windows();
            });

            // 4. 应用已保存的主题模式（明 / 暗 / 跟随系统），与 settings 外观节一致。
            //    `system` 走 `Theme::sync_system_appearance`：首帧即按系统外观取主题。
            let mode = SettingsService::theme_mode(cx);
            SettingsService::set_theme_mode(mode, None, cx);

            // 4b. 应用已保存的界面字号：主题字号（global）+ 现有窗口 rem 基准同步。
            //     新窗口在 `open_window` 回调里再同步一次 rem（窗口创建默认 16px，
            //     不设会与主题字号脱节，rem 系布局就不缩放）。
            SettingsService::set_font_size(SettingsService::font_size(cx), None, cx);

            // 4c. 应用已保存的界面语言：同步 `shared::i18n` 全局（`tr()` 查表基准）。
            SettingsService::set_locale(SettingsService::locale(cx).code(), None, cx);

            // 5. 快捷键：Quick Open（Ctrl+P）、设置（Ctrl+,）。
            //    Quick Open 触发后由 workbench 的 key_context("workbench") on_action 处理。
            //    A10：编辑器键位绑在 key_context("editor")（面板根元素）上——
            //    只有焦点在工作区编辑面板内才生效，不抢导航树/草稿箱的同名键。
            cx.bind_keys([
                KeyBinding::new("ctrl-p", ToggleQuickOpen, Some("workbench")),
                // 「跳转到对象」档（仅元数据、主动作回树定位），与默认档共用浮层通道。
                KeyBinding::new("ctrl-shift-o", ToggleQuickGoto, Some("workbench")),
                // 浮层里的 `⌥↵`：在导航树中定位选中的元数据命中（只有元数据行可定位）。
                // 绑在 workbench 而不是浮层自己的 context：浮层不单独占 key_context，
                // 它渲染在工作台根下，焦点链会穿过工作台根到这个 on_action。
                KeyBinding::new("alt-enter", QuickOpenLocate, Some("workbench")),
                KeyBinding::new("ctrl-, ", OpenSettings, Some("workbench")),
                // 主题切换（明 / 暗 / 跟随系统）：显式模式两态切换；
                // 跟随系统时反切到显式对侧（一次按键即脱离跟随）。
                KeyBinding::new("ctrl-shift-l", ToggleThemeMode, Some("workbench")),
                // 设置页内（更深的 key_context 先拿到键）：`Esc` 关闭、`Ctrl+F` 聚焦搜索。
                // 与 workbench 的 `Ctrl+F`（聚焦数据源导航搜索）不冲突——那只在设置页外生效。
                KeyBinding::new("escape", CloseSettings, Some("settings")),
                KeyBinding::new("ctrl-f", FocusSettingsSearch, Some("settings")),
                // A10 编辑器：保存 / 行注释开关 / 关闭当前文档。
                // `Ctrl+F` 不在其中：内核（Input context）已绑 `input::Search`，键位先由内核拿到；
                // 编辑器查找（A11）落地后再定归属，**没实现就不宣传**。
                KeyBinding::new("ctrl-s", SaveDocument, Some("editor")),
                KeyBinding::new("ctrl-/", ToggleComment, Some("editor")),
                KeyBinding::new("ctrl-w", CloseDocument, Some("editor")),
                // A9 文档级：`Ctrl+O` 打开文件 / `Ctrl+Shift+S` 另存为（都弹系统文件对话框，
                // 由 `WorkbenchView` 处理）。两键内核都没占用（已核对 `input/base/state.rs`；
                // `Ctrl+O` 只被组件库的命令面板绑在 `Command` context 上，与本 context 不冲突）。
                KeyBinding::new("ctrl-o", OpenDocument, Some("editor")),
                KeyBinding::new("ctrl-shift-s", SaveDocumentAs, Some("editor")),
                // A14 执行：`Ctrl+Enter` = 选区优先 / 否则当前语句；`Ctrl+Shift+Enter` = 全部。
                // 这两个键内核没有占用（已核对 `input/base/state.rs` 的 `init`）。
                KeyBinding::new("ctrl-enter", ExecuteSql, Some("editor")),
                KeyBinding::new("ctrl-shift-enter", ExecuteAll, Some("editor")),
                // B10 格式化：`Ctrl+Shift+F`（A10 表里预留给它的键，已核对内核未占用）
                KeyBinding::new("ctrl-shift-f", FormatDocument, Some("editor")),
                // 【#54-C5】函数手册：`Ctrl+Shift+M`（已核对内核与 editor 现有键位无冲突）
                KeyBinding::new("ctrl-shift-m", FunctionManual, Some("editor")),
                // 【#54-C4】签名帮助：`Ctrl+Shift+Space`（已核对：内核无 `ctrl-shift-space`，
                // 项目内仅 `ctrl-space` 被 TriggerCompletion 占用，Shift 档空闲）
                KeyBinding::new("ctrl-shift-space", SignatureHelp, Some("editor")),
                // 【B9 切片二】手动补全：`Ctrl+Space`（内核没占用：grep 过 `input/` 下的 `ctrl-space` /
                // `"space"` 均为空；打字触发那条路由内核自己管，这条只是“再请一次候选”）
                KeyBinding::new("ctrl-space", TriggerCompletion, Some("editor")),
                // 【书签】`Ctrl+Shift+B` 切换当前行 / `F8` 下一个 / `Shift+F8` 上一个
                // （书签不改文本，只读文档也可用；键位已核对：editor context 与内核均无占用）
                KeyBinding::new("ctrl-shift-b", ToggleBookmark, Some("editor")),
                KeyBinding::new("f8", NextBookmark, Some("editor")),
                KeyBinding::new("shift-f8", PrevBookmark, Some("editor")),
                // 【B14】结果网格里的 `Ctrl+C` = 复制选中的一格 / 一整行。**另一个 context**：
                // 它只挂在结果网格那层元素上，所以编辑区里按 `Ctrl+C` 仍是内核的文本复制
                // ——两个 context 互不覆盖（配对处见 `commands::RESULT_GRID_CONTEXT` 的注释）
                KeyBinding::new(
                    "ctrl-c",
                    CopyGridSelection,
                    Some(editor::commands::RESULT_GRID_CONTEXT),
                ),
                // 【撤销/重做】结果网格里的 `Ctrl+Z` / `Ctrl+Shift+Z` = 撤销 / 重做单元格编辑。
                // 同样挂在网格上下文上：编辑框内 `Ctrl+Z` 由输入内核先处理（撤销输入），
                // 只有焦点在网格（非编辑框）时才走到这两个动作。
                KeyBinding::new(
                    "ctrl-z",
                    editor::commands::UndoResultEdit,
                    Some(editor::commands::RESULT_GRID_CONTEXT),
                ),
                KeyBinding::new(
                    "ctrl-shift-z",
                    editor::commands::RedoResultEdit,
                    Some(editor::commands::RESULT_GRID_CONTEXT),
                ),
                // 【第 59 批】结果网格的 `ENTER`（进入行内编辑）/ `Ctrl+反引号`（切换表示）。
                // 对齐 DBeaver `plugin.xml:1072` 的 `CMD_ROW_EDIT_INLINE`（`ENTER`）与
                // `:1059` 的 `CMD_SWITCH_PRESENTATION`（`Ctrl+反引号`），同挂在网格上下文上：
                // 焦点在编辑框时 `ENTER` 由输入内核先处理（提交），不会重复进入编辑。
                KeyBinding::new(
                    "enter",
                    editor::commands::EnterCellEdit,
                    Some(editor::commands::RESULT_GRID_CONTEXT),
                ),
                KeyBinding::new(
                    "ctrl-`",
                    editor::commands::CycleResultPresentation,
                    Some(editor::commands::RESULT_GRID_CONTEXT),
                ),
                // 【第 68 批】结果网格的 `Ctrl+S` = 提交待提交变更
                // （DBeaver `CMD_APPLY_CHANGES`，`plugin.xml:1082`）。同一个键在 `editor`
                // context 是「保存文档」：网格这层更深，焦点在网格时先命中
                // （`database-nav` 的 `NavCommitStaged` 已在用这个模式）。
                KeyBinding::new(
                    "ctrl-s",
                    editor::commands::CommitResultChanges,
                    Some(editor::commands::RESULT_GRID_CONTEXT),
                ),
                // 【第 69 批】行级键位组（DBeaver `plugin.xml:1073/1075/1079/1077/1078`，
                // context 都是 `...resultset.focused`）：
                // `ALT+INSERT` 新增行 / `CTRL+ALT+INSERT` 复制行 / `ALT+DELETE` 删除行 /
                // `CTRL+D` 上一行填当前行 / `CTRL+ALT+D` 下一行填当前行。
                // 只读 / 无当前行 / 已删行 / 越界时由宿主留状态栏提示，不静默吞键。
                KeyBinding::new(
                    "alt-insert",
                    editor::commands::InsertResultRow,
                    Some(editor::commands::RESULT_GRID_CONTEXT),
                ),
                KeyBinding::new(
                    "ctrl-alt-insert",
                    editor::commands::DuplicateResultRow,
                    Some(editor::commands::RESULT_GRID_CONTEXT),
                ),
                KeyBinding::new(
                    "alt-delete",
                    editor::commands::DeleteResultRow,
                    Some(editor::commands::RESULT_GRID_CONTEXT),
                ),
                KeyBinding::new(
                    "ctrl-d",
                    editor::commands::CopyRowValuesFromAbove,
                    Some(editor::commands::RESULT_GRID_CONTEXT),
                ),
                KeyBinding::new(
                    "ctrl-alt-d",
                    editor::commands::CopyRowValuesFromBelow,
                    Some(editor::commands::RESULT_GRID_CONTEXT),
                ),
                // 【第 70 批】取数与跳转（`plugin.xml:1069` / `:1091`，context 都是
                // `...resultset.focused`）：
                // `CTRL+ALT+N` = `CMD_FETCH_PAGE` → `readNextSegment()`（取下一段，
                // 与状态栏「获取数据」钮同一条路）；`CTRL+G` = `CMD_GO_TO_ROW` →
                // `GotoLineDialog`（本仓落到状态栏那口常驻行号框，`ENTER` 后焦点回网格）。
                // 两条都只挂网格 context：`ctrl-g` 在本仓此前没有绑定，不覆写任何既有键。
                KeyBinding::new(
                    "ctrl-alt-n",
                    editor::commands::FetchNextSegment,
                    Some(editor::commands::RESULT_GRID_CONTEXT),
                ),
                KeyBinding::new(
                    "ctrl-g",
                    editor::commands::FocusRowJump,
                    Some(editor::commands::RESULT_GRID_CONTEXT),
                ),
                // 【第 72 批】`CTRL+SHIFT+=` = `CMD_FETCH_ALL` → `readAllData()`
                // （`plugin.xml:1070`）。DBeaver 点下去先过 `CONFIRM_RS_FETCH_ALL` 确认
                // （`ResultSetViewer:4433-4440`），本仓同序：键只送 `AskFetchAll`，
                // 弹确认浮层 → 用户点「继续」才真取。键名写物理键 `=`（shift 下打出 `+`，
                // gpui 的 `Keystroke` 比的是规范化键名 + 修饰位，`platform/keystroke.rs:112`）。
                KeyBinding::new(
                    "ctrl-shift-=",
                    editor::commands::FetchAllData,
                    Some(editor::commands::RESULT_GRID_CONTEXT),
                ),
                // 【第 74 批】`CTRL+R` = `CMD_REJECT_CHANGES` → `rejectChanges()`
                // （`plugin.xml:1083`；`ResultSetHandlerMain:313-314`）。DBeaver 在
                // `!isDirty()` 时静默 return（`ResultSetViewer:4787-4789`），本仓键位层
                // 留一句「没有可撤销的变更」（第 69 批口径）。回滚不写源库，所以不绑
                // `editable` 前置（与 `ctrl-s` 提交不同）。
                KeyBinding::new(
                    "ctrl-r",
                    editor::commands::RejectPendingChanges,
                    Some(editor::commands::RESULT_GRID_CONTEXT),
                ),
                // 【第 75 批】`CTRL+SHIFT+G` = `CMD_GO_TO_COLUMN` → `askForColumnToGo`
                // （`plugin.xml:1090`；`ResultSetHandlerMain:526-534`）。与 `CTRL+G` 的
                // 行号跳转成对：那条复用状态栏常驻行号框，这条开面板内浮层（列名 /
                // 1 基序号二选一）。`ctrl-shift-g` 此前没有绑定，不覆写任何既有键。
                KeyBinding::new(
                    "ctrl-shift-g",
                    editor::commands::GotoColumn,
                    Some(editor::commands::RESULT_GRID_CONTEXT),
                ),
                // 【第 76 批】`CTRL+ALT+C` / `CTRL+ALT+R` = `CMD_SELECT_COLUMNS` /
                // `CMD_SELECT_ROWS`（`plugin.xml:1088/1089`；两个 action 都在
                // `SpreadsheetCommandHandler:106-131`，不进 `ResultSetHandlerMain`）。
                // 语义是「把当前格所在的整列 / 整行选成单元格」；本仓单区域选区，等价表达
                // 取组件整列 / 整行选中。两个键此前都没绑定（已占的 ctrl-alt 只有 d / n /
                // insert），不覆写任何既有键。
                KeyBinding::new(
                    "ctrl-alt-c",
                    editor::commands::SelectCurrentColumn,
                    Some(editor::commands::RESULT_GRID_CONTEXT),
                ),
                KeyBinding::new(
                    "ctrl-alt-r",
                    editor::commands::SelectCurrentRow,
                    Some(editor::commands::RESULT_GRID_CONTEXT),
                ),
                // 【第 77 批】`CTRL+ALT+SHIFT+T` = `CMD_FOCUS_FILTER` →
                // `ResultSetViewer.switchFilterFocus()`（`plugin.xml:1058`；
                // `ResultSetHandlerMain:179-181`）。双向：筛选框有焦点就交回呈现，否则交到
                // 筛选框。**挂面板层 context**（上游同一条也绑 `...resultset` 而不是
                // `...resultset.focused`）——焦点已经在筛选框里时也要能命中，否则「切回来」
                // 那一半按不到。
                KeyBinding::new(
                    "ctrl-alt-shift-t",
                    editor::commands::SwitchFilterFocus,
                    Some(editor::commands::RESULT_PANEL_CONTEXT),
                ),

                // 【第 78 批】`ALT+SHIFT+H` / `ALT+SHIFT+T` = `CMD_HIDE_COLUMNS` /
                // `CMD_SHOW_COLUMNS`（`plugin.xml:1096/1097`；
                // `SpreadsheetCommandHandler:174-194 / 195-212`）。上游这两条挂的是整块面板的
                // `...ui.context.resultset`，这里同口径挂面板层——焦点在筛选框或侧栏里也能按到。
                KeyBinding::new(
                    "alt-shift-h",
                    editor::commands::HideCurrentColumn,
                    Some(editor::commands::RESULT_PANEL_CONTEXT),
                ),
                KeyBinding::new(
                    "alt-shift-t",
                    editor::commands::ShowHiddenColumns,
                    Some(editor::commands::RESULT_PANEL_CONTEXT),
                ),
                // 【第 79 批】`ALT+SHIFT+C` = `CMD_COPY_COLUMN_NAMES`（`plugin.xml:1095`；
                // `ResultSetHandlerMain:333-375`）。上游同样挂整块面板的
                // `...ui.context.resultset`，这里跟第 78 批一样挂面板层。
                KeyBinding::new(
                    "alt-shift-c",
                    editor::commands::CopyColumnNames,
                    Some(editor::commands::RESULT_PANEL_CONTEXT),
                ),
                // 【第 80 批】`ALT+SHIFT+F` = `CMD_FILTER_EDIT_SETTINGS`（`plugin.xml:1094`；
                // `ResultSetHandlerMain:546-549` → `showFilterSettingsDialog()`）。上游同样挂
                // 整块面板的 `...ui.context.resultset`，这里跟第 78/79 批一样挂面板层。
                KeyBinding::new(
                    "alt-shift-f",
                    editor::commands::OpenFilterSettings,
                    Some(editor::commands::RESULT_PANEL_CONTEXT),
                ),
                // 【第 82 批】`F7` / `CTRL+7` = `CMD_TOGGLE_PANELS`
                // （`plugin.xml:1084/1085`；`ResultSetHandlerMain:167-169` →
                // `ResultSetViewer.showPanels(!isPanelsVisible(), true, true)`）。
                // 上游 contextId 同样是整块 `...ui.context.resultset`，这里跟第 78-80 批
                // 一样挂面板层——焦点在网格或筛选框里都按得到。
                KeyBinding::new(
                    "f7",
                    editor::commands::TogglePanels,
                    Some(editor::commands::RESULT_PANEL_CONTEXT),
                ),
                KeyBinding::new(
                    "ctrl-7",
                    editor::commands::TogglePanels,
                    Some(editor::commands::RESULT_PANEL_CONTEXT),
                ),
                // 【第 83 批】`CTRL+ALT+F2..F6` = `CMD_TOGGLE_PANEL` + `panelId`
                // （`plugin.xml:1099-1113`；handler `ResultSetHandlerTogglePanel:64-81`：
                // 该页可见 → `closePanel`，否则 `activatePanel(id, true, true)`）。
                // 五条都是同一命令加不同 `panelId`；gpui 侧改为五条零参 action（见
                // `edit_cmds.rs::dispatch_toggle_panel` 的取舍说明）。上游 contextId 仍是整块
                // `...ui.context.resultset`，故与第 78-82 批一样挂面板层。
                // 顺序照上游：F2 值详情、F3 引用、F4 列浏览器（metadata）、F5 分组、F6 计算。
                // `CTRL+SHIFT+F2..F6`（`activatePanel` 那组键位）不在本批范围，见文档「遗留」。
                KeyBinding::new(
                    "ctrl-alt-f2",
                    editor::commands::ToggleValuePanel,
                    Some(editor::commands::RESULT_PANEL_CONTEXT),
                ),
                KeyBinding::new(
                    "ctrl-alt-f3",
                    editor::commands::ToggleReferencePanel,
                    Some(editor::commands::RESULT_PANEL_CONTEXT),
                ),
                KeyBinding::new(
                    "ctrl-alt-f4",
                    editor::commands::ToggleBrowserPanel,
                    Some(editor::commands::RESULT_PANEL_CONTEXT),
                ),
                KeyBinding::new(
                    "ctrl-alt-f5",
                    editor::commands::ToggleGroupPanel,
                    Some(editor::commands::RESULT_PANEL_CONTEXT),
                ),
                KeyBinding::new(
                    "ctrl-alt-f6",
                    editor::commands::ToggleStatsPanel,
                    Some(editor::commands::RESULT_PANEL_CONTEXT),
                ),
                // 【第 60 批】同一条 `Ctrl+反引号` 再绑到**面板层**上下文：文本态下网格
                // 整块不渲染，网格 context 不在焦点路径上；焦点落在面板根时靠这条命中
                // （两层同时匹配时 gpui 按 context 深度取更深的网格那条，不会切两次）。
                KeyBinding::new(
                    "ctrl-`",
                    editor::commands::CycleResultPresentation,
                    Some(editor::commands::RESULT_PANEL_CONTEXT),
                ),
                // M8 洞察：`Ctrl+Shift+R` = 重算当前目标的画像。键位绑在 `insight` context 上
                // （面板根元素的 `key_context`），只有焦点在洞察面板内才生效，
                // 不抢其它面板的同名键。
                KeyBinding::new("ctrl-shift-r", InsightRefresh, Some("insight")),
                // M7 Mock：`Ctrl+Enter` = 生成当前草稿（中央「Mock · {表}」tab 的 key_context）。
                // 与编辑器同在 Ctrl+Enter 上不冲突：两者的 context 不同（那里是「执行 SQL」），
                // 且结果表 tab 上该动作无意义（D38：要改就回草稿改完再生成）。
                KeyBinding::new("ctrl-enter", GenerateMock, Some("mock-detail")),
                // A11 查找 / 替换**不注册键位**：`Ctrl+F` / `Ctrl+H` 是编辑器内核自己的能力
                // （`input::Search` / `input::Replace` → 组件库的查找面板），内核在 `Input`
                // context 里先拿到按键，应用层再绑只会重复。焦点不在编辑器内时，
                // `Ctrl+F` 仍落到工作台的“聚焦数据源导航搜索”（另一个 context）。
                // M4 数据源导航：聚焦搜索框（先切到数据源面板并展开左侧 Dock）。
                KeyBinding::new("ctrl-f", FocusNavSearch, Some("workbench")),
                // M4 导航树键盘导航（仅当焦点在导航面板内时生效）。
                KeyBinding::new("up", NavUp, Some("database-nav")),
                KeyBinding::new("down", NavDown, Some("database-nav")),
                KeyBinding::new("right", NavExpand, Some("database-nav")),
                KeyBinding::new("left", NavCollapse, Some("database-nav")),
                KeyBinding::new("f4", NavOpenProperties, Some("database-nav")),
                KeyBinding::new("enter", NavOpenProperties, Some("database-nav")),
                // F2 重命名：选中连接 → 编辑对话框（`database-nav` 专属，与草稿箱/资产库的 F2 不冲突）。
                KeyBinding::new("f2", NavRename, Some("database-nav")),
                // S4-② 键盘补全：Home/End 跳首尾、PageUp/PageDown 翻页（仅导航面板焦点内生效）。
                KeyBinding::new("home", NavHome, Some("database-nav")),
                KeyBinding::new("end", NavEnd, Some("database-nav")),
                KeyBinding::new("pageup", NavPageUp, Some("database-nav")),
                KeyBinding::new("pagedown", NavPageDown, Some("database-nav")),
                // 清空搜索框（只清搜索词，facet 筛选不动；语义与资产库的 `Esc` 一致）。
                KeyBinding::new("escape", NavClearSearch, Some("database-nav")),
                // 条目重排（对齐 VS Code 的 Alt+↑/↓）：只改顺序，不改光标位置。
                KeyBinding::new("alt-up", NavReorderUp, Some("database-nav")),
                KeyBinding::new("alt-down", NavReorderDown, Some("database-nav")),
                // B6 staged：`Delete` 把当前选中对象加入待提交删除清单（单项确认后入队）；
                // `Ctrl+Z` 撤销全部待提交变更；`Ctrl+S` 打开汇总确认对话框提交清单。三者只在
                // database-nav 焦点内生效——`delete` 的 scratchpad / analytics-resource 绑定、
                // `ctrl-z` 的结果网格绑定、`ctrl-s` 的编辑器保存绑定都在各自更深 context，互不抢占。
                KeyBinding::new("delete", NavDeleteToStaged, Some("database-nav")),
                KeyBinding::new("ctrl-z", NavRevertAllStaged, Some("database-nav")),
                KeyBinding::new("ctrl-s", NavCommitStaged, Some("database-nav")),
                // M5 草稿箱：全选 / 重命名 / 删除 / 取消编辑 / 树内导航 / 粘贴（仅当焦点在草稿箱面板内时生效）。
                KeyBinding::new("ctrl-a", ScratchpadSelectAll, Some("scratchpad")),
                KeyBinding::new("f2", ScratchpadRename, Some("scratchpad")),
                KeyBinding::new("delete", ScratchpadDelete, Some("scratchpad")),
                KeyBinding::new("escape", ScratchpadCancelEdit, Some("scratchpad")),
                KeyBinding::new("up", ScratchpadUp, Some("scratchpad")),
                KeyBinding::new("down", ScratchpadDown, Some("scratchpad")),
                KeyBinding::new("enter", ScratchpadOpen, Some("scratchpad")),
                KeyBinding::new("ctrl-n", ScratchpadNewFile, Some("scratchpad")),
                // 粘贴剪贴板里的草稿（剪切 → 移动，复制 → 递归复制）。内联重命名输入
                // 有自己的 `ctrl-v`（文本粘贴），Input 在更深层先消费按键；处理器另做
                // 「编辑态早退」兜底，不会把文本粘贴误当草稿粘贴。
                KeyBinding::new("ctrl-v", ScratchpadPaste, Some("scratchpad")),
                // M6 资产库（仅当焦点在资产库面板内时生效）：`Ctrl+F` 聚焦搜索 /
                // `Esc` 清搜索词 / `Delete` 移入回收站。`Ctrl+F` 与 workbench 的
                // 「聚焦数据源导航搜索」、设置页的同名键均不冲突——各自绑在更深的
                // context 上，只在对应面板内生效（与设置页的注释同一口径）。
                // 行漫游（`↑↓`）与打开（`Enter`）由列表组件自己的选中 / 确认通道处理。
                KeyBinding::new("ctrl-f", FocusSearch, Some("analytics-resource")),
                KeyBinding::new("escape", ClearSearch, Some("analytics-resource")),
                KeyBinding::new("delete", DeleteSelected, Some("analytics-resource")),
                // 全选可见行（多选态；行的多选手势见 `classify_row_click`）。
                KeyBinding::new("ctrl-a", SelectAllRows, Some("analytics-resource")),
                // 重命名显示名（原型 §2.3 / §9）：只改 `project.db` 里的名字，`resources/`
                // 下的文件名与路径不动——想改文件名要先取回再归档（原型 §1 原则 2）。
                KeyBinding::new("f2", RenameSelected, Some("analytics-resource")),
                // 打开（只读）（原型 §9 的 `Enter` 走列表确认通道，`Ctrl+O` 是给
                // 焦点不在行上时留的等价入口：同一条 `OpenSelected`，同一套判据）。
                KeyBinding::new("ctrl-o", OpenSelected, Some("analytics-resource")),
                // 取回（检出）为工作副本（原型 §4.5；与右键「取回（检出）…」同一动作，
                // 用 `Ctrl+Shift+O` 与「打开」成对，避免占用 `Ctrl+C` 一类通用键）。
                KeyBinding::new("ctrl-shift-o", CheckoutSelected, Some("analytics-resource")),
                // 归档入口：落到面板头 `＋▾` 的第二项「从本地文件归档…」（处理器里写明
                // "动作没有选菜单这一步，落到本地文件那条"）。草稿挑选那条没有键，草稿箱
                // （`scratchpad` context）也**没有**同名键——它只绑了
                // `ctrl-a` / `f2` / `delete` / `escape` / `up` / `down` / `enter` / `ctrl-n` / `ctrl-v`。
                KeyBinding::new("ctrl-shift-a", RequestArchive, Some("analytics-resource")),
                // M1 项目管理：切换项目（回选择器）/ 关闭项目。
                KeyBinding::new("ctrl-shift-p", SwitchProject, Some("workbench")),
                KeyBinding::new("ctrl-shift-w", CloseProject, Some("workbench")),
                // M3 连接对话框（独立于 workbench 的元素层）：
                // 仅在对话框容器的 key_context("connection-dialog") 内生效；
                // Ctrl+Enter 保存（= 旧 `secondary-enter`；gpui-pre 0.3.10 静态绑定
                // 不再解析 `secondary-` 前缀——动态解析需 `KeyBinding::load` 按 OS 解析，
                // Windows/Linux 下 Ctrl+Enter 语义一致，直接写显式键）。
                KeyBinding::new("ctrl-enter", SaveConnection, Some("connection-dialog")),
                KeyBinding::new("ctrl-t", TestConnection, Some("connection-dialog")),
                KeyBinding::new("up", DraftPrev, Some("connection-dialog")),
                KeyBinding::new("down", DraftNext, Some("connection-dialog")),
            ]);

            cx.spawn(async move |cx| {
                // 启动门禁：主密码档未解锁时先开解锁窗（成功回调里再开主窗口）。
                // 语义与「为什么没有跳过入口」见 `unlock.rs` 文件头。
                let unlock_first = workbench::unlock::needs_unlock();
                cx.update(|cx| {
                    if unlock_first {
                        let on_unlocked: std::rc::Rc<dyn Fn(&mut App)> =
                            std::rc::Rc::new(open_main_window);
                        workbench::unlock::open_unlock_window(cx, on_unlocked);
                    } else {
                        open_main_window(cx);
                    }
                });
            })
            .detach();
        });
}

/// 打开主窗口（workbench）。
///
/// 自绘标题栏：隐藏系统标题栏（appears_transparent），拖拽与窗口控件（最小化/最大化/关闭）
/// 由 workbench 标题栏的 `window_control_area` 自绘机制接管（Windows/macOS）。
///
/// 抽成独立函数的原因：启动时可能是「解锁窗 → 主窗口」两段式（见 `unlock.rs`），
/// 解锁成功回调需要一个可调用的入口。
fn open_main_window(cx: &mut App) {
    let mut options = TitleBar::window_options();
    if let Some(titlebar) = options.titlebar.as_mut() {
        titlebar.title = Some("RdataStation".into());
    }
    cx.open_window(options, |window, cx| {
        // 同步界面字号：窗口创建默认 rem_size = 16px，按设置覆盖
        // （rems / Tailwind 档位 / 布局全缩放；主题字号已在启动 4b 应用）。
        window.set_rem_size(px(SettingsService::font_size(cx)));
        // 窗口材质（Mica / Mica Alt）：必须在建窗回调里设，建完再设会先出一帧不透明底。
        SettingsService::apply_window_material(window, cx);
        // 跟随系统外观：`system` 模式下系统明暗变化即时跟随。
        // 订阅由下方 spawn 任务保活（Subscription drop 即取消）；回调只
        // 在 `system` 时生效，显式模式不受系统外观影响。
        let appearance_subscription = window.observe_window_appearance(|window, cx| {
            if SettingsService::theme_mode(cx) == AppearanceMode::System {
                Theme::sync_system_appearance(Some(window), cx);
                // 系统明暗切换同样会重建 `ThemeColor`（alpha 归 1.0），材质的外壳 alpha
                // 得跟着重放，否则跟随系统一变化材质就"消失"。
                SettingsService::apply_window_material_alpha(cx);
            }
        });
        let workspace = cx.new(|cx| WorkbenchView::new(cx));
        // E3【窗口退出草稿兜底】：平台关闭路径（点 ✕ / `Alt+F4`）没有任何钩子，
        // 会话只在 `Ctrl+S` 与「关掉这份文档」时写——不补这一刀，敲了一半的 SQL 直接丢。
        // 它把**每一份**打开文档的会话落库，然后**返回 true**：兜底是「存了再走」，
        // 不是拦住不让走（拦人那是「关单个文档」那条路的事，那里有三态确认）。
        let session_saver = workspace.clone();
        window.on_window_should_close(cx, move |_window, cx| {
            session_saver.update(cx, |view, cx| view.save_all_editor_sessions(cx));
            true
        });
        // 保活外观订阅：spawn 一个永不完成的空任务持有它（Subscription
        // drop 即取消；窗口销毁后 SubscriberSet 随 window drop，回调不再触发）。
        cx.spawn(async move |_| {
            let _keep_alive = appearance_subscription;
            std::future::pending::<()>().await;
        })
        .detach();
        // 窗口第一层必须是 Root
        cx.new(|cx| Root::new(workspace, window, cx))
    })
    .expect("failed to open window");
}

/// Windows 控制台输出代码页切到 UTF-8（cp65001）。
///
/// 背景（2026-10-03）：tracing 的 stderr layer 与 `eprintln!` 直接写 UTF-8 字节，
/// 交互式控制台默认按系统 ANSI 代码页（中文系统 = cp936）渲染 → 中文日志显示乱码；
/// 文件与 `app_logs` 库层均为 UTF-8，不受影响。此调用只改本进程控制台的显示/输入代码页，
/// 对重定向到文件 / 管道的字节流无副作用（那本就是 UTF-8）。
#[cfg(windows)]
fn set_console_utf8() {
    use windows_sys::Win32::System::Console::{SetConsoleCP, SetConsoleOutputCP};
    unsafe {
        let _ = SetConsoleCP(65001);
        let _ = SetConsoleOutputCP(65001);
    }
}

#[cfg(not(windows))]
fn set_console_utf8() {}

/// 初始化全局系统库（执行全局迁移 + 建立连接池单例）并接上日志。
///
/// 运行时全部常驻：sqlx 连接池的后台维护任务依托其存活，不可随初始化结束而销毁。
/// 失败不阻断启动：工作台会以降级模式显示空列表与错误提示。
fn init_global_system() {
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    /// 日志消费者任务：存住它才叫"应用级"生命周期清晰（丢弃也不会中止任务，
    /// 但留存句柄后将来要做优雅退出时有东西可 abort）。
    static LOG_CONSUMER: std::sync::OnceLock<tokio::task::JoinHandle<()>> =
        std::sync::OnceLock::new();

    let runtime = RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("rds-global-db")
            .build()
            .expect("failed to build global-db runtime")
    });
    let outcome = runtime.block_on(engine::migration::initialize_global_system());
    if let Err(e) = &outcome {
        // 启动期一次性错误：stderr 供开发/诊断查看，UI 侧由工作台降级提示补充。
        eprintln!("[startup] 全局系统库初始化失败: {e}");
        // 治理（2026-10-30）：接线前入缓冲，`init_logging` 成功后重放三层
        //（接线后的补记只带结果摘要，这里带完整错误详情）。
        engine::logging::startup::record(
            tracing::Level::ERROR,
            format!("全局系统库初始化失败: {e}"),
        );
    }

    // 日志接线：库层要写全局库的 `app_logs` 表、并起一个异步消费者任务，
    // 所以只能排在全局库建立之后。`runtime.enter()` 给当前线程挂上运行时上下文。
    //
    // 级别/保留期从**设置**里读（此刻 `SettingsService::init` 还没跑——设置页尚未创建，
    // 直接读盘即可；之后用户在设置页改级别时由装配层注册的 sink 走 reload，不走这里）。
    let saved = settings::load_settings();
    let log_config = engine::LogConfig {
        min_level: engine::LogLevel::parse_level(saved.logging.min_level.as_str())
            .unwrap_or(engine::LogLevel::Info),
        ..engine::LogConfig::default()
    };
    let _in_runtime = runtime.enter();
    match engine::init_app_logging(&log_config) {
        Ok(handle) => {
            let _ = LOG_CONSUMER.set(handle);
            // 订阅者是刚挂上的：这之前的日志（含全局库初始化的结果）在这里补记一条，
            // 否则最早的失败只在 stderr，事后翻文件/库都查不到。
            match outcome {
                Ok(()) => tracing::info!("全局系统库初始化完成"),
                Err(e) => tracing::error!(error = %e, "全局系统库初始化失败"),
            }
            tracing::info!(
                data_root = %paths::home().display(),
                origin = paths::home_origin().label(),
                level = log_config.min_level.as_str(),
                "日志系统已启用"
            );
        }
        // 不阻断启动：拿不到订阅者时日志只走 stderr（代码里大量 eprintln! 仍在）。
        Err(e) => eprintln!("[startup] 日志系统未启用（只输出 stderr）: {e}"),
    }

    // 插件运行时初始化（宿主接线，2026-10-15）：扫描 `<RDS_HOME>/plugins/` 的已安装
    // 插件并拉起运行时循环（sidecar 的心跳/空闲回收/反向 host.* 请求分发全靠它 tick）。
    // 失败不阻断启动（与全局库同口径）：插件不可用只影响扩展能力，不影响核心功能。
    // 插件 SSH 隧道源（S5）：**必须在 `init_plugin_manager` 之前**注入——
    // init 内部只在"已注入"时才把设施装进管理器（`manager.set_ssh_tunnel`）。
    // 启动时通常还没打开项目，路径先给 `None`（只有全局档案可解）；
    // 项目打开 / 切换时由 `workbench::services::plugin_tunnel::set_active_project_path`
    // 更新槽，装配本身不再发生第二次。
    let tunnel_installed = workbench::services::plugin_tunnel::install_shared(
        runtime.handle().clone(),
        None,
        engine::connection_manager::get_connection_manager().clone(),
    );
    tracing::info!(
        installed = tunnel_installed,
        "插件 SSH 隧道源已装配（host.ssh.* 对插件可用）"
    );

    let plugin_outcome = runtime.block_on(plugin::init_plugin_manager(paths::plugins_dir()));
    match &plugin_outcome {
        Ok(()) => tracing::info!("插件管理器已就绪（{}）", paths::plugins_dir().display()),
        Err(e) => {
            // 治理（2026-10-30）：此处已在日志接线之后——错误进三层（stderr 层也会打印，
            // 保留 eprintln 仅为"接线失败"场景兜底，双写无碍）。
            tracing::error!(error = %e, "插件管理器初始化失败");
            eprintln!("[startup] 插件管理器初始化失败: {e}");
        }
    }
}

/// 同步读取主题目录内的 JSON 资产并注册到 `ThemeRegistry`。
///
/// `watch_dir` 的首次加载是异步的，若仅依赖它，窗口可能在加载完成前创建并以
/// gpui-kit 默认主题渲染；此处先同步注册，保证 RDS 主题立即可用。
fn load_theme_assets(themes_dir: &std::path::Path, cx: &mut App) {
    let registry = ThemeRegistry::global_mut(cx);
    // 键名白名单（由 tools/gen_theme_keys.py 从 gpui-kit schema 生成，与守门测试同源）。
    let known_keys = load_theme_key_whitelist(themes_dir);
    if known_keys.is_none() {
        eprintln!(
            "[startup] 未读到 theme-keys.json（{}），跳过主题键名校验",
            themes_dir.join("theme-keys.json").display()
        );
    }
    let Ok(entries) = std::fs::read_dir(themes_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        // 产品语义 token 不是主题文件（结构不同），由 `attach_product_tokens` 单独加载；
        // 键名白名单同理，它只是校验用的清单。
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if file_name == "product-tokens.json" || file_name == "theme-keys.json" {
            continue;
        }
        match std::fs::read_to_string(&path) {
            Ok(content) => {
                validate_theme_color_keys(&path, &content, known_keys.as_ref());
                if let Err(e) = registry.load_themes_from_str(&content) {
                    eprintln!("[startup] 主题文件解析失败 {}: {e}", path.display());
                }
            }
            Err(e) => eprintln!("[startup] 主题文件读取失败 {}: {e}", path.display()),
        }
    }
}

/// 读 `assets/themes/theme-keys.json` 作为 colors 键名白名单；缺失时返回 `None`（不阻塞启动）。
fn load_theme_key_whitelist(themes_dir: &std::path::Path) -> Option<HashSet<String>> {
    let content = std::fs::read_to_string(themes_dir.join("theme-keys.json")).ok()?;
    let value = serde_json::from_str::<serde_json::Value>(&content).ok()?;
    let keys = value.get("keys")?.as_array()?;
    let set = keys
        .iter()
        .filter_map(|v| v.as_str())
        .map(str::to_string)
        .collect::<HashSet<String>>();
    if set.is_empty() {
        return None;
    }
    Some(set)
}

/// 校验主题 JSON 里 `colors` 的键名是否都在白名单内。
///
/// `ThemeConfigColors` 没有 `deny_unknown_fields`，未知键会被 serde **静默忽略**，
/// 结果是该 token 回退 gpui-kit 默认色（默认蓝主题掺进珊瑚 UI 里）——不报错、极难排查，
/// 故在此显式告警。校验失败不阻断加载（主题本身仍可用）。
fn validate_theme_color_keys(
    path: &std::path::Path,
    content: &str,
    known: Option<&HashSet<String>>,
) {
    let Some(known) = known else { return };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(content) else {
        return;
    };
    let Some(themes) = value.get("themes").and_then(|v| v.as_array()) else {
        return;
    };
    for theme in themes {
        let name = theme.get("name").and_then(|v| v.as_str()).unwrap_or("?");
        let Some(colors) = theme.get("colors").and_then(|v| v.as_object()) else {
            continue;
        };
        let unknown = colors
            .keys()
            .filter(|k| !known.contains(*k))
            .map(String::as_str)
            .collect::<Vec<_>>();
        if !unknown.is_empty() {
            eprintln!(
                "[startup] 主题 {name}（{}）含 {} 个未知 colors 键，将被静默忽略并回退默认色：{unknown:?}",
                path.display(),
                unknown.len()
            );
        }
    }
}

/// 加载产品语义 token（默认 `assets/themes/product-tokens.json`）为 GPUI global。
///
/// 设了 `RDS_THEME_PACK`（试色覆盖）或设置页选了非默认方案时，优先读包内的
/// `product-tokens.json`：产品 token 只按明暗模式
/// 解析、没有主题维度，只换主题文件会让活动栏底色 / Quick Open 组头 / 搜索命中底 /
/// 结果集四槽残留上一包的色值（静默不一致），所以换包必须两个文件一起换。
fn attach_product_tokens(themes_dir: &std::path::Path, cx: &mut App) {
    if let Some(pack) = theme_pack::selected(themes_dir, &SettingsService::theme_pack(cx)) {
        let pack_path = pack.product_tokens_file();
        if pack_path.exists() {
            match settings::product_tokens::apply_from_path(&pack_path, cx) {
                Ok(()) => return,
                Err(e) => eprintln!(
                    "[startup] 主题包 {} 产品 token 不可用：{e}（回退现役 product-tokens.json）",
                    pack.id
                ),
            }
        } else {
            eprintln!(
                "[startup] 主题包 {} 缺 product-tokens.json（{}）——产品槽会残留现役包的值",
                pack.id,
                pack_path.display()
            );
        }
    }
    let path = themes_dir.join("product-tokens.json");
    if let Err(e) = settings::product_tokens::apply_from_path(&path, cx) {
        eprintln!("[startup] {e}（回退标准字段）");
    }
}

/// 按「设置值 + 环境变量覆盖」重装整套主题方案（设置页换包与目录热更新共用）。
///
/// 三件事必须一起做，缺一件就是“只换一半”：
///
/// 1. `Theme` 的明暗两槽换成该包（[`attach_rds_theme`]）；
/// 2. 产品语义 token 换该包（[`attach_product_tokens`]）；
/// 3. 按当前模式重新应用一次 —— `Theme::change` 会重载明暗槽里的配置，并把 Base 层
///    （滚动条 / 拖拽手柄）和所有窗口一起刷新；它末尾还会重放用户字号
///    （主题配置声明了 `font.size: 16`，不重放会把用户的字号档位打回 16px）。
///
/// 作为 [`settings::install_theme_pack_sink`] 的出口注册在启动装配的第 1a 步。
fn apply_theme_pack_state(cx: &mut App) {
    let themes_dir = paths::assets_dir().join("themes");
    attach_rds_theme(&themes_dir, cx);
    attach_product_tokens(&themes_dir, cx);
    let mode = SettingsService::theme_mode(cx);
    SettingsService::set_theme_mode(mode, None, cx);
}

/// 把 RDS 明暗主题接入全局 `Theme`。
///
/// `Theme::change` 只应用 `light_theme` / `dark_theme` 字段所指配置，而主题目录中
/// 的自定义主题不会自动写入这两个字段，需按名字显式接入；未注册时保持当前主题。
///
/// 顺序：环境变量 `RDS_THEME_PACK=<id>`（试色覆盖）→ 设置页「外观 → 主题方案」
/// (`appearance.theme_pack`) 选中的包 → 都没有则回落现役 `RDS Light` / `RDS Dark`
/// —— 默认（`rds`）行为零变化。
fn attach_rds_theme(themes_dir: &std::path::Path, cx: &mut App) {
    if let Some(pack) = theme_pack::selected(themes_dir, &SettingsService::theme_pack(cx)) {
        match pack.load_pair() {
            Ok((light, dark)) => {
                let theme = cx.global_mut::<Theme>();
                theme.light_theme = std::rc::Rc::new(light);
                theme.dark_theme = std::rc::Rc::new(dark);
                eprintln!(
                    "[startup] 主题包 {} 已接入（{}）",
                    pack.id,
                    pack.dir.display()
                );
                return;
            }
            Err(e) => eprintln!(
                "[startup] 主题包 {} 不可用：{e}（回退现役 RDS Light / RDS Dark）",
                pack.id
            ),
        }
    }
    let (light, dark) = {
        let registry = ThemeRegistry::global(cx);
        (
            registry.themes().get("RDS Light").cloned(),
            registry.themes().get("RDS Dark").cloned(),
        )
    };
    if let (Some(light), Some(dark)) = (light, dark) {
        let theme = cx.global_mut::<Theme>();
        theme.light_theme = light;
        theme.dark_theme = dark;
    }
}
