// 责任: 文件档位（Normal / Large / Huge）与逐能力降级表；纯函数，只按字节数判定。
//
// 口径：
// - **只做判定，不做 I/O**：取文件大小（`fs::metadata`）属 services 的 `FilePort`，
//   这里只吃 `u64`。这样四条边界（49.9 / 50 / 199.9 / 200 MB）能在单测里逐条钉住，不必造真文件。
// - 档位是"这一份文档能开哪些重能力"的唯一来源：各模块只问 `plan()`，不再各自写
//   `matches!(tier, Normal)` —— 逐能力降级才能既保住能看的、又不带上重活。

/// 大文件门槛（50 MiB）：越过它就关掉"每次按键都要重算"的能力
pub const LARGE_FILE_BYTES: u64 = 50 * 1024 * 1024;

/// 超大文件门槛（200 MiB）：越过它只读打开，内容不进编辑会话
pub const HUGE_FILE_BYTES: u64 = 200 * 1024 * 1024;

/// 文件档位
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileTier {
    /// 常规：全功能
    Normal,
    /// 大：保留看的能力，关掉重能力
    Large,
    /// 超大：只读 + 提示卡
    Huge,
}

impl FileTier {
    /// 按字节数判定（边界含下界：正好 50 MiB 属 Large）
    pub const fn for_size(bytes: u64) -> Self {
        if bytes >= HUGE_FILE_BYTES {
            Self::Huge
        } else if bytes >= LARGE_FILE_BYTES {
            Self::Large
        } else {
            Self::Normal
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "常规",
            Self::Large => "大文件",
            Self::Huge => "超大文件",
        }
    }

    /// 只读打开：超大文件不建可编辑会话（用户能看、能搜，但改了也存不回去）
    pub const fn read_only(self) -> bool {
        matches!(self, Self::Huge)
    }

    /// 需要提示卡（只读原因要说出来，不能静默变灰）
    pub const fn needs_notice(self) -> bool {
        matches!(self, Self::Huge)
    }

    /// 提示文案（`None` = 不必说；大文件也有话要说，只是不必占一条横幅）。
    ///
    /// 文案只认**本版真实生效的降级**：`Large` 关掉的是打字期诊断（补全 / 折叠在新栈
    /// 还没有消费点，等面板接上再改这一句，不能先写"已关闭补全"）。
    pub const fn notice(self) -> Option<&'static str> {
        match self {
            Self::Normal => None,
            Self::Large => Some("大文件：已关闭打字期诊断，高亮按行数自行降级"),
            Self::Huge => Some(
                "超大文件（≥200 MiB）：未加载内容以免占用内存；请用外部工具查看，或截取片段后再打开",
            ),
        }
    }

    /// 逐能力降级表
    pub const fn plan(self) -> CapabilityPlan {
        match self {
            Self::Normal => CapabilityPlan {
                highlight: true,
                folding: true,
                completion: true,
                diagnostics: true,
                statements: true,
            },
            // 大文件：高亮留给内核按行数自行降级；折叠/补全/诊断每次按键都全文重扫，关掉
            Self::Large => CapabilityPlan {
                highlight: true,
                folding: false,
                completion: false,
                diagnostics: false,
                statements: true,
            },
            // 超大：内容没进会话，一个都不开
            Self::Huge => CapabilityPlan {
                highlight: false,
                folding: false,
                completion: false,
                diagnostics: false,
                statements: false,
            },
        }
    }
}

/// 档位 → 能力开关（逐能力一位，不是"关重能力"一句话）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CapabilityPlan {
    /// 语法 / 语义着色（一趟词法扫描，O(n)）
    pub highlight: bool,
    /// 折叠候选（要全文词法扫描）
    pub folding: bool,
    /// 补全（要表目录 + 每次输入问一次内核）
    pub completion: bool,
    /// 打字期诊断（与折叠共用一趟扫描）
    pub diagnostics: bool,
    /// 语句计数（状态栏用，成本最低）
    pub statements: bool,
}

impl CapabilityPlan {
    /// 全关：未打开文档 / 只读占位面板时的口径
    pub const NONE: Self = Self {
        highlight: false,
        folding: false,
        completion: false,
        diagnostics: false,
        statements: false,
    };

    /// 一项都不开时面板只做"显示纯文本"，可以据此跳过整条装饰流水线
    pub const fn is_none(self) -> bool {
        !self.highlight
            && !self.folding
            && !self.completion
            && !self.diagnostics
            && !self.statements
    }
}

impl Default for CapabilityPlan {
    fn default() -> Self {
        Self::NONE
    }
}
