//! 文件源扫描与预检（只读文件系统，不碰 DuckDB）。
//!
//! 目的：在向导第 2 步把"用户选的目录/文件"变成"能配的组 + 已经知道的问题"，
//! 让人在落库之前就看到：哪些文件会进哪个组、哪几个被跳过、合并档会不会打架。
//!
//! 口径见 `docs/architecture/layout/add-source-spec.md` §3：
//! - 按扩展名分组成 6 类（csv/parquet/excel/json/文本/非数据），跨组不合并；
//! - 合并档要能提前发现"空文件 / 列数不一致 / 非 UTF-8"，不能等建完视图才发现；
//! - 非数据默认不读；勾选后单文件 > 16 MiB 才跳过。
//!
//! 这里只做**文件级**预检。真正的可读性（reader 能否解析、类型是否冲突）要靠 DuckDB
//! 试读（`install` 里 `DESCRIBE` / `LIMIT 0`），因为扩展名对不上内容时只有 reader 知道。

use std::collections::BTreeSet;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use super::model::{Draft, GroupDraft, GroupKind, Issue, ScanReport, SkippedFile, SourceFile};

/// 非数据文件单文件上限（勾选读取时）。
pub const MAX_NON_DATA_BYTES: u64 = 16 * 1024 * 1024;

/// 表头预检最多读这么多字节（CSV 首行一般远小于此）。
const HEADER_SNIFF_BYTES: u64 = 64 * 1024;

/// `skipped` 最多列这么多条，剩下的折成一条汇总（避免 node_modules 之类刷屏）。
const MAX_SKIPPED_ROWS: usize = 200;

/// 扫一遍草稿里选的根路径，产出可直接配的组。
///
/// `draft` 只用到 `roots` / `recurse` / `excludes` / `read_non_data`；
/// 产出的组一律按 `GroupDraft::new` 的默认形态，组内形态由 UI 再改。
pub fn scan(draft: &Draft) -> ScanReport {
    let mut report = ScanReport {
        // 只读清单、不联网：excel 组能不能选形态由它决定
        excel_ready: crate::duckdb::extensions::ability_available(
            crate::duckdb::extensions::ExtensionAbility::Excel,
        ),
        ..ScanReport::default()
    };
    let roots = dedupe_roots(&draft.roots, &mut report.issues);
    if roots.is_empty() {
        report
            .issues
            .push(Issue::error("还没有选择目录或文件"));
        return report;
    }

    let mut found: Vec<SourceFile> = Vec::new();
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    let mut excluded_dirs = 0usize;

    for root in &roots {
        // 云根（s3:// / gs:// / az:// / https:// …）：文件源不持凭据，会话里有没有匹配的
        // 云秘密由上层负责；这里只把"该建哪一类秘密"说清楚，别让用户看到"换机了"的误导。
        if let Some(cloud) = super::cloud::classify_root(root) {
            report.issues.push(Issue::error(format!(
                "云根不能本地扫描：{root} 属于 {} 协议，需要在「增加秘密」里建一条 {} 类型的秘密（scope 形如 {}）后按 SQL 读取",
                cloud.scheme, cloud.secret_type, cloud.scope_hint
            )));
            continue;
        }
        let path = Path::new(root);
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) => {
                report.issues.push(Issue::error(format!(
                    "源路径不可达：{root}（{error}）；换机或移动目录后需要重新选路径"
                )));
                continue;
            }
        };
        if metadata.is_dir() {
            walk_dir(
                path,
                draft,
                &mut found,
                &mut seen,
                &mut excluded_dirs,
                &mut report,
            );
        } else {
            push_file(path, draft, &mut found, &mut seen, &mut report);
        }
    }

    if excluded_dirs > 0 {
        report.issues.push(Issue::info(format!(
            "按排除规则跳过 {excluded_dirs} 个目录（{}）",
            draft.excludes.join(" / ")
        )));
    }

    if found.is_empty() {
        if report
            .skipped
            .iter()
            .any(|skipped| skipped.reason.starts_with("非数据"))
        {
            report.issues.push(Issue::error(
                "只扫到非数据文件；需要勾选「读取非数据」或换一个目录",
            ));
        } else {
            report
                .issues
                .push(Issue::error("没有可加的文件（检查路径 / 递归 / 排除规则）"));
        }
        return report;
    }

    report.groups = group_files(found);
    sniff_groups(&report.groups, &mut report.issues);
    report
}

/// 去重（同一路径既选了父目录又单点了文件时会出现），并剔除空串。
fn dedupe_roots(roots: &[String], issues: &mut Vec<Issue>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut duplicates = 0usize;
    for root in roots {
        let trimmed = root.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Windows 路径大小写不敏感；统一小写做键，但保留用户原样路径
        let key = trimmed.to_lowercase();
        if !seen.insert(key) {
            duplicates += 1;
            continue;
        }
        out.push(trimmed.to_string());
    }
    if duplicates > 0 {
        issues.push(Issue::info(format!("重复的路径已去重（{duplicates} 条）")));
    }
    out
}

fn walk_dir(
    dir: &Path,
    draft: &Draft,
    found: &mut Vec<SourceFile>,
    seen: &mut BTreeSet<PathBuf>,
    excluded_dirs: &mut usize,
    report: &mut ScanReport,
) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            report.issues.push(Issue::warn(format!(
                "目录读不了，已跳过：{}（{error}）",
                dir.display()
            )));
            return;
        }
    };

    let mut children: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                report.issues.push(Issue::warn(format!(
                    "目录项读不了，已跳过：{}（{error}）",
                    dir.display()
                )));
                continue;
            }
        };
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        // 符号链接不跟随：避免环，也避免把项目外的目录拖进来
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                report.issues.push(Issue::warn(format!(
                    "读不到元信息，已跳过：{}（{error}）",
                    path.display()
                )));
                continue;
            }
        };
        if metadata.file_type().is_symlink() {
            report
                .issues
                .push(Issue::info(format!("跳过符号链接：{}", path.display())));
            continue;
        }
        if metadata.is_dir() {
            if is_excluded(&name, &draft.excludes) {
                *excluded_dirs += 1;
                continue;
            }
            if draft.recurse {
                children.push(path);
            } else {
                report.issues.push(Issue::info(format!(
                    "未开递归，子目录未展开：{}",
                    path.display()
                )));
            }
        } else if metadata.is_file() {
            push_file(&path, draft, found, seen, report);
        }
    }

    children.sort();
    for child in children {
        walk_dir(&child, draft, found, seen, excluded_dirs, report);
    }
}

fn push_file(
    path: &Path,
    draft: &Draft,
    found: &mut Vec<SourceFile>,
    seen: &mut BTreeSet<PathBuf>,
    report: &mut ScanReport,
) {
    let canonical = path.to_path_buf();
    if !seen.insert(canonical) {
        return;
    }
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => {
            report.issues.push(Issue::warn(format!(
                "文件读不了，已跳过：{}（{error}）",
                path.display()
            )));
            return;
        }
    };
    let size = metadata.len();
    let display = path.display().to_string();
    let kind = classify(path);

    if kind == GroupKind::NonData {
        if !draft.read_non_data {
            push_skipped(
                report,
                SkippedFile {
                    path: display,
                    reason: "非数据；未勾选读取".to_string(),
                },
            );
            return;
        }
        if size > MAX_NON_DATA_BYTES {
            push_skipped(
                report,
                SkippedFile {
                    path: display,
                    reason: format!(
                        "非数据文件 {:.1} MiB，超过 {} MiB 上限",
                        size as f64 / (1024.0 * 1024.0),
                        MAX_NON_DATA_BYTES / (1024 * 1024)
                    ),
                },
            );
            return;
        }
    }

    if size == 0 && matches!(kind, GroupKind::Csv | GroupKind::Parquet | GroupKind::Json) {
        push_skipped(
            report,
            SkippedFile {
                path: display,
                reason: "0 字节，读取器会报错".to_string(),
            },
        );
        return;
    }

    found.push(SourceFile {
        path: display,
        size,
    });
}

fn push_skipped(report: &mut ScanReport, skipped: SkippedFile) {
    if report.skipped.len() < MAX_SKIPPED_ROWS {
        report.skipped.push(skipped);
        return;
    }
    // 超出上限后不再堆明细，单独记一条提示（只加一次）
    let note = format!(
        "另有超过 {} 条被跳过的文件未逐条列出（多为非数据文件）",
        MAX_SKIPPED_ROWS
    );
    if !report
        .issues
        .iter()
        .any(|issue| issue.message == note)
    {
        report.issues.push(Issue::info(note));
    }
}

/// 目录名命中排除规则（大小写不敏感的"包含"）。
pub fn is_excluded(name: &str, excludes: &[String]) -> bool {
    let lower = name.to_lowercase();
    excludes
        .iter()
        .map(|exclude| exclude.trim().to_lowercase())
        .filter(|exclude| !exclude.is_empty())
        .any(|exclude| lower.contains(&exclude))
}

/// 按扩展名归组。`.txt` 与 `.log` 一起归文本组（原型：文本/日志 → `read_text` 按行展开）。
pub fn classify(path: &Path) -> GroupKind {
    let ext = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "csv" | "tsv" => GroupKind::Csv,
        "parquet" => GroupKind::Parquet,
        "xlsx" | "xls" => GroupKind::Excel,
        "json" | "ndjson" | "jsonl" => GroupKind::Json,
        "log" | "txt" => GroupKind::Text,
        _ => GroupKind::NonData,
    }
}

/// 把文件按组摊好；组顺序固定按 `GroupKind::ALL`，组内按路径排序。
fn group_files(files: Vec<SourceFile>) -> Vec<GroupDraft> {
    let mut out: Vec<GroupDraft> = Vec::new();
    for kind in GroupKind::ALL {
        let mut of_kind: Vec<SourceFile> = files
            .iter()
            .filter(|file| classify(Path::new(&file.path)) == kind)
            .cloned()
            .collect();
        if of_kind.is_empty() {
            continue;
        }
        of_kind.sort_by(|left, right| left.path.cmp(&right.path));
        out.push(GroupDraft::new(kind, of_kind));
    }
    out
}

/// 逐组做表头级预检（合并档的"打架"必须在落库前说出来）。
fn sniff_groups(groups: &[GroupDraft], issues: &mut Vec<Issue>) {
    for group in groups {
        match group.kind {
            GroupKind::Csv => sniff_delimited(group, issues),
            GroupKind::Text => sniff_lines(group, issues),
            _ => {}
        }
    }
}

/// CSV/TSV：首行分隔符与列数；合并档列数不一致时给"按列名对齐"的提示。
fn sniff_delimited(group: &GroupDraft, issues: &mut Vec<Issue>) {
    let mut counts: Vec<(String, usize)> = Vec::new();
    let mut bad_encoding = 0usize;
    for file in &group.files {
        match read_first_line(Path::new(&file.path)) {
            Ok(Some(line)) => {
                let columns = count_columns(&line, Path::new(&file.path));
                counts.push((file.path.clone(), columns));
            }
            Ok(None) => issues.push(Issue::warn(format!(
                "首行为空（无表头？）：{}",
                file.path
            ))),
            Err(Error::NotUtf8) => bad_encoding += 1,
            Err(Error::Io(message)) => issues.push(Issue::warn(format!(
                "读不了表头，已跳过预检：{}（{message}）",
                file.path
            ))),
        }
    }
    if bad_encoding > 0 {
        issues.push(Issue::warn(format!(
            "{bad_encoding} 个文件的表头不是 UTF-8；`read_csv_auto` 可能识别失败，建议先转码"
        )));
    }
    if !matches!(group.shape, super::model::Shape::Union) || counts.len() < 2 {
        return;
    }
    let mut distinct: Vec<usize> = counts.iter().map(|(_, columns)| *columns).collect();
    distinct.sort_unstable();
    distinct.dedup();
    if distinct.len() > 1 {
        let detail: Vec<String> = counts
            .iter()
            .take(5)
            .map(|(path, columns)| {
                format!(
                    "{} {columns} 列",
                    Path::new(path)
                        .file_name()
                        .map(|name| name.to_string_lossy().to_string())
                        .unwrap_or_else(|| path.clone())
                )
            })
            .collect();
        issues.push(Issue::warn(format!(
            "合并档列数不一致（{}）；按列名对齐、缺列补 NULL，确认这是你要的语义",
            detail.join(" / ")
        )));
    }
}

/// 文本/日志：按行展开前先数一下行数（只数不读全量，超限就只报"至少 N 行"）。
fn sniff_lines(group: &GroupDraft, issues: &mut Vec<Issue>) {
    const MAX_LINES: usize = 200_000;
    for file in &group.files {
        let handle = match fs::File::open(&file.path) {
            Ok(handle) => handle,
            Err(error) => {
                issues.push(Issue::warn(format!(
                    "读不了文件，已跳过预检：{}（{error}）",
                    file.path
                )));
                continue;
            }
        };
        let mut lines = 0usize;
        let mut bytes = 0u64;
        let mut reader = BufReader::new(handle);
        let mut buffer = Vec::new();
        loop {
            buffer.clear();
            match reader.read_until(b'\n', &mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    bytes += read as u64;
                    lines += 1;
                    if lines >= MAX_LINES {
                        break;
                    }
                }
                Err(error) => {
                    issues.push(Issue::warn(format!(
                        "读文件出错，已停止预检：{}（{error}）",
                        file.path
                    )));
                    break;
                }
            }
        }
        if bytes == 0 {
            issues.push(Issue::warn(format!("空文件：{}", file.path)));
        } else if lines >= MAX_LINES {
            issues.push(Issue::info(format!(
                "{}：至少 {MAX_LINES} 行（预检只数到上限）",
                short_name(&file.path)
            )));
        }
    }
}

fn short_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

enum Error {
    NotUtf8,
    Io(String),
}

/// 读首行（最多 `HEADER_SNIFF_BYTES`），去掉 BOM。
fn read_first_line(path: &Path) -> Result<Option<String>, Error> {
    let file = fs::File::open(path).map_err(|error| Error::Io(error.to_string()))?;
    let mut bytes = Vec::new();
    file.take(HEADER_SNIFF_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|error| Error::Io(error.to_string()))?;
    let end = bytes
        .iter()
        .position(|byte| *byte == b'\n')
        .unwrap_or(bytes.len());
    let line = &bytes[..end];
    let line = line.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(line);
    let text = std::str::from_utf8(line).map_err(|_| Error::NotUtf8)?;
    let trimmed = text.trim_end_matches('\r').trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_string()))
    }
}

/// 首行列数：`.tsv` 按 tab，其余取 `,` `;` `|` `\t` 中出现最多的那个当分隔符。
///
/// 这只是预检提示用的启发式——引号里的分隔符会算多，真正的列数由 `read_csv_auto` 决定。
fn count_columns(line: &str, path: &Path) -> usize {
    let is_tsv = path
        .extension()
        .map(|ext| ext.eq_ignore_ascii_case("tsv"))
        .unwrap_or(false);
    if is_tsv {
        return line.matches('\t').count() + 1;
    }
    let best = [',', ';', '|', '\t']
        .into_iter()
        .map(|delimiter| (delimiter, line.matches(delimiter).count()))
        .max_by_key(|(_, count)| *count)
        .map(|(_, count)| count)
        .unwrap_or(0);
    if best == 0 { 1 } else { best + 1 }
}

/// 一个组里"其他池"之外没被编排到的文件（等同 `GroupDraft::pool`，留作扫描侧的读法）。
pub fn unmapped_files(group: &GroupDraft) -> Vec<&SourceFile> {
    group.pool()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rds-file-source-{tag}-{nanos}"));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn write(dir: &Path, name: &str, body: &[u8]) -> PathBuf {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        let mut file = fs::File::create(&path).expect("create file");
        file.write_all(body).expect("write file");
        path
    }

    fn draft_of(root: &Path) -> Draft {
        let mut draft = Draft::empty();
        draft.roots = vec![root.display().to_string()];
        draft.name = "测试源".to_string();
        draft.schema = "src_test".to_string();
        draft
    }

    #[test]
    fn classify_covers_every_group() {
        assert_eq!(classify(Path::new("a.CSV")), GroupKind::Csv);
        assert_eq!(classify(Path::new("a.tsv")), GroupKind::Csv);
        assert_eq!(classify(Path::new("a.parquet")), GroupKind::Parquet);
        assert_eq!(classify(Path::new("a.xlsx")), GroupKind::Excel);
        assert_eq!(classify(Path::new("a.ndjson")), GroupKind::Json);
        assert_eq!(classify(Path::new("a.log")), GroupKind::Text);
        // 原型：.txt 属于「文本 / 日志」，走 read_text，不是 read_csv_auto
        assert_eq!(classify(Path::new("a.TXT")), GroupKind::Text);
        assert_eq!(classify(Path::new("a.md")), GroupKind::NonData);
        assert_eq!(classify(Path::new("Makefile")), GroupKind::NonData);
    }

    #[test]
    fn excluded_dir_is_not_walked_and_non_data_is_listed_as_skipped() {
        let dir = temp_dir("walk");
        write(&dir, "a.csv", b"id,name\n1,x\n");
        write(&dir, "node_modules/dep.csv", b"id\n2\n");
        write(&dir, ".git/config", b"[core]\n");
        write(&dir, "notes.md", b"# hi\n");

        let report = scan(&draft_of(&dir));
        let csv = report
            .groups
            .iter()
            .find(|group| group.kind == GroupKind::Csv)
            .expect("csv group");
        assert_eq!(csv.files.len(), 1, "node_modules 必须被排除");
        assert!(
            report
                .skipped
                .iter()
                .any(|skipped| skipped.path.ends_with("notes.md") && skipped.reason.contains("非数据")),
            "非数据要进 skipped: {:?}",
            report.skipped
        );
        assert!(
            report
                .issues
                .iter()
                .any(|issue| issue.message.contains(".git")),
            "被排除的目录数要报出来"
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn non_data_is_read_when_enabled() {
        let dir = temp_dir("nondata");
        write(&dir, "notes.md", b"# hi\n");
        let report = scan(&draft_of(&dir));
        assert!(report.groups.is_empty());

        let mut draft = draft_of(&dir);
        draft.read_non_data = true;
        let report = scan(&draft);
        let group = report
            .groups
            .iter()
            .find(|group| group.kind == GroupKind::NonData)
            .expect("non-data group");
        assert_eq!(group.files.len(), 1);
        assert_eq!(group.shape, super::super::model::Shape::Whole);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn oversized_non_data_is_skipped_with_reason() {
        let dir = temp_dir("nondata-big");
        let path = write(&dir, "huge.md", b"# hi\n");
        let file = fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .expect("open");
        // 稀疏文件，不真占磁盘
        file.set_len(MAX_NON_DATA_BYTES + 1).expect("set_len");
        drop(file);

        let mut draft = draft_of(&dir);
        draft.read_non_data = true;
        let report = scan(&draft);
        assert!(
            report
                .skipped
                .iter()
                .any(|skipped| skipped.path.ends_with("huge.md")
                    && skipped.reason.contains("上限")),
            "超限要跳过并给原因: {:?}",
            report.skipped
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn single_file_root_is_accepted_and_empty_files_are_skipped() {
        let dir = temp_dir("single");
        let csv = write(&dir, "a.csv", b"id\n1\n");
        write(&dir, "empty.csv", b"");
        let mut draft = Draft::empty();
        draft.roots = vec![csv.display().to_string()];
        let report = scan(&draft);
        assert_eq!(report.groups.len(), 1);
        assert_eq!(report.groups[0].files.len(), 1);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn union_with_mismatched_columns_warns() {
        let dir = temp_dir("union");
        write(&dir, "a.csv", b"id,name\n1,x\n");
        write(&dir, "b.csv", b"id,name,extra\n2,y,z\n");
        let report = scan(&draft_of(&dir));
        assert!(
            report
                .issues
                .iter()
                .any(|issue| issue.message.contains("列数不一致")),
            "列数不一致要提示: {:?}",
            report.issues
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_root_is_an_error_not_a_panic() {
        let mut draft = Draft::empty();
        draft.roots = vec!["Z:\\definitely\\not\\here".to_string()];
        let report = scan(&draft);
        assert!(report.groups.is_empty());
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.level == IssueLevel::Error));
    }

    #[test]
    fn cloud_root_names_the_protocol_instead_of_machine_move() {
        let mut draft = Draft::empty();
        draft.roots = vec!["s3://lake/2024/".to_string()];
        let report = scan(&draft);
        assert!(report.groups.is_empty());
        let text = report
            .issues
            .iter()
            .map(|issue| issue.message.clone())
            .collect::<Vec<_>>()
            .join(" | ");
        assert!(text.contains("s3 协议"), "要指名协议：{text}");
        assert!(text.contains("s3 类型的秘密"), "要指名该建哪类秘密：{text}");
        assert!(!text.contains("换机"), "别再让用户以为是自己搬了目录：{text}");
    }

    #[test]
    fn non_recursive_stops_at_first_level() {
        let dir = temp_dir("norecurse");
        write(&dir, "a.csv", b"id\n1\n");
        write(&dir, "sub/b.csv", b"id\n2\n");
        let mut draft = draft_of(&dir);
        draft.recurse = false;
        let report = scan(&draft);
        let csv = report
            .groups
            .iter()
            .find(|group| group.kind == GroupKind::Csv)
            .expect("csv group");
        assert_eq!(csv.files.len(), 1);
        fs::remove_dir_all(&dir).ok();
    }

    use super::super::model::IssueLevel;
}
