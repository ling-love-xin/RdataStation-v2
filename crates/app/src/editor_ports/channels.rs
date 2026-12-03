// 责任: 执行通道两档（本地加速 / 联邦）的**可用性快照**——宿主把「登记事实 + 驱动能力 + 本文档绑定」
//       翻成菜单门控，替换 `ChannelAvailabilitySet::default()`（那只是「尚未接入」的占位）。
//
// 判据只认三处既有事实，不新造口径（`docs/architecture/layout/analysis-sources-spec.md:177`）：
//   1. `analysis_sources` 的进程级快照：这条连接登记成了哪一档（`AnalysisMountKind`）；
//   2. 驱动能力：`AccelKind::from_db_type` + `local_accel_support`（Oracle 只能做联邦源）；
//   3. 本文档绑定的连接：联邦源清单 = 登记过的 ∪ 本文档绑定（≥1 即可切）。
//
// 边界：**只读内存快照、不做 I/O**（工具栏每帧都会问一次）。"连接是否已建立"不在这一层——
// 源库档由 `menu_items` 的 `connected` 参数回答，两档分析通道靠上面的 1/2/3 作答。

use editor_services::sql::channel::{ChannelAvailability, ChannelAvailabilitySet};
use engine::duckdb::accel::AccelKind;
use engine::persistence::analysis_sources::{self, AnalysisMountKind};

/// 攒一次判定需要的全部事实（读快照的那一步与纯判定分开，便于逐条断言）
#[derive(Debug, Clone, Default)]
struct Facts {
    /// 本文档绑定的连接（`None` / 空串 = 没绑定）
    bound: Option<String>,
    /// 它登记成的档（`None` = 没登记）
    bound_kind: Option<AnalysisMountKind>,
    /// 它的驱动类型（`None` = 读不到）
    driver: Option<String>,
    /// 联邦源清单的条数（登记过的 ∪ 本文档绑定，去重后）
    federated_sources: usize,
}

impl Facts {
    fn gather(bound: Option<&str>, driver: Option<&str>) -> Self {
        let registered = analysis_sources::registered_connections();
        let binding = bound
            .map(str::trim)
            .filter(|conn| !conn.is_empty())
            .map(str::to_string);
        let mut federated_sources = registered.len();
        if let Some(conn) = binding.as_deref() {
            if !registered.iter().any(|(id, _, _)| id == conn) {
                federated_sources += 1;
            }
        }
        Self {
            bound_kind: binding
                .as_deref()
                .and_then(analysis_sources::mount_kind_for_connection),
            driver: driver.map(str::to_string),
            federated_sources,
            bound: binding,
        }
    }
}

/// 当前这一刻两档分析通道能不能选（工具栏下拉的门控输入）
pub fn channel_availability(bound: Option<&str>, driver: Option<&str>) -> ChannelAvailabilitySet {
    decide(&Facts::gather(bound, driver))
}

/// 纯判定（不读快照；测试直接喂 `Facts`）
fn decide(facts: &Facts) -> ChannelAvailabilitySet {
    ChannelAvailabilitySet {
        accelerated: accelerated_of(facts),
        federated: federated_of(facts),
    }
}

fn accelerated_of(facts: &Facts) -> ChannelAvailability {
    let Some(conn) = facts.bound.as_deref() else {
        return ChannelAvailability::blocked(
            "先给这份文档绑定一条连接：本地加速要把它的数据挂进 DuckDB",
        );
    };
    if facts.bound_kind != Some(AnalysisMountKind::Accel) {
        return ChannelAvailability::blocked(format!(
            "连接 {conn} 没在项目里登记成「本地加速」源：先在分析源里登记这一档"
        ));
    }
    let Some(driver) = facts.driver.as_deref() else {
        return ChannelAvailability::blocked("读不到这条连接的驱动类型，无法判断能不能加速");
    };
    match AccelKind::from_db_type(driver) {
        // 认不出的驱动不猜（猜错会把语句发到不相干的库上）
        Err(reason) => ChannelAvailability::blocked(reason),
        Ok(kind) => match kind.local_accel_support() {
            Ok(()) => ChannelAvailability::ok(),
            Err(reason) => ChannelAvailability::blocked(reason),
        },
    }
}

fn federated_of(facts: &Facts) -> ChannelAvailability {
    if facts.federated_sources == 0 {
        return ChannelAvailability::blocked(
            "还没有可用作联邦源的连接：先绑定一条连接，或在项目里把它登记为分析源",
        );
    }
    ChannelAvailability::ok()
}

#[cfg(test)]
mod tests {
    use super::{accelerated_of, decide, federated_of, Facts};
    use engine::persistence::analysis_sources::AnalysisMountKind;

    fn bound_to(kind: Option<AnalysisMountKind>, driver: &str) -> Facts {
        Facts {
            bound: Some("conn-1".to_string()),
            bound_kind: kind,
            driver: Some(driver.to_string()),
            federated_sources: 1,
        }
    }

    #[test]
    fn nothing_registered_blocks_both_with_reasons() {
        let facts = Facts::default();
        let set = decide(&facts);
        assert!(!set.accelerated.available);
        assert!(!set.federated.available);
        assert!(set.accelerated.reason.as_deref().is_some_and(|r| r.contains("绑定")));
        assert!(set.federated.reason.as_deref().is_some_and(|r| r.contains("联邦源")));
    }

    #[test]
    fn accel_needs_the_accel_mount_kind() {
        for kind in [None, Some(AnalysisMountKind::Federation), Some(AnalysisMountKind::AttachFile)] {
            let availability = accelerated_of(&bound_to(kind, "mysql_native"));
            assert!(!availability.available, "{kind:?} 不该放进加速档");
            assert!(
                availability.reason.as_deref().is_some_and(|r| r.contains("本地加速")),
                "{kind:?}"
            );
        }
        assert!(accelerated_of(&bound_to(Some(AnalysisMountKind::Accel), "mysql_native")).available);
    }

    #[test]
    fn accel_refuses_oracle_like_the_engine_does() {
        // 引擎的 `local_accel_support` 才是唯一判据：这里只转述它的拒绝，不自己列黑名单
        let availability = accelerated_of(&bound_to(Some(AnalysisMountKind::Accel), "oracle_19c"));
        assert!(!availability.available);
        assert!(availability.reason.as_deref().is_some_and(|r| r.contains("Secret")));
    }

    #[test]
    fn accel_refuses_unknown_driver() {
        let availability = accelerated_of(&bound_to(Some(AnalysisMountKind::Accel), "weird_db"));
        assert!(!availability.available);
        assert!(availability.reason.as_deref().is_some_and(|r| r.contains("weird_db")));
    }

    #[test]
    fn federated_only_needs_one_source() {
        let mut facts = Facts::default();
        assert!(!federated_of(&facts).available);
        facts.federated_sources = 1;
        assert!(federated_of(&facts).available);
    }
}
