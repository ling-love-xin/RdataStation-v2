// 责任: 断言编码与换行的纯判据——五档编解码可逆、BOM 处理、UTF-16 手写编码、
//       **无 BOM 非 UTF-8 的 chardetng 判定**（GBK / Shift-JIS / Big5 / EUC-KR / windows-1252）、
//       换行检测与规范化幂等、不可表示字符拒绝保存。

use rds_editor_services::fs::encoding::{self, Encoding, FileFormat, Newline};
#[test]
fn every_core_encoding_round_trips_text() {
    let text = "select '中文' from 表;";
    for encoding in Encoding::ALL {
        let bytes = encoding::encode(text, FileFormat::new(encoding, Newline::Lf))
            .unwrap_or_else(|error| panic!("{} 编码失败：{error}", encoding.label()));
        let (decoded, detected) = encoding::decode_bytes(&bytes);
        assert_eq!(decoded, text, "{} 解码后应还原原文", encoding.label());
        assert_eq!(detected, encoding, "{} 应被正确识别", encoding.label());
    }
}

#[test]
fn utf8_bom_writes_the_marker_and_decodes_back() {
    let bytes = encoding::encode("abc", FileFormat::new(Encoding::Utf8Bom, Newline::Lf)).unwrap();
    assert_eq!(&bytes[..3], &[0xEF, 0xBB, 0xBF]);
    assert_eq!(&bytes[3..], b"abc");
    let (text, detected) = encoding::decode_bytes(&bytes);
    assert_eq!(text, "abc");
    assert_eq!(detected, Encoding::Utf8Bom);
}

#[test]
fn utf16_always_writes_a_bom_and_real_utf16_bytes() {
    // 无 BOM 的 UTF-16 LE（ASCII 区）是合法 UTF-8（带 NUL）→ 会被误判；编码端必须带 BOM，往返才可逆。
    // 顺带守住历史 bug：`encoding_rs::UTF_16LE.encode()` 返回的是 **UTF-8** 字节（WHATWG 的输出编码），
    // 用它写出来的是"标称 UTF-16 的 UTF-8"——这里断言真实字节布局。
    let le = encoding::encode("ab", FileFormat::new(Encoding::Utf16Le, Newline::Lf)).unwrap();
    assert_eq!(
        le,
        vec![0xFF, 0xFE, b'a', 0x00, b'b', 0x00],
        "UTF-16 LE 必须是双字节"
    );
    let (text, detected) = encoding::decode_bytes(&le);
    assert_eq!((text.as_str(), detected), ("ab", Encoding::Utf16Le));

    let be = encoding::encode("ab", FileFormat::new(Encoding::Utf16Be, Newline::Lf)).unwrap();
    assert_eq!(
        be,
        vec![0xFE, 0xFF, 0x00, b'a', 0x00, b'b'],
        "UTF-16 BE 必须是双字节"
    );
    let (text, detected) = encoding::decode_bytes(&be);
    assert_eq!((text.as_str(), detected), ("ab", Encoding::Utf16Be));
}

#[test]
fn non_utf8_bytes_fall_back_to_gbk() {
    // "中国" 的 GBK 字节，不是合法 UTF-8
    let gbk = [0xD6, 0xD0, 0xB9, 0xFA];
    let (text, detected) = encoding::decode_bytes(&gbk);
    assert_eq!(detected, Encoding::Gbk);
    assert_eq!(text, "中国");
}

#[test]
fn valid_utf8_and_empty_bytes_are_utf8() {
    let (text, detected) = encoding::decode_bytes("select 1".as_bytes());
    assert_eq!((text.as_str(), detected), ("select 1", Encoding::Utf8));
    let (text, detected) = encoding::decode_bytes(&[]);
    assert_eq!((text.as_str(), detected), ("", Encoding::Utf8));
}

/// 长样本文本：`chardetng` 只在统计特征足够时才敢判（短文本走 GBK 兜底，见下一条用例）
const JA: &str = "これは日本語のテキストです。データベースのスクリプトを書いています。";
const ZH_TW: &str = "這是繁體中文的測試文字，用來確認編碼偵測是否正確運作。";
const KO: &str = "이것은 한국어 테스트 텍스트입니다. 데이터베이스 스크립트를 작성합니다.";
const FR: &str = "Voilà un texte en français avec des accents : é, à, ç, ù, œ.";

/// 无 BOM 非 UTF-8：chardetng 该判出真实编码，而不是一律当 GBK 解成乱码
#[test]
fn detects_common_non_gbk_encodings_without_bom() {
    // 反复拼接放大样本，让统计特征稳定（真实文件远长于一行）
    let cases: [(&'static encoding_rs::Encoding, &str); 4] = [
        (encoding_rs::SHIFT_JIS, JA),
        (encoding_rs::BIG5, ZH_TW),
        (encoding_rs::EUC_KR, KO),
        (encoding_rs::WINDOWS_1252, FR),
    ];
    for (reference, sample) in cases {
        let long = sample.repeat(6);
        let (bytes, _, had_unmappable) = reference.encode(&long);
        assert!(!had_unmappable, "{} 样例应可编码", reference.name());
        let (text, detected) = encoding::decode_bytes(&bytes);
        assert_eq!(
            detected,
            Encoding::Other(reference.name()),
            "{} 应被识别为该编码（实际 {detected:?}）",
            reference.name()
        );
        assert_eq!(text, long, "{} 解码内容应与原文一致", reference.name());
    }
}

/// 回归：短 GBK 中文曾被 `chardetng` 自信（`certain`）判成 ISO-8859-5 西里尔，
/// 解出 `select 'ЦРОД' from ±н;`。GBK 合法时必须压过单字节判定。
#[test]
fn gbk_cjk_beats_confident_single_byte_guess() {
    let (bytes, _, _) = encoding_rs::GBK.encode("select '中文' from 表;");
    let (text, detected) = encoding::decode_bytes(&bytes);
    assert_eq!(
        (text.as_str(), detected),
        ("select '中文' from 表;", Encoding::Gbk)
    );
}

/// 短文本猜不准时**不倒退**：仍按 GBK 兜底（与历史行为一致），而不是换成另一种乱码
#[test]
fn short_ambiguous_bytes_stay_on_gbk_fallback() {
    // 4 字节 GBK，统计特征不足以让检测器"明显胜出"
    let gbk = [0xD6, 0xD0, 0xB9, 0xFA];
    let (text, detected) = encoding::decode_bytes(&gbk);
    assert_eq!((text.as_str(), detected), ("中国", Encoding::Gbk));
}

#[test]
fn decode_as_forces_the_requested_encoding() {
    let (gbk, _, _) = encoding_rs::GBK.encode("中文");
    // 强制按 UTF-8 解：解出乱码也是用户的明确选择，不 panic、不回落
    let forced = encoding::decode_as(&gbk, Encoding::Utf8);
    assert_ne!(forced, "中文");
    // 强制按 GBK 解：回到原文
    assert_eq!(encoding::decode_as(&gbk, Encoding::Gbk), "中文");
    // `Other` 按规范名反查：Shift_JIS 样例仍能正确强制解码
    let (sjis, _, _) = encoding_rs::SHIFT_JIS.encode(JA);
    assert_eq!(encoding::decode_as(&sjis, Encoding::Other("Shift_JIS")), JA);
}

#[test]
fn emoji_survives_utf16_round_trip() {
    // 代理对（非 BMP）在 UTF-16 编解码里最容易写错：往返必须原样
    let text = "a😀b";
    for encoding in [Encoding::Utf16Le, Encoding::Utf16Be] {
        let bytes = encoding::encode(text, FileFormat::new(encoding, Newline::Lf));
        let (decoded, _) = encoding::decode_bytes(&bytes.unwrap());
        assert_eq!(decoded, text, "{} 丢了一个代理对", encoding.label());
    }
}

#[test]
fn unmappable_text_is_rejected_not_replaced() {
    // 补充平面字符 GBK 无法表示：必须报错，不能静默写成 `?`
    let error = encoding::encode("😀", FileFormat::new(Encoding::Gbk, Newline::Lf)).unwrap_err();
    assert_eq!(error.label, "GBK");
    // 检测出的 `Other` 同样受这条约束
    let error = encoding::encode(
        "😀",
        FileFormat::new(Encoding::Other("windows-1252"), Newline::Lf),
    )
    .unwrap_err();
    assert_eq!(error.label, "windows-1252");
}

#[test]
fn newline_detection_uses_first_break() {
    assert_eq!(encoding::detect_newline("a\nb"), Newline::Lf);
    assert_eq!(encoding::detect_newline("a\r\nb"), Newline::Crlf);
    assert_eq!(encoding::detect_newline("a\r\nb\nc"), Newline::Crlf);
    assert_eq!(encoding::detect_newline("a\nb\r\nc"), Newline::Lf);
    assert_eq!(encoding::detect_newline("no newline"), Newline::Lf);
    assert_eq!(
        encoding::detect_newline("a\rb"),
        Newline::Lf,
        "lone CR 不算 CRLF"
    );
}

#[test]
fn newline_normalize_is_idempotent_and_handles_mixed() {
    assert_eq!(
        encoding::normalize_newlines("a\r\nb\rc\n", Newline::Lf),
        "a\nb\nc\n"
    );
    assert_eq!(
        encoding::normalize_newlines("a\nb\n", Newline::Lf),
        "a\nb\n"
    );
    assert_eq!(
        encoding::normalize_newlines("a\r\nb\nc", Newline::Crlf),
        "a\r\nb\r\nc"
    );
    assert_eq!(
        encoding::normalize_newlines("a\r\nb\r\n", Newline::Crlf),
        "a\r\nb\r\n"
    );
}

#[test]
fn encode_applies_eol_before_encoding() {
    assert_eq!(
        encoding::encode("a\nb", FileFormat::new(Encoding::Utf8, Newline::Crlf)).unwrap(),
        b"a\r\nb"
    );

    // GBK + CRLF：换行先规范，再按编码编
    let bytes = encoding::encode("中\n文", FileFormat::new(Encoding::Gbk, Newline::Crlf)).unwrap();
    let (text, detected) = encoding::decode_bytes(&bytes);
    assert_eq!(detected, Encoding::Gbk);
    assert_eq!(text, "中\r\n文");
}

#[test]
fn file_format_defaults_and_swaps_keep_the_other_axis() {
    let default = FileFormat::default();
    assert_eq!(default.encoding, Encoding::Utf8);
    assert_eq!(default.newline, Newline::Lf);

    let swapped = default.with_encoding(Encoding::Gbk);
    assert_eq!(swapped.newline, Newline::Lf);
    let swapped = swapped.with_newline(Newline::Crlf);
    assert_eq!(swapped.encoding, Encoding::Gbk);
}

#[test]
fn other_encoding_label_is_the_canonical_name() {
    assert_eq!(Encoding::Other("Shift_JIS").label(), "Shift_JIS");
    // 状态栏文案走同一份 `label()`，`FileFormat::label` 也要能显示检测出的档
    assert_eq!(
        FileFormat::new(Encoding::Other("Big5"), Newline::Crlf).label(),
        "Big5 · CRLF"
    );
}
