//! 驱动能力字典（**一本**）：能力键 → 中文标签 +（可选的）运行时能力位 + 真机验收状态。
//!
//! ## 为什么要有这本字典
//!
//! 同一个数据库可以有多个驱动实现（`mysql` 的 sqlx 版与 Official 版、`postgres` 的两个实现），
//! **能力差异正是"新增数据源"对话框存在「能力」Tab 的理由**。但落进代码后能力有三个面，
//! 过去各说各话：
//!
//! | 面 | 过去的载体 | 问题 |
//! | --- | --- | --- |
//! | 界面 | `drivers.capabilities`（种子 JSON 数组）+ 视图里的 12 键标签表 | 键**没有任何门控**，纯粹展示；标签表是第二份字典 |
//! | 运行时 | `DataSourceMeta` 的布尔位（`traits.rs`） | 6 位里 5 位没有读者；且按**数据库族**给（同族两个实现共用一份） |
//! | 验收 | 文档表格 | 与代码无关联，容易"声明了就算支持"（本仓 D10：未真机验收不算可用） |
//!
//! 本模块把**键的语义**固定成一处：界面标签、运行时位映射、验收状态都从这里取；
//! 每个驱动**声明哪些键**仍来自 `drivers.capabilities`（驱动目录是读模型；
//! 决策 ② 落地后改由代码 upsert，届时键声明也进这里）。
//!
//! ## 不改什么
//!
//! 运行时的位仍然由**驱动自己**给出（`DataSourceMeta` 的各构造器）——驱动知道自己的实现细节；
//! 本字典只负责「键 ⇄ 位」的对应关系，并用测试盯住两边不漂移（`capability::tests`）。

use crate::traits::DataSourceMeta;

/// 运行时能力位（`DataSourceMeta` 的布尔位）。
///
/// `None`（键没有对应位）= 纯界面能力（如 `table_editor`：是产品功能开关，不在驱动里判定）。
///
/// **`Streaming` 已于 B1 移出本枚举**：同一个 bool 上压了两种问题（「客户端库具备流式
/// 接口」vs「我们实现了流式交付」），能力矩阵因此把「没做」显示成「支持」。
/// 取数流式语义由 [`crate::fetch::Transport::streaming`] 承载，逐驱动声明、绑客户端库版本。
/// `DataSourceMeta::supports_streaming` 仍保留（库能力的事实，插件通道会用到），但它
/// **不再映射任何界面能力位**。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetaBit {
    Transaction,
    Arrow,
    Federated,
    ConcurrentWrite,
    InMemory,
}

impl MetaBit {
    /// 该位在给定 meta 上的取值。
    pub fn of(self, meta: &DataSourceMeta) -> bool {
        match self {
            MetaBit::Transaction => meta.supports_transaction,
            MetaBit::Arrow => meta.supports_arrow,
            MetaBit::Federated => meta.supports_federated,
            MetaBit::ConcurrentWrite => meta.supports_concurrent_write,
            MetaBit::InMemory => meta.is_in_memory,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            MetaBit::Transaction => "supports_transaction",
            MetaBit::Arrow => "supports_arrow",
            MetaBit::Federated => "supports_federated",
            MetaBit::ConcurrentWrite => "supports_concurrent_write",
            MetaBit::InMemory => "is_in_memory",
        }
    }
}

/// 真机验收状态（D10 口径：未真机验收不算可用）。
///
/// `evidence` 写**可复现的用例名**（测试目标 / 用例），而不是"某天跑过"——
/// 界面据此如实标注，不假装通过。
///
/// **写法约定**（有测试盯着，见 `crates/engine/tests/acceptance_evidence_is_real.rs`）：
/// - 名字用**测试目标**（`crates/*/tests/<名>.rs` 的文件名）或**用例函数名**；
/// - 多个用 ` + ` 连接（如 `"db_navigator + editor_exec_real"`）；
/// - 补充说明放**全角括号**里（如 `"editor_exec_real（四库事务：回滚作废/提交生效）"`），
///   括号内容不参与校验——它的位置只放人读的定语，不放另一个名字。
///
/// 为什么要有这层约定：界面会把这段文字原样展示成"已验收 · <证据>"，
/// 一旦引用的用例被改名 / 删除，界面就在指向不存在的东西（D10 的口径就空了）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Acceptance {
    pub verified: bool,
    pub evidence: &'static str,
}

impl Acceptance {
    /// 已真机验收（附用例名）。
    pub const fn verified(evidence: &'static str) -> Self {
        Self {
            verified: true,
            evidence,
        }
    }

    /// 未真机验收（声明了但还没有真机证据）。
    pub const fn unverified() -> Self {
        Self {
            verified: false,
            evidence: "",
        }
    }

    /// 界面用的一句话（"已验收（用例）" / "未验收"）。
    pub fn label(&self) -> String {
        if self.verified {
            format!("已验收 · {}", self.evidence)
        } else {
            "未验收".to_string()
        }
    }
}

/// 能力键的归属：**驱动能力**还是**应用级功能**。
///
/// 这一档不是为了分类好看：`export` / `mock` / `resource` 是应用自己的功能（导出结果、
/// 生成测试数据、看资产库），**每个驱动都能用**——没有驱动声明它们，也不会随驱动变。
/// 把它们混在驱动能力矩阵里，界面上会被读成「MySQL 不支持数据导出」（假信息）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// 驱动能力：逐驱动声明，可在能力矩阵里逐行对比。
    Driver,
    /// 应用级功能：与驱动无关（不进驱动能力矩阵，单独一句说明）。
    App,
}

/// 功能是否已经存在（与 "验收没验收" 是两回事，后者见 [`Acceptance`]）。
///
/// 为什么要有这一档：声明跑在功能前面就会变成**假承诺**——能力矩阵里“声明了”的一行，
/// 读起来就是“这个驱动能做这件事”，而如果产品里压根没有这个入口（如索引分析 / 表编辑器），
/// 测试者会去找一个不存在的东西，或者把“没实现”当成缺陷报回来。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// 功能已存在（可能尚未真机验收）。
    Ready,
    /// 功能尚未实现：字典里保留这个键是为了记“打算做什么”，但它**不得被任何驱动声明**，
    /// 界面上也不能显示成“支持”。
    NotBuilt,
}

/// 一个能力键的定义。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilitySpec {
    /// 键（`drivers.capabilities` 里的字符串）。
    pub key: &'static str,
    /// 中文标签（界面唯一来源）。
    pub label: &'static str,
    /// 归属（驱动能力 / 应用级功能）。
    pub scope: Scope,
    /// 功能是否已经存在。
    pub stage: Stage,
    /// 对应的运行时能力位；`None` = 纯界面能力。
    pub meta_bit: Option<MetaBit>,
    /// 真机验收状态。
    pub acceptance: Acceptance,
}

/// 能力字典（与代码里的驱动声明一致；新增键请同时更新各驱动声明）。
pub const CAPABILITY_DICTIONARY: [CapabilitySpec; 25] = [
    CapabilitySpec {
        key: "tree",
        label: "数据库导航",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: None,
        // 导航树读元数据：真机覆盖面见 `db_navigator` / `editor_exec_real`（四库导航对象已跑通）
        acceptance: Acceptance::verified("db_navigator + editor_exec_real"),
    },
    CapabilitySpec {
        key: "fetch",
        label: "取数策略",
        // 取数通道（上限/流式/游标）尚未接线，B1 只落了声明骨架（`crate::fetch`）。
        // 功能落地（B2/B3）后改 `Ready` 并由真实现了的驱动声明。
        stage: Stage::NotBuilt,
        scope: Scope::Driver,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
    CapabilitySpec {
        key: "health_check",
        label: "健康检查",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: None,
        // 连接探测：真机 192.168.3.138（MySQL/PG）+ 本地 SQLite/DuckDB 均有探测用例
        acceptance: Acceptance::verified("data_source_lifecycle + official_driver_real"),
    },
    CapabilitySpec {
        key: "transactions",
        label: "事务",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: Some(MetaBit::Transaction),
        acceptance: Acceptance::verified("editor_exec_real（四库事务：回滚作废/提交生效）"),
    },
    CapabilitySpec {
        key: "index_analysis",
        label: "索引分析",
        stage: Stage::NotBuilt,
        scope: Scope::Driver,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
    CapabilitySpec {
        key: "sql_autocomplete",
        label: "SQL 补全",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
    CapabilitySpec {
        key: "schema_browser",
        label: "模式浏览",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: None,
        // PG/SQLite/DuckDB 的 schema 层：`insight_schema_real` 有真机覆盖
        acceptance: Acceptance::verified("insight_schema_real"),
    },
    CapabilitySpec {
        key: "table_editor",
        label: "表编辑器",
        stage: Stage::NotBuilt,
        scope: Scope::Driver,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
    CapabilitySpec {
        key: "analytics",
        label: "分析查询",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: None,
        // 结果二次分析/本地加速：`editor_exec_real` 的加速通道（DuckDB 真机）
        acceptance: Acceptance::verified("editor_exec_real（本地加速通道）"),
    },
    CapabilitySpec {
        key: "federation",
        label: "联邦查询",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: Some(MetaBit::Federated),
        acceptance: Acceptance::verified("federation_sources（mysql_native 跨源）"),
    },
    CapabilitySpec {
        key: "export",
        label: "数据导出",
        stage: Stage::Ready,
        scope: Scope::App,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
    CapabilitySpec {
        key: "mock",
        label: "Mock 生成",
        stage: Stage::Ready,
        scope: Scope::App,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
    CapabilitySpec {
        key: "resource",
        label: "资源分析",
        stage: Stage::Ready,
        scope: Scope::App,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
    // ↓ 九个**元数据面能力位**（2026-11-12 引入，方案见
    // `docs/architecture/plugin/driver-capability-gating-plan.md` §4.1）。
    //
    // 它们**不映射** [`MetaBit`]：这里问的不是"运行时开关开没开"，而是"这条取数通道
    // 在这个驱动里有没有真实现"。消费方是属性面板的分区（索引 / 约束 / DDL / 源码）
    // 与导航的序列 / 触发器文件夹：**键在** = 该驱动真给得出；**键缺席** = 对应页签
    // 置灰并给原因（`property::Availability::Unsupported`），不再把缺口显示成「0 条」。
    //
    // 声明一律按**实测代码**给，不按数据库族推导——同族两个实现的分叉正在这些键上
    // （`mysql_native` 没有 `list_indexes` 覆写、`postgres` 没有源版 DDL）。
    // 全部 `unverified()`：置灰门控本身还没真机用例，按 D10 不标已验收。
    CapabilitySpec {
        key: "meta_index_detail",
        label: "索引明细",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
    CapabilitySpec {
        key: "meta_constraint_detail",
        label: "约束明细",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
    CapabilitySpec {
        key: "meta_ddl_source",
        label: "源版 DDL",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
    CapabilitySpec {
        key: "meta_ddl_compose",
        label: "合成 DDL",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
    CapabilitySpec {
        key: "meta_routine_source",
        label: "例程源码",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
    CapabilitySpec {
        key: "meta_sequences",
        label: "序列",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
    CapabilitySpec {
        key: "meta_triggers",
        label: "触发器",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
    CapabilitySpec {
        key: "meta_fk_target",
        label: "列外键目标",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
    CapabilitySpec {
        key: "meta_column_ordinal",
        label: "列序号",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
    // ↓ 三个**网络能力**键（迁移 017 引入，原来只写在 SQL 里）。
    // 它们不在描述符里手写：键由网络布尔位**派生**（`DriverDescriptor::capability_keys`）——
    // `supports_ssh_tunnel` / `supports_ssl` / `supports_http_proxy|supports_socks_proxy`。
    // 验收：`connection::chain` 的隧道/代理链与 `official_driver_real` 的 TLS 两档是真机路径，
    // 但「按声明门控 UI」尚未接，按 D10 不标已验收。
    CapabilitySpec {
        key: "ssh_tunnel",
        label: "SSH 隧道",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
    CapabilitySpec {
        key: "ssl_tls",
        label: "TLS 加密",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
    CapabilitySpec {
        key: "proxy",
        label: "网络代理",
        stage: Stage::Ready,
        scope: Scope::Driver,
        meta_bit: None,
        acceptance: Acceptance::unverified(),
    },
];

/// 字典里**没有**对应界面的运行时位（有意如此，改动前先读理由）。
///
/// 与 [`CAPABILITY_DICTIONARY`] 的 `meta_bit` 合起来必须覆盖所有 [`MetaBit`]——
/// 由 `capability::tests::every_meta_bit_is_accounted_for` 盯住：新增一个位就必须在这里
/// 或字典里表态，不允许"悄悄多一个没人管的位"。
pub const META_BITS_WITHOUT_UI_KEY: [MetaBit; 3] = [
    // 流式：**不再有位**——B1 把语义移进 `fetch::Transport::streaming`（逐驱动、绑版本），
    // 因为原来的 bool 把「库有流式接口」和「我们做了流式交付」压成同一个值。
    // Arrow：本仓的 Arrow 通路读的是**查询结果**的 batch，该位目前只用于插件通信声明
    MetaBit::Arrow,
    // 并发写：没有读者（写路径不做并发判定）
    MetaBit::ConcurrentWrite,
    // 内存库：没有键，靠连接串 `:memory:` 表达
    MetaBit::InMemory,
];

/// 按键取定义（未收录 → `None`，调用方原样展示键，不丢信息）。
pub fn spec(key: &str) -> Option<&'static CapabilitySpec> {
    CAPABILITY_DICTIONARY.iter().find(|s| s.key == key)
}

/// **驱动能力**键（[`Scope::Driver`]）——能力矩阵逐行对比用的就是这一批。
pub fn driver_keys() -> Vec<&'static CapabilitySpec> {
    CAPABILITY_DICTIONARY
        .iter()
        .filter(|s| s.scope == Scope::Driver)
        .collect()
}

/// **应用级功能**键（[`Scope::App`]）——与驱动无关，界面上不能拿它们当“该驱动不支持”说事。
pub fn app_level_keys() -> Vec<&'static CapabilitySpec> {
    CAPABILITY_DICTIONARY
        .iter()
        .filter(|s| s.scope == Scope::App)
        .collect()
}

/// 按键取中文标签（未收录 → 原样返回键）。
pub fn label(key: &str) -> String {
    spec(key)
        .map(|s| s.label.to_string())
        .unwrap_or_else(|| key.to_string())
}

/// 按键取运行时能力位。
pub fn meta_bit(key: &str) -> Option<MetaBit> {
    spec(key).and_then(|s| s.meta_bit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictionary_keys_and_labels_are_unique_and_non_empty() {
        let mut keys: Vec<&str> = CAPABILITY_DICTIONARY.iter().map(|s| s.key).collect();
        let n = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), n, "能力键必须唯一");
        for s in CAPABILITY_DICTIONARY {
            assert!(!s.label.trim().is_empty(), "{} 缺中文标签", s.key);
        }
    }

    /// 功能未实现（`Stage::NotBuilt`）的键：
    /// - **不得被任何驱动声明**（声明就是假承诺，能力矩阵会读成“这个驱动支持”）；
    /// - 不得标已验收（没功能，谈不上验收）。
    #[test]
    fn not_built_keys_are_claimed_by_nobody() {
        crate::AutoDriverRegistrar::register_builtin_drivers();
        let not_built: Vec<&str> = CAPABILITY_DICTIONARY
            .iter()
            .filter(|s| s.stage == Stage::NotBuilt)
            .map(|s| s.key)
            .collect();
        assert!(
            not_built.contains(&"index_analysis") && not_built.contains(&"table_editor"),
            "这两个键目前没有对应功能，应在字典里标 NotBuilt：{not_built:?}"
        );
        for spec in CAPABILITY_DICTIONARY
            .iter()
            .filter(|s| s.stage == Stage::NotBuilt)
        {
            assert!(
                !spec.acceptance.verified,
                "{}：功能未实现就不可能已验收",
                spec.key
            );
        }
        for d in crate::DriverRegistry::all_descriptors() {
            for key in d.capability_keys() {
                assert!(
                    !not_built.contains(&key.as_str()),
                    "{} 声明了尚未实现的 {key}——功能落地后再声明",
                    d.id
                );
            }
        }
    }

    /// 应用级功能键**不能**被任何驱动声明：声明了就是自相矛盾（它们与驱动无关），
    /// 也会让能力矩阵把它们当驱动能力逐行对比（界面读成“该驱动不支持”）。
    #[test]
    fn app_level_keys_are_declared_by_no_driver() {
        crate::AutoDriverRegistrar::register_builtin_drivers();
        let app_keys: Vec<&str> = app_level_keys().iter().map(|s| s.key).collect();
        assert!(
            app_keys.contains(&"export")
                && app_keys.contains(&"mock")
                && app_keys.contains(&"resource"),
            "三个应用级键应在字典里标成 Scope::App：{app_keys:?}"
        );
        for d in crate::DriverRegistry::all_descriptors() {
            for key in d.capability_keys() {
                assert!(
                    !app_keys.contains(&key.as_str()),
                    "{} 声明了应用级键 {key}——它不该出现在驱动声明里",
                    d.id
                );
            }
        }
    }

    /// `driver_keys()` 只给驱动能力，且必须覆盖所有驱动声明过的键
    /// （否则能力矩阵会漏行——声明的键在矩阵里找不到位置）。
    #[test]
    fn driver_keys_cover_every_declared_key() {
        crate::AutoDriverRegistrar::register_builtin_drivers();
        let scope_driver: Vec<&str> = driver_keys().iter().map(|s| s.key).collect();
        for d in crate::DriverRegistry::all_descriptors() {
            for key in d.capability_keys() {
                assert!(
                    scope_driver.contains(&key.as_str()),
                    "{} 声明的 {key} 不在驱动能力字典里（能力矩阵会漏行）",
                    d.id
                );
            }
        }
    }

    /// 每个能力位只能被一个键映射，且「字典 + 有意不映射清单」必须穷尽所有位。
    ///
    /// 这条是给未来的自己看的：新增一个 `MetaBit` 而不表态，测试就红。
    #[test]
    fn every_meta_bit_is_accounted_for() {
        let all = [
            MetaBit::Transaction,
            MetaBit::Arrow,
            MetaBit::Federated,
            MetaBit::ConcurrentWrite,
            MetaBit::InMemory,
        ];

        for bit in all {
            let mapped_by: Vec<&str> = CAPABILITY_DICTIONARY
                .iter()
                .filter(|s| s.meta_bit == Some(bit))
                .map(|s| s.key)
                .collect();
            let explicitly_unmapped = META_BITS_WITHOUT_UI_KEY.contains(&bit);
            assert!(
                mapped_by.len() == 1 || explicitly_unmapped,
                "{} 必须恰好被一个能力键映射，或列入 META_BITS_WITHOUT_UI_KEY",
                bit.key()
            );
            if explicitly_unmapped {
                assert!(
                    mapped_by.is_empty(),
                    "{} 同时被映射又被声明为无界面键，二选一",
                    bit.key()
                );
            }
        }
    }

    #[test]
    fn bit_reads_the_right_field() {
        let duck = DataSourceMeta::duckdb();
        assert!(MetaBit::Federated.of(&duck));
        assert!(!MetaBit::Federated.of(&DataSourceMeta::mysql()));
        assert!(MetaBit::Transaction.of(&DataSourceMeta::sqlite()));
    }

    #[test]
    fn unknown_key_falls_back_to_the_raw_key() {
        assert_eq!(label("brand_new"), "brand_new");
        assert!(spec("brand_new").is_none());
        assert!(meta_bit("brand_new").is_none());
        assert_eq!(meta_bit("transactions"), Some(MetaBit::Transaction));
    }

    /// 验收标记的两种形态（界面按此如实标注，不假装通过）。
    #[test]
    fn acceptance_labels_are_honest() {
        assert_eq!(
            Acceptance::verified("some_test").label(),
            "已验收 · some_test"
        );
        assert_eq!(Acceptance::unverified().label(), "未验收");
        assert!(!Acceptance::unverified().verified);
    }

    /// 元数据面能力位不得成为「死键」：每个 `meta_*` 键至少要被一个驱动真声明。
    ///
    /// 反过来说，字典里不允许出现"谁都不支持"的键——那种键在能力矩阵里是一行
    /// 永远打不上勾的空行，读者会以为是缺陷。
    #[test]
    fn meta_keys_are_declared_by_at_least_one_driver() {
        crate::AutoDriverRegistrar::register_builtin_drivers();
        let descriptors = crate::DriverRegistry::all_descriptors();
        for spec in CAPABILITY_DICTIONARY
            .iter()
            .filter(|s| s.key.starts_with("meta_"))
        {
            let declared_by: Vec<&str> = descriptors
                .iter()
                .filter(|d| d.capability_keys().iter().any(|k| k == spec.key))
                .map(|d| d.id.as_str())
                .collect();
            assert!(
                !declared_by.is_empty(),
                "{} 没有任何驱动声明（死键）",
                spec.key
            );
        }
    }

    /// 官方实现**只声明它真做了的**元数据面：声明与实现不能两张皮。
    ///
    /// 历史：这条原来比较同族两个实现（`mysql`(sqlx) vs `mysql_native`）。D3 把 sqlx
    /// 实现整体搬到 sidecar 插件后，内核每族只剩一条官方实现 —— 那对比较对象不存在了，
    /// 同族分叉的等价断言现在落在插件侧（`driver.describe` 的 `capabilities`，见
    /// `sqlx-driver-extraction-plan.md` §7.2 的真机验收表）。
    #[test]
    fn native_drivers_declare_only_what_they_implement() {
        use crate::registry::{mysql_native_driver, postgres_native_driver};

        fn has(keys: &[String], k: &str) -> bool {
            keys.iter().any(|x| x == k)
        }

        let native_mysql = mysql_native_driver().capability_keys();
        assert!(has(&native_mysql, "meta_constraint_detail"));
        assert!(
            !has(&native_mysql, "meta_index_detail"),
            "mysql_native 已补上 list_indexes？补上后把它加回声明并改这条断言"
        );

        let native_pg = postgres_native_driver().capability_keys();
        assert!(
            !has(&native_pg, "meta_ddl_source"),
            "PG 没有 SHOW CREATE 等价物，源版 DDL 只能合成"
        );
        assert!(has(&native_pg, "meta_ddl_compose"));
        assert!(has(&native_pg, "meta_sequences") && has(&native_pg, "meta_triggers"));
    }

    /// 驱动 id → 运行时能力原型（与各驱动 `meta()` 里的 `..DataSourceMeta::xxx()` 同一份）。
    fn prototype(driver_id: &str) -> Option<DataSourceMeta> {
        Some(match driver_id {
            "mysql" => DataSourceMeta::mysql(),
            "mysql_native" => DataSourceMeta::mysql_native(),
            "postgres" => DataSourceMeta::postgres(),
            "postgres_native" => DataSourceMeta::postgres_native(),
            "sqlite" => DataSourceMeta::sqlite(),
            "duckdb" => DataSourceMeta::duckdb(),
            _ => return None,
        })
    }

    /// 驱动声明里的能力键（代码：`DriverRegistry::all_descriptors()`）↔ 运行时能力位。
    ///
    /// 两个方向合起来才是「能力 Tab 的声明 ↔ 运行时的位」真正对上——
    /// 真机已经证明同族两个实现会不一样（TLS 能力），
    /// 所以不能拿「族」将就，必须逐驱动对。
    #[test]
    fn declared_capabilities_and_runtime_bits_agree() {
        // 注册表是进程级 OnceLock：测试自己先注册，不依赖别的测试跑过。
        crate::AutoDriverRegistrar::register_builtin_drivers();
        let declarations = crate::DriverRegistry::all_descriptors();
        assert!(
            declarations.len() >= 4,
            "内置驱动声明应至少 4 条（每族一条官方实现），实得 {}（内置驱动发现器没注册？）",
            declarations.len()
        );

        for d in &declarations {
            let meta = prototype(&d.id).unwrap_or_else(|| panic!("{} 缺运行时原型", d.id));
            let declared = d.capability_keys();

            // 方向一：声明了键 → 键认识，且若有运行时位则必须为 true
            for key in &declared {
                let spec = spec(key).unwrap_or_else(|| panic!("{} 声明了字典外的键 {key}", d.id));
                if let Some(bit) = spec.meta_bit {
                    assert!(
                        bit.of(&meta),
                        "{} 声明了 {}（{bit:?}），但运行时原型为 false——两边必须一致",
                        d.id,
                        spec.key,
                        bit = bit.key()
                    );
                }
            }

            // 方向二：原型为 true 的位，若该位有对应的界面键，就必须被声明
            for bit in [
                MetaBit::Transaction,
                MetaBit::Arrow,
                MetaBit::Federated,
                MetaBit::ConcurrentWrite,
                MetaBit::InMemory,
            ] {
                if !bit.of(&meta) || META_BITS_WITHOUT_UI_KEY.contains(&bit) {
                    continue;
                }
                let key = CAPABILITY_DICTIONARY
                    .iter()
                    .find(|s| s.meta_bit == Some(bit))
                    .map(|s| s.key)
                    .expect("有界面键的位必在字典里");
                assert!(
                    declared.iter().any(|k| k == key),
                    "{} 的运行时位 {bit_key} 为 true，但声明里没有能力键 {key}",
                    d.id,
                    bit_key = bit.key()
                );
            }
        }
    }

    /// 网络能力键由布尔位**派生**（不是手写第三份）：
    /// 网络型驱动三个都该有，文件型一个都不该有。
    #[test]
    fn network_keys_are_derived_from_the_booleans() {
        use crate::registry::{duckdb_driver, mysql_native_driver, sqlite_driver};

        let mysql = mysql_native_driver().capability_keys();
        for key in ["ssh_tunnel", "ssl_tls", "proxy"] {
            assert!(
                mysql.iter().any(|k| k == key),
                "mysql_native 应派生 {key}：{mysql:?}"
            );
        }
        for d in [sqlite_driver(), duckdb_driver()] {
            for key in ["ssh_tunnel", "ssl_tls", "proxy"] {
                assert!(
                    !d.capability_keys().iter().any(|k| k == key),
                    "{} 是文件型，不应有网络能力键 {key}",
                    d.id
                );
            }
        }

        // 不重复：派生只在显式声明里没有该键时补一次
        let mut doubled = mysql_native_driver();
        doubled.capabilities.push("ssl_tls".to_string());
        let keys = doubled.capability_keys();
        assert_eq!(
            keys.iter().filter(|k| k.as_str() == "ssl_tls").count(),
            1,
            "能力键不得重复：{keys:?}"
        );
    }
}
