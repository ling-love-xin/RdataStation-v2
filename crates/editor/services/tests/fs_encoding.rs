// 责任: 断言编码与换行的纯判据——设置文本往返、五档编码编解码可逆、BOM 处理、GBK 兜底、换行规范幂等。

use rds_editor_services::fs::encoding::{
    self, LineEnding, SaveFormat, TextEncoding,
};

#[test]
fn settings_texts_round_trip_and_unknown_is_rejected() {
    for (text, want) in [
        ("UTF-8", TextEncoding::Utf8),
        ("UTF-8-BOM", TextEncoding::Utf8Bom),
        ("GBK", TextEncoding::Gbk),
        ("UTF-16LE", TextEncoding::Utf16Le),
        ("UTF-16BE", TextEncoding::Utf16Be),
    ] {
        assert_eq!(TextEncoding::from_setting(text), Some(want), "{text}");
    }
    assert_eq!(TextEncoding::from_setting("Shift-JIS"), None);
    assert_eq!(TextEncoding::from_setting("utf-8"), None, "大小写不宽容");
    assert_eq!(LineEnding::from_setting("LF"), Some(LineEnding::Lf));
    assert_eq!(LineEnding::from_setting("CRLF"), Some(LineEnding::Crlf));
    assert_eq!(LineEnding::from_setting("lf"), None);
}

#[test]
fn every_encoding_round_trips_text() {
    let text = "select '中文' from 表;";
    for encoding in [
        TextEncoding::Utf8,
        TextEncoding::Utf8Bom,
        TextEncoding::Gbk,
        TextEncoding::Utf16Le,
        TextEncoding::Utf16Be,
    ] {
        let bytes = encoding.encode(text);
        let (decoded, detected) = encoding::decode_bytes(&bytes);
        assert_eq!(decoded, text, "{} 解码后应还原原文", encoding.label());
        assert_eq!(detected, encoding, "{} 应被正确识别", encoding.label());
    }
}

#[test]
fn utf8_bom_writes_the_marker_and_decodes_back() {
    let bytes = TextEncoding::Utf8Bom.encode("abc");
    assert_eq!(&bytes[..3], &[0xEF, 0xBB, 0xBF]);
    assert_eq!(&bytes[3..], b"abc");
    let (text, detected) = encoding::decode_bytes(&bytes);
    assert_eq!(text, "abc");
    assert_eq!(detected, TextEncoding::Utf8Bom);
}

#[test]
fn utf16_always_writes_a_bom() {
    // 无 BOM 的 UTF-16 LE（ASCII 区）是合法 UTF-8（带 NUL）→ 会被误判；编码端必须带 BOM，往返才可逆
    let le = TextEncoding::Utf16Le.encode("ab");
    assert_eq!(&le[..2], &[0xFF, 0xFE]);
    let (text, detected) = encoding::decode_bytes(&le);
    assert_eq!((text.as_str(), detected), ("ab", TextEncoding::Utf16Le));

    let be = TextEncoding::Utf16Be.encode("ab");
    assert_eq!(&be[..2], &[0xFE, 0xFF]);
    let (text, detected) = encoding::decode_bytes(&be);
    assert_eq!((text.as_str(), detected), ("ab", TextEncoding::Utf16Be));
}

#[test]
fn non_utf8_bytes_fall_back_to_gbk() {
    // "中国" 的 GBK 字节，不是合法 UTF-8
    let gbk = [0xD6, 0xD0, 0xB9, 0xFA];
    let (text, detected) = encoding::decode_bytes(&gbk);
    assert_eq!(detected, TextEncoding::Gbk);
    assert_eq!(text, "中国");
}

#[test]
fn valid_utf8_and_empty_bytes_are_utf8() {
    let (text, detected) = encoding::decode_bytes("select 1".as_bytes());
    assert_eq!((text.as_str(), detected), ("select 1", TextEncoding::Utf8));
    let (text, detected) = encoding::decode_bytes(&[]);
    assert_eq!((text.as_str(), detected), ("", TextEncoding::Utf8));
}

#[test]
fn emoji_survives_utf16_round_trip() {
    // 代理对（非 BMP）在 UTF-16 编解码里最容易写错：往返必须原样
    let text = "a😀b";
    for encoding in [TextEncoding::Utf16Le, TextEncoding::Utf16Be] {
        let bytes = encoding.encode(text);
        let (decoded, _) = encoding::decode_bytes(&bytes);
        assert_eq!(decoded, text, "{} 丢了一个代理对", encoding.label());
    }
}

#[test]
fn line_ending_detects_crlf_only_on_crlf() {
    assert_eq!(LineEnding::detect("a\nb"), LineEnding::Lf);
    assert_eq!(LineEnding::detect("a\r\nb"), LineEnding::Crlf);
    assert_eq!(LineEnding::detect("a\r\nb\nc"), LineEnding::Crlf);
    assert_eq!(LineEnding::detect("a\rb"), LineEnding::Lf, "lone CR 不算 CRLF");
}

#[test]
fn line_ending_normalize_is_idempotent_and_handles_mixed() {
    assert_eq!(LineEnding::Lf.normalize("a\r\nb\rc\n"), "a\nb\nc\n");
    assert_eq!(LineEnding::Lf.normalize("a\nb\n"), "a\nb\n");
    assert_eq!(LineEnding::Crlf.normalize("a\r\nb\nc"), "a\r\nb\r\nc");
    assert_eq!(LineEnding::Crlf.normalize("a\r\nb\r\n"), "a\r\nb\r\n");
    assert_eq!(LineEnding::Lf.normalize("a\nb\n"), "a\nb\n");
}

#[test]
fn encode_applies_eol_before_encoding() {
    let format = SaveFormat {
        encoding: TextEncoding::Utf8,
        eol: LineEnding::Crlf,
    };
    assert_eq!(encoding::encode("a\nb", format), b"a\r\nb");

    // GBK + CRLF：换行先规范，再按编码编
    let format = SaveFormat {
        encoding: TextEncoding::Gbk,
        eol: LineEnding::Crlf,
    };
    let bytes = encoding::encode("中\n文", format);
    let (text, detected) = encoding::decode_bytes(&bytes);
    assert_eq!(detected, TextEncoding::Gbk);
    assert_eq!(text, "中\r\n文");
}

#[test]
fn save_format_defaults_and_swaps_keep_the_other_axis() {
    let default = SaveFormat::default();
    assert_eq!(default.encoding, TextEncoding::Utf8);
    assert_eq!(default.eol, LineEnding::Lf);

    let swapped = default.with_encoding(TextEncoding::Gbk);
    assert_eq!(swapped.eol, LineEnding::Lf);
    let swapped = swapped.with_eol(LineEnding::Crlf);
    assert_eq!(swapped.encoding, TextEncoding::Gbk);
}
