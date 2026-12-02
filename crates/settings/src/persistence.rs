//! 设置持久化与进程级快照（与具体设置域无关的横切基础设施）。
//!
//! - 磁盘读写：`config_dir` / `settings_path` / `load_settings` / `save_settings`
//!   （原子写：临时文件 + rename，避免进程中途退出留下半截 JSON）。
//! - 进程级快照：`CONNECTION_DEFAULTS` 供**无 `App` 的异步连接路径**读取；
//!   `LAST_SAVE_ERROR` 供界面提示上一次落盘失败原因（落盘失败不影响本进程生效）。

use std::path::PathBuf;
use std::sync::RwLock;

use crate::model::{ConnectionDefaults, Settings};

/// 进程级连接默认值快照：供**无 `App` 的异步连接路径**（`ConnectionService`）读取。
///
/// 由 `save_settings` / `SettingsService::init` 发布：async 上下文拿不到 GPUI global，
/// 但又需要「建连超时 / LAN 关 TLS」这两个参数。
static CONNECTION_DEFAULTS: RwLock<Option<ConnectionDefaults>> = RwLock::new(None);

/// 上一次落盘失败的原因（`None` = 上一次落盘成功 / 还没写过）。
///
/// 为什么要有这个槽：落盘失败**不影响本进程生效**（值已经进了 global），
/// 但用户必须看得见——否则"改了没存住"是完全静默的（架构 §13 K2）。
static LAST_SAVE_ERROR: RwLock<Option<String>> = RwLock::new(None);

/// 读取连接默认值（未发布时回退模型默认）。
pub fn connection_defaults() -> ConnectionDefaults {
    CONNECTION_DEFAULTS
        .read()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_default()
}

/// 发布连接默认值快照（内部使用；`save_settings` / `init` 调用）。
pub(crate) fn publish_connection_defaults(defaults: &ConnectionDefaults) {
    if let Ok(mut guard) = CONNECTION_DEFAULTS.write() {
        *guard = Some(defaults.clone());
    }
}

/// 全局设置目录：`<RDS_HOME>/config`（默认 RDS_HOME = 可执行文件所在目录，即安装目录）。
///
/// 路径口径全在 [`paths`]：本 crate **不自拼** `APPDATA` / 目录名（见 `docs/architecture/runtime/data-paths.md`）。
/// 测试构建的数据根本身由 `paths` 的 `test-support` 隔离（各成员在 `[dev-dependencies]` 打开），
/// 因此这里不需要任何测试专用分支。
pub fn config_dir() -> PathBuf {
    paths::config_dir()
}

/// 配置文件路径。
pub fn settings_path() -> PathBuf {
    config_dir().join("settings.json")
}

/// 从指定路径加载设置；文件不存在时用默认值，**文件在但读不动**时先试 `.bak`，
/// 仍不行才回退默认值并明确告警（不覆盖坏文件）。
pub fn load_settings_from(path: &std::path::Path) -> Settings {
    let settings = if path.exists() {
        match read_settings_file(path) {
            Ok(settings) => settings,
            Err(reason) => {
                // 静默回退默认等于把用户配置全丢掉，还让人以为"设置没了"是本机问题；
                // 先把坏因说出来，再尝试上一次保存留下的备份。
                eprintln!(
                    "[settings] {} 解析失败（{reason}）；原文件保持不动",
                    path.display()
                );
                let backup = backup_path(path);
                match read_settings_file(&backup) {
                    Ok(settings) => {
                        eprintln!(
                            "[settings] 本次用备份 {} 的值恢复（下一次保存会覆盖主文件）",
                            backup.display()
                        );
                        settings
                    }
                    Err(backup_reason) => {
                        eprintln!(
                            "[settings] 备份 {} 也不可用（{backup_reason}）；本次用默认值",
                            backup.display()
                        );
                        Settings::default()
                    }
                }
            }
        }
    } else {
        Settings::default()
    };
    // 取全部开关的进程内镜像随加载同步（执行网关在 tokio 线程里读它，见
    // `model::result_panel::fetch_all_now` 的注释）。
    crate::model::result_panel::publish_fetch_all(settings.result_panel.fetch_all);
    settings
}

/// 读一个设置文件并解析（含 JSON 级迁移）；错误带上可读原因。
fn read_settings_file(path: &std::path::Path) -> Result<Settings, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("读取失败：{e}"))?;
    serde_json::from_str(&migrate_editor_format_keys(&text))
        .map_err(|e| format!("JSON 解析失败：{e}"))
}

/// 上一次保存的备份路径：`settings.json` → `settings.json.bak`。
fn backup_path(path: &std::path::Path) -> std::path::PathBuf {
    path.with_extension("json.bak")
}

/// 【2026-11-19】旧 `editor.format_*` 三键 → `sql_format.*` 迁移（JSON 级预变换）。
///
/// SQL 格式化设置自 editor 域迁出成独立节（模型字段随迁）；用户已存的值不能静默
/// 丢成默认。只做**搬移**：旧键存在且新键缺失时才搬，搬完删旧键；两边都有时以
/// 新键为准（用户此后又改过新键的场景）。非对象 / 缺 editor 的 JSON 原样返回。
fn migrate_editor_format_keys(text: &str) -> String {
    let Ok(mut root) = serde_json::from_str::<serde_json::Value>(text) else {
        return text.to_string();
    };
    const LEGACY: [(&str, &str); 3] = [
        ("format_keyword_case", "keyword_case"),
        ("format_indent_width", "indent_width"),
        ("format_on_save", "format_on_save"),
    ];
    // 先取出旧值（`editor` 的可变借用在这块结束时释放），再写入新节
    let mut taken: Vec<(&str, serde_json::Value)> = Vec::new();
    {
        let Some(editor) = root.get_mut("editor").and_then(|v| v.as_object_mut()) else {
            return text.to_string();
        };
        for (old_key, new_key) in LEGACY {
            if let Some(value) = editor.remove(old_key) {
                taken.push((new_key, value));
            }
        }
    }
    if taken.is_empty() {
        return text.to_string();
    }
    if let Some(root_map) = root.as_object_mut() {
        let target = root_map
            .entry("sql_format")
            .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
        if let Some(map) = target.as_object_mut() {
            for (new_key, value) in taken {
                map.entry(new_key).or_insert(value);
            }
        }
    }
    serde_json::to_string(&root).unwrap_or_else(|_| text.to_string())
}

/// 从磁盘加载设置（用户配置目录）。
pub fn load_settings() -> Settings {
    load_settings_from(&settings_path())
}

/// 保存到指定路径：**原子写**（唯一临时文件 + fsync + rename），并留一份 `.bak`。
///
/// 为什么不是直写：直写时进程在写一半退出，`settings.json` 就会是半截 JSON——
/// 下次启动解析失败即回退默认，等于把用户配置全丢了。
/// 为什么临时文件名带 pid + 纳秒：两个实例同时保存时，原来的固定 `json.tmp`
/// 会被对方改写/删掉，最后 rename 上去的可能是一份别人的半截内容。
/// 为什么先 `sync_all`：rename 只是改目录项，数据可能还在页缓存里；掉电后
/// 会出现"文件存在但内容为新旧混合"的 JSON——比没有备份更难诊断。
pub fn save_settings_to(path: &std::path::Path, settings: &Settings) -> Result<(), String> {
    use std::io::Write;

    let dir = path
        .parent()
        .ok_or_else(|| format!("配置路径没有父目录：{}", path.display()))?;
    let text = serde_json::to_string_pretty(settings).map_err(|e| format!("序列化失败：{e}"))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = dir.join(format!(
        "{}.{}.{}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("settings.json"),
        std::process::id(),
        stamp
    ));

    let write_tmp = std::fs::create_dir_all(dir)
        .map_err(|e| format!("未能写入：建配置目录失败：{e}"))
        .and_then(|()| {
            let mut file = std::fs::File::create(&tmp)
                .map_err(|e| format!("未能写入：建临时文件失败：{e}"))?;
            file.write_all(text.as_bytes())
                .map_err(|e| format!("未能写入：写临时文件失败：{e}"))?;
            // 先把内容刷到磁盘，再让 rename 生效（否则掉电后可能拿到空/半截文件）。
            file.sync_all()
                .map_err(|e| format!("未能写入：刷盘失败：{e}"))
        })
        .and_then(|()| {
            // 备份上一次的好文件；备份失败不阻断保存（没有备份也比不保存强）。
            if path.exists() {
                if let Err(e) = std::fs::copy(path, backup_path(path)) {
                    eprintln!("[settings] 写备份失败（已跳过）：{e}");
                }
            }
            Ok(())
        })
        .and_then(|()| {
            std::fs::rename(&tmp, path)
                .map_err(|e| format!("未能写入 {}：{e}", path.display()))
        });

    if let Err(error) = write_tmp {
        // 失败的临时文件不留在用户配置目录里。
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    Ok(())
}

/// 上一次落盘失败的原因（不清除；下一次成功后自动清空）。
pub fn last_save_error() -> Option<String> {
    LAST_SAVE_ERROR.read().ok().and_then(|g| g.clone())
}

/// 记录落盘结果。
pub(crate) fn set_last_save_error(err: Option<String>) {
    if let Ok(mut guard) = LAST_SAVE_ERROR.write() {
        *guard = err;
    }
}

/// 保存设置到磁盘（幂等）。
///
/// 失败时**不改本进程已生效的值**（已进 global），只记录原因供界面提示
/// （[`last_save_error`]）。
pub fn save_settings(settings: &Settings) -> Result<(), String> {
    // 先发布快照：本进程内的消费方（异步连接路径等）不受落盘结果影响。
    publish_connection_defaults(&settings.connection_defaults);
    let result = save_settings_to(&settings_path(), settings);
    set_last_save_error(result.as_ref().err().cloned());
    result
}

/// 落盘并忽略返回值（失败原因已记进 `LAST_SAVE_ERROR`，由设置页展示）。
///
/// 各 `set_*` 走这里：它们不因落盘失败而回滚内存值，也不向调用方改签名。
pub(crate) fn persist(settings: &Settings) {
    // 每次落盘都把「取全部」开关同步进进程内镜像：设置页勾选后下一次执行即生效，
    // 不依赖重启（执行侧没有 `App`，读不到 `Settings`，见 `model::result_panel`）。
    crate::model::result_panel::publish_fetch_all(settings.result_panel.fetch_all);
    let _ = save_settings(settings);
}

#[cfg(test)]
mod tests {
    use super::migrate_editor_format_keys;

    /// 旧 editor.format_* 三键搬进 sql_format.*，旧键删除、其余键不动
    #[test]
    fn legacy_editor_format_keys_move_to_sql_format() {
        let old = r#"{
            "editor": {"show_line_numbers": true, "format_keyword_case": "upper", "format_indent_width": 4, "format_on_save": true},
            "appearance": {"font_size": 14}
        }"#;
        let out = migrate_editor_format_keys(old);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        // 旧键已删
        assert!(v["editor"].get("format_keyword_case").is_none());
        assert!(v["editor"].get("format_indent_width").is_none());
        assert!(v["editor"].get("format_on_save").is_none());
        // 新键在位，值原样
        assert_eq!(v["sql_format"]["keyword_case"], "upper");
        assert_eq!(v["sql_format"]["indent_width"], 4);
        assert_eq!(v["sql_format"]["format_on_save"], true);
        // editor 其余键与别的节不动
        assert_eq!(v["editor"]["show_line_numbers"], true);
        assert_eq!(v["appearance"]["font_size"], 14);
    }

    /// 两边都有时以新键为准（用户迁移后又改过新键的场景）
    #[test]
    fn existing_sql_format_keys_win_over_legacy() {
        let old = r#"{
            "editor": {"format_keyword_case": "upper"},
            "sql_format": {"keyword_case": "lower"}
        }"#;
        let out = migrate_editor_format_keys(old);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["sql_format"]["keyword_case"], "lower");
        assert!(v["editor"].get("format_keyword_case").is_none());
    }

    /// 没有旧键 / 坏 JSON：原样返回
    #[test]
    fn untouched_inputs_pass_through() {
        let fresh = r#"{"editor": {"env_timeout_ms": 60000}}"#;
        assert_eq!(migrate_editor_format_keys(fresh), fresh);
        let broken = "not json";
        assert_eq!(migrate_editor_format_keys(broken), broken);
    }

    /// 迁移后的 JSON 能解析进 Settings（sql_format 字段拿到搬来的值）
    #[test]
    fn migrated_json_loads_into_settings() {
        let old = r#"{"editor": {"format_keyword_case": "upper", "format_indent_width": 8}}"#;
        let migrated = migrate_editor_format_keys(old);
        let settings: super::Settings = serde_json::from_str(&migrated).unwrap();
        assert_eq!(settings.sql_format.keyword_case, "upper");
        assert_eq!(settings.sql_format.indent_width, 8);
    }

    /// 每次保存的文件路径（各用例独立目录，避免互相干扰）。
    fn temp_settings_path(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rds_settings_persist_{}_{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建目录");
        dir.join("settings.json")
    }

    /// 保存前先备份它要替换的那份文件：主文件被写坏时才有东西可回。
    #[test]
    fn save_backs_up_the_file_it_replaces() {
        let path = temp_settings_path("backup");
        std::fs::write(&path, r#"{"marker":"old"}"#).expect("预置旧文件");

        super::save_settings_to(&path, &super::Settings::default()).expect("保存");

        let backup = std::fs::read_to_string(super::backup_path(&path)).expect("读备份");
        assert_eq!(backup, r#"{"marker":"old"}"#, "备份必须是上一次文件的原文");
        let text = std::fs::read_to_string(&path).expect("读主文件");
        serde_json::from_str::<serde_json::Value>(&text).expect("主文件必须是合法 JSON");
    }

    /// 主文件是半截 JSON 时用备份的值，并且**不覆盖**坏文件（留给用户/诊断）。
    #[test]
    fn broken_main_file_falls_back_to_the_backup() {
        let path = temp_settings_path("broken");
        let good = serde_json::to_string(&super::Settings::default()).expect("序列化默认值");
        std::fs::write(super::backup_path(&path), &good).expect("写备份");
        std::fs::write(&path, "{ \"appearance\": {").expect("写坏主文件");

        let loaded = super::load_settings_from(&path);

        assert_eq!(
            std::fs::read_to_string(&path).expect("读坏文件"),
            "{ \"appearance\": {",
            "加载不得改写坏文件"
        );
        let loaded_value =
            serde_json::to_value(&loaded).expect("序列化加载结果");
        let backup_value: serde_json::Value =
            serde_json::from_str(&good).expect("解析备份内容");
        assert_eq!(
            loaded_value, backup_value,
            "坏主文件必须回落到备份的值，而不是静默默认"
        );
    }
}
