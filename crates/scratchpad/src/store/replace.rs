//! Search and replace plus diff: regex compile, case-preserving apply, fingerprints, hunk plan.
//
//! Split out of `store.rs` (W5) - pure move, behavior unchanged.

use tokio::fs;

use crate::models::{
    DiffLine, DiffLineKind, DiffResult, REPLACE_PLAN_HUNKS_PER_FILE, ReplaceApplyOutcome,
    ReplacePlanFile, ReplacePlanHunk, ReplaceRequest, ReplaceResult,
};
use shared::error::{CoreError, StorageError};

use super::*;

impl ScratchpadStore {
    /// 正则 / 字面量替换（字面量模式转义后仍走 regex，以共享大小写开关）。
    ///
    /// - 正则模式的替换串支持 `$1` 分组引用；字面量模式不解析 `$`（用 `NoExpand`）；
    /// - 无命中时不写盘。
    pub async fn replace_in_file(
        &self,
        relative_path: &str,
        pattern: &str,
        replacement: &str,
        is_regex: bool,
        case_sensitive: bool,
        whole_word: bool,
        preserve_case: bool,
    ) -> Result<ReplaceResult, CoreError> {
        let file_path = self.resolve_path(relative_path)?;
        let original = fs::read_to_string(&file_path).await.map_err(|e| {
            CoreError::storage(StorageError::io(
                file_path.display().to_string(),
                "read",
                e.to_string(),
            ))
        })?;

        let re =
            compile_replace_regex(pattern, is_regex, case_sensitive, whole_word).map_err(|e| {
                CoreError::storage(StorageError::io(
                    file_path.display().to_string(),
                    "regex_compile",
                    e.to_string(),
                ))
            })?;
        let (replaced, new_content) =
            apply_replacement(&re, &original, replacement, is_regex, preserve_case);
        if let Some(new_content) = new_content {
            self.save_file(relative_path, &new_content).await?;
        }

        Ok(ReplaceResult {
            replaced,
            file_path: relative_path.to_string(),
        })
    }
    /// 批量替换的**计划阶段**：只算不写（新增于 2026-12-10，W1「替换两阶段」）。
    ///
    /// 返回 `Ok(None)` = 该文件无命中；非 UTF-8 / 读失败的**文件级错误**由调用方计入
    /// 「跳过」而不是中断整批（一个坏文件不该让用户点不了确认）。
    pub async fn plan_replace_in_file(
        &self,
        relative_path: &str,
        request: &ReplaceRequest,
    ) -> Result<Option<ReplacePlanFile>, CoreError> {
        let file_path = self.resolve_path(relative_path)?;
        let original = fs::read_to_string(&file_path).await.map_err(|e| {
            CoreError::storage(StorageError::io(
                file_path.display().to_string(),
                "read",
                e.to_string(),
            ))
        })?;
        let re = compile_replace_regex(
            &request.query,
            request.is_regex,
            request.case_sensitive,
            request.whole_word,
        )
        .map_err(|e| {
            CoreError::storage(StorageError::io(
                file_path.display().to_string(),
                "regex_compile",
                e.to_string(),
            ))
        })?;
        let (hits, new_content) = apply_replacement(
            &re,
            &original,
            &request.replacement,
            request.is_regex,
            request.preserve_case,
        );
        let Some(new_content) = new_content else {
            return Ok(None);
        };
        let (hunks, truncated) = plan_hunks(&original, &new_content, REPLACE_PLAN_HUNKS_PER_FILE);
        Ok(Some(ReplacePlanFile {
            file: relative_path.to_string(),
            hits,
            hunks,
            truncated,
            fingerprint: content_fingerprint(&original),
        }))
    }
    /// 批量替换的**执行阶段**：指纹对不上就跳过（计划之后被改过 → 不覆盖）。
    ///
    /// 为什么要比对指纹而不是直接写：预览与确认之间用户可能在编辑器里改了这份草稿，
    /// 直接写会静默吞掉那次改动。跳过比覆盖安全，被跳过的文件数会回传给弹窗/通知。
    pub async fn replace_in_file_if_unchanged(
        &self,
        relative_path: &str,
        request: &ReplaceRequest,
        expected_fingerprint: u64,
    ) -> Result<ReplaceApplyOutcome, CoreError> {
        let file_path = self.resolve_path(relative_path)?;
        let original = fs::read_to_string(&file_path).await.map_err(|e| {
            CoreError::storage(StorageError::io(
                file_path.display().to_string(),
                "read",
                e.to_string(),
            ))
        })?;
        if content_fingerprint(&original) != expected_fingerprint {
            return Ok(ReplaceApplyOutcome {
                replaced: 0,
                stale: true,
            });
        }
        let re = compile_replace_regex(
            &request.query,
            request.is_regex,
            request.case_sensitive,
            request.whole_word,
        )
        .map_err(|e| {
            CoreError::storage(StorageError::io(
                file_path.display().to_string(),
                "regex_compile",
                e.to_string(),
            ))
        })?;
        let (replaced, new_content) = apply_replacement(
            &re,
            &original,
            &request.replacement,
            request.is_regex,
            request.preserve_case,
        );
        if let Some(new_content) = new_content {
            self.save_file(relative_path, &new_content).await?;
        }
        Ok(ReplaceApplyOutcome {
            replaced,
            stale: false,
        })
    }
    pub async fn diff_with_content(
        &self,
        relative_path: &str,
        other_content: &str,
        left_label: &str,
        right_label: &str,
    ) -> Result<DiffResult, CoreError> {
        let file_path = self.resolve_path(relative_path)?;
        let file_content = fs::read_to_string(&file_path).await.map_err(|e| {
            CoreError::storage(StorageError::io(
                file_path.display().to_string(),
                "read",
                e.to_string(),
            ))
        })?;

        let other_owned = other_content.to_string();
        let diff = similar::TextDiff::from_lines(&file_content, &other_owned);
        let mut lines = Vec::new();

        for change in diff.iter_all_changes() {
            let (kind, left_num, right_num) = match change.tag() {
                similar::ChangeTag::Equal => (
                    DiffLineKind::Unchanged,
                    change.old_index().map(|i| i + 1),
                    change.new_index().map(|i| i + 1),
                ),
                similar::ChangeTag::Delete => (
                    DiffLineKind::Removed,
                    change.old_index().map(|i| i + 1),
                    None,
                ),
                similar::ChangeTag::Insert => {
                    (DiffLineKind::Added, None, change.new_index().map(|i| i + 1))
                }
            };
            lines.push(DiffLine {
                line_number_left: left_num,
                line_number_right: right_num,
                kind,
                content: change.to_string_lossy().to_string(),
            });
        }

        Ok(DiffResult {
            lines,
            left_label: left_label.to_string(),
            right_label: right_label.to_string(),
        })
    }
}

/// 替换用的正则：字面量模式转义；全字模式包 `\b(?:…)\b`（`ab` 开关）。
///
/// 与 `content_search::search_directory` 同口径——搜索和替换必须认同一批命中，
/// 否则会出现「搜到 3 处、只替换 2 处」。
pub(super) fn compile_replace_regex(
    pattern: &str,
    is_regex: bool,
    case_sensitive: bool,
    whole_word: bool,
) -> Result<regex::Regex, regex::Error> {
    let expression = match (is_regex, whole_word) {
        (true, true) => format!("\\b(?:{pattern})\\b"),
        (false, true) => format!("\\b(?:{})\\b", regex::escape(pattern)),
        (true, false) => pattern.to_string(),
        (false, false) => regex::escape(pattern),
    };
    regex::RegexBuilder::new(&expression)
        .case_insensitive(!case_sensitive)
        .build()
}
/// 纯计算替换：`(命中处数, 替换后内容)`；无命中时第二项为 `None`（调用方据此跳过写盘）。
pub(super) fn apply_replacement(
    re: &regex::Regex,
    original: &str,
    replacement: &str,
    is_regex: bool,
    preserve_case: bool,
) -> (usize, Option<String>) {
    let replaced = re.find_iter(original).count();
    if replaced == 0 {
        return (0, None);
    }
    let new_content = if preserve_case {
        // AB 保留大小写（2026-10-11 接线）：逐匹配替换，替换文本先按捕获组展开
        // （正则 `$1` 等），再按**命中文本**的大小写形态转换（VSCode 语义：
        // 全大写 → 全大写；首字母大写 → 首字母大写；混合/全小写 → 原样）。
        let mut out = String::with_capacity(original.len() + replaced * replacement.len());
        let mut last = 0;
        for caps in re.captures_iter(original) {
            let m = caps.get(0).expect("捕获组 0 恒存在");
            out.push_str(&original[last..m.start()]);
            let hit = &original[m.start()..m.end()];
            let mut expanded = String::new();
            caps.expand(replacement, &mut expanded);
            out.push_str(&preserve_case_transform(hit, &expanded));
            last = m.end();
        }
        out.push_str(&original[last..]);
        out
    } else if is_regex {
        re.replace_all(original, replacement).to_string()
    } else {
        re.replace_all(original, regex::NoExpand(replacement))
            .to_string()
    };
    (replaced, Some(new_content))
}
/// 内容指纹（FNV-1a 64）：只用于「计划之后这份文件有没有被动过」的比对，
/// 不做安全用途。选它是因为确定、无依赖、几 MB 文本也是微秒级。
pub fn content_fingerprint(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}
/// 行级对照：逐行 diff 出「替换前 → 替换后」，最多 `limit` 条。
///
/// 返回 `(对照, 是否截断)`。整行被删（替换成空串）会配成 before=旧行 / after=空串，
/// 这样弹窗里「这条会把整行干掉」一眼可见。
pub(super) fn plan_hunks(before: &str, after: &str, limit: usize) -> (Vec<ReplacePlanHunk>, bool) {
    let diff = similar::TextDiff::from_lines(before, after);
    let mut hunks: Vec<ReplacePlanHunk> = Vec::new();
    let mut total = 0usize;
    // 待配对的删除行（old_index + 文本）。
    let mut pending: Vec<(usize, String)> = Vec::new();
    let push = |hunk: ReplacePlanHunk, total: &mut usize, hunks: &mut Vec<ReplacePlanHunk>| {
        *total += 1;
        if hunks.len() < limit {
            hunks.push(hunk);
        }
    };
    let clean = |value: &str| value.trim_end_matches('\n').to_string();

    for change in diff.iter_all_changes() {
        match change.tag() {
            similar::ChangeTag::Equal => {
                for (line, old) in pending.drain(..) {
                    push(
                        ReplacePlanHunk {
                            line,
                            before: old,
                            after: String::new(),
                        },
                        &mut total,
                        &mut hunks,
                    );
                }
            }
            similar::ChangeTag::Delete => pending.push((
                change.old_index().map(|i| i + 1).unwrap_or(0),
                clean(change.value()),
            )),
            similar::ChangeTag::Insert => {
                let new_text = clean(change.value());
                if pending.is_empty() {
                    push(
                        ReplacePlanHunk {
                            line: change.new_index().map(|i| i + 1).unwrap_or(0),
                            before: String::new(),
                            after: new_text,
                        },
                        &mut total,
                        &mut hunks,
                    );
                } else {
                    let (line, old) = pending.remove(0);
                    push(
                        ReplacePlanHunk {
                            line,
                            before: old,
                            after: new_text,
                        },
                        &mut total,
                        &mut hunks,
                    );
                }
            }
        }
    }
    for (line, old) in pending.drain(..) {
        push(
            ReplacePlanHunk {
                line,
                before: old,
                after: String::new(),
            },
            &mut total,
            &mut hunks,
        );
    }
    (hunks, total > limit)
}
/// VSCode 式保留大小写（AB 开关，2026-10-11 接线）：替换文本按**命中文本**的大小写
/// 形态自适应——命中全大写（`FOO`）→ 替换全大写；命中首字母大写、其余小写（`Foo`）
/// → 替换首字母大写、其余小写；混合（`fOO`）/ 全小写 → 原样。
///
/// 空命中（正则 `*` 之类可匹配空串）或空替换文本按原样返回，不做形态转换。
pub(super) fn preserve_case_transform(hit: &str, replacement: &str) -> String {
    if replacement.is_empty() || hit.is_empty() {
        return replacement.to_string();
    }
    let hit_has_upper = hit.chars().any(char::is_uppercase);
    let hit_has_lower = hit.chars().any(char::is_lowercase);
    if hit_has_upper && !hit_has_lower {
        // 全大写（如 `FOO` / `FOO_BAR`）
        replacement.to_uppercase()
    } else if hit_has_upper
        && hit
            .chars()
            .next()
            .map(|c| c.is_uppercase())
            .unwrap_or(false)
        && hit.chars().skip(1).all(|c| !c.is_uppercase())
    {
        // 首字母大写、其余小写（如 `Foo`）——只对「其余全小写」的命中做首字母转换，
        // `FooBar` 这类驼峰命中保持原样（VSCode 同口径：不猜驼峰）。
        let mut chars = replacement.chars();
        let first = chars.next().expect("非空已判");
        let mut out = String::new();
        out.extend(first.to_uppercase());
        for c in chars {
            out.extend(c.to_lowercase());
        }
        out
    } else {
        replacement.to_string()
    }
}
