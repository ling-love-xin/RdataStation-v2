// 责任: 文档只读锁的唯一判据——哪一维锁着、界面怎么说；纯数据 + 纯函数，不做 I/O。
//
// 口径：
// - 与 `limits::FileTier` 分工：档位说"文件有多大"，这里说"因此禁了什么"；
//   [`ReadOnly::from_tier`] 是两者之间的唯一翻译点，别处不许再写 `tier == Huge`。
// - **只报第一条**原因（沿用结果集 `EditGate` 的既有口径）：用户改掉最上面那条就够，
//   界面不摆四条锁让用户自己猜哪条生效。
// - `too_large` 的理由由状态栏的档位段（"超大文件"）承担，徽标只写"只读"；
//   项目 / 查看态 / 用户手动 / 连接这四条没有别的段可说，徽标必须自带原因——**不能只给一个灰字**，
//   否则"为什么打不了字"没人回答。
// - 连接只读是"只留位、不猜来源"：连接侧写策略由宿主提供，本版没有来源就保持 false。

use crate::limits::FileTier;

/// 锁的来源（界面文案的唯一出处）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LockCause {
    /// 项目为只读模式（标题栏的锁）
    Project,
    /// 超大文件：内容没进可编辑会话
    TooLarge,
    /// 文档本身是查看态（历史快照 / 锁定资源 / 只读预览）
    ViewOnly,
    /// 用户手动切成了只读（工具栏 roLock；点一下就能回到编辑）
    User,
    /// 连接策略只读（可查不可写）
    Connection,
}

impl LockCause {
    /// 人话原因（补在"只读"后面）
    pub const fn text(self) -> &'static str {
        match self {
            Self::Project => "项目只读模式",
            Self::TooLarge => "超大文件未加载内容",
            Self::ViewOnly => "查看态文档",
            Self::User => "手动切换只读",
            Self::Connection => "连接为只读",
        }
    }
}

/// 文档只读锁的五维快照
///
/// 各维互相独立：项目锁不该在打开文档时被"折进"文档自己的只读位里（折进去就再也
/// 分不清"是项目锁了"还是"这份文档本来就只能看"，解锁项目后也无法如实还原）。
/// 用户手动那一维同理：它是视图自己的开关，不跟宿主推来的快照混存。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ReadOnly {
    /// 项目为只读（全局策略，先于文档自身）
    pub project: bool,
    /// 超大文件：内容未加载，改了也存不回去
    pub too_large: bool,
    /// 文档自身是查看态
    pub view_only: bool,
    /// 用户手动切成只读（工具栏 roLock）
    ///
    /// 这一维**只由视图自己翻**：宿主推来的快照（项目锁 / 连接策略）不带它，
    /// 回写时按位合并而不是整份覆盖（见 `EditorView::set_lock`）。
    /// 不借 `view_only` 表达：后者说的是"这份文档本来就是查看态"，混用会让
    /// 状态栏把用户自己的开关说成"查看态文档"。
    pub user: bool,
    /// 连接策略只读（本版无来源时恒 false）
    pub connection: bool,
}

impl ReadOnly {
    /// 全放行
    pub const NONE: Self = Self {
        project: false,
        too_large: false,
        view_only: false,
        user: false,
        connection: false,
    };

    /// 档位 → 只读（唯一翻译点）
    pub const fn from_tier(tier: FileTier) -> Self {
        Self {
            too_large: tier.read_only(),
            ..Self::NONE
        }
    }

    pub const fn with_project(self, yes: bool) -> Self {
        Self {
            project: yes,
            ..self
        }
    }

    pub const fn with_view_only(self, yes: bool) -> Self {
        Self {
            view_only: yes,
            ..self
        }
    }

    /// 用户手动只读开关（工具栏 roLock 的产物）
    pub const fn with_user(self, yes: bool) -> Self {
        Self {
            user: yes,
            ..self
        }
    }

    pub const fn with_connection(self, yes: bool) -> Self {
        Self {
            connection: yes,
            ..self
        }
    }

    /// 有没有任何一维锁着
    pub const fn locked(self) -> bool {
        self.project || self.too_large || self.view_only || self.user || self.connection
    }

    /// 能不能改文本（四维全放行才为真）
    pub const fn can_edit(self) -> bool {
        !self.locked()
    }

    /// 第一条过不去的原因（`None` = 没锁）
    ///
    /// 顺序：项目 → 超大文件 → 查看态 → 用户手动 → 连接。项目排第一，因为它是用户**能自己解开**的
    /// 那一条；用户手动开关排在查看态之后，因为前者是用户自己切的（说得越靠后越不抢话）。
    pub const fn first(self) -> Option<LockCause> {
        if self.project {
            Some(LockCause::Project)
        } else if self.too_large {
            Some(LockCause::TooLarge)
        } else if self.view_only {
            Some(LockCause::ViewOnly)
        } else if self.user {
            Some(LockCause::User)
        } else if self.connection {
            Some(LockCause::Connection)
        } else {
            None
        }
    }

    /// 状态栏徽标（`None` = 可编辑，不显示）
    ///
    /// 只读 + 能自己说清的原因合成一段；超大文件只写"只读"，理由交给档位段（"超大文件"），
    /// 免得同一件事在状态栏说两遍。
    pub const fn status_text(self) -> Option<&'static str> {
        match self.first() {
            None => None,
            Some(LockCause::TooLarge) => Some("只读"),
            Some(LockCause::Project) => Some("只读 · 项目只读模式"),
            Some(LockCause::ViewOnly) => Some("只读 · 查看态文档"),
            Some(LockCause::User) => Some("只读 · 手动切换"),
            Some(LockCause::Connection) => Some("只读 · 连接为只读"),
        }
    }
}
