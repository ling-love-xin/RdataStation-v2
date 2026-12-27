// 责任: LSP 帧编解码的单测（完整帧 / 多帧 / 半帧 / 续喂 / 畸形头 / 超限）。

use rds_editor_services::lsp::framing::{Frame, FrameError, MAX_BODY_BYTES, encode, parse};

fn frame_of(id: &str) -> (Vec<u8>, Frame) {
    let body = format!(r#"{{"jsonrpc":"2.0","id":{id}}}"#).into_bytes();
    let len = body.len();
    (
        encode(&body),
        Frame {
            content_length: len,
            body,
        },
    )
}

#[test]
fn encode_puts_length_first_then_body() {
    let body = br#"{"jsonrpc":"2.0","method":"initialize"}"#;
    let frame = encode(body);
    let head = String::from_utf8_lossy(&frame[..32.min(frame.len())]).to_string();
    assert!(head.starts_with("Content-Length: "), "{head:?}");
    assert!(frame.ends_with(body), "正文原样跟在头后面");
    assert!(head.contains("\r\n\r\n"), "头与正文之间是空行");
}

#[test]
fn one_complete_frame_round_trips() {
    let (frame, expected) = frame_of("1");
    let (frames, rest) = parse(&frame, MAX_BODY_BYTES).expect("完整帧");
    assert_eq!(frames, vec![expected]);
    assert!(rest.is_empty());
}

#[test]
fn several_frames_in_one_buffer_are_all_extracted() {
    let (first, _) = frame_of("1");
    let (second, _) = frame_of("2");
    let mut joined = first.clone();
    joined.extend_from_slice(&second);
    let (frames, rest) = parse(&joined, MAX_BODY_BYTES).expect("两条帧");
    assert_eq!(frames.len(), 2);
    assert!(rest.is_empty());
}

#[test]
fn half_frame_returns_nothing_and_keeps_buffer() {
    let (frame, _) = frame_of("1");
    let half = &frame[..frame.len() - 3];
    let (frames, rest) = parse(half, MAX_BODY_BYTES).expect("半条不是错误");
    assert!(frames.is_empty());
    assert_eq!(rest, half, "没凑够就原样留下");
}

#[test]
fn feeding_more_bytes_completes_the_frame() {
    let (frame, expected) = frame_of("7");
    let (first, rest) = parse(&frame[..10], MAX_BODY_BYTES).expect("不足一帧");
    assert!(first.is_empty());
    let mut buffer = rest.to_vec();
    buffer.extend_from_slice(&frame[10..]);
    let (frames, rest) = parse(&buffer, MAX_BODY_BYTES).expect("补足后");
    assert_eq!(frames, vec![expected]);
    assert!(rest.is_empty());
}

#[test]
fn trailing_half_of_next_frame_is_kept() {
    let (first, _) = frame_of("1");
    let (second, _) = frame_of("2");
    let mut joined = first;
    joined.extend_from_slice(&second[..second.len() - 2]);
    let (frames, rest) = parse(&joined, MAX_BODY_BYTES).expect("首帧完整 + 尾帧半条");
    assert_eq!(frames.len(), 1);
    assert!(!rest.is_empty());
}

#[test]
fn header_without_length_is_rejected() {
    let bogus = b"X-Ignored: 1\r\n\r\n{}";
    match parse(bogus, MAX_BODY_BYTES) {
        Err(FrameError::MissingHeader) => {}
        other => panic!("应当报 MissingHeader，得到 {other:?}"),
    }
}

#[test]
fn non_numeric_or_prefixed_zero_length_is_rejected() {
    for raw in ["abc", "-1", "", "12abc", "007"] {
        let header = format!("Content-Length: {raw}\r\n\r\n{{}}").into_bytes();
        match parse(&header, MAX_BODY_BYTES) {
            Err(FrameError::InvalidLength(_)) => {}
            other => panic!("{raw:?} 应当报 InvalidLength，得到 {other:?}"),
        }
    }
}

#[test]
fn oversized_declaration_is_rejected_against_the_limit() {
    let header = b"Content-Length: 99999999999\r\n\r\n".to_vec();
    match parse(&header, 1024) {
        Err(FrameError::LengthTooLarge { declared, limit }) => {
            assert_eq!(declared, 99_999_999_999);
            assert_eq!(limit, 1024);
        }
        other => panic!("超限应当被拒，得到 {other:?}"),
    }
}

#[test]
fn header_name_is_case_insensitive() {
    let body = b"{}";
    let header = b"content-LENGTH: 2\r\n\r\n".to_vec();
    let mut buffer = header;
    buffer.extend_from_slice(body);
    let (frames, _) = parse(&buffer, MAX_BODY_BYTES).expect("大小写不敏感");
    assert_eq!(frames[0].body, b"{}");
}

#[test]
fn extra_headers_are_ignored() {
    let mut buffer =
        b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\nContent-Length: 2\r\n\r\n"
            .to_vec();
    buffer.extend_from_slice(b"{}");
    let (frames, _) = parse(&buffer, MAX_BODY_BYTES).expect("多余头不影响");
    assert_eq!(frames.len(), 1);
}
