// 责任: 签名帮助的内容模型——把 model 的 `Signature` 的完整标签切成"参数片段 + 当前高亮"，
// 供弹层按区间上色。**只产出数据**：弹层容器与定位由宿主负责。
//
// 关键取舍：片段区间只能**在完整标签里顺序查找**得到，不能自己按逗号拼一遍——参数名可能出现在
// 类型里（`foo("x"), x: String`），按逗号切会切错；找不到的参数如实跳过，不猜位置。

use editor_model::contract::lsp::{Signature, SignatureHelp};

/// 标签里的一个参数片段（字节区间，半开）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamSegment {
    /// 参数下标（与 `SignatureHelp.active_param` 同一口径）
    pub index: usize,
    pub start: usize,
    pub end: usize,
}

impl ParamSegment {
    pub fn contains(&self, offset: usize) -> bool {
        offset >= self.start && offset < self.end
    }
}

/// 一条签名在弹层里的形态
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureView {
    pub label: String,
    pub documentation: String,
    pub segments: Vec<ParamSegment>,
    /// 高亮的参数下标（越界时 `None`：宁可都不亮，也不乱亮一个）
    pub active: Option<usize>,
}

impl SignatureView {
    /// 从模型构造；`active_param` 越界视为没有当前参数
    pub fn new(signature: &Signature, active_param: usize) -> Self {
        let active = if active_param < signature.params.len() {
            Some(active_param)
        } else {
            None
        };
        let segments = segments(&signature.label, &signature.params);
        Self {
            label: signature.label.clone(),
            documentation: signature.documentation.clone(),
            segments,
            active,
        }
    }

    /// 指定偏移是否落在当前高亮的参数上（绘制侧据此选底色）
    pub fn is_active_at(&self, offset: usize) -> bool {
        match self.active {
            Some(index) => self
                .segments
                .iter()
                .any(|segment| segment.index == index && segment.contains(offset)),
            None => false,
        }
    }

    /// 当前参数的文本（状态栏"第 2 个参数"这类文案用）
    pub fn active_text(&self) -> Option<&str> {
        let index = self.active?;
        self.segments
            .iter()
            .find(|segment| segment.index == index)
            .map(|segment| &self.label[segment.start..segment.end])
    }
}

/// 整个签名帮助：候选组 + 当前组
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignatureHelpView {
    views: Vec<SignatureView>,
    active_signature: usize,
}

impl SignatureHelpView {
    pub fn is_empty(&self) -> bool {
        self.views.is_empty()
    }

    pub fn views(&self) -> &[SignatureView] {
        &self.views
    }

    /// 当前该显示的那条（下标越界退回第一条，与 `SignatureHelp::active` 同口径）
    pub fn current(&self) -> Option<&SignatureView> {
        self.views
            .get(self.active_signature)
            .or_else(|| self.views.first())
    }

    pub fn active_signature(&self) -> usize {
        self.active_signature
    }

    /// 切到下一条候选（绕回；单条候选时不动）
    pub fn next(&mut self) {
        if self.views.len() > 1 {
            self.active_signature = (self.active_signature + 1) % self.views.len();
        }
    }

    /// 切到上一条候选（绕回）
    pub fn prev(&mut self) {
        if self.views.len() > 1 {
            self.active_signature =
                (self.active_signature + self.views.len() - 1) % self.views.len();
        }
    }

    /// 高亮参数前进 / 后退（夹在 `[0, 参数数-1]`；没有候选或没有参数时不动）
    pub fn shift_param(&mut self, delta: i32) {
        if self.views.is_empty() {
            return;
        }
        let index = if self.active_signature < self.views.len() {
            self.active_signature
        } else {
            0
        };
        let view = &mut self.views[index];
        let count = view.segments.len();
        if count == 0 {
            return;
        }
        let current_index = view.active.unwrap_or(0) as i32;
        view.active = Some((current_index + delta).clamp(0, count as i32 - 1) as usize);
    }
}

/// 由模型构造（空白候选已被过滤：没有标签的签名不显示）
pub fn from_help(help: &SignatureHelp) -> SignatureHelpView {
    let views: Vec<SignatureView> = help
        .signatures
        .iter()
        .filter(|signature| !signature.label.trim().is_empty())
        .map(|signature| SignatureView::new(signature, help.active_param))
        .collect();
    let active_signature = if help.active_signature < views.len() {
        help.active_signature
    } else {
        0
    };
    SignatureHelpView {
        views,
        active_signature,
    }
}

/// 在完整标签里顺序查找每个参数
///
/// 规则：从上一个片段之后开始找；找不到就跳过（不猜）。同名的后续参数（如
/// `concat(a, b, a)`）会各自命中自己的那次出现。
fn segments(label: &str, params: &[String]) -> Vec<ParamSegment> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    for (index, param) in params.iter().enumerate() {
        let needle = param.trim();
        if needle.is_empty() || cursor >= label.len() {
            continue;
        }
        let Some(offset) = label[cursor..].find(needle) else {
            continue;
        };
        let start = cursor + offset;
        // 边界检查：命中点前一个字符若是标识符字符，说明命中的是某个更长的名字的一部分
        let boundary_ok = label[..start]
            .chars()
            .next_back()
            .map(|ch| !ch.is_alphanumeric() && ch != '_')
            .unwrap_or(true);
        if !boundary_ok {
            continue;
        }
        let end = start + needle.len();
        cursor = end;
        out.push(ParamSegment { index, start, end });
    }
    out
}
