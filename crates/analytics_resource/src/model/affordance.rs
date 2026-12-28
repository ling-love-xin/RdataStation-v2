//! 动作可用性判据：**一处判定，所有入口共用**。
//!
//! 同一条存档的动作在四个地方出现（行右键菜单 / `F2` 快捷键 / 详情头部名字与别名 /
//! 详情动作区），四个入口各写一遍判据就会漂：实测出现过「右键置灰但 `F2` 能开窗」
//! 「全局行详情能点名字改名」这类偏差——用户碰得到，测试却各测各的。
//!
//! 本模块只做**纯判定**（不碰 UI、不查库）：调用方把当前上下文装成 [`ActionContext`]，
//! 再问 `can_*`。文案（禁用理由）留在各入口自己手里——同一件事在不同位置需要不同的
//! 说法（菜单不给长句，按钮下方要给出口）。

use super::{ArchiveStatus, RowScope};

/// 一次动作判定的全部输入。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionContext {
    /// 实例归属：项目行可操作，全局行只读（只能分发到本项目）。
    pub scope: RowScope,
    /// 本体状态（缺失 = 本体被删/被移走，只剩登记）。
    pub status: ArchiveStatus,
    /// 本体是否是**文件**（File 档 = `resources/` 下相对路径；引用型是源绝对路径）。
    ///
    /// 取回与「移入回收站搬本体」都只认它：表型没有文件可复制、可搬。
    pub has_payload: bool,
    /// 本体是否是**分析库里的一张表**（表型；`analytics_table` 非空、没有文件路径）。
    ///
    /// 有它就算「有本体」：打开（洞察取样）、升级到全局（整表导出）、移入回收站
    /// （只软删登记）都成立——过去只看 `has_payload`，把这一类全挡住了。
    pub has_table: bool,
    /// **项目**是否只读（不是行的 `readonly` 列：那是归档只读，两者不是一件事）。
    pub read_only: bool,
    /// 本次动作作用几行（多选时是整选集）。
    pub multi_count: usize,
    /// 是不是「全局引用」资产（项目行，`kind='table_ref'` + `origin_kind='global'`）。
    ///
    /// 它没有本地本体，`name` 是全局本名、项目里只能改 `alias`；改名类动作必须改道别名。
    pub global_ref: bool,
    /// 版本时间线选中版（None = 没点过，恢复动作按上一版兜底）。
    pub selected_version: Option<i32>,
}

impl ActionContext {
    /// 项目行（只有 `ArchiveRow`、没有详情时的降级构造；`has_payload` 给 `false`——
    /// 需要本体的动作会因此判为不可用，这是安全的一侧）。
    pub fn from_row(
        scope: RowScope,
        status: ArchiveStatus,
        read_only: bool,
        multi_count: usize,
    ) -> Self {
        Self {
            scope,
            status,
            has_payload: false,
            has_table: false,
            read_only,
            multi_count,
            global_ref: false,
            selected_version: None,
        }
    }

    /// 单行、单选、非只读项目的常态上下文（测试与简单调用点用）。
    pub fn project_row() -> Self {
        Self {
            scope: RowScope::Project,
            status: ArchiveStatus::Normal,
            has_payload: true,
            has_table: false,
            read_only: false,
            multi_count: 1,
            global_ref: false,
            selected_version: None,
        }
    }

    /// 表型资产（本体是分析库里的一张表、没有文件路径）的常态上下文。
    pub fn project_table_row() -> Self {
        Self {
            has_payload: false,
            has_table: true,
            ..Self::project_row()
        }
    }

    /// 有没有本体（文件或分析库表）。打开 / 升级 / 详情删除都只问这一件事。
    fn has_body(&self) -> bool {
        self.has_payload || self.has_table
    }

    fn single(&self) -> bool {
        self.multi_count <= 1
    }

    fn project(&self) -> bool {
        self.scope == RowScope::Project
    }
}

/// 打开本体（只读）：本体必须还在（文件或分析库表），且只开一条（多选时打开哪一条都是猜）。
///
/// 表型没有文件路径，但「打开」走洞察取样（`SELECT * FROM <表>`），所以它也算有本体。
/// 全局引用没有本地本体，但可按 pin 的全局表只读取样，同样允许打开。
pub fn can_open(ctx: &ActionContext) -> bool {
    ctx.single() && ctx.status != ArchiveStatus::Missing && (ctx.has_body() || ctx.global_ref)
}

/// 取回（检出）：往草稿箱写工作副本——项目文件行或**全局文件行**、本体正常、项目非只读。
///
/// 全局文件的本体在全局 CAS，取回后落本项目草稿箱并写 `base_scope=global` 租约；
/// 全局表 / 项目表没有文件可复制，仍挡在这里。
///
/// 内容已变（`ContentChanged`）也挡：那是"本体被绕过只读改过"，先让用户在状态行
/// 接受当前内容或从历史还原，再取回（否则取走的是来路不明的内容）。
pub fn can_checkout(ctx: &ActionContext) -> bool {
    let scope = ctx.project() || ctx.scope == RowScope::Global;
    scope && ctx.status == ArchiveStatus::Normal && !ctx.read_only && ctx.has_payload
}

/// 升级到全局：本质是一次发布——项目行、本体在位（文件或表）、单选、项目非只读。
///
/// 全局行必须挡（否则能把全局表再"升级"一次，撞同名冲突）；这一点旧判据漏了。
/// 表型走整表导出（`PromoteRequest::source_table`）：只认「有本体」，不要求文件路径。
pub fn can_promote(ctx: &ActionContext) -> bool {
    ctx.project()
        && ctx.status != ArchiveStatus::Missing
        && ctx.has_body()
        && ctx.single()
        && !ctx.read_only
}

/// 分发到本项目：全局行、本体在位（表被删了但登记还在时 COPY 必失败）、单选、项目非只读。
///
/// 注意**不**要求 `has_payload`：分析表型全局行的本体是 CAS parquet 快照，`file_rel_path`
/// 本就是空——要求它会把最常分发的那一类挡掉。
pub fn can_distribute(ctx: &ActionContext) -> bool {
    ctx.scope == RowScope::Global
        && ctx.status != ArchiveStatus::Missing
        && ctx.single()
        && !ctx.read_only
}

/// 改显示名 / 别名：只写登记、不碰本体，但**本体缺失的行不给**（原型 §3.1：那一行先走索引修复，
/// 改名只会让人以为问题解决了）。
///
/// 全局行必须挡：全局登记不归本项目管（旧判据只在菜单里挡，`F2` 与详情头部都漏了）。
/// 全局引用资产也挡：它的 `name` 是全局本名，项目里只能改 `alias`（另走「改别名…」）。
pub fn can_rename(ctx: &ActionContext) -> bool {
    ctx.project()
        && !ctx.global_ref
        && ctx.single()
        && ctx.status != ArchiveStatus::Missing
        && !ctx.read_only
}

/// 改标签：只写组织归属，不需要本体；全局行没有项目标签归属。
pub fn can_edit_tags(ctx: &ActionContext) -> bool {
    ctx.project() && !ctx.read_only
}

/// 移动到分组：全局行没有项目分组归属；只读项目写不进去。
pub fn can_move_to_group(ctx: &ActionContext) -> bool {
    ctx.project() && !ctx.read_only
}

/// 移入全局回收站（刀 B）：全局行、单选。
///
/// **不看 `status`**：本体缺失（全局表被手工删 / 版本裁剪过）也要允许处理——
/// 这正是清理脏登记的手段；进站只软删登记，表已不在也不影响登记清理。
///
/// **也不看项目只读**：回收站只动全局登记，不写项目 `analytics.duckdb` / `resources/`；
/// 只读项目里同样要能清理全局脏登记。
pub fn can_delete_global(ctx: &ActionContext) -> bool {
    !ctx.project() && ctx.single()
}

/// 移入回收站（列表 / 多选）：项目行、项目非只读；本体缺失的文件型不给入口
/// （服务层对“没有文件路径 / 本体不在”的 Copy 行会拒绝，列表不能给一个必失败的入口）。
/// 表型的“本体”是分析库里的表，缺失时仍可只软删登记，所以 `has_table` 放行。
pub fn can_delete_row(ctx: &ActionContext) -> bool {
    ctx.project() && !ctx.read_only && (ctx.status != ArchiveStatus::Missing || ctx.has_table)
}

/// 移入回收站（详情危险区）：比列表多两道——本体必须还在、项目非只读。
///
/// 与列表不同是有意的：详情下面那句提示要说清"本体去哪了"，而缺失行没有本体可送进
/// 回收站（该先走索引修复）。
pub fn can_delete_from_detail(ctx: &ActionContext) -> bool {
    ctx.project()
        && ctx.status != ArchiveStatus::Missing
        && (ctx.has_body() || ctx.global_ref)
        && !ctx.read_only
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_rows_can_only_distribute() {
        let mut ctx = ActionContext::project_row();
        ctx.scope = RowScope::Global;
        ctx.has_payload = false; // 分析表型全局行
        assert!(can_distribute(&ctx), "分析表型全局行也要能分发");
        assert!(!can_promote(&ctx), "全局行不能再升级一次");
        assert!(!can_rename(&ctx), "全局登记不归本项目管");
        assert!(!can_edit_tags(&ctx));
        assert!(!can_move_to_group(&ctx));
        assert!(!can_delete_row(&ctx));
        assert!(can_delete_global(&ctx), "全局行可以从全局实例删除（刀 B）");
        assert!(!can_checkout(&ctx), "全局表没有文件本体，不能按文件取回");
    }

    #[test]
    fn global_file_row_can_checkout() {
        let mut ctx = ActionContext::project_row();
        ctx.scope = RowScope::Global;
        ctx.has_payload = true;
        ctx.has_table = false;
        assert!(can_checkout(&ctx), "全局文件取回 = CAS 物化到本项目草稿箱");
        ctx.read_only = true;
        assert!(!can_checkout(&ctx), "只读项目不能往草稿箱写");
    }

    #[test]
    fn global_reference_can_open_and_alias_but_not_rename() {
        let mut ctx = ActionContext::project_row();
        ctx.global_ref = true;
        ctx.has_payload = false;
        ctx.has_table = false;
        assert!(can_open(&ctx), "全局引用要能按 pin 的版本只读查看");
        assert!(!can_rename(&ctx), "全局本名不可改，只能改 alias");
        assert!(!can_promote(&ctx), "引用没有本地本体，不能再升级到全局");
        assert!(can_edit_tags(&ctx), "项目引用层可以打标签");
        assert!(can_move_to_group(&ctx), "项目引用层可以进项目分组");
    }

    #[test]
    fn read_only_project_can_still_delete_a_global_asset() {
        let mut ctx = ActionContext::project_row();
        ctx.scope = RowScope::Global;
        ctx.read_only = true;
        assert!(
            can_delete_global(&ctx),
            "删除只动全局库，只读项目不该挡住清理全局脏登记"
        );
    }

    #[test]
    fn missing_global_row_is_not_distributable() {
        let mut ctx = ActionContext::project_row();
        ctx.scope = RowScope::Global;
        ctx.status = ArchiveStatus::Missing;
        assert!(
            !can_distribute(&ctx),
            "本体缺失时 COPY 必失败，入口就该置灰"
        );
    }

    #[test]
    fn read_only_project_blocks_every_writing_action() {
        let mut ctx = ActionContext::project_row();
        ctx.read_only = true;
        assert!(!can_checkout(&ctx));
        assert!(!can_promote(&ctx));
        assert!(!can_rename(&ctx));
        assert!(!can_edit_tags(&ctx));
        assert!(!can_move_to_group(&ctx));
        assert!(!can_delete_from_detail(&ctx));
        assert!(can_open(&ctx), "读本体不写库，只读项目也能打开");
    }

    #[test]
    fn multi_selection_blocks_single_row_actions() {
        let mut ctx = ActionContext::project_row();
        ctx.multi_count = 2;
        assert!(!can_promote(&ctx));
        assert!(!can_open(&ctx), "多选时打开哪一条都是猜");
        assert!(!can_rename(&ctx));
        assert!(can_edit_tags(&ctx), "打标签是唯一按整选集生效的组织动作");
        assert!(can_delete_row(&ctx), "删除是多选唯一可用的破坏性项");
    }

    #[test]
    fn missing_project_row_keeps_only_the_cleanup_paths() {
        let mut ctx = ActionContext::project_row();
        ctx.status = ArchiveStatus::Missing;
        assert!(!can_rename(&ctx), "本体缺失先走索引修复，改名只会掩盖问题");
        assert!(!can_open(&ctx));
        assert!(!can_delete_from_detail(&ctx), "详情要先走索引修复");
        assert!(
            !can_delete_row(&ctx),
            "文件型本体缺失时服务层会拒绝移入回收站，列表不能给必失败入口"
        );
    }

    #[test]
    fn read_only_project_hides_trash_entry() {
        let mut ctx = ActionContext::project_row();
        ctx.read_only = true;
        assert!(
            !can_delete_row(&ctx),
            "宿主 request_delete 会拒绝只读项目，列表判据不能先给入口"
        );
    }

    #[test]
    fn missing_table_asset_can_still_be_trashed_as_registry_only() {
        let mut ctx = ActionContext::project_table_row();
        ctx.status = ArchiveStatus::Missing;
        assert!(
            can_delete_row(&ctx),
            "表型缺失时服务层仍只软删登记：列表要保留清理入口"
        );
    }

    #[test]
    fn table_assets_are_openable_promotable_and_deletable_but_not_checkout() {
        let ctx = ActionContext::project_table_row();
        assert!(can_open(&ctx), "表型打开走洞察取样，不该被没有文件路径挡住");
        assert!(
            can_promote(&ctx),
            "表型升级走整表导出（source_table），不是没有本体"
        );
        assert!(
            can_delete_from_detail(&ctx),
            "表型移入回收站 = 只软删登记，表留在分析库"
        );
        assert!(can_rename(&ctx), "改显示名只动登记");
        assert!(
            !can_checkout(&ctx),
            "表型没有文件可复制：取回必失败，按钮必须置灰"
        );
    }

    #[test]
    fn checkout_requires_a_file_payload_not_a_table() {
        let mut ctx = ActionContext::project_row();
        ctx.has_payload = false;
        ctx.has_table = true;
        assert!(!can_checkout(&ctx));
        assert!(can_open(&ctx), "表型仍可打开");
    }
}
