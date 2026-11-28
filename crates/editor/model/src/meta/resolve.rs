// 责任: 元数据的解析——把"意图 + 本机记忆 + 当前候选连接"解析成一个可解释的结论，
// 把"书签行号 + 行文本锚点"解析回当前文本里的行。全部纯函数：不读文件、不看系统状态。
//
// 口径（为什么解析放在 model）：
// - 解析结果是"文档级事实"（这份文件现在绑哪个库、这个书签现在在哪一行），渲染层只展示结论；
// - 放 model 才能在没有 I/O 的测试里把六种绑定情形、四种书签情形逐一钉住；
// - 不引入摘要库：锚点用 FNV-1a 64（零依赖、稳定、可复算），不存明文行文本——sidecar 会随
//   文件进版本库，没必要把源码片段抄一份到旁路文件里。
//
// 行号基：书签输入/输出都是 1 基；`lines` 是 0 基切片（索引即内核行号）。

use crate::meta::types::{BindingIntent, Bookmark, ConnFingerprint, ConnIdentity};

/// FNV-1a 64：零依赖的稳定行指纹（跨进程、跨平台可复算；不走 `DefaultHasher`，它有随机种子）
fn anchor_line(text: &str) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

/// 绑定解析结论（每一档都要能在属性面板上说清"为什么"）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    /// 钉住且连接在
    Pinned { id: String },
    /// 钉住但连接不在了：不自动换，等用户处理
    PinnedMissing { id: String },
    /// 指纹精确命中唯一候选（方言 + 端点摘要 + 库名全等）
    Exact { id: String },
    /// 只按方言 + 库名命中唯一候选：可能是另一台实例，面板要标"弱匹配"
    Weak { id: String },
    /// 指纹命中多个候选：让用户选，不猜
    Ambiguous { ids: Vec<String> },
    /// 无指纹 / 指纹落空，回退到本机上次使用的连接
    Memory { id: String },
    /// 什么都没有：不绑（只读/纯编辑）
    Unbound,
}

/// 指纹是否"就是这条连接"（精确）：库名两侧都无时按端点摘要判，避免 `None == None` 蒙对
fn is_exact(fingerprint: &ConnFingerprint, identity: &ConnIdentity) -> bool {
    fingerprint.dialect == identity.dialect
        && fingerprint.endpoint_digest == identity.endpoint_digest
        && fingerprint.database == identity.database
}

/// 弱匹配：方言相同且库名相同（库名必须有值，否则退化成"同方言所有连接都算")
fn is_weak(fingerprint: &ConnFingerprint, identity: &ConnIdentity) -> bool {
    fingerprint.dialect == identity.dialect
        && fingerprint.database.is_some()
        && fingerprint.database == identity.database
}

/// 解析绑定。`memory` 是本机层记录的"上次用的连接 id"。
pub fn resolve_binding(
    intent: Option<&BindingIntent>,
    memory: Option<&str>,
    candidates: &[ConnIdentity],
) -> Resolution {
    if let Some(intent) = intent {
        if let Some(pinned) = &intent.pinned {
            if candidates.iter().any(|item| item.id == pinned.id) {
                return Resolution::Pinned {
                    id: pinned.id.clone(),
                };
            }
            // 钉住失效不回落：静默换库比"没连上"危险得多
            return Resolution::PinnedMissing {
                id: pinned.id.clone(),
            };
        }

        if let Some(fingerprint) = &intent.declared {
            let exact: Vec<&ConnIdentity> = candidates
                .iter()
                .filter(|item| is_exact(fingerprint, item))
                .collect();
            match exact.len() {
                1 => {
                    return Resolution::Exact {
                        id: exact[0].id.clone(),
                    };
                }
                0 => {}
                _ => {
                    return Resolution::Ambiguous {
                        ids: sorted_ids(&exact),
                    };
                }
            }

            let weak: Vec<&ConnIdentity> = candidates
                .iter()
                .filter(|item| is_weak(fingerprint, item))
                .collect();
            match weak.len() {
                1 => {
                    return Resolution::Weak {
                        id: weak[0].id.clone(),
                    };
                }
                0 => {}
                _ => {
                    return Resolution::Ambiguous {
                        ids: sorted_ids(&weak),
                    };
                }
            }
        }
    }

    if let Some(id) = memory {
        if candidates.iter().any(|item| item.id == id) {
            return Resolution::Memory { id: id.to_string() };
        }
    }
    Resolution::Unbound
}

fn sorted_ids(items: &[&ConnIdentity]) -> Vec<String> {
    let mut ids: Vec<String> = items.iter().map(|item| item.id.clone()).collect();
    ids.sort();
    ids
}

/// 锚点：行文本归一（去首尾空白）后的 FNV-1a 64；空行返回空串（不参与漂移找回）
pub fn anchor_of(line: &str) -> String {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    format!("{:016x}", anchor_line(trimmed))
}

/// 一个书签落在当前文本里的位置与状态
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedBookmark {
    /// 当前行号（1 基）
    pub line: usize,
    pub label: String,
    /// 当前行文本锚点（写回 sidecar 用，随文件改动更新）
    pub anchor: String,
    pub state: BookmarkState,
}

/// 书签解析状态
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookmarkState {
    /// 原行号仍对得上锚点
    Kept,
    /// 行号变了，按锚点找回（`line` 是新行号）
    Drifted,
    /// 锚点也找不到：`line` 保留原值，面板标"已丢失"
    Lost,
}

/// 把书签解析到 `lines`（0 基切片）上。
///
/// 先按原行号对锚点；对不上再全文找同一锚点，取离原行最近且未被别的书签占用的行；
/// 仍找不到判 `Lost`。一个位置只归一个书签，避免两个书签抢同一行。
pub fn place_bookmarks(bookmarks: &[Bookmark], lines: &[&str]) -> Vec<PlacedBookmark> {
    let mut used = vec![false; lines.len()];
    let mut placed = Vec::with_capacity(bookmarks.len());

    for bookmark in bookmarks {
        let wanted = bookmark.line.checked_sub(1);
        let anchored = |index: usize| -> bool {
            bookmark.anchor.is_empty() || anchor_of(lines[index]) == bookmark.anchor
        };

        if let Some(index) = wanted {
            if index < lines.len() && !used[index] && anchored(index) {
                used[index] = true;
                placed.push(PlacedBookmark {
                    line: index + 1,
                    label: bookmark.label.clone(),
                    anchor: anchor_of(lines[index]),
                    state: BookmarkState::Kept,
                });
                continue;
            }
        }

        if !bookmark.anchor.is_empty() {
            let origin = wanted.unwrap_or(0);
            let nearest = lines
                .iter()
                .enumerate()
                .filter(|(index, line)| !used[*index] && anchor_of(line) == bookmark.anchor)
                .min_by_key(|(index, _)| index.abs_diff(origin));
            if let Some((index, line)) = nearest {
                used[index] = true;
                placed.push(PlacedBookmark {
                    line: index + 1,
                    label: bookmark.label.clone(),
                    anchor: anchor_of(line),
                    state: BookmarkState::Drifted,
                });
                continue;
            }
        }

        placed.push(PlacedBookmark {
            line: bookmark.line,
            label: bookmark.label.clone(),
            anchor: bookmark.anchor.clone(),
            state: BookmarkState::Lost,
        });
    }

    placed
}
