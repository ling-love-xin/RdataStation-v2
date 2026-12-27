//! 详情分区行与异常提示行（纯数据，不碰视图）。

use super::*;

/// 分区标题 → （标签, 值）行。
///
/// 空值**不产生行**：面板里一排"（无）"除了占地方没有信息量；只有"缺失/异常"这类
/// **需要用户处理**的状态才显式出现。
pub fn detail_rows(detail: &ArchiveDetail) -> Vec<(String, Vec<(&'static str, String)>)> {
    let mut sections = Vec::new();

    // 1) 基本信息
    let kind_text = if detail.kind == ArchiveKind::TableRef
        && detail.origin_kind.as_deref() == Some(crate::model::ORIGIN_KIND_GLOBAL)
    {
        "全局引用（只读，可固化为本地表）"
    } else {
        kind_label(detail.kind)
    };
    let mut basic = vec![
        ("种类", kind_text.to_string()),
        ("版本", format!("v{}", detail.version)),
        (
            "实例",
            match detail.scope {
                RowScope::Project => "当前项目".to_string(),
                RowScope::Global => "全局实例（只读，可分发到本项目）".to_string(),
            },
        ),
        (
            "只读",
            if detail.readonly {
                "归档后不可写，需取回编辑".to_string()
            } else {
                "可写（非文件型本体不带只读属性）".to_string()
            },
        ),
        (
            "归档方式",
            match detail.payload_mode {
                PayloadMode::Copy => "复制存档（本体在 resources/ 下，只读）".to_string(),
                PayloadMode::Reference => "引用存档（本体留在源位置，快照指向源路径）".to_string(),
            },
        ),
    ];
    // 本体在哪：copy 模式的本体在存档目录下，reference 模式没有这一项（它在源位置，由
    // 「来源」区的「源路径」回答）。相对路径是相对 `resources/` 的，直接摆一个 `reports/x.csv`
    // 看不出从哪算起，所以拼上 `resources/` 让它对**项目根**成立。
    if let Some(path) = detail.payload_rel_path.as_deref() {
        basic.push((
            PAYLOAD_PATH_LABEL,
            format!("{}/{path}", crate::payload::RESOURCES_DIR_NAME),
        ));
    }
    // 表型资产的真身在分析库里的表名：不摆它，详情里就只写着一句“分析库表”，
    // 想拿这个表名去写 SQL 只能回列表复制（行尾有复制按钮）。
    if let Some(table) = detail.analytics_table.as_deref() {
        basic.push((ANALYTICS_TABLE_LABEL, table.to_string()));
    }
    if !detail.size_label.is_empty() {
        basic.push(("大小", detail.size_label.clone()));
    }
    // 「创建」与「修改」两行都摆：前者是资产诞生时间（只有第一版写），后者随每次升版变。
    // 缺了创建时间，用户分不清“这资产是新加的”还是“老资产刚换了内容”。
    if !detail.created_label.is_empty() {
        basic.push(("创建时间", detail.created_label.clone()));
    }
    if !detail.modified_label.is_empty() {
        basic.push(("修改时间", detail.modified_label.clone()));
    }
    if !detail.archived_label.is_empty() {
        basic.push(("归档时间", detail.archived_label.clone()));
    }
    // 全局行才有的「使用面」：这个全局存档被哪些项目用过（回执聚合）。
    // 项目行与没人用过时为空串 → 不产生这一行。
    if !detail.dispatch_label.is_empty() {
        basic.push(("使用", detail.dispatch_label.clone()));
    }
    // 活跃取回：同一资产同时只能有一份草稿在外面；不摆出来，用户不知道为什么再取回会被拒。
    if let Some(label) = detail.checkout_label.as_deref() {
        basic.push(("取回", label.to_string()));
    }
    sections.push((BASIC_SECTION_TITLE.to_string(), basic));

    // 2) 来源（归档凭证的"出处"：回答这结论是用什么数据得出的）
    let mut source = Vec::new();
    if let Some(from) = detail.promoted_from.as_deref() {
        // 一字段两义（升级写全局 id、草稿归档写相对路径）：按前缀分开说，不把
        // `global:arg_…` 当成一个路径卖给用户。
        let from = PromotedFrom::parse(from);
        source.push((from.label(), from.value().to_string()));
    }
    // 跨项目搬运的直接上游（A 的 v5 / 全局的 v1）：只指一跳，整条链逐层往上找，
    // 不冗余记录——用户口径是「各层各自编号，但要有线索可寻」。
    if !detail.origin_label.is_empty() {
        source.push(("上游", detail.origin_label.clone()));
    }
    if let Some(conn) = detail.source_connection_id.as_deref() {
        source.push((SOURCE_CONNECTION_LABEL, conn.to_string()));
    }
    if let Some(table) = detail.source_table.as_deref() {
        source.push(("来源表", table.to_string()));
    }
    // reference 模式的本体在源位置：把源绝对路径摆出来，方便判断引用对象是谁。
    if let Some(src) = detail.source_path.as_deref() {
        source.push(("源路径", src.to_string()));
    }
    source.push((HASH_LABEL, short_hash(detail.content_hash.as_deref())));
    sections.push((SOURCE_SECTION_TITLE.to_string(), source));

    // 2.5) 业务口径（选填）：回答「这个数是什么意思」。没填就整区不摆——
    // 一排「（无）」除了占地方没有信息量（与 `detail_rows` 的空值纪律一致）。
    if let Some(assertion) = &detail.assertion {
        let mut semantics: Vec<(&'static str, String)> = Vec::new();
        for (label, value) in [
            ("业务问题", assertion.question.as_deref()),
            ("指标", assertion.metric_name.as_deref()),
            ("口径定义", assertion.definition.as_deref()),
            ("过滤与假设", assertion.assumptions.as_deref()),
            ("业务时间窗", assertion.time_window.as_deref()),
            ("结论摘要", assertion.conclusion.as_deref()),
            ("责任人", assertion.owner.as_deref()),
        ] {
            if let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) {
                semantics.push((label, value.to_string()));
            }
        }
        semantics.push(("效力", detail.lifecycle.label().to_string()));
        if semantics.len() > 1 {
            sections.push(("业务口径".to_string(), semantics));
        }
    }

    // 3) 版本（**总是出现**：只有 v1 的存档也能打开版本历史看一眼——那个列表里
    //    至少有一行当前版本，而“没有历史”本身就是一条信息）
    let history = if detail.history_label.is_empty() {
        "只有当前版本".to_string()
    } else {
        detail.history_label.clone()
    };
    sections.push((VERSION_SECTION_TITLE.to_string(), vec![("历史", history)]));

    // 4) 组织（**只有分组**：标签是可交互的 chips，在 `render_tag_section` 里单独渲染——
    //    （标签, 值）两列是纯文本通道，装不下带 × 的控件）
    //
    //    项目行**总是**给出这一区（未分组也写「未分组」）：这一区下面挂「移动…」入口，
    //    没有它就没地方把“未分组”的存档移进某个组（原型 §3.1）。
    //    全局行没有项目分组归属，不摆。
    if detail.scope != RowScope::Global {
        let group = detail
            .group
            .as_deref()
            .map(str::to_string)
            .unwrap_or_else(|| "未分组".to_string());
        sections.push((ORG_SECTION_TITLE.to_string(), vec![("分组", group)]));
    }

    sections
}

/// 异常提示行：只有需要用户处理的状态才出现（缺失 / 内容已变 / 引用可能失效）。
pub fn alert_line(detail: &ArchiveDetail) -> Option<String> {
    match (detail.status, detail.kind) {
        (ArchiveStatus::Missing, _) => {
            Some("本体缺失：可能被手工删除或移动，可用索引修复还原或删除记录".to_string())
        }
        // 两类“变了”的原因不同，文案不能合用：普通文件是**字节**被改过；带结构指纹的行
        // 看的是**定义与列结构**（行数变化不算，见 `analysis.rs` 的裁决 R4）。判据是「有没有
        // 指纹」，不是种类：种类收成两档后，同一个 `File` 里两种情况都存在。
        (ArchiveStatus::ContentChanged, _) if detail.has_definition => Some(format!(
            "{}：可接受当前结构（生成新版本）或从历史还原",
            crate::analysis::STRUCTURE_CHANGED_NOTE
        )),
        (ArchiveStatus::ContentChanged, _) => Some(
            "内容已变：本体被绕过只读改过，可接受当前内容（生成新版本）或从历史还原".to_string(),
        ),
        // 引用型复现强度最弱：常态就提示，不等它失效。
        (ArchiveStatus::Normal, ArchiveKind::TableRef) => {
            Some("这是引用：源表可能已变更或被删除，使用前建议立即校验".to_string())
        }
        // 本地文件引用（§12.1.1 末段）：常态即说明本体归属与失效条件；与旧 TableRef 正交。
        (ArchiveStatus::Normal, _) if detail.payload_mode == PayloadMode::Reference => {
            Some("引用型：本体在源位置，源变更后快照失效".to_string())
        }
        _ => None,
    }
}
