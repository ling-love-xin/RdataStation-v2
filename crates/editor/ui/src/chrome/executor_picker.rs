// 责任: 执行器选择器的内容模型——把宿主给的候选排成"可用在前、当前绑定置顶并打勾"的一张表，
// 并给出"一个都不可用"时的提示文案。不发现候选（发现属于 services / 宿主），不弹窗、不派发。
//
// 边界：候选的身份是 `label`（`ExecTarget::label()` 的原文本，如 `python -m pip` / `连接 conn-1`），
// 本层只用它做"哪个是当前绑定"的比较键；`kind` 只用于分组显示与图标选择。

use editor_model::session::BackendKind;

/// 一个候选
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub kind: BackendKind,
    /// 选择器里的一行（`ExecTarget::label()` / `ExecProgram::label()` 原文）
    pub label: String,
    /// 当前是否可用（可用性由宿主探测：程序存在 / 连接在 / 内核在）
    pub available: bool,
}

impl Candidate {
    pub fn new(kind: BackendKind, label: impl Into<String>, available: bool) -> Self {
        Self {
            kind,
            label: label.into(),
            available,
        }
    }
}

/// 选择器里的一行
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub kind: BackendKind,
    pub label: String,
    pub available: bool,
    /// 当前绑定（唯一一个；渲染成勾选态）
    pub bound: bool,
}

/// 选择器快照
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerModel {
    rows: Vec<Row>,
    note: Option<String>,
}

/// 行数上限（超出只给前 N 行 + 提示；选择器不该长成列表）
pub const MAX_ROWS: usize = 8;

impl PickerModel {
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// 空态提示（`None` = 有候选，不需要提示）
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// 当前绑定行
    pub fn bound(&self) -> Option<&Row> {
        self.rows.iter().find(|row| row.bound)
    }

    /// 第一个可用且未绑定的行（"换个执行器"的默认落点）
    pub fn first_selectable(&self) -> Option<&Row> {
        self.rows
            .iter()
            .find(|row| row.available && !row.bound)
            .or_else(|| self.rows.iter().find(|row| row.available))
    }

    pub fn available_count(&self) -> usize {
        self.rows.iter().filter(|row| row.available).count()
    }
}

/// 从候选算出选择器
///
/// 排序：绑定行 → 可用行 → 不可用行（同档保持入参顺序，不另排——候选顺序本身带语义，
/// 例如"最近用的在前"）。`bound_label` 命中多个时只认第一个，避免一份绑定被标两次。
pub fn build(candidates: &[Candidate], bound_label: Option<&str>) -> PickerModel {
    if candidates.is_empty() {
        return PickerModel {
            rows: Vec::new(),
            note: Some("没有可选的执行器".to_string()),
        };
    }

    let mut marked = false;
    let mut ranked: Vec<(u8, usize, Row)> = Vec::with_capacity(candidates.len());
    for (order, candidate) in candidates.iter().enumerate() {
        let bound = !marked
            && bound_label
                .map(|label| label == candidate.label)
                .unwrap_or(false);
        if bound {
            marked = true;
        }
        let rank = if bound {
            0
        } else if candidate.available {
            1
        } else {
            2
        };
        ranked.push((
            rank,
            order,
            Row {
                kind: candidate.kind,
                label: candidate.label.clone(),
                available: candidate.available,
                bound,
            },
        ));
    }
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut rows: Vec<Row> = ranked.into_iter().map(|(_, _, row)| row).collect();

    let note = if rows.iter().all(|row| !row.available) {
        Some("当前没有可用执行器".to_string())
    } else if rows.len() > MAX_ROWS {
        rows.truncate(MAX_ROWS);
        Some(format!("仅显示前 {MAX_ROWS} 个执行器"))
    } else {
        None
    };

    PickerModel { rows, note }
}
