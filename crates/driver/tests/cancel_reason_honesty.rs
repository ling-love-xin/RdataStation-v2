//! A2b 回归：客户端取消必须**说实话**。
//!
//! 现状（A2 之后、A3 之前）：四个 native 驱动的"取消"都只是 `select!` 放弃等待，
//! 返回后那条语句在服务端 / 阻塞线程里可能仍在执行。所以错误正文不能写"已取消"。
//!
//! 这一刀把文案收进 `traits::CANCELLED_BY_CLIENT_REASON` 一个常量，并用源码级断言
//! 防止四个驱动各自漂移回旧字面量。

#[test]
fn cancel_reason_does_not_claim_a_real_cancel() {
    let reason = rds_driver::traits::CANCELLED_BY_CLIENT_REASON;
    assert!(
        reason.contains("放弃等待"),
        "必须说清「只是不再等」：{reason}"
    );
    assert!(
        reason.contains("可能仍在执行"),
        "必须提示服务端可能还在跑：{reason}"
    );
    assert!(
        !reason.contains("已取消"),
        "A3 落地前不得声称真取消：{reason}"
    );
    assert!(
        !reason.contains("Query cancelled"),
        "旧英文文案不得回流：{reason}"
    );
}

/// 四个驱动必须共用同一个诚实常量，且不再出现旧的 `"Query cancelled"` 字面量。
#[test]
fn every_native_driver_uses_the_shared_reason() {
    let sources = [
        (
            "postgres_native",
            include_str!("../src/native/postgres_native.rs"),
        ),
        (
            "mysql_native",
            include_str!("../src/native/mysql_native.rs"),
        ),
        ("duckdb", include_str!("../src/native/duckdb.rs")),
        ("sqlite", include_str!("../src/native/sqlite.rs")),
    ];
    for (name, source) in sources {
        assert!(
            !source.contains("\"Query cancelled\""),
            "{name} 仍有旧文案，取消措辞会与其它驱动不一致"
        );
        assert!(
            source.contains("CANCELLED_BY_CLIENT_REASON"),
            "{name} 必须引用共享常量"
        );
    }
}
