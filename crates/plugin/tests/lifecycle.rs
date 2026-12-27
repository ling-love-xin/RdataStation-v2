//! 插件生命周期端到端（热插拔 diff / 磁盘卸载 / 启停 / 全量重载）
//!
//! 不依赖真 sidecar 进程：插件用 frontend 形态摆（无进程依赖），临时安装目录
//! 随测试 Drop 清理。覆盖 P4 生命周期的四条主线：
//!
//! - 热插拔：目录出现 → 自动加载激活；目录消失 → 自动停用移除；清单变化 → needs_reload
//! - 磁盘卸载：目录删除 + 索引清理 + 事件（依赖拒绝走真实 DB，不在本文件 —— 见 #20 注记）
//! - 启停：disable 停用 + 事件；enable 重新激活 + 事件
//! - 全量重载：清快照后重扫，全部插件重新加载激活

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rds_plugin::PluginService;
use rds_plugin::events::{PluginEvent, get_event_manager};
use rds_plugin::manager::{LoadStatus, PluginDiff, PluginInfo, PluginManager};

/// 一次性临时安装目录（Drop 时清掉，不留 .rds/tmp 外的过程产物）
struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("rds-plugin-lifecycle-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 摆一个最小 frontend 插件目录（无进程依赖，热插拔/启停测试专用）。
///
/// `marker` 写进清单注释里：改它就能让内容 hash 变化（测 needs_reload）。
fn write_plugin(dir: &Path, id: &str, marker: &str) {
    write_plugin_with_contributes(dir, id, marker, "");
}

/// 同 [`write_plugin`]，额外拼一段贡献点声明（注册表用例用）。
fn write_plugin_with_contributes(dir: &Path, id: &str, marker: &str, contributes: &str) {
    let plugin_dir = dir.join(id);
    std::fs::create_dir_all(&plugin_dir).unwrap();
    std::fs::write(
        plugin_dir.join("plugin.toml"),
        format!(
            r#"[plugin]
id = "{id}"
name = "{id}"
version = "1.0.0"
publisher = "test"

[plugin.engines]
rdatastation = ">=0.1"

[capabilities.frontend]
entry = "main.js"

# {marker}

{contributes}
"#
        ),
    )
    .unwrap();
    std::fs::write(plugin_dir.join("main.js"), "// stub").unwrap();
}

/// 收广播直到出现 `pred` 命中的事件（低频生命周期事件，宽容超时）。
///
/// `rx` 必须在触发动作**之前**订阅：broadcast 不重放订阅前的旧消息。
fn recv_matching<F>(rx: &mut tokio::sync::broadcast::Receiver<PluginEvent>, pred: F) -> PluginEvent
where
    F: Fn(&PluginEvent) -> bool,
{
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match rx.try_recv() {
            Ok(event) if pred(&event) => return event,
            Ok(_) => {}
            Err(_) => {}
        }
        assert!(std::time::Instant::now() < deadline, "等待插件事件超时");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// 带 `checksums.json` 的包在**加载时**也要校验：安装期校验的是解压产物，
/// 装好之后被改（热插拔直接拷目录、手改文件）同样必须被拦住。
#[tokio::test]
async fn load_rejects_a_package_whose_checksums_no_longer_match() {
    let dir = TempDir::new("tampered");
    let manager = PluginManager::new(dir.0.clone());
    manager.init().await.unwrap();
    write_plugin(&dir.0, "com.example.tampered", "v1");

    let checksums = r#"{
        "algorithm": "sha256",
        "files": {
            "plugin.toml": "0000000000000000000000000000000000000000000000000000000000000000",
            "main.js": "0000000000000000000000000000000000000000000000000000000000000000"
        }
    }"#;
    std::fs::write(
        dir.0.join("com.example.tampered").join("checksums.json"),
        checksums,
    )
    .unwrap();

    let err = manager
        .load_plugin_from_dir(&dir.0.join("com.example.tampered"))
        .await
        .expect_err("哈希不匹配的包不应加载成功");
    let message = format!("{err}");
    assert!(
        message.contains("完整性校验失败"),
        "错误信息应点明完整性校验：{message}"
    );

    // 校验失败的包仍要留在会话缓存里，面板才看得到「出错」并能直接卸载；
    // 早期实现直接 return，坏包从列表里消失，用户只剩手删目录一条路。
    let listed = manager.list_plugins().unwrap();
    let entry = listed
        .iter()
        .find(|p| p.id == "com.example.tampered")
        .expect("校验失败的包应仍出现在列表里");
    assert_eq!(entry.state, rds_plugin::wasm::PluginState::Error);
    assert!(
        entry
            .error
            .as_deref()
            .unwrap_or("")
            .contains("完整性校验失败"),
        "列表行应带上失败原因：{:?}",
        entry.error
    );
}

/// 清单解析失败时，目录仍要留在列表里并带错误原因。
///
/// 这类目录连 `PluginManifest` 都建不出来，以前直接 `return Err`，面板列表里
/// 没有这一行；用户只能去磁盘上猜哪个目录坏了。
#[tokio::test]
async fn a_plugin_with_a_broken_manifest_stays_in_the_list_with_the_reason() {
    let dir = TempDir::new("broken-manifest");
    let manager = PluginManager::new(dir.0.clone());
    manager.init().await.unwrap();

    let broken = dir.0.join("com.example.broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("plugin.toml"), "this is not = [valid toml").unwrap();

    let err = manager
        .load_plugin_from_dir(&broken)
        .await
        .expect_err("清单解析失败不应加载成功");
    assert!(!format!("{err}").is_empty());

    let listed = manager.list_plugins().unwrap();
    let entry = listed
        .iter()
        .find(|p| p.id == "com.example.broken")
        .expect("解析失败的包应仍出现在列表里");
    assert_eq!(entry.state, rds_plugin::wasm::PluginState::Error);
    assert!(
        entry.error.as_deref().is_some_and(|e| !e.is_empty()),
        "列表行应带上解析失败原因：{:?}",
        entry.error
    );
}

/// 坏包也得能从面板卸载：按目录名删掉，并从错误行列表里消失。
#[tokio::test]
async fn a_package_with_a_broken_manifest_can_be_uninstalled_by_its_directory_name() {
    let dir = TempDir::new("broken-uninstall");
    let manager = PluginManager::new(dir.0.clone());
    manager.init().await.unwrap();

    let broken = dir.0.join("com.example.broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("plugin.toml"), "this is not = [valid toml").unwrap();
    manager.load_plugin_from_dir(&broken).await.unwrap_err();

    let ids = |plugins: Vec<PluginInfo>| plugins.into_iter().map(|p| p.id).collect::<Vec<_>>();
    assert!(ids(manager.list_plugins().unwrap()).contains(&"com.example.broken".to_string()));

    manager
        .uninstall_plugin("com.example.broken")
        .await
        .expect("坏包应能按目录名卸载");
    assert!(!broken.exists(), "卸载后目录应被删除");
    assert!(
        !ids(manager.list_plugins().unwrap()).contains(&"com.example.broken".to_string()),
        "卸载后不该再留下错误行"
    );
}

/// 坏包不能被“启用”：没有可激活的运行时，持久标记也不该被翻成启用。
#[tokio::test]
async fn enable_is_refused_for_a_plugin_with_a_broken_manifest() {
    let dir = TempDir::new("broken-enable");
    let manager = PluginManager::new(dir.0.clone());
    manager.init().await.unwrap();

    let broken = dir.0.join("com.example.broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("plugin.toml"), "this is not = [valid toml").unwrap();
    manager.load_plugin_from_dir(&broken).await.unwrap_err();

    let err = manager
        .enable_plugin("com.example.broken")
        .await
        .expect_err("清单损坏的包不应启用成功");
    assert!(
        format!("{err}").contains("清单损坏"),
        "启用失败应点明清单损坏：{err}"
    );
}

/// 目录名与清单 id 不一致时，按目录名留一行错误，面板才能按 id 删对目录。
#[tokio::test]
async fn a_plugin_whose_directory_name_disagrees_with_the_manifest_stays_in_the_list() {
    let dir = TempDir::new("dir-name-mismatch");
    let manager = PluginManager::new(dir.0.clone());
    manager.init().await.unwrap();

    write_plugin(&dir.0, "com.example.declared", "v1");
    let actual = dir.0.join("com.example.alias");
    std::fs::rename(dir.0.join("com.example.declared"), &actual).unwrap();

    let err = manager
        .load_plugin_from_dir(&actual)
        .await
        .expect_err("目录名与清单 id 不一致不应加载成功");
    assert!(
        format!("{err}").contains("目录名与清单 id 不一致"),
        "错误信息应点明目录名不一致：{err}"
    );

    let listed = manager.list_plugins().unwrap();
    let entry = listed
        .iter()
        .find(|p| p.id == "com.example.alias")
        .expect("目录名不一致的包应仍出现在列表里");
    assert_eq!(entry.state, rds_plugin::wasm::PluginState::Error);
    assert!(
        entry
            .error
            .as_deref()
            .is_some_and(|e| e.contains("目录名与清单 id 不一致")),
        "列表行应带上目录名不一致的原因：{:?}",
        entry.error
    );
}

/// 两个插件声明同一个命令 id：第二个在加载期被拒绝，第一个保持可用。
///
/// 冲突若拖到查注册表时才报，两个插件都会显示「已加载」，宿主拿到的是整体错误。
/// 现在第二个插件以错误行留在列表（可看原因、可卸载），修好清单后能重新加载。
#[tokio::test]
async fn a_contribution_id_conflict_rejects_the_second_plugin() {
    use rds_plugin::manager::PluginKind;

    let dir = TempDir::new("contrib-conflict");
    let manager = PluginManager::new(dir.0.clone());
    manager.init().await.unwrap();

    let command = r#"[[contributes.commands]]
id = "shared.cmd"
title = "共享命令"
"#;
    write_plugin_with_contributes(&dir.0, "com.example.a", "v1", command);
    write_plugin_with_contributes(&dir.0, "com.example.b", "v1", command);
    let plugin_a = dir.0.join("com.example.a");
    let plugin_b = dir.0.join("com.example.b");
    manager.load_plugin_from_dir(&plugin_a).await.unwrap();

    let error = manager.load_plugin_from_dir(&plugin_b).await.unwrap_err();
    let error = error.to_string();
    assert!(error.contains("命令贡献点 id 冲突"), "{error}");
    assert!(error.contains("shared.cmd"), "{error}");
    assert!(error.contains("com.example.a"), "{error}");
    assert!(error.contains("com.example.b"), "{error}");

    // 被拒的插件不进加载缓存，但以错误行留在列表：面板看得到原因、也能卸载。
    assert!(manager.get_loaded_plugin("com.example.b").is_none());
    let row = manager
        .list_plugins()
        .unwrap()
        .into_iter()
        .find(|plugin| plugin.id == "com.example.b")
        .expect("被拒插件应留在列表");
    assert_eq!(row.kind, PluginKind::Unknown);
    assert!(row.error.as_deref().is_some_and(|e| e.contains("贡献点")));

    // 注册表只剩先加载的插件，不再整体失败。
    let registry = manager.contributions().unwrap();
    assert_eq!(registry.commands().len(), 1);
    assert_eq!(registry.commands()[0].plugin_id, "com.example.a");

    // 同名插件重载不算冲突（排除自身，否则改完清单也永远装不回来）。
    manager.load_plugin_from_dir(&plugin_a).await.unwrap();

    // 改掉冲突 id 后第二个插件可正常加载，错误行被清掉。
    let unique = r#"[[contributes.commands]]
id = "unique.cmd"
title = "独立命令"
"#;
    write_plugin_with_contributes(&dir.0, "com.example.b", "v2-fixed", unique);
    manager.load_plugin_from_dir(&plugin_b).await.unwrap();
    let registry = manager.contributions().unwrap();
    assert_eq!(registry.commands().len(), 2);
    let row = manager
        .list_plugins()
        .unwrap()
        .into_iter()
        .find(|plugin| plugin.id == "com.example.b")
        .expect("修好后应恢复为正常行");
    assert!(row.error.is_none());

    // 卸载一侧后，另一侧的声明仍在。
    manager.uninstall_plugin("com.example.a").await.unwrap();
    let registry = manager.contributions().unwrap();
    assert_eq!(registry.commands().len(), 1);
    assert_eq!(registry.commands()[0].id, "unique.cmd");
    assert_eq!(registry.commands()[0].plugin_id, "com.example.b");
}

/// 冲突方卸载后，被拒插件可显式重试加载（不用重启应用）。
#[tokio::test]
async fn a_conflict_rejected_plugin_can_be_retried_after_the_other_is_uninstalled() {
    let dir = TempDir::new("contrib-retry");
    let manager = PluginManager::new(dir.0.clone());
    manager.init().await.unwrap();

    let command = r#"[[contributes.commands]]
id = "shared.cmd"
title = "共享命令"
"#;
    write_plugin_with_contributes(&dir.0, "com.example.a", "v1", command);
    write_plugin_with_contributes(&dir.0, "com.example.b", "v1", command);
    manager
        .load_plugin_from_dir(&dir.0.join("com.example.a"))
        .await
        .unwrap();
    assert!(
        manager
            .load_plugin_from_dir(&dir.0.join("com.example.b"))
            .await
            .is_err()
    );

    manager.uninstall_plugin("com.example.a").await.unwrap();
    manager.retry_load_plugin("com.example.b").await.unwrap();

    let registry = manager.contributions().unwrap();
    assert_eq!(registry.commands().len(), 1);
    assert_eq!(registry.commands()[0].id, "shared.cmd");
    assert_eq!(registry.commands()[0].plugin_id, "com.example.b");
    let row = manager
        .list_plugins()
        .unwrap()
        .into_iter()
        .find(|plugin| plugin.id == "com.example.b")
        .expect("重试成功后应恢复为正常行");
    assert!(row.error.is_none());
}

/// 按插件统计贡献点：命令 / 面板 / 设置来自注册表，驱动来自清单。
///
/// 宿主面板据此显示「贡献 N」；驱动型插件不能因为驱动不在注册表里就显示 0。
#[tokio::test]
async fn contribution_counts_cover_all_four_kinds_per_plugin() {
    let dir = TempDir::new("contrib-counts");
    let manager = PluginManager::new(dir.0.clone());
    manager.init().await.unwrap();

    let contributes = r#"
[[contributes.commands]]
id = "count.cmd.a"
title = "命令 A"

[[contributes.commands]]
id = "count.cmd.b"
title = "命令 B"

[[contributes.panels]]
id = "count.panel"
title = "面板"
location = "left"

[[contributes.settings]]
key = "count.setting"
type = "boolean"
default = false

[[contributes.drivers]]
id = "count.driver"
display_name = "计数驱动"
"#;
    write_plugin_with_contributes(&dir.0, "com.example.counts", "v1", contributes);
    manager
        .load_plugin_from_dir(&dir.0.join("com.example.counts"))
        .await
        .unwrap();

    let counts = manager.contribution_counts().unwrap();
    assert_eq!(counts.len(), 1, "只应有加载成功的插件");
    let counts = counts
        .get("com.example.counts")
        .expect("加载成功的插件必须有计数");
    assert_eq!(counts.commands, 2);
    assert_eq!(counts.panels, 1);
    assert_eq!(counts.settings, 1);
    assert_eq!(counts.drivers, 1);
    assert_eq!(counts.total(), 5);
}

/// 注册表输出按插件 id 排序，不受加载顺序（`HashMap` 遍历顺序）影响。
#[tokio::test]
async fn contributions_are_sorted_by_plugin_id() {
    let dir = TempDir::new("contrib-order");
    let manager = PluginManager::new(dir.0.clone());
    manager.init().await.unwrap();

    let command_a = "[[contributes.commands]]\nid = \"a.cmd\"\ntitle = \"A\"\n";
    let command_b = "[[contributes.commands]]\nid = \"b.cmd\"\ntitle = \"B\"\n";
    write_plugin_with_contributes(&dir.0, "com.example.b", "v1", command_b);
    write_plugin_with_contributes(&dir.0, "com.example.a", "v1", command_a);
    manager
        .load_plugin_from_dir(&dir.0.join("com.example.b"))
        .await
        .unwrap();
    manager
        .load_plugin_from_dir(&dir.0.join("com.example.a"))
        .await
        .unwrap();

    let registry = manager.contributions().unwrap();
    assert_eq!(
        registry
            .commands()
            .iter()
            .map(|command| command.plugin_id.as_str())
            .collect::<Vec<_>>(),
        vec!["com.example.a", "com.example.b"]
    );
}

/// 热插拔：空目录 → 摆插件（出现）→ 删目录（消失）→ 改清单（变化置重载）。
#[tokio::test]
async fn hot_plug_adds_removes_and_marks_reload() {
    let dir = TempDir::new("hotplug");
    let manager = Arc::new(PluginManager::new(dir.0.clone()));
    manager.init().await.unwrap();

    // 空目录：diff 为空
    assert_eq!(
        manager.scan_and_diff_plugins().await.unwrap(),
        PluginDiff::default()
    );

    // 目录出现 = 插件出现：自动加载并激活（frontend 激活只记状态）
    write_plugin(&dir.0, "com.example.hot", "v1");
    let diff = manager.scan_and_diff_plugins().await.unwrap();
    assert_eq!(diff.added, vec!["com.example.hot"]);
    assert!(manager.get_loaded_plugin("com.example.hot").is_some());

    // 清单内容变化：置 needs_reload，不热生效；并发出 PluginChanged 供面板
    // 立刻显示「重载 N」（此前只改内存标记、不发事件，面板订阅了也看不到）。
    let mut rx = get_event_manager().subscribe();
    write_plugin(&dir.0, "com.example.hot", "v2-changed");
    let diff = manager.scan_and_diff_plugins().await.unwrap();
    assert_eq!(diff.changed, vec!["com.example.hot"]);
    assert_eq!(manager.pending_reloads(), vec!["com.example.hot"]);
    let event = recv_matching(&mut rx, |event| {
        matches!(
            event,
            PluginEvent::PluginChanged { plugin_id } if plugin_id == "com.example.hot"
        )
    });
    assert!(matches!(event, PluginEvent::PluginChanged { .. }));

    // 目录消失 = 插件消失：停用 + 移出运行时索引与安装态缓存
    std::fs::remove_dir_all(dir.0.join("com.example.hot")).unwrap();
    let diff = manager.scan_and_diff_plugins().await.unwrap();
    assert_eq!(diff.removed, vec!["com.example.hot"]);
    assert!(manager.get_loaded_plugin("com.example.hot").is_none());
    // 变化标记随插件消失一并清掉（否则面板会提示一个已不存在的插件要重载）
    assert!(manager.pending_reloads().is_empty());
}

/// 载荷变化（清单没变）：自动重启该插件，**不**进待重载清单。
///
/// 真实场景：重编 sidecar 的 `agent.exe`、换 wasm、改 py 脚本——`plugin.toml`
/// 一个字节都没变。旧实现只看清单 hash，判「无变化」，运行中的插件一直跑旧镜像，
/// 必须重连或重启宿主才换新。这里钉住「认出载荷变化 → 自己重启 → 状态仍是 Active」。
#[tokio::test]
async fn payload_change_restarts_plugin_without_asking_for_reload() {
    let dir = TempDir::new("payload");
    let manager = Arc::new(PluginManager::new(dir.0.clone()));
    manager.init().await.unwrap();

    write_plugin(&dir.0, "com.example.payload", "v1");
    manager.scan_and_diff_plugins().await.unwrap();
    assert_eq!(
        manager
            .get_loaded_plugin("com.example.payload")
            .unwrap()
            .status,
        LoadStatus::Active
    );

    // 只改载荷文件，清单原样
    let payload = dir.0.join("com.example.payload").join("main.js");
    std::fs::write(&payload, "// v2 payload（只换内容，不动清单）").unwrap();
    let diff = manager.scan_and_diff_plugins().await.unwrap();
    assert_eq!(diff.reloaded, vec!["com.example.payload"]);
    assert!(
        diff.changed.is_empty(),
        "载荷变化应该自动重启，不该要求人工重载"
    );
    assert!(manager.pending_reloads().is_empty());
    // 重启 = 停用 + 激活，终态必须是 Active（不能停在 Loaded 装成「已启动」）
    assert_eq!(
        manager
            .get_loaded_plugin("com.example.payload")
            .unwrap()
            .status,
        LoadStatus::Active
    );

    // 再扫一轮不该重复报「刚重启过」：快照已更新成新指纹
    let diff = manager.scan_and_diff_plugins().await.unwrap();
    assert!(diff.reloaded.is_empty());
    assert_eq!(diff, PluginDiff::default());
}

/// 面板读 `list_plugins`：运行中的插件必须报 `Active`。
///
/// 此前 sidecar / frontend 分支一律写死 `Inactive`，面板把正在跑的插件显示成「已停用」，
/// 行尾只给「启用」——用户在面板里根本停不掉一个运行中的插件。
#[tokio::test]
async fn list_reports_running_plugins_as_active() {
    use rds_plugin::wasm::PluginState;

    let dir = TempDir::new("liststate");
    let manager = PluginManager::new(dir.0.clone());
    manager.init().await.unwrap();

    write_plugin(&dir.0, "com.example.run", "v1");
    manager.scan_and_diff_plugins().await.unwrap();

    let state_of = |manager: &PluginManager| {
        manager
            .list_plugins()
            .unwrap()
            .into_iter()
            .find(|p| p.id == "com.example.run")
            .expect("插件应出现在清单里")
            .state
    };
    assert_eq!(state_of(&manager), PluginState::Active);

    manager.disable_plugin("com.example.run").await.unwrap();
    assert_eq!(state_of(&manager), PluginState::Inactive);

    manager.enable_plugin("com.example.run").await.unwrap();
    assert_eq!(state_of(&manager), PluginState::Active);
}

/// 停用被依赖的插件：API 入口自己查反向依赖并拒绝，不依赖面板缓存。
///
/// 面板缓存可能过期（插件刚装上 / 刚改清单 / 其它调用方直接走 manager），
/// 所以 `disable_plugin` 必须在写 `is_enabled` 前拦一次。
#[tokio::test]
async fn disable_rejects_a_plugin_with_a_dependent() {
    // 守卫读的是 global.db 的反向依赖；测试里得先初始化全局库，
    // 否则 `get_global_db_manager()` 为 None，只会测到「没有库就不拦」。
    // 全局库是进程级单例：同文件其他守卫用例可能已初始化，重复调用会报错。
    if engine::migration::get_global_db_manager().is_none() {
        engine::migration::initialize_global_system()
            .await
            .expect("初始化全局库");
    }
    let dir = TempDir::new("disableguard");
    let manager = PluginManager::new(dir.0.clone());
    manager.init().await.unwrap();

    write_plugin(&dir.0, "com.example.base", "v1");
    write_plugin_with_contributes(
        &dir.0,
        "com.example.child",
        "v1",
        r#"[[dependencies]]
id = "com.example.base"
version = "^1.0.0"
"#,
    );
    manager.scan_and_diff_plugins().await.unwrap();

    let err = manager
        .disable_plugin("com.example.base")
        .await
        .expect_err("被其他插件依赖的插件不应允许停用");
    let message = format!("{err}");
    assert!(message.contains("被以下插件依赖"), "{message}");
    assert!(message.contains("com.example.child"), "{message}");

    // service 是另一条写库入口，同样不能绕过依赖守卫；被拒后 DB 必须保持启用。
    let db = engine::migration::get_global_db_manager().expect("全局库已初始化");
    let service = PluginService::new(db);
    let err = service
        .disable_plugin("com.example.base")
        .await
        .expect_err("service 入口也不应允许停用被依赖插件");
    assert!(format!("{err}").contains("com.example.child"));
    let row = service
        .get_plugin_by_code("com.example.base")
        .await
        .unwrap()
        .expect("base 已登记");
    assert!(row.is_enabled, "被拒的停用不能把 is_enabled 改成 0");

    // 登记行卸载同样要查依赖，否则会留下引用 base 的孤儿 child。
    let err = service
        .uninstall_plugin("com.example.base")
        .await
        .expect_err("service 卸载登记不应允许被依赖插件");
    assert!(format!("{err}").contains("com.example.child"));
    assert!(
        service
            .get_plugin_by_code("com.example.base")
            .await
            .unwrap()
            .is_some(),
        "被拒的卸载不能删掉登记行"
    );
}

/// 启用被依赖插件：依赖未安装时拒绝，且不把 DB 翻成启用。
#[tokio::test]
async fn enable_rejects_a_plugin_with_a_missing_dependency() {
    if engine::migration::get_global_db_manager().is_none() {
        engine::migration::initialize_global_system()
            .await
            .expect("初始化全局库");
    }
    let dir = TempDir::new("enableguard");
    let manager = PluginManager::new(dir.0.clone());
    manager.init().await.unwrap();

    write_plugin_with_contributes(
        &dir.0,
        "com.example.enableguard-child",
        "v1",
        r#"[[dependencies]]
id = "com.example.enableguard-base"
version = "^1.0.0"
"#,
    );
    manager.scan_and_diff_plugins().await.unwrap();
    // 先停用，才能验证「启用被拒」不会把 is_enabled 翻回来。
    manager
        .disable_plugin("com.example.enableguard-child")
        .await
        .unwrap();

    let err = manager
        .enable_plugin("com.example.enableguard-child")
        .await
        .expect_err("依赖缺失的插件不应允许启用");
    let message = format!("{err}");
    assert!(message.contains("missing dependencies"), "{message}");
    assert!(
        message.contains("com.example.enableguard-base@^1.0.0"),
        "{message}"
    );

    let db = engine::migration::get_global_db_manager().expect("全局库已初始化");
    let service = PluginService::new(db);
    let err = service
        .enable_plugin("com.example.enableguard-child")
        .await
        .expect_err("service 启用入口同样不能绕过依赖检查");
    assert!(format!("{err}").contains("com.example.enableguard-base"));
    let row = service
        .get_plugin_by_code("com.example.enableguard-child")
        .await
        .unwrap()
        .expect("child 已登记");
    assert!(!row.is_enabled, "被拒的启用不能把 is_enabled 改成 1");
}

/// 激活是所有运行时的共同入口：重试 / 热插拔绕过 `enable_plugin` 时也不能激活成功。
#[tokio::test]
async fn activation_rejects_a_plugin_with_a_missing_dependency() {
    if engine::migration::get_global_db_manager().is_none() {
        engine::migration::initialize_global_system()
            .await
            .expect("初始化全局库");
    }
    let dir = TempDir::new("activateguard");
    let manager = PluginManager::new(dir.0.clone());
    manager.init().await.unwrap();

    write_plugin_with_contributes(
        &dir.0,
        "com.example.activateguard-child",
        "v1",
        r#"[[dependencies]]
id = "com.example.activateguard-base"
version = "^1.0.0"
"#,
    );
    manager
        .load_plugin_from_dir(&dir.0.join("com.example.activateguard-child"))
        .await
        .unwrap();

    let err = manager
        .activate_plugin("com.example.activateguard-child")
        .await
        .expect_err("依赖缺失时不能激活");
    let message = format!("{err}");
    assert!(message.contains("missing dependencies"), "{message}");
    assert!(
        message.contains("com.example.activateguard-base@^1.0.0"),
        "{message}"
    );
    assert!(
        matches!(
            manager
                .get_loaded_plugin("com.example.activateguard-child")
                .unwrap()
                .status,
            LoadStatus::ActivationFailed(_)
        ),
        "激活被拒后状态必须是 ActivationFailed，不能停在 Loaded / Active"
    );

    // retry 走的是「加载 → 补登记 → 直接激活」，不经过 enable_plugin，同样要拦住。
    let err = manager
        .retry_load_plugin("com.example.activateguard-child")
        .await
        .expect_err("重试也不能绕过依赖检查");
    assert!(format!("{err}").contains("com.example.activateguard-base"));

    // 补登记不能先于依赖检查发生：否则 DB 会留下 is_enabled=1 的行，用户只看到「已启用」。
    let service =
        PluginService::new(engine::migration::get_global_db_manager().expect("全局库已初始化"));
    assert!(
        service
            .get_plugin_by_code("com.example.activateguard-child")
            .await
            .unwrap()
            .is_none(),
        "激活被拒后不应留下自动补登记的启用行"
    );
}

/// 热插拔自动补登记不能留下假启用：依赖未就绪时登记为停用，状态说明原因。
#[tokio::test]
async fn hot_plug_registers_unready_plugin_as_disabled() {
    if engine::migration::get_global_db_manager().is_none() {
        engine::migration::initialize_global_system()
            .await
            .expect("初始化全局库");
    }
    let dir = TempDir::new("scanguard");
    let manager = PluginManager::new(dir.0.clone());
    manager.init().await.unwrap();

    write_plugin_with_contributes(
        &dir.0,
        "com.example.scanguard-child",
        "v1",
        r#"[[dependencies]]
id = "com.example.scanguard-base"
version = "^1.0.0"
"#,
    );

    let diff = manager.scan_and_diff_plugins().await.unwrap();
    assert_eq!(diff.added, vec!["com.example.scanguard-child"]);

    let loaded = manager
        .get_loaded_plugin("com.example.scanguard-child")
        .expect("热插拔应加载插件");
    assert!(
        matches!(loaded.status, LoadStatus::ActivationFailed(_)),
        "依赖缺失时应说明激活失败原因"
    );

    let service =
        PluginService::new(engine::migration::get_global_db_manager().expect("全局库已初始化"));
    let row = service
        .get_plugin_by_code("com.example.scanguard-child")
        .await
        .unwrap()
        .expect("热插拔仍要补登记，否则停用 / 卸载命中 0 行");
    assert!(!row.is_enabled, "依赖未就绪的插件不能登记成已启用");
}

/// 同一次扫描里新增的底座和依赖方要一起激活：先登记全部，再统一解析依赖。
#[tokio::test]
async fn scan_activates_a_plugin_whose_dependency_arrives_in_the_same_scan() {
    if engine::migration::get_global_db_manager().is_none() {
        engine::migration::initialize_global_system()
            .await
            .expect("初始化全局库");
    }
    let dir = TempDir::new("scanbatch");
    let manager = PluginManager::new(dir.0.clone());
    manager.init().await.unwrap();

    write_plugin(&dir.0, "com.example.scanbatch-aa-base", "v1");
    write_plugin_with_contributes(
        &dir.0,
        "com.example.scanbatch-zz-child",
        "v1",
        r#"[[dependencies]]
id = "com.example.scanbatch-aa-base"
version = "^1.0.0"
"#,
    );

    manager.scan_and_diff_plugins().await.unwrap();

    for id in [
        "com.example.scanbatch-aa-base",
        "com.example.scanbatch-zz-child",
    ] {
        assert!(
            matches!(
                manager.get_loaded_plugin(id).unwrap().status,
                LoadStatus::Active
            ),
            "{id} 应与底座一起激活"
        );
    }

    let service =
        PluginService::new(engine::migration::get_global_db_manager().expect("全局库已初始化"));
    let row = service
        .get_plugin_by_code("com.example.scanbatch-zz-child")
        .await
        .unwrap()
        .expect("child 已登记");
    assert!(row.is_enabled, "依赖就绪后应保持启用");
}

/// 磁盘卸载：目录删除 + 索引清理 + PluginUninstalled 事件。
#[tokio::test]
async fn uninstall_removes_dir_and_index_and_emits() {
    let dir = TempDir::new("uninstall");
    let manager = Arc::new(PluginManager::new(dir.0.clone()));
    manager.init().await.unwrap();

    write_plugin(&dir.0, "com.example.bye", "v1");
    manager.scan_and_diff_plugins().await.unwrap();
    assert!(dir.0.join("com.example.bye").exists());
    assert!(manager.is_loaded("com.example.bye"));

    // 订阅必须在动作前（broadcast 不重放订阅前的旧消息）
    let mut rx = get_event_manager().subscribe();
    manager.uninstall_plugin("com.example.bye").await.unwrap();

    assert!(!dir.0.join("com.example.bye").exists(), "插件目录要删掉");
    assert!(!manager.is_loaded("com.example.bye"));
    assert!(manager.get_loaded_plugin("com.example.bye").is_none());
    let event = recv_matching(
        &mut rx,
        |e| matches!(e, PluginEvent::PluginUninstalled { plugin_id } if plugin_id == "com.example.bye"),
    );
    assert!(matches!(event, PluginEvent::PluginUninstalled { .. }));

    // 卸载后重复卸载：目录已不存在也幂等成功（VS Code 卸载已卸载扩展同样无操作）
    manager.uninstall_plugin("com.example.bye").await.unwrap();
}

/// service 层只删登记、不删目录；运行时存在与否不能影响这条边界。
#[tokio::test]
async fn service_uninstall_removes_registration_but_keeps_directory() {
    if engine::migration::get_global_db_manager().is_none() {
        engine::migration::initialize_global_system()
            .await
            .expect("初始化全局库");
    }
    let dir = TempDir::new("serviceuninstall");
    let manager = PluginManager::new(dir.0.clone());
    manager.init().await.unwrap();
    write_plugin(&dir.0, "com.example.serviceuninstall", "v1");
    manager.scan_and_diff_plugins().await.unwrap();

    let db = engine::migration::get_global_db_manager().expect("全局库已初始化");
    let service = PluginService::new(db);
    service
        .uninstall_plugin("com.example.serviceuninstall")
        .await
        .unwrap();

    assert!(
        dir.0.join("com.example.serviceuninstall").exists(),
        "service 卸载只删登记，不删磁盘目录"
    );
    assert!(
        service
            .get_plugin_by_code("com.example.serviceuninstall")
            .await
            .unwrap()
            .is_none(),
        "登记行应已删除"
    );
}

/// 卸载要清掉待重载标记与扫描快照：已删除的插件不该再提示重载，
/// 下一轮扫描也不该把它当成「又一次消失」。
#[tokio::test]
async fn uninstall_clears_pending_reload_and_scan_snapshot() {
    let dir = TempDir::new("uninstallpending");
    let manager = Arc::new(PluginManager::new(dir.0.clone()));
    manager.init().await.unwrap();

    let id = "com.example.uninstallpending";
    write_plugin(&dir.0, id, "v1");
    manager.scan_and_diff_plugins().await.unwrap();

    // 模拟运行中清单被换过：置 needs_reload
    write_plugin(&dir.0, id, "v2");
    manager.scan_and_diff_plugins().await.unwrap();
    assert_eq!(manager.pending_reloads(), vec![id]);

    manager.uninstall_plugin(id).await.unwrap();
    assert!(manager.pending_reloads().is_empty());

    let diff = manager.scan_and_diff_plugins().await.unwrap();
    assert!(
        diff.removed.is_empty(),
        "卸载已经处理过消失，快照应同步清掉: {diff:?}"
    );
}

/// 目录在管理器启动前就被删掉时，`diff.removed` 看不到它；扫描兜底要清掉登记行，
/// 否则面板会留下一个「已启用但目录不存在」的幽灵插件。
#[tokio::test]
async fn scan_prunes_registration_for_missing_install_dir() {
    if engine::migration::get_global_db_manager().is_none() {
        engine::migration::initialize_global_system()
            .await
            .expect("初始化全局库");
    }
    let dir = TempDir::new("ghostprune");
    let manager = Arc::new(PluginManager::new(dir.0.clone()));
    manager.init().await.unwrap();

    let id = "com.example.ghostprune";
    write_plugin(&dir.0, id, "v1");
    manager.scan_and_diff_plugins().await.unwrap();
    let db = engine::migration::get_global_db_manager().expect("全局库已初始化");
    assert!(
        db.get_plugin_by_code(id).await.unwrap().is_some(),
        "首轮扫描应登记"
    );

    // 目录整个消失（模拟用户手动删除 / 外部安装器清理），下一轮扫描不能只 unload。
    std::fs::remove_dir_all(dir.0.join(id)).unwrap();
    manager.scan_and_diff_plugins().await.unwrap();
    assert!(
        db.get_plugin_by_code(id).await.unwrap().is_none(),
        "目录已缺失的登记行应被清掉"
    );
}

/// 卸载 id 不合法（拼路径前的安全校验）必须被拒，不能碰磁盘。
#[tokio::test]
async fn uninstall_rejects_an_unsafe_id() {
    let dir = TempDir::new("unsafeid");
    let manager = Arc::new(PluginManager::new(dir.0.clone()));
    let err = manager.uninstall_plugin("../../evil").await.unwrap_err();
    assert!(format!("{err}").contains("不合法"), "{err}");
}

/// 启停：disable 停用 + 事件；enable 重新激活 + 事件（DB 未初始化时持久化跳过，
/// 动作照走）。
#[tokio::test]
async fn disable_then_enable_roundtrips() {
    let dir = TempDir::new("toggledisable");
    let manager = Arc::new(PluginManager::new(dir.0.clone()));
    manager.init().await.unwrap();

    write_plugin(&dir.0, "com.example.toggle", "v1");
    manager.scan_and_diff_plugins().await.unwrap();
    assert!(manager.get_loaded_plugin("com.example.toggle").is_some());

    // 先订阅后动作（broadcast 不重放旧消息）
    let mut rx = get_event_manager().subscribe();
    manager.disable_plugin("com.example.toggle").await.unwrap();
    let event = recv_matching(
        &mut rx,
        |e| matches!(e, PluginEvent::PluginDisabled { plugin_id } if plugin_id == "com.example.toggle"),
    );
    assert!(matches!(event, PluginEvent::PluginDisabled { .. }));

    let mut rx = get_event_manager().subscribe();
    manager.enable_plugin("com.example.toggle").await.unwrap();
    let event = recv_matching(
        &mut rx,
        |e| matches!(e, PluginEvent::PluginEnabled { plugin_id } if plugin_id == "com.example.toggle"),
    );
    assert!(matches!(event, PluginEvent::PluginEnabled { .. }));
}

/// 全量重载（VS Code Reload Window）：清快照 → 重扫 → 全部插件重新加载激活。
#[tokio::test]
async fn reload_reloads_everything() {
    let dir = TempDir::new("reload");
    let manager = Arc::new(PluginManager::new(dir.0.clone()));
    manager.init().await.unwrap();

    write_plugin(&dir.0, "com.example.one", "v1");
    write_plugin(&dir.0, "com.example.two", "v1");
    manager.scan_and_diff_plugins().await.unwrap();
    assert_eq!(manager.list_loaded_plugins().len(), 2);

    // 先制造一个 needs_reload（模拟运行中清单被换过）
    write_plugin(&dir.0, "com.example.one", "v2");
    manager.scan_and_diff_plugins().await.unwrap();
    assert_eq!(manager.pending_reloads().len(), 1);

    // 重载后：重载标记清空，两个插件重新在运行时（快照清空 → 全部走「新增」）
    let diff = manager.reload_plugins().await.unwrap();
    assert_eq!(diff.added.len(), 2, "{diff:?}");
    assert!(manager.pending_reloads().is_empty());
    assert_eq!(manager.list_loaded_plugins().len(), 2);
    assert!(manager.get_loaded_plugin("com.example.one").is_some());
    assert!(manager.get_loaded_plugin("com.example.two").is_some());
}

/// 没有安装目录（空 install_dir，未配置）时扫描是空操作，不 panic。
#[tokio::test]
async fn scan_without_install_dir_is_a_noop() {
    let manager = Arc::new(PluginManager::new(PathBuf::new()));
    let diff = manager.scan_and_diff_plugins().await.unwrap();
    assert_eq!(diff, PluginDiff::default());
}
