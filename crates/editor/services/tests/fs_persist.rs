// 责任: 断言落盘与取盘的真实行为——往返、编码保留、缺文件报路径、覆盖不留残渣、外部修改检测、
//       强制按指定编码重读、不可表示字符拒绝写。每个用例自带独立临时目录（互不干扰），跑完尽力清理。

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rds_editor_services::fs::{self, Encoding, FileFormat, FsError, Newline};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rds-editor-m28-fs-{tag}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("建临时目录");
    dir
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("列目录")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn read_write_round_trips_utf8_and_reports_format() {
    let dir = temp_dir("roundtrip");
    let path = dir.join("query.sql");
    fs::write_text(&path, "select '中文' as x;", FileFormat::default()).expect("写盘");

    let loaded = fs::read_text(&path).expect("读盘");
    assert_eq!(loaded.text, "select '中文' as x;");
    assert_eq!(loaded.format.encoding, Encoding::Utf8);
    assert_eq!(loaded.format.newline, Newline::Lf);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn saving_keeps_the_detected_encoding_and_eol() {
    let dir = temp_dir("keep-format");
    let path = dir.join("gbk_crlf.sql");
    let format = FileFormat::new(Encoding::Gbk, Newline::Crlf);
    fs::write_text(&path, "中\r\n文", format).expect("写盘");

    let loaded = fs::read_text(&path).expect("读盘");
    assert_eq!(
        loaded.format.encoding,
        Encoding::Gbk,
        "GBK 文件不能被悄悄改存成 UTF-8"
    );
    assert_eq!(loaded.format.newline, Newline::Crlf);

    // 原样再存一次：字节必须逐字相同（否则每次保存都在改文件）
    let first = fs::read_bytes(&path).expect("读字节");
    fs::write_text(&path, &loaded.text, loaded.format).expect("再写");
    assert_eq!(fs::read_bytes(&path).expect("读字节"), first);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn missing_file_error_names_the_path() {
    let dir = temp_dir("missing");
    let path = dir.join("nope.sql");
    let error = fs::read_text(&path).expect_err("不存在的文件应报错");
    let message = error.to_string();
    assert!(message.contains("nope.sql"), "{message}");
    match &error {
        FsError::Io { path: reported, .. } => assert_eq!(reported, &path),
        other => panic!("应为 Io 错误：{other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn writing_creates_missing_parent_directories() {
    let dir = temp_dir("parents");
    let path = dir.join("deep").join("nested").join("a.sql");
    fs::write_text(&path, "select 1", FileFormat::default()).expect("写盘");
    assert_eq!(fs::read_text(&path).expect("读盘").text, "select 1");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn overwriting_leaves_no_temp_or_backup_files() {
    let dir = temp_dir("clean");
    let path = dir.join("a.sql");
    fs::write_text(&path, "first", FileFormat::default()).expect("首次写");
    fs::write_text(&path, "second", FileFormat::default()).expect("覆盖写");
    assert_eq!(fs::read_text(&path).expect("读盘").text, "second");
    assert_eq!(
        names(&dir),
        vec!["a.sql".to_string()],
        "覆盖后目录里只能有目标文件（临时文件 / .bak 必须清掉）"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn external_modification_is_detected_by_mtime_and_absence() {
    let dir = temp_dir("external");
    let path = dir.join("a.sql");
    fs::write_text(&path, "select 1", FileFormat::default()).expect("写盘");

    let recorded = fs::modified_time(&path).expect("mtime");
    assert!(
        !fs::external_modified(&path, recorded),
        "刚写的不算外部改过"
    );

    let very_old = SystemTime::UNIX_EPOCH + Duration::from_secs(1);
    assert!(
        fs::external_modified(&path, very_old),
        "更早的记录点 → 外部改过"
    );

    std::fs::remove_file(&path).expect("删除");
    assert!(
        fs::external_modified(&path, recorded),
        "文件消失也算外部变化"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bom_is_stripped_on_read_but_remembered() {
    let dir = temp_dir("bom");
    let path = dir.join("bom.sql");
    let format = FileFormat::new(Encoding::Utf8Bom, Newline::Crlf);
    fs::write_text(&path, "select 1", format).expect("写盘");

    let loaded = fs::read_text(&path).expect("读盘");
    assert_eq!(loaded.text, "select 1", "BOM 不能进内核文本");
    assert_eq!(loaded.format.encoding, Encoding::Utf8Bom);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn empty_file_reads_as_empty_utf8() {
    let dir = temp_dir("empty");
    let path = dir.join("empty.sql");
    fs::write_text(&path, "", FileFormat::default()).expect("写空文件");
    let loaded = fs::read_text(&path).expect("读盘");
    assert_eq!(loaded.text, "");
    assert_eq!(loaded.format.encoding, Encoding::Utf8);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn read_with_forces_the_requested_encoding() {
    let dir = temp_dir("read-with");
    let path = dir.join("gbk.sql");
    let (gbk, _, _) = encoding_rs::GBK.encode("select '中文';");
    std::fs::write(&path, &gbk).expect("写 GBK 字节");

    // 按 GBK 强制读 → 原文
    let loaded = fs::read_text_with(&path, Encoding::Gbk).expect("读盘");
    assert_eq!(loaded.text, "select '中文';");
    assert_eq!(loaded.format.encoding, Encoding::Gbk);
    assert_eq!(loaded.format.newline, Newline::Lf);

    // 按 UTF-8 强制读 → 乱码但格式标签照用户的明确选择，不 panic、不回落成 GBK
    let forced = fs::read_text_with(&path, Encoding::Utf8).expect("读盘");
    assert_ne!(forced.text, "select '中文';");
    assert_eq!(forced.format.encoding, Encoding::Utf8);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unmappable_text_is_refused_before_touching_disk() {
    let dir = temp_dir("unmappable");
    let path = dir.join("a.sql");
    fs::write_text(&path, "original", FileFormat::default()).expect("先写一份正常内容");
    let before = fs::read_bytes(&path).expect("读字节");

    let error = fs::write_text(&path, "😀", FileFormat::new(Encoding::Gbk, Newline::Lf))
        .expect_err("GBK 写不了补充平面字符");
    match error {
        FsError::Unmappable { label } => assert_eq!(label, "GBK"),
        other => panic!("应为 Unmappable：{other:?}"),
    }
    assert_eq!(
        fs::read_bytes(&path).expect("读字节"),
        before,
        "失败不能动原文件"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
