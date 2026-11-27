// 责任: 批量策略——一条出结果之后，后面的还跑不跑；"批量不中断"的唯一判据来源。
//
// 为什么单独一个文件：笔记本"全部运行"、结果集"重跑全部"、脚本批量执行都需要这条判断，
// 但判断本身只有两三行；散在 runner 里会让每种批量各写一份，最后一份"跳过失败"另一份"停"。
//
// 口径：
// - 失败 → 看策略（默认继续，符合"批量不中断"）；
// - 用户取消 → 一律停（用户明确要停，不该继续偷偷跑后面的）；
// - 其余（成功 / 提示 / 表格 / 流）→ 继续。

use editor_model::result::ResultKind;

/// 批量里"失败之后怎么办"
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BatchPolicy {
    /// 一条失败，后面的照跑（默认；"批量不中断"）
    #[default]
    ContinueOnError,
    /// 一条失败就停（"遇错即停"开关）
    StopOnError,
}

/// 这一条之后：继续下一条，还是停
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchAction {
    RunNext,
    Stop,
}

impl BatchPolicy {
    /// 由"遇错即停"开关得到策略（设置项是一个布尔，界面文案不该直接喂给执行器）
    pub fn from_stop_on_failure(stop_on_failure: bool) -> Self {
        if stop_on_failure {
            Self::StopOnError
        } else {
            Self::ContinueOnError
        }
    }

    pub fn after(&self, kind: ResultKind) -> BatchAction {
        match kind {
            ResultKind::Cancelled => BatchAction::Stop,
            ResultKind::Error => match self {
                Self::ContinueOnError => BatchAction::RunNext,
                Self::StopOnError => BatchAction::Stop,
            },
            _ => BatchAction::RunNext,
        }
    }

    /// 需求原文"批量中途失败不影响后续"——把这条口径固化成断言可用的一句话
    pub fn keeps_going(&self, kind: ResultKind) -> bool {
        matches!(self.after(kind), BatchAction::RunNext)
    }
}
