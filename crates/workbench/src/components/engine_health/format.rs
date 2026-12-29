//! 分析引擎健康度面板的**纯函数层**：字节转人话、阈值分档、tag / 库的中文名、
//! 状态栏文案、相对时间。
//!
//! 设计约束（`docs/architecture/ui/status-bar-analysis-engine.md` §1/§2.1）：
//! - render 只渲染快照，判断全在 render 之前一次算完；本文件不碰 I/O、不读全局。
//! - 阈值是三档（正常 / 偏高 / 危险），定义在 §2.1，改动必须先改文档。

use engine::duckdb::instance::SessionRole;

/// 内存占用率达到此值即「危险」（§2.1）。
pub const DANGER_RATIO: f32 = 0.85;
/// 内存占用率达到此值即「偏高」（§2.1）。
pub const HIGH_RATIO: f32 = 0.60;
/// 溢写到这个体积即「危险」（§2.1）。
pub const DANGER_SPILL_BYTES: u64 = 1 << 30;
/// 任务行「当前语句」显示的最大字数（§2.4）。
pub const TASK_SQL_CHARS: usize = 48;

/// 一眼可见的健康度档位。
///
/// 颜色由渲染层按主题 token 取（本层不依赖 Theme）：危险 `danger`、偏高 `warning`、
/// 正常 `success`、未启动 `muted_foreground`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthLevel {
    NotStarted,
    Normal,
    High,
    Danger,
}

impl HealthLevel {
    pub fn label(self) -> &'static str {
        match self {
            HealthLevel::NotStarted => "未启动",
            HealthLevel::Normal => "正常",
            HealthLevel::High => "偏高",
            HealthLevel::Danger => "危险",
        }
    }
}

/// 判定式（§2.1）：`危险 = ratio >= 0.85 或 溢写 >= 1GB`，`偏高 = ratio >= 0.60 或 溢写 > 0`。
///
/// `ratio` 为 `None`（上限读不出，例如还没启动）时只按溢写判，再不行就是正常。
pub fn health_level(started: bool, ratio: Option<f32>, spill_bytes: u64) -> HealthLevel {
    if !started {
        return HealthLevel::NotStarted;
    }
    if ratio.is_some_and(|r| r >= DANGER_RATIO) || spill_bytes >= DANGER_SPILL_BYTES {
        return HealthLevel::Danger;
    }
    if ratio.is_some_and(|r| r >= HIGH_RATIO) || spill_bytes > 0 {
        return HealthLevel::High;
    }
    HealthLevel::Normal
}

/// 字节 → 人话（二进制档；`1.8 GB` / `640 MB` / `0 B`）。
///
/// 10 以下留一位小数（1.8 GB 这样有信息量），10 以上取整（42 GB 不要小数噪音）。
pub fn human_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }
    let value = bytes as f64;
    let (scaled, unit) = if bytes >= 1 << 30 {
        (value / (1u64 << 30) as f64, "GB")
    } else if bytes >= 1 << 20 {
        (value / (1u64 << 20) as f64, "MB")
    } else if bytes >= 1 << 10 {
        (value / (1u64 << 10) as f64, "KB")
    } else {
        (value, "B")
    };
    if unit == "B" {
        format!("{bytes} B")
    } else if scaled >= 10.0 {
        format!("{scaled:.0} {unit}")
    } else {
        format!("{scaled:.1} {unit}")
    }
}

/// 占用率 → `45%`；读不出（上限为 0）给 `—`，不显示 `inf%`。
pub fn percent_text(ratio: Option<f32>) -> String {
    match ratio {
        Some(ratio) => format!("{:.0}%", (ratio * 100.0).clamp(0.0, 999.0)),
        None => "—".to_string(),
    }
}

/// `duckdb_memory()` 的 tag → 中文名（§2.3 那张表，写死）。
///
/// 引擎若新增 tag，界面显示原名而不是「其它」——不猜它的语义。
pub fn tag_label(tag: &str) -> &'static str {
    match tag {
        "BASE_TABLE" => "表数据",
        "HASH_TABLE" => "哈希表",
        "ORDER_BY" => "排序",
        "WINDOW" => "窗口函数",
        "PARQUET_READER" => "Parquet 读取",
        "CSV_READER" => "CSV 读取",
        "ART_INDEX" => "索引",
        "COLUMN_DATA" => "列数据",
        "METADATA" => "元数据",
        "OVERFLOW_STRINGS" => "超长字符串",
        "IN_MEMORY_TABLE" => "内存表",
        "ALLOCATOR" => "分配器",
        "EXTENSION" => "扩展",
        "TRANSACTION" => "事务",
        "EXTERNAL_FILE_CACHE" => "外部缓存",
        "OBJECT_CACHE" => "对象缓存",
        _ => "其它",
    }
}

/// catalog 名 → 中文别名（§2.5）；不认识的名字原样返回。
///
/// 只给**真实存在**的 catalog 留中文名：`rds_global` 随全局分析库退役（2026-12-10），
/// 再给它映射只会让健康度面板把不存在的库显示成"在"。
pub fn database_label(name: &str) -> String {
    match name {
        "analytics" => "项目分析库".to_string(),
        "memory" => "临时表区".to_string(),
        "system" => "系统库".to_string(),
        other => other.to_string(),
    }
}

/// 会话角色 → 中文（面板任务行的「角色」列）。
pub fn role_label(role: SessionRole) -> &'static str {
    match role {
        SessionRole::User => "用户",
        SessionRole::Process => "进程",
        SessionRole::System => "系统",
    }
}

/// 毫秒时间戳 → `刚刚` / `3 秒前` / `2 分钟前` / `1 小时前` / `2 天前`。
pub fn relative_time(now_ms: u64, then_ms: u64) -> String {
    let delta = now_ms.saturating_sub(then_ms);
    if delta < 3_000 {
        "刚刚".to_string()
    } else if delta < 60_000 {
        format!("{} 秒前", delta / 1_000)
    } else if delta < 3_600_000 {
        format!("{} 分钟前", delta / 60_000)
    } else if delta < 86_400_000 {
        format!("{} 小时前", delta / 3_600_000)
    } else {
        format!("{} 天前", delta / 86_400_000)
    }
}

/// 时间戳 → `HH:MM:SS`（页脚「上次刷新」）。只用于当天读数，跨天不标日期。
pub fn clock_text(ms: u64) -> String {
    let total_seconds = ms / 1_000;
    let seconds = total_seconds % 60;
    let minutes = (total_seconds / 60) % 60;
    let hours = (total_seconds / 3_600) % 24;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

/// 状态栏文案（§3 三态）。`running` 是正在跑语句的会话数。
///
/// 单独一个纯函数而不是塞进 render：状态栏与面板标题都要用同一份口径。
pub fn chip_text(engine_started: bool, running: usize) -> String {
    if !engine_started {
        return "分析引擎：未启动".to_string();
    }
    match running {
        0 => "分析引擎：就绪".to_string(),
        1 => "分析引擎：1 条查询".to_string(),
        n => format!("分析引擎：{n} 条查询"),
    }
}

/// 当前语句截断（按字符计，不按字节）：`SELECT …` 太长时留前 N 字 + `…`。
pub fn sql_head(sql: &str, max_chars: usize) -> String {
    let mut chars = sql.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_bytes_switches_units_by_binary_steps() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(999), "999 B");
        assert_eq!(human_bytes(1_536), "1.5 KB");
        assert_eq!(human_bytes(1024 * 1024), "1.0 MB");
        assert_eq!(human_bytes(640 * 1024 * 1024), "640 MB");
        assert_eq!(human_bytes(1_932_735_283), "1.8 GB");
        assert_eq!(human_bytes(11_u64 << 30), "11 GB");
    }

    #[test]
    fn health_level_follows_documented_thresholds() {
        assert_eq!(health_level(false, None, 0), HealthLevel::NotStarted);
        assert_eq!(health_level(true, Some(0.45), 0), HealthLevel::Normal);
        assert_eq!(health_level(true, Some(0.60), 0), HealthLevel::High);
        assert_eq!(health_level(true, Some(0.85), 0), HealthLevel::Danger);
        // 溢写只看有没有 / 超没超 1 GB，不看占用率
        assert_eq!(health_level(true, Some(0.10), 1), HealthLevel::High);
        assert_eq!(
            health_level(true, None, DANGER_SPILL_BYTES),
            HealthLevel::Danger
        );
        // 上限读不出（None）时不因占用率误判
        assert_eq!(health_level(true, None, 0), HealthLevel::Normal);
    }

    #[test]
    fn percent_text_clamps_and_handles_missing_limit() {
        assert_eq!(percent_text(Some(0.45)), "45%");
        assert_eq!(percent_text(Some(9.0)), "900%");
        assert_eq!(percent_text(None), "—");
    }

    #[test]
    fn chip_text_has_three_states() {
        assert_eq!(chip_text(false, 0), "分析引擎：未启动");
        assert_eq!(chip_text(true, 0), "分析引擎：就绪");
        assert_eq!(chip_text(true, 1), "分析引擎：1 条查询");
        assert_eq!(chip_text(true, 3), "分析引擎：3 条查询");
    }

    #[test]
    fn sql_head_counts_characters_not_bytes() {
        assert_eq!(sql_head("SELECT 1", 48), "SELECT 1");
        let long = "查询".repeat(30);
        let head = sql_head(&long, TASK_SQL_CHARS);
        assert_eq!(head.chars().count(), TASK_SQL_CHARS + 1); // 48 字 + 省略号
        assert!(head.ends_with('…'));
    }

    #[test]
    fn relative_time_reads_like_a_person_wrote_it() {
        assert_eq!(relative_time(1_000_000, 999_500), "刚刚");
        assert_eq!(relative_time(1_000_000, 997_000), "3 秒前");
        assert_eq!(relative_time(1_000_000, 880_000), "2 分钟前");
        assert_eq!(relative_time(3_600_000 * 2, 3_600_000), "1 小时前");
    }

    #[test]
    fn clock_text_pads_hours_minutes_seconds() {
        // 20:19:03 UTC+8 → 本地 12:19:03 之前的时间戳口径不参与，只验格式
        assert_eq!(clock_text(0), "00:00:00");
        assert_eq!(clock_text(20 * 3_600_000 + 19 * 60_000 + 3_000), "20:19:03");
    }

    #[test]
    fn tag_and_database_labels_are_human() {
        assert_eq!(tag_label("BASE_TABLE"), "表数据");
        assert_eq!(tag_label("UNKNOWN_TAG"), "其它");
        assert_eq!(database_label("analytics"), "项目分析库");
        assert_eq!(database_label("user_db"), "user_db");
        assert_eq!(role_label(SessionRole::Process), "进程");
    }
}
