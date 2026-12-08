//! rds-connection — 数据源连接领域模型（Phase A）。
//!
//! 字段对齐 `global_connections` 表列（engine/persistence/global_db.rs）与
//! v1 `DATA-SOURCE-MODULE.md` 表设计；ID 前缀见 engine `id_prefix.rs`：
//!   - `G_xxx`   全局（global.db / global_connections），所有项目可见
//!   - `P_xxx`   项目（project.db / connections），仅当前项目
//!
//! 历史 `GP_xxx`（项目内保存的全局快照）已退役：作用域只有「全局 / 项目」两值，
//! 全局的意义就是「所有项目都能引用」，不再往项目库里落第二份快照。

use serde::{Deserialize, Serialize};
use specta::Type;

/// 连接作用域（二选一，没有第三态）。
///
/// - `Global`：存全局（G_xxx），所有项目可见 / 可引用
/// - `Project`：存当前项目（P_xxx），仅本项目可见
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Type)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionScope {
    /// 全局（所有项目可见）
    #[default]
    Global,
    /// 仅当前项目
    Project,
}

impl ConnectionScope {
    /// 是否包含全局侧（恒为真，仅 `Global` 一档）。
    pub fn includes_global(&self) -> bool {
        matches!(self, Self::Global)
    }

    /// 是否包含项目侧（恒为真，仅 `Project` 一档）。
    pub fn includes_project(&self) -> bool {
        matches!(self, Self::Project)
    }

    /// UI 提示文案：说明保存作用域与落库位置（G_/P_ 前缀）。
    /// 原型 v2（§2.1/§7 #6）已移除「行内落点提示行」，此处仅为保存时的作用域说明文本。
    pub fn hint(&self) -> &'static str {
        match self {
            Self::Global => "全局 → 保存至 global_connections（G_xxx），所有项目可见",
            Self::Project => "项目 → 保存至当前项目 project.db（P_xxx）",
        }
    }
}

/// 数据源连接（领域模型）。
///
/// 由 `DataSourceSaveInput` 保存后回读得到；`password` 仅以密文形式出现
/// （`password_encrypted`，engine `shared::crypto::encrypt_password`）。
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DataSource {
    /// 连接 ID（G_/P_ 前缀，engine id_prefix 生成）
    pub id: String,
    /// 连接名称（全局唯一，大写检查见 global_db）
    pub name: String,
    /// 驱动类型（"mysql" | "postgres" | "sqlite" | "duckdb" | …）
    pub db_type: String,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub database: Option<String>,
    pub schema_name: Option<String>,
    pub username: Option<String>,
    /// AES-256-GCM 加密后的密码（列表/导出场景禁止回显明文）
    pub password_encrypted: Option<String>,
    pub description: Option<String>,
    pub driver_id: Option<String>,
    pub environment_id: Option<String>,
    pub auth_config_id: Option<String>,
    pub auth_method: Option<String>,
    /// 旧单值引用（决策 #136 后不再写入，仅列保留）。
    pub network_config_id: Option<String>,
    /// 有序网络节点引用：`[{"node_id":"…","enabled":true}]`（决策 #136）。
    pub network_refs: Option<String>,
    /// 驱动属性 JSON（key-value）
    pub driver_properties: Option<String>,
    /// 高级选项 JSON
    pub advanced_options: Option<String>,
    /// 额外选项 JSON
    pub options: Option<String>,
    /// 标签 JSON 数组
    pub tags: Option<String>,
    /// DuckDB 联邦元数据缓存路径（global_connections.metadata_path）
    pub metadata_path: Option<String>,
    /// 测试/连接时探测到的服务器版本
    pub server_version: Option<String>,
    /// 作用域
    pub scope: ConnectionScope,
    pub is_active: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// 新建/更新连接的保存输入（Phase A 对话框提交对象）。
///
/// `url` 为完整 URI（可含 user:pass 凭据）；`username`/`password` 单独提供时
/// 若 URL 无凭据则注入（service 层处理）。
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DataSourceSaveInput {
    /// 连接名称
    pub name: String,
    /// 驱动类型
    pub db_type: String,
    /// 连接 URL（如 mysql://host:3306/db）
    pub url: String,
    pub username: Option<String>,
    pub password: Option<String>,
    /// 作用域（默认仅全局）
    #[serde(default)]
    pub scope: ConnectionScope,
    pub description: Option<String>,
    pub driver_id: Option<String>,
    pub environment_id: Option<String>,
    pub auth_config_id: Option<String>,
    pub auth_method: Option<String>,
    /// 旧单值引用（决策 #136 后不再写入，仅列保留）。
    pub network_config_id: Option<String>,
    /// 有序网络节点引用：`[{"node_id":"…","enabled":true}]`（决策 #136）。
    pub network_refs: Option<String>,
    pub driver_properties: Option<String>,
    pub advanced_options: Option<String>,
    pub options: Option<String>,
    pub tags: Option<String>,
    /// 是否保存凭据（P0-4，2026-10-24）：`false` 时密码（含落库加密）不写入，
    /// 仅本次会话可用、下次需重输；默认保存（对齐 DBeaver `setSavePassword(true)`）。
    #[serde(default)]
    pub save_password: Option<bool>,
    pub schema_name: Option<String>,
    /// DuckDB 联邦加速的元数据缓存路径（对应 global_connections.metadata_path）。
    pub metadata_path: Option<String>,
}

impl DataSource {
    /// 连接级导航偏好（P1，2026-10-25）：从 `advanced_options` JSON 解析，缺失回退默认。
    pub fn navigator_settings(&self) -> NavigatorSettings {
        NavigatorSettings::from_advanced_options(self.advanced_options.as_deref())
    }
}

impl DataSourceSaveInput {
    /// 快速构造（对话框默认路径）
    pub fn new(
        name: impl Into<String>,
        db_type: impl Into<String>,
        url: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            db_type: db_type.into(),
            url: url.into(),
            username: None,
            password: None,
            scope: ConnectionScope::Global,
            description: None,
            driver_id: None,
            environment_id: None,
            auth_config_id: None,
            auth_method: None,
            network_config_id: None,
            network_refs: None,
            driver_properties: None,
            advanced_options: None,
            options: None,
            tags: None,
            save_password: None,
            schema_name: None,
            metadata_path: None,
        }
    }
}

/// 连接级导航偏好（P1「导航设置并入连接设置」，2026-10-25，对齐 DBeaver `DBNBrowseSettings`）。
///
/// 序列化进 `DataSource.advanced_options` JSON 的 `navigator` 子对象（其余键保留）；
/// 缺省 = 全 `false` = 现状（隐藏系统对象）。只建模 RDS 有语义的字段——DBeaver 的
/// `hideFolders` / `mergeEntities` / `showUtilityObjects` / `hideVirtualModel` 在 RDS
/// 导航结构（NavPath：Connection→Catalog→Schema→Folder→Table）下无对应物，不建模。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub struct NavigatorSettings {
    /// 显示系统对象（默认 `false` = 隐藏系统 catalog / schema，现状）。
    pub show_system_objects: bool,
    /// 隐藏 schema 层（PG 单 schema 库展平；二期，声明不渲染）。
    pub hide_schemas: bool,
    /// 只显示实体（二期，声明不渲染）。
    pub show_only_entities: bool,
}

impl NavigatorSettings {
    /// advanced_options JSON 中承载本设置组的键。
    pub const KEY: &'static str = "navigator";

    /// 从 `advanced_options` JSON 解析（缺失 / 非法 JSON / 无 `navigator` 键 → 全默认，
    /// 不 panic、不静默丢数据——与 `strip_file_db_noise` 同一策略）。
    pub fn from_advanced_options(raw: Option<&str>) -> Self {
        let Some(raw) = raw else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
            return Self::default();
        };
        value
            .get(Self::KEY)
            .and_then(|n| serde_json::from_value::<NavigatorSettings>(n.clone()).ok())
            .unwrap_or_default()
    }

    /// 把本设置组**并入** `advanced_options` JSON（保留 ssl / network_chain / policy_overrides
    /// 等其他键；原值为非对象或非法 JSON 时以全新对象开始）。
    pub fn apply_to_advanced_options(&self, raw: Option<&str>) -> Option<String> {
        let mut value = raw
            .and_then(|r| serde_json::from_str::<serde_json::Value>(r).ok())
            .filter(|v| v.is_object())
            .unwrap_or_else(|| serde_json::json!({}));
        if let Some(obj) = value.as_object_mut() {
            obj.insert(
                Self::KEY.into(),
                serde_json::to_value(*self).unwrap_or_else(|_| serde_json::json!({})),
            );
        }
        Some(value.to_string())
    }
}

/// 会话初始化偏好（刀 6，2026-12-08，对齐 DBeaver「连接设置 › 会话初始化」）。
///
/// 序列化进 `DataSource.advanced_options` JSON 的 `session` 子对象（其余键保留）。
/// 只建模**有消费点**的一项：`default_schema` —— 建连成功（以及每次重连成功）后在会话里
/// 执行方言对应的「切默认 schema」语句（PG `SET search_path` / MySQL `USE` / DuckDB `USE`），
/// 让未限定名的第一条查询就落在它上面，不必用户先去导航里点一次 schema。
///
/// 不建模的项（隔离级别 / 空闲回收 / Bootstrap SQL）在当前实现里没有消费通道，
/// 发布成开关就是假开关 —— 理由与替代路径见开发计划 §6 刀 6。
/// 保活空闲秒数在 `driver_properties` 里的键名。
///
/// 必须是**下划线**形态：`tokio-postgres` 的配置解析只认 `keepalives_idle`，
/// 驼峰 `keepalivesIdle` 会落入「未知键」分支直接让连接失败
/// （vendor `tokio-postgres-0.7.18/src/config.rs`：`keepalives` / `keepalives_idle` /
/// `keepalives_interval` / `keepalives_retries`）。
pub const KEEPALIVE_IDLE_KEY: &str = "keepalives_idle";

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub struct SessionSettings {
    /// 默认 schema（`None` / 空串 = 用服务端或库的默认，不下发任何语句）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_schema: Option<String>,
    /// 查询前 SQL（刀 13）：每条**用户语句**下发前，先在同一连接上执行这一段。
    ///
    /// 与「建连后一次性」的 [`Self::bootstrap_sql`] 严格区分：这一项是**每次**查询前的
    /// 准备语句（典型用法：`SET statement_timeout` / `SET TIME ZONE` / 临时会话变量）。
    ///
    /// 消费点在 `engine::services::sql_service::execute` 的非事务分支：
    /// 应用 schema 上下文之后、下发用户语句之前；**显式事务内不执行**（不污染事务），
    /// 存在本项时该连接的结果缓存读写都关闭（否则命中缓存等于这段 SQL 没跑）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pre_query_sql: Option<String>,
    /// Bootstrap SQL（刀 14）：**每次建连成功后**执行一次（首连 + 每次重连）。
    ///
    /// 对齐 DBeaver「Initialization › Bootstrap SQL queries」的时机，但边界更严：
    /// 只放行会话设置类语句（`SET` / `USE` / `RESET` / `ALTER SESSION` / `PRAGMA`，
    /// 且拒绝 `SET GLOBAL` / `SET PERSIST` / `PRAGMA writable_schema` 与含 `rds_global` 的语句），
    /// 白名单在 `engine::services::session_init` 里。
    ///
    /// 多句用 `;` 分隔，按序执行；与 `pre_query_sql` 的区别只在**频率**：
    /// 这里每连接一次，那里每条语句一次。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bootstrap_sql: Option<String>,
    /// Bootstrap SQL 失败时是否只告警继续（对齐 DBeaver「Ignore SQL errors」）。
    ///
    /// 默认 `false` = 失败即致命（建连失败）。只有真正存在 `bootstrap_sql` 时才有意义；
    /// 单独打开它不会让 `session` 键留在 JSON 里（见 `apply_to_advanced_options`）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bootstrap_ignore_errors: bool,
}

impl SessionSettings {
    /// advanced_options JSON 中承载本设置组的键。
    pub const KEY: &'static str = "session";

    /// 从 `advanced_options` JSON 解析（缺失 / 非法 JSON / 无 `session` 键 → 默认，
    /// 空白串按「未设」处理——界面上清空输入框等于取消默认 schema）。
    pub fn from_advanced_options(raw: Option<&str>) -> Self {
        let Some(raw) = raw else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
            return Self::default();
        };
        let mut parsed = value
            .get(Self::KEY)
            .and_then(|s| serde_json::from_value::<SessionSettings>(s.clone()).ok())
            .unwrap_or_default();
        parsed.default_schema = parsed
            .default_schema
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        // 查询前 SQL 只去掉首尾空白：中间的换行/缩进是用户的排版，不能动
        // （多语句、行注释都靠换行维持，压缩成一行会把 `--` 之后的语句吃掉）。
        parsed.pre_query_sql = parsed
            .pre_query_sql
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        // Bootstrap SQL 同理：只去首尾空白，多句之间的换行与 `;` 一律原样交给切分器
        parsed.bootstrap_sql = parsed
            .bootstrap_sql
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        // 「忽略错误」只在这一段真的存在时才算设置；空 Bootstrap 留着它会让
        // 「有没有配置」和「要不要忽略」两件事糊在一起，UNCHANGED 判定也会被扰动
        if parsed.bootstrap_sql.is_none() {
            parsed.bootstrap_ignore_errors = false;
        }
        parsed
    }

    /// 把本设置组**并入** `advanced_options` JSON（保留 ssl / network_chain / policy_overrides /
    /// navigator 等其他键；原值为非对象或非法 JSON 时以全新对象开始）。
    ///
    /// 两个字段都为空时**移除**该键而不是写 `null`：落库里「没设」与「设了个空」
    /// 必须是同一种形态，否则旧配置比对 / UNCHANGED 判定会被空对象扰动。
    /// 只有一项为空时不能直接 remove 整个键——否则会连带抹掉另一项（刀 13 加
    /// `pre_query_sql` 时就必须把判据从"只 default_schema 非空"改成"两者皆空"）。
    pub fn apply_to_advanced_options(&self, raw: Option<&str>) -> Option<String> {
        let mut value = raw
            .and_then(|r| serde_json::from_str::<serde_json::Value>(r).ok())
            .filter(|v| v.is_object())
            .unwrap_or_else(|| serde_json::json!({}));
        let obj = value.as_object_mut()?;
        let schema_set = self
            .default_schema
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        let pre_query_set = self
            .pre_query_sql
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        let bootstrap_set = self
            .bootstrap_sql
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
        if schema_set || pre_query_set || bootstrap_set {
            obj.insert(
                Self::KEY.into(),
                // 「忽略错误」只随 Bootstrap 一起落库：没配 SQL 却留下 true，
                // 会让下一次读到"有个开关是开的"而无处生效（假开关的另一种形态）
                serde_json::to_value(SessionSettings {
                    bootstrap_ignore_errors: self.bootstrap_ignore_errors && bootstrap_set,
                    ..self.clone()
                })
                .unwrap_or_else(|_| serde_json::json!({})),
            );
        } else {
            obj.remove(Self::KEY);
        }
        Some(value.to_string())
    }
}

/// 连接级「错误和超时」（刀 8）。
///
/// 只建模**有消费点**的一项：`connect_ms` —— 建连超时（毫秒）。消费点是
/// `connection_service/runtime.rs` 的建连循环：连接级覆盖优先，没有就继承全局
/// `settings::connection_defaults().connect_timeout_ms`。
///
/// 不建模的六项（关闭超时 / 校验超时 / 出错回滚 / 断连恢复 / 重试次数 / 取消检查间隔）
/// 在当前实现里没有消费通道，发布成控件就是假开关 —— 页面用禁用行写清原因，
/// 理由与升级路径见开发计划 §6 刀 8。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub struct TimeoutSettings {
    /// 建连超时（毫秒）；`None` = 继承全局。`0` 按「未设」处理——界面上清空或填 0
    /// 都表示"用全局"，落库里必须是同一种形态。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect_ms: Option<u64>,
}

impl TimeoutSettings {
    /// advanced_options JSON 中承载本设置组的键。
    pub const KEY: &'static str = "timeouts";

    /// 从 `advanced_options` JSON 解析（缺失 / 非法 JSON / 无 `timeouts` 键 → 默认）。
    ///
    /// `connect_ms == Some(0)` 归一成 `None`：0 秒超时不可能是一次有意义的配置，
    /// 真实的 0 只会让建连立刻失败。
    pub fn from_advanced_options(raw: Option<&str>) -> Self {
        let Some(raw) = raw else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
            return Self::default();
        };
        let mut parsed = value
            .get(Self::KEY)
            .and_then(|s| serde_json::from_value::<TimeoutSettings>(s.clone()).ok())
            .unwrap_or_default();
        parsed.connect_ms = parsed.connect_ms.filter(|v| *v > 0);
        parsed
    }

    /// 把本设置组**并入** `advanced_options` JSON（保留其它键）。
    ///
    /// `connect_ms` 为 `None` 时**移除**该键而不是写 `null`：与 [`SessionSettings`] 同口径——
    /// "没设"和"设了个空"必须是同一种落库形态，否则旧配置比对会被空对象扰动。
    pub fn apply_to_advanced_options(&self, raw: Option<&str>) -> Option<String> {
        let mut value = raw
            .and_then(|r| serde_json::from_str::<serde_json::Value>(r).ok())
            .filter(|v| v.is_object())
            .unwrap_or_else(|| serde_json::json!({}));
        let obj = value.as_object_mut()?;
        match self.connect_ms.filter(|v| *v > 0) {
            Some(_) => {
                obj.insert(
                    Self::KEY.into(),
                    serde_json::to_value(*self).unwrap_or_else(|_| serde_json::json!({})),
                );
            }
            None => {
                obj.remove(Self::KEY);
            }
        }
        Some(value.to_string())
    }
}

/// 测试连接结果。
///
/// 与原型「测试连接 → 成功（版本＋延迟）」反馈一致；失败时 `message` 承载可读原因。
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct TestResult {
    pub success: bool,
    pub message: String,
    /// 建连+探测总耗时（毫秒）
    pub latency_ms: Option<u64>,
    /// 探测到的服务器版本（如 "8.4.0" / "16.4"）
    pub version: Option<String>,
}

impl TestResult {
    pub fn ok(message: impl Into<String>, latency_ms: u64, version: Option<String>) -> Self {
        Self {
            success: true,
            message: message.into(),
            latency_ms: Some(latency_ms),
            version,
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            success: false,
            message: message.into(),
            latency_ms: None,
            version: None,
        }
    }
}

/// 删除结果（删除连接时同时清理 Secret 联动，见 service 层）。
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct DeleteResult {
    pub conn_id: String,
    pub removed_secret: bool,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    // ===== P1 导航设置（2026-10-25）=====

    #[test]
    fn navigator_settings_serde_roundtrip() {
        let s = NavigatorSettings {
            show_system_objects: true,
            ..Default::default()
        };
        let raw = s.apply_to_advanced_options(None).expect("序列化");
        assert!(raw.contains("\"navigator\""));
        let back = NavigatorSettings::from_advanced_options(Some(&raw));
        assert!(back.show_system_objects);
        // 默认全 false 序列化也产出 navigator 键（关=现状，与显式写 true 可区分）。
        let off = NavigatorSettings::default()
            .apply_to_advanced_options(None)
            .unwrap();
        assert!(!NavigatorSettings::from_advanced_options(Some(&off)).show_system_objects);
    }

    #[test]
    fn navigator_settings_missing_or_bad_json_falls_back() {
        assert_eq!(
            NavigatorSettings::from_advanced_options(None),
            Default::default()
        );
        assert_eq!(
            NavigatorSettings::from_advanced_options(Some("not-json")),
            Default::default()
        );
        // 有 advanced_options 但无 navigator 键 → 默认（不 panic）。
        assert_eq!(
            NavigatorSettings::from_advanced_options(Some(r#"{"ssl":{"mode":"disable"}}"#)),
            Default::default()
        );
    }

    #[test]
    fn navigator_settings_preserves_other_advanced_keys() {
        let raw = Some(r#"{"ssl":{"mode":"verify-full"},"policy_overrides":["read_only"]}"#);
        let merged = NavigatorSettings {
            show_system_objects: true,
            ..Default::default()
        }
        .apply_to_advanced_options(raw)
        .expect("并入");
        let v: serde_json::Value = serde_json::from_str(&merged).expect("json");
        assert_eq!(v["ssl"]["mode"], "verify-full");
        assert_eq!(v["policy_overrides"][0], "read_only");
        assert_eq!(v["navigator"]["show_system_objects"], true);
    }

    #[test]
    fn data_source_navigator_settings_accessor() {
        let mut ds = DataSource {
            id: "G_conn_1".to_string(),
            name: "prod".to_string(),
            db_type: "postgres".to_string(),
            host: None,
            port: None,
            database: None,
            schema_name: None,
            username: None,
            password_encrypted: None,
            description: None,
            driver_id: None,
            environment_id: None,
            auth_config_id: None,
            auth_method: None,
            network_config_id: None,
            network_refs: None,
            driver_properties: None,
            advanced_options: None,
            options: None,
            tags: None,
            metadata_path: None,
            server_version: None,
            scope: ConnectionScope::Global,
            is_active: false,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        };
        assert!(!ds.navigator_settings().show_system_objects);
        ds.advanced_options = Some(
            NavigatorSettings {
                show_system_objects: true,
                ..Default::default()
            }
            .apply_to_advanced_options(None)
            .unwrap(),
        );
        assert!(ds.navigator_settings().show_system_objects);
    }

    #[test]
    fn test_scope_semantics() {
        assert!(ConnectionScope::Global.includes_global());
        assert!(!ConnectionScope::Global.includes_project());
        assert!(ConnectionScope::Project.includes_project());
        assert!(!ConnectionScope::Project.includes_global());
        assert!(ConnectionScope::Global.hint().contains("G_"));
        assert!(ConnectionScope::Project.hint().contains("P_"));
    }

    #[test]
    fn test_test_result_ok_err() {
        let ok = TestResult::ok("成功", 12, Some("8.4.0".into()));
        assert!(ok.success);
        assert_eq!(ok.latency_ms, Some(12));
        assert_eq!(ok.version.as_deref(), Some("8.4.0"));

        let err = TestResult::err("连接被拒绝");
        assert!(!err.success);
        assert_eq!(err.latency_ms, None);
    }

    #[test]
    fn test_save_input_serde_roundtrip() {
        let input = DataSourceSaveInput {
            scope: ConnectionScope::Project,
            ..DataSourceSaveInput::new("demo", "postgres", "postgres://h:5432/db")
        };
        let json = serde_json::to_string(&input).expect("serialize");
        assert!(json.contains("\"project\""));
        let back: DataSourceSaveInput = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.scope, ConnectionScope::Project);
        assert_eq!(back.name, "demo");
    }

    #[test]
    fn test_scope_hint_texts() {
        // 作用域只有「全局 / 项目」两值（GlobalAndProject 已退役）
        assert_eq!(
            ConnectionScope::Global.hint(),
            "全局 → 保存至 global_connections（G_xxx），所有项目可见"
        );
        assert_eq!(
            ConnectionScope::Project.hint(),
            "项目 → 保存至当前项目 project.db（P_xxx）"
        );

    }

    #[test]
    fn test_scope_serde_roundtrip() {
        for scope in [
            ConnectionScope::Global,
            ConnectionScope::Project,
        ] {
            let json = serde_json::to_string(&scope).unwrap();
            let back: ConnectionScope = serde_json::from_str(&json).unwrap();
            assert_eq!(back, scope);
        }
    }

    #[test]
    fn test_data_source_serde_roundtrip() {
        let ds = DataSource {
            id: "G_conn_1".to_string(),
            name: "prod".to_string(),
            db_type: "postgres".to_string(),
            host: Some("10.0.0.9".to_string()),
            port: Some(5432),
            database: Some("warehouse".to_string()),
            schema_name: Some("public".to_string()),
            username: Some("alice".to_string()),
            password_encrypted: Some("AES:xxxx".to_string()),
            description: Some("生产库".to_string()),
            driver_id: Some("postgres_native".to_string()),
            environment_id: None,
            auth_config_id: None,
            auth_method: Some("password".to_string()),
            network_config_id: None,
            network_refs: None,
            driver_properties: Some("{}".to_string()),
            advanced_options: None,
            options: None,
            tags: Some("[\"prod\",\"core\"]".to_string()),
            metadata_path: Some("/cache/meta".to_string()),
            server_version: Some("16.4".to_string()),
            scope: ConnectionScope::Project,
            is_active: true,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
        };
        let json = serde_json::to_string(&ds).unwrap();
        let back: DataSource = serde_json::from_str(&json).unwrap();
        assert_eq!(back.id, ds.id);
        assert_eq!(back.name, ds.name);
        assert_eq!(back.db_type, ds.db_type);
        assert_eq!(back.password_encrypted, ds.password_encrypted);
        assert_eq!(back.scope, ds.scope);
        assert_eq!(back.server_version.as_deref(), Some("16.4"));
        assert_eq!(back.tags.as_deref(), Some("[\"prod\",\"core\"]"));
    }

    #[test]
    fn test_delete_and_test_result_serde() {
        let del = DeleteResult {
            conn_id: "G_1".to_string(),
            removed_secret: true,
            message: "已删除".to_string(),
        };
        let back: DeleteResult =
            serde_json::from_str(&serde_json::to_string(&del).unwrap()).unwrap();
        assert_eq!(back.conn_id, "G_1");
        assert!(back.removed_secret);

        let tr = TestResult::ok("已连接", 12, Some("8.4.0".to_string()));
        let back: TestResult = serde_json::from_str(&serde_json::to_string(&tr).unwrap()).unwrap();
        assert!(back.success);
        assert_eq!(back.latency_ms, Some(12));
        assert_eq!(back.version.as_deref(), Some("8.4.0"));
    }

    #[test]
    fn session_settings_default_to_none() {
        assert_eq!(
            SessionSettings::from_advanced_options(None).default_schema,
            None
        );
        // 非法 JSON / 无 session 键 / 空白值：一律「未设」，不 panic 不静默留脏值
        assert_eq!(
            SessionSettings::from_advanced_options(Some("{oops")).default_schema,
            None
        );
        assert_eq!(
            SessionSettings::from_advanced_options(Some(r#"{"ssl":{"mode":"require"}}"#))
                .default_schema,
            None
        );
        assert_eq!(
            SessionSettings::from_advanced_options(Some(r#"{"session":{"default_schema":"  "}}"#))
                .default_schema,
            None
        );
    }

    #[test]
    fn session_settings_merge_keeps_other_keys() {
        let raw = r#"{"ssl":{"mode":"require"},"navigator":{"show_system_objects":true}}"#;
        let out = SessionSettings {
            default_schema: Some("sales".to_string()),
            pre_query_sql: None,
            ..Default::default()
        }
        .apply_to_advanced_options(Some(raw))
        .expect("应产出 JSON");
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["session"]["default_schema"], "sales");
        // 其余键必须原样保留（否则改一次默认 schema 会顺手抹掉 SSL 与导航偏好）
        assert_eq!(value["ssl"]["mode"], "require");
        assert_eq!(value["navigator"]["show_system_objects"], true);
        // 往返：再解析回来应得到同一个值
        assert_eq!(
            SessionSettings::from_advanced_options(Some(&out)).default_schema,
            Some("sales".to_string())
        );
    }

    #[test]
    fn session_settings_clear_removes_key_not_null() {
        let raw = r#"{"session":{"default_schema":"sales"},"ssl":{"mode":"require"}}"#;
        let out = SessionSettings {
            default_schema: None,
            pre_query_sql: None,
            ..Default::default()
        }
        .apply_to_advanced_options(Some(raw))
        .expect("应产出 JSON");
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        // 清空 = 移除键（不是写 null），且不能碰其他键
        assert!(value.get("session").is_none(), "清空后不该留 session 键");
        assert_eq!(value["ssl"]["mode"], "require");
    }

    /// 刀 13：两个字段分别设 / 分别清，不能互相抹掉。
    ///
    /// 这条守的是「判据从『default_schema 非空』放宽到『两者皆空』」——
    /// 只清 schema 时如果把整个 `session` 键 remove 掉，用户设的查询前 SQL
    /// 就会在下次保存时静默消失（表单里有、库里没有）。
    #[test]
    fn session_settings_pre_query_survives_schema_clear() {
        let only_pre = SessionSettings {
            default_schema: None,
            pre_query_sql: Some("SET statement_timeout = '30s'".to_string()),
            ..Default::default()
        }
        .apply_to_advanced_options(Some(r#"{"ssl":{"mode":"require"}}"#))
        .expect("应产出 JSON");
        let value: serde_json::Value = serde_json::from_str(&only_pre).unwrap();
        assert_eq!(
            value["session"]["pre_query_sql"], "SET statement_timeout = '30s'",
            "只设查询前 SQL 时必须落库（以前只认 default_schema 非空 → 会被整键移除）"
        );
        assert!(value["session"].get("default_schema").is_none());

        // 清掉 schema、保留 pre_query：session 键仍在，且 pre_query 没丢
        let after = SessionSettings {
            default_schema: None,
            pre_query_sql: Some("SET statement_timeout = '30s'".to_string()),
            ..Default::default()
        }
        .apply_to_advanced_options(Some(
            r#"{"session":{"default_schema":"sales","pre_query_sql":"SET statement_timeout = '30s'"}}"#,
        ))
        .expect("应产出 JSON");
        let value: serde_json::Value = serde_json::from_str(&after).unwrap();
        assert!(value["session"].get("default_schema").is_none());
        assert_eq!(
            value["session"]["pre_query_sql"], "SET statement_timeout = '30s'"
        );

        // 往返：解析回来值一致，且空白串归一成「未设」
        assert_eq!(
            SessionSettings::from_advanced_options(Some(&after)).pre_query_sql,
            Some("SET statement_timeout = '30s'".to_string())
        );
        assert_eq!(
            SessionSettings::from_advanced_options(Some(
                r#"{"session":{"pre_query_sql":"   \n\t "}}"#
            ))
            .pre_query_sql,
            None
        );
    }

    /// 中间的换行 / 缩进必须原样保留：多语句与 `--` 行注释都靠换行分隔，
    /// 一旦压成一行，注释会把后面的语句整段吃掉。
    #[test]
    fn session_pre_query_keeps_inner_newlines() {
        let raw = r#"{"session":{"pre_query_sql":"  SET a = 1;\nSET b = 2;  "}}"#;
        assert_eq!(
            SessionSettings::from_advanced_options(Some(raw)).pre_query_sql,
            Some("SET a = 1;\nSET b = 2;".to_string())
        );
    }

    /// 刀 14：Bootstrap SQL 与查询前 SQL 是**两个独立项**，各自设 / 清都不能互相抹掉。
    #[test]
    fn session_bootstrap_and_pre_query_are_independent() {
        let only_bootstrap = SessionSettings {
            bootstrap_sql: Some("SET TIME ZONE 'UTC'".to_string()),
            bootstrap_ignore_errors: true,
            ..Default::default()
        }
        .apply_to_advanced_options(Some(r#"{"ssl":{"mode":"require"}}"#))
        .expect("应产出 JSON");
        let value: serde_json::Value = serde_json::from_str(&only_bootstrap).unwrap();
        assert_eq!(value["session"]["bootstrap_sql"], "SET TIME ZONE 'UTC'");
        assert_eq!(value["session"]["bootstrap_ignore_errors"], true);
        assert!(value["session"].get("pre_query_sql").is_none());
        assert_eq!(value["ssl"]["mode"], "require");

        // 反向：在只设 Bootstrap 的记录上再设查询前 SQL，两项都要在
        let both = SessionSettings {
            pre_query_sql: Some("SET statement_timeout = '5s'".to_string()),
            bootstrap_sql: Some("SET TIME ZONE 'UTC'".to_string()),
            ..Default::default()
        }
        .apply_to_advanced_options(Some(&only_bootstrap))
        .expect("应产出 JSON");
        let value: serde_json::Value = serde_json::from_str(&both).unwrap();
        assert_eq!(value["session"]["bootstrap_sql"], "SET TIME ZONE 'UTC'");
        assert_eq!(
            value["session"]["pre_query_sql"],
            "SET statement_timeout = '5s'"
        );

        // 清掉 Bootstrap 但保留查询前 SQL：session 键仍在，且 pre_query 没丢
        let cleared = SessionSettings {
            pre_query_sql: Some("SET statement_timeout = '5s'".to_string()),
            ..Default::default()
        }
        .apply_to_advanced_options(Some(&both))
        .expect("应产出 JSON");
        let value: serde_json::Value = serde_json::from_str(&cleared).unwrap();
        assert!(value["session"].get("bootstrap_sql").is_none());
        assert_eq!(
            value["session"]["pre_query_sql"],
            "SET statement_timeout = '5s'"
        );
    }

    /// 「忽略 SQL 错误」只在真的配了 Bootstrap 时才算设置：没配 SQL 却留一个 true，
    /// 就是"配了无效"的假开关，还会扰动 UNCHANGED 判定。
    #[test]
    fn bootstrap_ignore_errors_without_sql_is_not_persisted() {
        let out = SessionSettings {
            bootstrap_ignore_errors: true,
            ..Default::default()
        }
        .apply_to_advanced_options(Some(r#"{"ssl":{"mode":"require"}}"#))
        .expect("应产出 JSON");
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert!(
            value.get("session").is_none(),
            "没配 Bootstrap SQL 却留下 session 键 = 假开关：{out}"
        );

        // 读回来同样归一：空白 bootstrap_sql + true → 两项都当没设
        let parsed = SessionSettings::from_advanced_options(Some(
            r#"{"session":{"bootstrap_sql":"   ","bootstrap_ignore_errors":true}}"#,
        ));
        assert_eq!(parsed.bootstrap_sql, None);
        assert!(!parsed.bootstrap_ignore_errors);
    }

    #[test]
    fn timeout_settings_default_to_inherit() {
        assert_eq!(
            TimeoutSettings::from_advanced_options(None).connect_ms,
            None
        );
        // 非法 JSON / 无 timeouts 键 / 0 值：一律「继承全局」
        assert_eq!(
            TimeoutSettings::from_advanced_options(Some("{oops")).connect_ms,
            None
        );
        assert_eq!(
            TimeoutSettings::from_advanced_options(Some(r#"{"ssl":{"mode":"require"}}"#))
                .connect_ms,
            None
        );
        assert_eq!(
            TimeoutSettings::from_advanced_options(Some(r#"{"timeouts":{"connect_ms":0}}"#))
                .connect_ms,
            None,
            "0 秒超时没有意义，按未设处理"
        );
    }

    #[test]
    fn timeout_settings_merge_keeps_other_keys_and_round_trips() {
        let raw = r#"{"ssl":{"mode":"require"},"session":{"default_schema":"sales"}}"#;
        let out = TimeoutSettings {
            connect_ms: Some(3_000),
        }
        .apply_to_advanced_options(Some(raw))
        .expect("应产出 JSON");
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["timeouts"]["connect_ms"], 3_000);
        // 其余分组必须原样保留（否则改一次超时会抹掉 SSL 与默认 schema）
        assert_eq!(value["ssl"]["mode"], "require");
        assert_eq!(value["session"]["default_schema"], "sales");
        assert_eq!(
            TimeoutSettings::from_advanced_options(Some(&out)).connect_ms,
            Some(3_000)
        );
    }

    #[test]
    fn timeout_settings_clear_removes_key_not_null() {
        let raw = r#"{"timeouts":{"connect_ms":3000},"ssl":{"mode":"require"}}"#;
        let out = TimeoutSettings { connect_ms: None }
            .apply_to_advanced_options(Some(raw))
            .expect("应产出 JSON");
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert!(value.get("timeouts").is_none(), "清空后不该留 timeouts 键");
        assert_eq!(value["ssl"]["mode"], "require");
    }
}
