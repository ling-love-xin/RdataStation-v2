// 责任: 面板生命周期——打开 / 激活 / 转后台 / 关闭，以及文档 `rev` 前进时的重载判据。
// 只判"要不要重建视图"，不碰内容：内容真相在内核 `EditorState`，这里只维护一个显式阶段位。

/// 面板阶段（三态，没有隐式默认分支）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// 已关闭：面板对象可以存在（用于重开），但不渲染
    Closed,
    /// 打开但非当前焦点
    Background,
    /// 当前焦点面板
    Active,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Closed => "已关闭",
            Self::Background => "后台",
            Self::Active => "活跃",
        }
    }

    pub fn is_open(self) -> bool {
        !matches!(self, Self::Closed)
    }
}

/// `sync_rev` 的结论：同 / 新（要重建视图）/ 旧（丢弃）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevTrace {
    /// `rev` 没变：什么也不用做
    Same,
    /// `rev` 前进：调用方重建装饰层（高亮 / 折叠 / inlay），**不重载文本**
    Reload { from: u64, to: u64 },
    /// 来的 `rev` 比手里的旧：丢弃（乱序外部事件不许把面板倒回去）
    Stale,
}

/// 生命周期状态机
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lifecycle {
    phase: Phase,
    rev: u64,
}

impl Default for Lifecycle {
    fn default() -> Self {
        Self::new()
    }
}

impl Lifecycle {
    pub fn new() -> Self {
        Self {
            phase: Phase::Closed,
            rev: 0,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    /// 打开：从 `Closed` 进 `Background`（再 `activate` 才是焦点）；已打开时保持原阶段
    pub fn open(&mut self, rev: u64) {
        if !self.phase.is_open() {
            self.phase = Phase::Background;
        }
        self.rev = self.rev.max(rev);
    }

    /// 转焦点：只有开着的面板能被激活
    pub fn activate(&mut self) {
        if self.phase.is_open() {
            self.phase = Phase::Active;
        }
    }

    /// 失焦：回到 `Background`
    pub fn deactivate(&mut self) {
        if self.phase == Phase::Active {
            self.phase = Phase::Background;
        }
    }

    /// 关闭：清阶段位，`rev` 留着（重开时用来判断要不要重载）
    pub fn close(&mut self) {
        self.phase = Phase::Closed;
    }

    /// 收到文档侧的新 `rev`，判定是否要重建视图
    pub fn sync_rev(&mut self, rev: u64) -> RevTrace {
        if rev == self.rev {
            RevTrace::Same
        } else if rev > self.rev {
            let from = self.rev;
            self.rev = rev;
            RevTrace::Reload { from, to: rev }
        } else {
            RevTrace::Stale
        }
    }
}
