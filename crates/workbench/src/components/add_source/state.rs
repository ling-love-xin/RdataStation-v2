//! 加源向导的**选择状态**（纯数据：不读盘、不查库）。
//!
//! 口径见 `docs/architecture/layout/add-source-spec.md`：两种源（数据库源 / 文件源），
//! 四步（类型 → 配置 → 预检 → 执行）。这里只放"用户选了哪一项、走到第几步"，
//! 扫描与安装都在引擎侧（`engine::duckdb::file_source`），向导手上不握 I/O。

/// 加哪种源（规格 §2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// 数据库源：把一条**已连上的连接**挂成分析源（`ATTACH`，数据留在源库）
    Database,
    /// 文件源：读目录 / 文件，落项目分析库里的一个 `src_<slug>` schema
    File,
}

impl SourceKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Database => "数据库源",
            Self::File => "文件源",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Database => {
                "把一条连接挂进分析库：表留在源库、查询下推，不复制数据（需要该库的 DuckDB 扩展）"
            }
            Self::File => {
                "读本机目录 / 文件（csv / parquet / excel / json / 文本）：在项目分析库里建一个 src_* schema"
            }
        }
    }
}

/// 向导的第几步（序号从 1 起，给步骤条用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 选类型：数据库源 / 文件源
    Kind,
    /// 配置：名称 / schema，文件源还要选根路径
    Configure,
    /// 预检：扫描结果（文件数 / 跳过 / 列数告警）与视图 / 物化选择
    Scan,
    /// 执行：落 schema + 写登记
    Run,
}

impl Step {
    pub const ALL: [Self; 4] = [Self::Kind, Self::Configure, Self::Scan, Self::Run];

    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|step| *step == self)
            .map(|index| index + 1)
            .unwrap_or(1)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Kind => "类型",
            Self::Configure => "配置",
            Self::Scan => "预检",
            Self::Run => "执行",
        }
    }

    /// 前一步（第一步没有前一步）。
    pub fn prev(self) -> Option<Self> {
        let index = self.index();
        (index > 1).then(|| Self::ALL[index - 2])
    }

    pub fn next(self) -> Option<Self> {
        Self::ALL.get(self.index()).copied()
    }
}

/// 一次加源的选择（对话框一开一份，关掉即丢）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wizard {
    pub step: Step,
    pub kind: Option<SourceKind>,
}

impl Wizard {
    pub fn new() -> Self {
        Self {
            step: Step::Kind,
            kind: None,
        }
    }

    pub fn pick(&mut self, kind: SourceKind) {
        self.kind = Some(kind);
    }

    /// 能不能离开当前步。
    ///
    /// 只判**这一步自己的必填项**：类型没选不放行；配置 / 预检的必填项随各自那一刀接入
    /// （`true` 表示这一步暂时没有拦截条件，不是"做完了"）。
    pub fn can_advance(&self) -> bool {
        match self.step {
            Step::Kind => self.kind.is_some(),
            Step::Configure | Step::Scan | Step::Run => true,
        }
    }

    /// 前进一步（不满足条件返回 `false`，由调用方决定提示）。
    pub fn advance(&mut self) -> bool {
        if !self.can_advance() {
            return false;
        }
        match self.step.next() {
            Some(next) => {
                self.step = next;
                true
            }
            // 最后一步没有"下一步"：执行由执行步自己的按钮发起
            None => false,
        }
    }

    pub fn back(&mut self) -> bool {
        match self.step.prev() {
            Some(prev) => {
                self.step = prev;
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SourceKind, Step, Wizard};

    #[test]
    fn kind_must_be_picked_before_leaving_the_first_step() {
        let mut wizard = Wizard::new();
        assert_eq!(wizard.step, Step::Kind);
        assert!(!wizard.advance(), "没选类型不许下一步");
        wizard.pick(SourceKind::File);
        assert!(wizard.advance());
        assert_eq!(wizard.step, Step::Configure);
    }

    #[test]
    fn steps_walk_forward_and_back_without_wrapping() {
        let mut wizard = Wizard::new();
        assert!(!wizard.back(), "第一步没有前一步");
        wizard.pick(SourceKind::Database);
        let mut walked = vec![wizard.step.index()];
        while wizard.advance() {
            walked.push(wizard.step.index());
        }
        assert_eq!(walked, vec![1, 2, 3, 4]);
        assert_eq!(wizard.step, Step::Run);
        assert!(wizard.back());
        assert_eq!(wizard.step, Step::Scan);
        assert_eq!(Step::Run.next(), None);
        assert_eq!(Step::Kind.prev(), None);
    }
}
