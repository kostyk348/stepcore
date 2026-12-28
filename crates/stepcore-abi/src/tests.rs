use super::*;
use std::fmt;

// ---- deterministic LCG for property/fuzz loops -----------------------------

#[derive(Clone)]
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let x = self.0;
        x ^ (x >> 29)
    }
    fn next_u32(&mut self) -> u32 {
        self.next_u64() as u32
    }
    fn next_u16(&mut self) -> u16 {
        self.next_u64() as u16
    }
    fn next_u8(&mut self) -> u8 {
        self.next_u64() as u8
    }
    fn next_i32(&mut self) -> i32 {
        self.next_u32() as i32
    }
    fn below(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        (self.next_u64() % n as u64) as u32
    }
    fn bytes(&mut self, max: usize) -> Vec<u8> {
        let n = self.below(max as u32 + 1) as usize;
        (0..n).map(|_| self.next_u8()).collect()
    }
    fn string(&mut self, max_chars: usize) -> String {
        const CHOICES: [char; 18] = [
            'a', 'b', 'Z', '0', '/', '.', '-', '_', ' ', 'é', 'ж', '中', '😀', '"', '\\', '\n',
            '\t', '\u{1}',
        ];
        let n = self.below(max_chars as u32 + 1) as usize;
        (0..n)
            .map(|_| CHOICES[self.below(CHOICES.len() as u32) as usize])
            .collect()
    }
    fn frame(&mut self, kinds: &[u16]) -> Frame {
        let kind = kinds[self.below(kinds.len() as u32) as usize];
        Frame {
            kind,
            flags: self.next_u16(),
            req_id: self.next_u64(),
            payload: self.bytes(48),
        }
    }
}

fn assert_prefixes_rejected<T: fmt::Debug>(
    label: &str,
    encoded: &[u8],
    parse: fn(&[u8]) -> Result<T, AbiError>,
) {
    for n in 0..encoded.len() {
        assert!(
            parse(&encoded[..n]).is_err(),
            "{}: prefix of {} byte(s) was accepted",
            label,
            n
        );
    }
    assert!(
        parse(encoded).is_ok(),
        "{}: full payload was rejected",
        label
    );
}

fn assert_trailing_rejected<T: fmt::Debug>(
    label: &str,
    encoded: &[u8],
    parse: fn(&[u8]) -> Result<T, AbiError>,
) {
    let mut v = encoded.to_vec();
    v.push(0);
    assert!(parse(&v).is_err(), "{}: trailing byte was accepted", label);
}

// ---- digest ----------------------------------------------------------------

#[test]
fn digest64_known_vectors() {
    assert_eq!(digest64(b""), 0xcbf2_9ce4_8422_2325);
    assert_eq!(digest64(b"hello"), 0xa430_d846_80aa_bd0b);
    assert_eq!(digest64(b"a"), 0xaf63_dc4c_8601_ec8c);
    assert_eq!(digest64(b"foobar"), 0x8594_4171_f739_67e8);
    assert_eq!(hex64(0xa430_d846_80aa_bd0b), "a430d84680aabd0b");
    assert_eq!(hex64(0), "0000000000000000");
    assert_eq!(hex64(u64::MAX), "ffffffffffffffff");
    // FNV-1a is order sensitive and byte-oriented.
    assert_ne!(digest64(b"ab"), digest64(b"ba"));
    assert_eq!(digest64(b"hello").to_le_bytes().len(), 8);
}

// ---- frames ----------------------------------------------------------------

#[test]
fn frame_encode_exact_layout() {
    let f = Frame {
        kind: 0x0201,
        flags: 0x0403,
        req_id: 0x0807_0605_0403_0201,
        payload: vec![0xAA, 0xBB],
    };
    let expected: Vec<u8> = vec![
        0x01, 0x02, // kind = 0x0201 LE
        0x03, 0x04, // flags = 0x0403 LE
        0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, // req_id
        0x02, 0x00, 0x00, 0x00, // payload_len = 2
        0xAA, 0xBB,
    ];
    let bytes = f.encode();
    assert_eq!(bytes, expected);
    assert_eq!(encode_frame(&f), expected);
    assert_eq!(bytes.len(), FRAME_HEADER_LEN + 2);

    let (decoded, used) = Frame::decode(&bytes).unwrap();
    assert_eq!(decoded, f);
    assert_eq!(used, bytes.len());
    assert_eq!(decode_frame(&bytes).unwrap(), f);

    // Frame::decode only consumes the head frame; decode_frame rejects trailing bytes.
    let mut with_tail = bytes.clone();
    with_tail.extend_from_slice(&[9, 9, 9]);
    let (decoded, used) = Frame::decode(&with_tail).unwrap();
    assert_eq!(decoded, f);
    assert_eq!(used, bytes.len());
    assert!(decode_frame(&with_tail).is_err());

    // Frame::new sets flags to zero.
    let n = Frame::new(input::TICK, 5, vec![1, 2, 3]);
    assert_eq!(n.flags, 0);
    assert_eq!(decode_frame(&n.encode()).unwrap(), n);
}

#[test]
fn frame_empty_and_large_payload() {
    let empty = Frame::new(effect::TTY_SIZE, 0, Vec::new());
    let bytes = empty.encode();
    assert_eq!(bytes.len(), FRAME_HEADER_LEN);
    assert_eq!(&bytes[12..16], &[0, 0, 0, 0]);
    assert_eq!(decode_frame(&bytes).unwrap(), empty);

    let payload: Vec<u8> = (0..=255u8).cycle().take(4096).collect();
    let big = Frame {
        kind: effect::STREAM_OUT,
        flags: 0xFFFF,
        req_id: u64::MAX,
        payload,
    };
    let bytes = big.encode();
    assert_eq!(&bytes[12..16], &(4096u32).to_le_bytes());
    assert_eq!(decode_frame(&bytes).unwrap(), big);
}

#[test]
fn frame_decode_truncations_and_errors() {
    let f = Frame::new(input::BOOT, 0x1122_3344_5566_7788, vec![7; 5]);
    let bytes = f.encode();

    // Truncated at every prefix.
    for n in 0..bytes.len() {
        let res = Frame::decode(&bytes[..n]);
        assert!(res.is_err(), "prefix {} bytes accepted", n);
        assert!(decode_frame(&bytes[..n]).is_err());
    }
    assert!(Frame::decode(&[]).is_err());

    // payload_len claims 1 byte more than available.
    let mut bad = bytes.clone();
    let inflated = (5u32 + 1).to_le_bytes();
    bad[12..16].copy_from_slice(&inflated);
    let err = Frame::decode(&bad).unwrap_err();
    assert!(
        err.message.contains("payload_len"),
        "unexpected message: {}",
        err.message
    );

    // payload_len = u32::MAX must be rejected, not overflow or allocate.
    let mut huge = bytes.clone();
    huge[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Frame::decode(&huge).is_err());
    assert!(Frame::decode(&huge[..FRAME_HEADER_LEN]).is_err());

    // Exact fit works when payload_len equals remaining bytes.
    let mut exact = bytes.clone();
    exact[12..16].copy_from_slice(&(bytes.len() as u32 - 16).to_le_bytes());
    assert_eq!(decode_frame(&exact).unwrap(), f);
}

// ---- effects_stream --------------------------------------------------------

#[test]
fn effects_stream_empty_is_four_zero_bytes() {
    let encoded = encode_effects(&[]);
    assert_eq!(encoded, vec![0, 0, 0, 0]);
    assert_eq!(encoded.len(), 4);
    assert!(decode_effects(&encoded).unwrap().is_empty());
}

#[test]
fn effects_stream_roundtrip_and_layout() {
    let frames = vec![
        Frame::new(effect::LOG, 0, payload_log(2, "hi")),
        Frame {
            kind: effect::FS_READ,
            flags: 1,
            req_id: 42,
            payload: payload_fs_read("a", 0, 9),
        },
        Frame::new(effect::TTY_SIZE, 0, Vec::new()),
    ];
    let encoded = encode_effects(&frames);
    assert_eq!(&encoded[..4], &(3u32).to_le_bytes());
    let mut expected = (frames.len() as u32).to_le_bytes().to_vec();
    for f in &frames {
        expected.extend_from_slice(&f.encode());
    }
    assert_eq!(encoded, expected);
    assert_eq!(decode_effects(&encoded).unwrap(), frames);
}

#[test]
fn effects_stream_count_mismatch_and_trailing() {
    let a = Frame::new(effect::LOG, 0, payload_log(1, "a"));
    let b = Frame::new(effect::LOG, 0, payload_log(1, "b"));
    let two = encode_effects(&[a.clone(), b.clone()]);

    // Declared count smaller than actual frames -> trailing bytes.
    let mut under = two.clone();
    under[0..4].copy_from_slice(&1u32.to_le_bytes());
    let err = decode_effects(&under).unwrap_err();
    assert!(
        err.message.contains("trailing"),
        "unexpected: {}",
        err.message
    );

    // Declared count zero with frames present -> trailing bytes.
    let mut zero = two.clone();
    zero[0..4].copy_from_slice(&0u32.to_le_bytes());
    assert!(decode_effects(&zero).is_err());

    // Declared count larger than actual frames.
    let mut over = two.clone();
    over[0..4].copy_from_slice(&3u32.to_le_bytes());
    let err = decode_effects(&over).unwrap_err();
    assert!(
        err.message.contains("count mismatch"),
        "unexpected: {}",
        err.message
    );

    // Huge count on an empty body.
    let mut huge = 0xFFFF_FFFFu32.to_le_bytes().to_vec();
    assert!(decode_effects(&huge).is_err());
    huge.extend_from_slice(&(0u32).to_le_bytes());
    assert!(decode_effects(&huge).is_err());

    // Extra byte after a complete stream.
    let mut trailing = encode_effects(&[a]);
    trailing.push(0);
    assert!(decode_effects(&trailing).is_err());

    // Short count prefix.
    assert!(decode_effects(&[]).is_err());
    assert!(decode_effects(&[0, 0, 0]).is_err());

    // Truncated at every prefix of a non-trivial stream.
    for n in 0..two.len() {
        assert!(decode_effects(&two[..n]).is_err(), "prefix {} accepted", n);
    }
}

// ---- payload helpers -------------------------------------------------------

#[test]
fn payload_boot_roundtrip_and_layout() {
    let cases = [
        (0u16, 0u16, 0u64, 0u64, 0u32),
        (ABI_MAJOR, ABI_MINOR, profile::CORE, 1, 1),
        (u16::MAX, u16::MAX, u64::MAX, u64::MAX, u32::MAX),
        (
            ABI_MAJOR,
            ABI_MINOR,
            profile::CORE | profile::MODERN_HOST,
            16 * 1024 * 1024,
            16000,
        ),
    ];
    for (a, b, c, d, e) in cases {
        let p = payload_boot(a, b, c, d, e);
        assert_eq!(p.len(), 24);
        assert_eq!(p.len(), BOOT_PAYLOAD_LEN);
        assert_eq!(parse_boot(&p).unwrap(), (a, b, c, d, e));
        assert_prefixes_rejected("boot", &p, parse_boot);
        assert_trailing_rejected("boot", &p, parse_boot);
    }

    let p = payload_boot(
        0x0102,
        0x0304,
        0x0807_0605_0403_0201,
        0x1817_1615_1413_1211,
        0x2423_2221,
    );
    let mut expected = Vec::new();
    expected.extend_from_slice(&[0x02, 0x01]);
    expected.extend_from_slice(&[0x04, 0x03]);
    expected.extend_from_slice(&[0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08]);
    expected.extend_from_slice(&[0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18]);
    expected.extend_from_slice(&[0x21, 0x22, 0x23, 0x24]);
    assert_eq!(p, expected);
}

#[test]
fn payload_tick_roundtrip_and_errors() {
    for (dt, now) in [(0u32, 0u64), (1, 1), (u32::MAX, u64::MAX), (16, 123456789)] {
        let p = payload_tick(dt, now);
        assert_eq!(p.len(), 12);
        assert_eq!(p.len(), TICK_PAYLOAD_LEN);
        assert_eq!(parse_tick(&p).unwrap(), (dt, now));
        assert_prefixes_rejected("tick", &p, parse_tick);
        assert_trailing_rejected("tick", &p, parse_tick);
    }
    let p = payload_tick(0x4433_2211, 0x0102_0304_0506_0708);
    assert_eq!(&p[..4], &[0x11, 0x22, 0x33, 0x44]);
    assert_eq!(&p[4..12], &[0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01]);
}

#[test]
fn payload_key_roundtrip_and_errors() {
    for (code, mods) in [
        (0u32, 0u32),
        (b'a' as u32, 0),
        (key::ESC, 0),
        (key::PGDN, 0xFFFF_FFFF),
        (0x10FFFF, u32::MAX),
    ] {
        let p = payload_key(code, mods);
        assert_eq!(p.len(), 8);
        assert_eq!(p.len(), KEY_PAYLOAD_LEN);
        assert_eq!(parse_key(&p).unwrap(), (code, mods));
        assert_prefixes_rejected("key", &p, parse_key);
        assert_trailing_rejected("key", &p, parse_key);
    }
    let p = payload_key(0x4433_2211, 0x8877_6655);
    assert_eq!(p, vec![0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88]);
    assert_eq!(key::ESC, 0x11_0000);
    assert_eq!(key::PGDN, 0x11_000C);
}

#[test]
fn payload_io_ok_is_identity() {
    assert_eq!(payload_io_ok(&[]), Vec::<u8>::new());
    assert_eq!(payload_io_ok(&[1, 2, 3]), vec![1, 2, 3]);
    assert!(parse_io_err(&payload_io_ok(&[1, 2])).is_err());
}

#[test]
fn payload_io_err_roundtrip_and_errors() {
    for code in 1..=7u32 {
        for msg in ["", "timeout", "é😀\n"] {
            let p = payload_io_err(code, msg);
            assert_eq!(&p[..4], &code.to_le_bytes());
            assert_eq!(p.len(), 4 + msg.len());
            assert_eq!(parse_io_err(&p).unwrap(), (code, msg.to_string()));
        }
    }
    assert_eq!(
        payload_io_err(io_err::CANCELLED, "x"),
        vec![2, 0, 0, 0, b'x']
    );
    for n in 0..4 {
        assert!(parse_io_err(&[1, 0, 0, 0][..n]).is_err());
    }
    assert!(parse_io_err(&[]).is_err());
    assert!(parse_io_err(&payload_io_err(0, "x")).is_err());
    assert!(parse_io_err(&payload_io_err(8, "x")).is_err());
    // Invalid UTF-8 in the message.
    assert!(parse_io_err(&[1, 0, 0, 0, 0xFF]).is_err());
    // A code-only payload is a valid empty message.
    assert_eq!(parse_io_err(&[1, 0, 0, 0]).unwrap(), (1, String::new()));
}

#[test]
fn payload_budget_pressure_roundtrip_and_errors() {
    for (level, free) in [(1u8, 0u64), (2, 1), (3, u64::MAX), (1, 1024 * 1024)] {
        let p = payload_budget_pressure(level, free);
        assert_eq!(p.len(), 9);
        assert_eq!(p.len(), BUDGET_PRESSURE_PAYLOAD_LEN);
        assert_eq!(p[0], level);
        assert_eq!(parse_budget_pressure(&p).unwrap(), (level, free));
        assert_prefixes_rejected("budget_pressure", &p, parse_budget_pressure);
        assert_trailing_rejected("budget_pressure", &p, parse_budget_pressure);
    }
    assert!(parse_budget_pressure(&payload_budget_pressure(0, 0)).is_err());
    assert!(parse_budget_pressure(&payload_budget_pressure(4, 0)).is_err());
}

#[test]
fn payload_lifecycle_roundtrip_and_errors() {
    for event in 1..=5u32 {
        let p = payload_lifecycle(event);
        assert_eq!(p.len(), 4);
        assert_eq!(parse_lifecycle(&p).unwrap(), event);
        assert_prefixes_rejected("lifecycle", &p, parse_lifecycle);
        assert_trailing_rejected("lifecycle", &p, parse_lifecycle);
    }
    assert!(parse_lifecycle(&payload_lifecycle(0)).is_err());
    assert!(parse_lifecycle(&payload_lifecycle(6)).is_err());
    assert!(parse_lifecycle(&payload_lifecycle(u32::MAX)).is_err());
}

#[test]
fn payload_log_roundtrip_and_errors() {
    for (level, msg) in [(0u8, ""), (1, "hello"), (255, "é😀\n\t")] {
        let p = payload_log(level, msg);
        assert_eq!(p[0], level);
        assert_eq!(p.len(), 1 + msg.len());
        assert_eq!(parse_log(&p).unwrap(), (level, msg.to_string()));
    }
    for n in 0..1 {
        assert!(parse_log(&[1, b'x'][..n]).is_err());
    }
    assert!(parse_log(&[]).is_err());
    assert!(parse_log(&[1, 0xFF]).is_err());
    assert_eq!(parse_log(&[7]).unwrap(), (7, String::new()));
}

#[test]
fn payload_fs_read_roundtrip_and_errors() {
    let cases = [
        ("", 0u64, 0u32),
        ("a", 1, 2),
        ("dir/sub/file.txt", u64::MAX, u32::MAX),
        ("é/😀", 42, 4096),
    ];
    for (path, offset, len) in cases {
        let p = payload_fs_read(path, offset, len);
        assert_eq!(&p[..2], &(path.len() as u16).to_le_bytes());
        assert_eq!(p.len(), 2 + path.len() + 12);
        assert_eq!(parse_fs_read(&p).unwrap(), (path.to_string(), offset, len));
        assert_prefixes_rejected("fs_read", &p, parse_fs_read);
        assert_trailing_rejected("fs_read", &p, parse_fs_read);
        assert!(parse_fs_read(&p[..p.len() - 1]).is_err());
    }
    let p = payload_fs_read("ab", 0x0102_0304_0506_0708, 0x1122_3344);
    let mut expected = vec![2, 0, b'a', b'b'];
    expected.extend_from_slice(&[0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01]);
    expected.extend_from_slice(&[0x44, 0x33, 0x22, 0x11]);
    assert_eq!(p, expected);

    // Invalid UTF-8 path.
    let mut bad = vec![1, 0, 0xFF];
    bad.extend_from_slice(&[0u8; 12]);
    assert!(parse_fs_read(&bad).is_err());
    // path_len larger than payload.
    assert!(parse_fs_read(&[9, 0, b'a']).is_err());
    // path_len shorter than payload (trailing bytes).
    let mut long = payload_fs_read("ab", 0, 0);
    long.push(0);
    assert!(parse_fs_read(&long).is_err());
}

#[test]
fn payload_fs_write_roundtrip_and_errors() {
    for (path, offset, data) in [
        ("", 0u64, vec![]),
        ("a/b", 1, vec![1u8, 2, 3]),
        ("é/😀", u64::MAX, vec![0xFF; 64]),
    ] {
        let p = payload_fs_write(path, offset, &data);
        assert_eq!(&p[..2], &(path.len() as u16).to_le_bytes());
        assert_eq!(p.len(), 2 + path.len() + 8 + data.len());
        assert_eq!(
            parse_fs_write(&p).unwrap(),
            (path.to_string(), offset, data.clone())
        );
        let mut v = p.clone();
        v.push(0xEE);
        let (_, _, d) = parse_fs_write(&v).unwrap();
        assert_eq!(d.len(), data.len() + 1);
    }
    let p = payload_fs_write("p", 0x0807_0605_0403_0201, &[0xAA]);
    assert_eq!(p.len(), 2 + 1 + 8 + 1);

    // Truncated header, truncated path, truncated offset (11 bytes is the
    // smallest complete payload, holding empty data).
    for n in 0..11 {
        assert!(parse_fs_write(&p[..n]).is_err(), "prefix {} accepted", n);
    }
    assert!(parse_fs_write(&[]).is_err());
    assert_eq!(
        parse_fs_write(&p[..11]).unwrap(),
        ("p".to_string(), 0x0807_0605_0403_0201, vec![])
    );
    assert_eq!(
        parse_fs_write(&p).unwrap(),
        ("p".to_string(), 0x0807_0605_0403_0201, vec![0xAA])
    );
    // Invalid UTF-8 path.
    let mut bad = vec![1, 0, 0xFF];
    bad.extend_from_slice(&[0u8; 8]);
    assert!(parse_fs_write(&bad).is_err());
}

#[test]
fn payload_fs_stat_roundtrip_and_errors() {
    for path in ["", "a", "dist/kilo.wasm", "é/😀"] {
        let p = payload_fs_stat(path);
        assert_eq!(p.len(), 2 + path.len());
        assert_eq!(parse_fs_stat(&p).unwrap(), path);
        assert_prefixes_rejected("fs_stat", &p, parse_fs_stat);
        assert_trailing_rejected("fs_stat", &p, parse_fs_stat);
    }
    let p = payload_fs_stat("x");
    assert_eq!(p, vec![1, 0, b'x']);
    let mut bad = vec![1, 0, 0xFF];
    assert!(parse_fs_stat(&bad).is_err());
    bad.push(b'y');
    assert!(parse_fs_stat(&bad).is_err());
    assert!(parse_fs_stat(&[2, 0, b'a']).is_err());
}

#[test]
fn payload_fs_stat_reply_roundtrip_and_errors() {
    for (size, kind) in [(0u64, 1u8), (1, 2), (u64::MAX, 1), (1234567890123, 2)] {
        let p = payload_fs_stat_reply(size, kind);
        assert_eq!(p.len(), 9);
        assert_eq!(p.len(), FS_STAT_REPLY_PAYLOAD_LEN);
        assert_eq!(p[8], kind);
        assert_eq!(parse_fs_stat_reply(&p).unwrap(), (size, kind));
        assert_prefixes_rejected("fs_stat_reply", &p, parse_fs_stat_reply);
        assert_trailing_rejected("fs_stat_reply", &p, parse_fs_stat_reply);
    }
    assert_eq!(
        payload_fs_stat_reply(0x0102_0304_0506_0708, 1),
        vec![0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, 1]
    );
    assert!(parse_fs_stat_reply(&payload_fs_stat_reply(0, 0)).is_err());
    assert!(parse_fs_stat_reply(&payload_fs_stat_reply(0, 3)).is_err());
}

#[test]
fn payload_cancel_exit_tty_roundtrip_and_errors() {
    for target in [0u64, 1, u64::MAX, 0x1122_3344_5566_7788] {
        let p = payload_cancel(target);
        assert_eq!(p.len(), 8);
        assert_eq!(parse_cancel(&p).unwrap(), target);
        assert_prefixes_rejected("cancel", &p, parse_cancel);
        assert_trailing_rejected("cancel", &p, parse_cancel);
    }
    for code in [0i32, 1, -1, i32::MIN, i32::MAX] {
        let p = payload_exit(code);
        assert_eq!(p.len(), 4);
        assert_eq!(p, code.to_le_bytes().to_vec());
        assert_eq!(parse_exit(&p).unwrap(), code);
        assert_prefixes_rejected("exit", &p, parse_exit);
        assert_trailing_rejected("exit", &p, parse_exit);
    }
    assert_eq!(payload_exit(-1), vec![0xFF, 0xFF, 0xFF, 0xFF]);
    for (cols, rows) in [(0u16, 0u16), (80, 24), (u16::MAX, u16::MAX)] {
        let p = payload_tty_size_reply(cols, rows);
        assert_eq!(p.len(), 4);
        assert_eq!(&p[..2], &cols.to_le_bytes());
        assert_eq!(&p[2..], &rows.to_le_bytes());
        assert_eq!(parse_tty_size_reply(&p).unwrap(), (cols, rows));
        assert_prefixes_rejected("tty_size_reply", &p, parse_tty_size_reply);
        assert_trailing_rejected("tty_size_reply", &p, parse_tty_size_reply);
    }
}

#[test]
fn payload_stream_roundtrip_and_errors() {
    for (fd, data) in [(1u8, vec![]), (2, vec![1u8, 2, 3]), (1, vec![b'h', b'i'])] {
        let p = payload_stream_out(fd, &data);
        assert_eq!(p[0], fd);
        assert_eq!(p.len(), 1 + data.len());
        assert_eq!(parse_stream_out(&p).unwrap(), (fd, data.clone()));
        let mut more = p.clone();
        more.push(0x42);
        let (fd2, data2) = parse_stream_out(&more).unwrap();
        assert_eq!(fd2, fd);
        assert_eq!(data2.len(), data.len() + 1);
    }
    assert!(parse_stream_out(&[]).is_err());
    assert!(parse_stream_out(&payload_stream_out(0, b"x")).is_err());
    assert!(parse_stream_out(&payload_stream_out(3, b"x")).is_err());
    assert_eq!(parse_stream_out(&[2]).unwrap(), (2, vec![]));

    for (fd, max_len) in [(0u8, 0u32), (1, 1), (255, u32::MAX)] {
        let p = payload_stream_in(fd, max_len);
        assert_eq!(p.len(), 5);
        assert_eq!(p.len(), STREAM_IN_PAYLOAD_LEN);
        assert_eq!(p[0], fd);
        assert_eq!(parse_stream_in(&p).unwrap(), (fd, max_len));
        assert_prefixes_rejected("stream_in", &p, parse_stream_in);
        assert_trailing_rejected("stream_in", &p, parse_stream_in);
    }
}

// ---- manifest --------------------------------------------------------------

const SAMPLE_MANIFEST: &str = r#"{
  "name": "kilo",
  "version": "0.1.0",
  "abi": "1.0",
  "personality": "posix",
  "entry": "dist/kilo.wasm",
  "profiles": ["core"],
  "optional_profiles": [],
  "allow_paths": ["."],
  "allow_net": [],
  "budget": { "mem_bytes": 16777216, "step_us": 16000 }
}"#;

#[test]
fn manifest_parses_spec_sample() {
    let m = Manifest::parse_json(SAMPLE_MANIFEST).unwrap();
    assert_eq!(m.name, "kilo");
    assert_eq!(m.version, "0.1.0");
    assert_eq!(m.abi_major, 1);
    assert_eq!(m.abi_minor, 0);
    assert_eq!(m.abi_string(), "1.0");
    assert_eq!(m.personality, Personality::Posix);
    assert_eq!(m.entry, "dist/kilo.wasm");
    assert_eq!(m.profiles, vec!["core".to_string()]);
    assert!(m.optional_profiles.is_empty());
    assert_eq!(m.allow_paths, vec![".".to_string()]);
    assert!(m.allow_net.is_empty());
    assert_eq!(m.budget_mem_bytes, 16_777_216);
    assert_eq!(m.budget_step_us, 16000);
    m.validate().unwrap();
}

#[test]
fn manifest_to_json_roundtrip() {
    let m = Manifest::parse_json(SAMPLE_MANIFEST).unwrap();
    let text = m.to_json();
    assert_eq!(Manifest::parse_json(&text).unwrap(), m);
    assert!(text.contains("\"abi\": \"1.0\""));

    let step = Manifest {
        name: "ki\"lo\\é😀".to_string(),
        version: "2.3.4".to_string(),
        abi_major: 1,
        abi_minor: 0,
        personality: Personality::Step,
        entry: "dist/app.wasm".to_string(),
        profiles: vec!["core".to_string(), "gfx2d".to_string()],
        optional_profiles: vec!["audio".to_string()],
        allow_paths: vec![".".to_string(), "saves/data".to_string()],
        allow_net: vec!["example.com:443".to_string()],
        budget_mem_bytes: 1_048_576,
        budget_step_us: 1,
    };
    step.validate().unwrap();
    let text = step.to_json();
    let back = Manifest::parse_json(&text).unwrap();
    assert_eq!(back, step);
    assert_eq!(back.personality, Personality::Step);

    // Optional fields may be omitted; they default to empty.
    let minimal = r#"{
      "name": "n", "version": "1", "abi": "1.0", "personality": "step",
      "entry": "app.wasm", "profiles": ["core"],
      "budget": { "mem_bytes": 1, "step_us": 1 }
    }"#;
    let m = Manifest::parse_json(minimal).unwrap();
    assert!(m.optional_profiles.is_empty());
    assert!(m.allow_paths.is_empty());
    assert!(m.allow_net.is_empty());
}

#[test]
fn manifest_rejects_unknown_fields_and_bad_shapes() {
    let sample = SAMPLE_MANIFEST;
    let cases: Vec<(&str, String)> = vec![
        (
            "top-level unknown field",
            sample.replace(
                "\"name\": \"kilo\",",
                "\"name\": \"kilo\", \"debug\": true,",
            ),
        ),
        (
            "budget unknown field",
            sample.replace("\"step_us\": 16000", "\"step_us\": 16000, \"cap\": 1"),
        ),
        ("missing name", sample.replace("\"name\": \"kilo\",", "")),
        (
            "missing version",
            sample.replace("\"version\": \"0.1.0\",", ""),
        ),
        ("missing abi", sample.replace("\"abi\": \"1.0\",", "")),
        (
            "missing personality",
            sample.replace("\"personality\": \"posix\",", ""),
        ),
        (
            "missing entry",
            sample.replace("\"entry\": \"dist/kilo.wasm\",", ""),
        ),
        (
            "missing profiles",
            sample.replace("\"profiles\": [\"core\"],", ""),
        ),
        (
            "missing budget",
            sample.replace(
                "\"budget\": { \"mem_bytes\": 16777216, \"step_us\": 16000 }",
                "",
            ),
        ),
        (
            "missing mem_bytes",
            sample.replace("\"mem_bytes\": 16777216, ", ""),
        ),
        (
            "missing step_us",
            sample.replace(", \"step_us\": 16000", ""),
        ),
        (
            "budget not object",
            sample.replace("{ \"mem_bytes\": 16777216, \"step_us\": 16000 }", "[]"),
        ),
        (
            "budget null",
            sample.replace("{ \"mem_bytes\": 16777216, \"step_us\": 16000 }", "null"),
        ),
        ("budget zero mem", sample.replace("16777216", "0")),
        ("budget zero step", sample.replace("16000", "0")),
        ("budget negative mem", sample.replace("16777216", "-1")),
        ("budget negative step", sample.replace("16000", "-5")),
        ("budget float", sample.replace("16777216", "16777216.0")),
        ("budget string", sample.replace("16777216", "\"16777216\"")),
        ("budget step too big", sample.replace("16000", "4294967296")),
        ("empty profiles", sample.replace("[\"core\"]", "[]")),
        (
            "profiles not array",
            sample.replace("[\"core\"]", "\"core\""),
        ),
        (
            "profiles non-string entry",
            sample.replace("[\"core\"]", "[1]"),
        ),
        ("unknown profile", sample.replace("[\"core\"]", "[\"gfx\"]")),
        (
            "duplicate profile",
            sample.replace("[\"core\"]", "[\"core\", \"core\"]"),
        ),
        (
            "overlap optional profile",
            sample.replace("[]", "[\"core\"]"),
        ),
        (
            "unknown optional profile",
            sample.replace(
                "\"optional_profiles\": [],",
                "\"optional_profiles\": [\"mystery\"],",
            ),
        ),
        (
            "duplicate optional profile",
            sample.replace(
                "\"optional_profiles\": [],",
                "\"optional_profiles\": [\"audio\", \"audio\"],",
            ),
        ),
        (
            "unknown personality",
            sample.replace("\"posix\"", "\"wasm\""),
        ),
        ("personality case", sample.replace("\"posix\"", "\"Posix\"")),
        ("personality not string", sample.replace("\"posix\"", "1")),
        (
            "absolute allow path",
            sample.replace("[\".\"]", "[\"/etc\"]"),
        ),
        ("dotdot allow path", sample.replace("[\".\"]", "[\"..\"]")),
        (
            "embedded dotdot allow path",
            sample.replace("[\".\"]", "[\"a/../b\"]"),
        ),
        (
            "deep dotdot allow path",
            sample.replace("[\".\"]", "[\"a/b/../../c\"]"),
        ),
        ("empty allow path", sample.replace("[\".\"]", "[\"\"]")),
        (
            "windows allow path",
            sample.replace("[\".\"]", "[\"C:/x\"]"),
        ),
        (
            "backslash allow path",
            sample.replace("[\".\"]", "[\"a\\\\b\"]"),
        ),
        ("allow_paths not array", sample.replace("[\".\"]", "\".\"")),
        (
            "duplicate allow path",
            sample.replace("[\".\"]", "[\".\", \".\"]"),
        ),
        (
            "absolute entry",
            sample.replace("\"dist/kilo.wasm\"", "\"/dist/kilo.wasm\""),
        ),
        (
            "dotdot entry",
            sample.replace("\"dist/kilo.wasm\"", "\"../kilo.wasm\""),
        ),
        (
            "embedded dotdot entry",
            sample.replace("\"dist/kilo.wasm\"", "\"dist/../kilo.wasm\""),
        ),
        ("empty entry", sample.replace("\"dist/kilo.wasm\"", "\"\"")),
        ("empty name", sample.replace("\"kilo\"", "\"\"")),
        ("blank name", sample.replace("\"kilo\"", "\"   \"")),
        ("name not string", sample.replace("\"kilo\"", "42")),
        ("empty version", sample.replace("\"0.1.0\"", "\"\"")),
        (
            "entry not string",
            sample.replace("\"dist/kilo.wasm\"", "[]"),
        ),
        ("top-level array", "[1, 2]".to_string()),
        ("top-level string", "\"manifest\"".to_string()),
        ("empty document", "".to_string()),
    ];
    for (label, text) in cases {
        assert!(
            Manifest::parse_json(&text).is_err(),
            "manifest case {:?} was accepted:\n{}",
            label,
            text
        );
    }
}

#[test]
fn manifest_rejects_bad_abi_strings() {
    let bad = [
        "1",
        "",
        "1.",
        ".0",
        "1.0.0",
        "1.x",
        "x.0",
        "2.0",
        "0.10",
        "1.1",
        "01.0",
        "1.00",
        "-1.0",
        "+1.0",
        " 1.0",
        "1.0 ",
        "1,0",
        "1..0",
        "4294967296.0",
        "1.-0",
        "v1.0",
    ];
    for abi in bad {
        let text = SAMPLE_MANIFEST.replace("\"abi\": \"1.0\"", &format!("\"abi\": {:?}", abi));
        assert!(
            Manifest::parse_json(&text).is_err(),
            "abi string {:?} was accepted",
            abi
        );
    }
    let non_string = SAMPLE_MANIFEST.replace("\"abi\": \"1.0\"", "\"abi\": 10");
    assert!(Manifest::parse_json(&non_string).is_err());
}

#[test]
fn manifest_allow_net_and_paths_validation() {
    let base = |allow_paths: &str, allow_net: &str| -> String {
        SAMPLE_MANIFEST.replace("[\".\"]", allow_paths).replace(
            "\"allow_net\": []",
            &format!("\"allow_net\": {}", allow_net),
        )
    };

    // Valid variants.
    assert!(Manifest::parse_json(&base(
        "[\"dist\", \"saves/data\", \"a/./b\", \"..x\"]",
        "[]"
    ))
    .is_ok());
    assert!(Manifest::parse_json(&base(
        "[\".\"]",
        "[\"example.com:443\", \"127.0.0.1:8080\"]"
    ))
    .is_ok());

    // Invalid allow_net entries.
    for net in [
        "[\"example.com\"]",
        "[\"example.com:0\"]",
        "[\":80\"]",
        "[\"a b:80\"]",
        "[\"example.com:http\"]",
        "[\"example.com:65536\"]",
        "[\"example.com:80\", \"example.com:80\"]",
        "[\"host/path:80\"]",
        "[80]",
        "\"example.com:80\"",
    ] {
        assert!(
            Manifest::parse_json(&base("[\".\"]", net)).is_err(),
            "allow_net {} was accepted",
            net
        );
    }
}

#[test]
fn manifest_validate_directly() {
    let good = Manifest::parse_json(SAMPLE_MANIFEST).unwrap();
    let mut m = good.clone();
    m.profiles.clear();
    assert!(m.validate().is_err());

    let mut m = good.clone();
    m.abi_major = 2;
    assert!(m.validate().is_err());

    let mut m = good.clone();
    m.abi_minor = 1;
    assert!(m.validate().is_err());

    let mut m = good.clone();
    m.entry = "/abs".to_string();
    assert!(m.validate().is_err());

    let mut m = good.clone();
    m.allow_paths = vec!["../x".to_string()];
    assert!(m.validate().is_err());

    let mut m = good.clone();
    m.budget_mem_bytes = 0;
    assert!(m.validate().is_err());

    let mut m = good;
    m.budget_step_us = 0;
    assert!(m.validate().is_err());
}

// ---- JSON parser -----------------------------------------------------------

#[test]
fn json_parse_valid_values() {
    assert_eq!(json_parse("null").unwrap(), Json::Null);
    assert_eq!(json_parse(" true ").unwrap(), Json::Bool(true));
    assert_eq!(json_parse("false").unwrap(), Json::Bool(false));
    assert_eq!(json_parse("0").unwrap(), Json::Int(0));
    assert_eq!(json_parse("-0").unwrap(), Json::Int(0));
    assert_eq!(json_parse("42").unwrap(), Json::Int(42));
    assert_eq!(json_parse("-42").unwrap(), Json::Int(-42));
    assert_eq!(
        json_parse("9223372036854775807").unwrap(),
        Json::Int(i64::MAX)
    );
    assert_eq!(
        json_parse("-9223372036854775808").unwrap(),
        Json::Int(i64::MIN)
    );
    assert_eq!(
        json_parse(&format!(
            "\t\r\n [ 1 , -2 , \"x\" , true , false , null , {{}} , [] ]\n"
        ))
        .unwrap(),
        Json::Arr(vec![
            Json::Int(1),
            Json::Int(-2),
            Json::Str("x".into()),
            Json::Bool(true),
            Json::Bool(false),
            Json::Null,
            Json::Obj(vec![]),
            Json::Arr(vec![]),
        ])
    );

    // Object insertion order is preserved and get() finds keys.
    let obj = json_parse(r#"{"b": 1, "a": {"k": [true, null]}}"#).unwrap();
    assert_eq!(
        obj,
        Json::Obj(vec![
            ("b".into(), Json::Int(1)),
            (
                "a".into(),
                Json::Obj(vec![(
                    "k".into(),
                    Json::Arr(vec![Json::Bool(true), Json::Null])
                )])
            ),
        ])
    );
    assert_eq!(obj.get("b"), Some(&Json::Int(1)));
    assert_eq!(obj.get("missing"), None);
    assert_eq!(Json::Int(1).get("b"), None);
    if let Json::Obj(items) = &obj {
        assert_eq!(items[0].0, "b");
        assert_eq!(items[1].0, "a");
    } else {
        panic!("expected object");
    }
}

#[test]
fn json_string_escapes_and_unicode() {
    assert_eq!(json_parse(r#""""#).unwrap(), Json::Str(String::new()));
    assert_eq!(json_parse(r#""hello""#).unwrap(), Json::Str("hello".into()));
    assert_eq!(
        json_parse(r#""\"\\\/\n\r\t""#).unwrap(),
        Json::Str("\"\\/\n\r\t".into())
    );
    assert_eq!(json_parse(r#""\u0041""#).unwrap(), Json::Str("A".into()));
    assert_eq!(json_parse(r#""\u00e9""#).unwrap(), Json::Str("é".into()));
    assert_eq!(json_parse(r#""\u20AC""#).unwrap(), Json::Str("€".into()));
    // Surrogate pair -> 4-byte UTF-8 (U+1F600).
    let s = json_parse(r#""\uD83D\uDE00""#).unwrap();
    assert_eq!(s, Json::Str("😀".into()));
    if let Json::Str(st) = &s {
        assert_eq!(st.as_bytes(), &[0xF0, 0x9F, 0x98, 0x80]);
        assert_eq!(st.chars().count(), 1);
    } else {
        panic!("expected string");
    }
    assert_eq!(
        json_parse(r#""a\uD83D\uDE00b""#).unwrap(),
        Json::Str("a😀b".into())
    );
    assert_eq!(
        json_parse(r#""\u0000""#).unwrap(),
        Json::Str("\u{0}".into())
    );
    // Raw non-ASCII UTF-8 passes through.
    assert_eq!(json_parse("\"é😀ж\"").unwrap(), Json::Str("é😀ж".into()));
}

#[test]
fn json_parse_syntax_errors() {
    let bad = [
        "",
        "   ",
        "\n",
        "{",
        "[",
        "]",
        "}",
        "\"",
        "\"abc",
        "\"abc\\",
        "{\"a\":1",
        "[1,2",
        "\"\\x\"",
        "\"\\b\"",
        "\"\\f\"",
        "\"\\v\"",
        "\"\\u\"",
        "\"\\u12\"",
        "\"\\uZZZZ\"",
        "\"\\u12G4\"",
        "\"\\uD800\"",
        "\"\\uDC00\"",
        "\"\\uD800\\u0041\"",
        "\"\\uD800x\"",
        "\"\\uD800\\uD800\"",
        "\"a\nb\"",
        "\"a\tb\"",
        "\"a\u{1}b\"",
        "1.0",
        "1.5",
        "0.1",
        "1.",
        ".5",
        "1e3",
        "1E3",
        "-1.5",
        "+1",
        "01",
        "-01",
        "--1",
        "-",
        "-a",
        "1+2",
        "0x10",
        "NaN",
        "Infinity",
        "9223372036854775808",
        "-9223372036854775809",
        "True",
        "TRUE",
        "False",
        "Null",
        "nul",
        "tru",
        "fals",
        "truex",
        "nullish",
        "{\"a\":1,}",
        "[1,]",
        "[,]",
        "[,1]",
        "{,}",
        "{\"a\" 1}",
        "{\"a\":1 \"b\":2}",
        "[1 2]",
        "{1:2}",
        "{'a':1}",
        "{\"a\":}",
        "{\"a\":1,,\"b\":2}",
        "[1,,2]",
        "{} {}",
        "[1]]",
        "{\"a\":1}}",
        "1 2",
        "\"a\" \"b\"",
        "true false",
        "nullx",
        "{\"a\":1,\"a\":2}",
        "{\"x\":{\"a\":1,\"a\":2}}",
        "{\"a\":1,\"a\":1}",
        "// comment",
        "\u{feff}{}",
        "{\"a\":true,}",
    ];
    for text in bad {
        let res = json_parse(text);
        assert!(res.is_err(), "bad JSON accepted: {:?} -> {:?}", text, res);
        let err = res.unwrap_err();
        assert!(!err.message.is_empty());
    }
}

#[test]
fn json_nesting_depth_limit() {
    let ok = format!(
        "{}{}",
        "[".repeat(JSON_MAX_DEPTH),
        "]".repeat(JSON_MAX_DEPTH)
    );
    let parsed = json_parse(&ok).unwrap();
    // Walk to the innermost empty array.
    let mut v = &parsed;
    for _ in 0..JSON_MAX_DEPTH - 1 {
        v = match v {
            Json::Arr(items) if items.len() == 1 => &items[0],
            _ => panic!("expected nested array"),
        };
    }
    assert_eq!(v, &Json::Arr(vec![]));

    let too_deep = format!(
        "{}{}",
        "[".repeat(JSON_MAX_DEPTH + 1),
        "]".repeat(JSON_MAX_DEPTH + 1)
    );
    assert!(json_parse(&too_deep).is_err());

    // Objects at the limit.
    let mut obj_ok = String::new();
    for _ in 0..JSON_MAX_DEPTH {
        obj_ok.push_str("{\"a\":");
    }
    obj_ok.push('1');
    for _ in 0..JSON_MAX_DEPTH {
        obj_ok.push('}');
    }
    assert!(json_parse(&obj_ok).is_ok());
    let mut obj_deep = String::new();
    for _ in 0..JSON_MAX_DEPTH + 1 {
        obj_deep.push_str("{\"a\":");
    }
    obj_deep.push('1');
    for _ in 0..JSON_MAX_DEPTH + 1 {
        obj_deep.push('}');
    }
    assert!(json_parse(&obj_deep).is_err());

    // Malicious deep input must fail fast without overflowing the stack.
    let evil = "[".repeat(100_000);
    assert!(json_parse(&evil).is_err());
    let evil_closed = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    assert!(json_parse(&evil_closed).is_err());
    let evil_mixed = "{\"a\":[".repeat(50_000);
    assert!(json_parse(&evil_mixed).is_err());
}

#[test]
fn json_all_prefixes_of_valid_document_rejected() {
    for n in 0..SAMPLE_MANIFEST.len() {
        assert!(
            json_parse(&SAMPLE_MANIFEST[..n]).is_err(),
            "prefix of {} bytes accepted",
            n
        );
    }
    for n in 0..SAMPLE_MANIFEST.len() {
        assert!(Manifest::parse_json(&SAMPLE_MANIFEST[..n]).is_err());
    }
}

// ---- trace log -------------------------------------------------------------

#[test]
fn trace_log_roundtrip_layout_and_digest() {
    let mut log = TraceLog::default();
    assert_eq!(log.encode(), vec![b'S', b'C', b'T', b'R', 1]);
    assert_eq!(TraceLog::decode(&log.encode()).unwrap(), log);
    assert_eq!(log.effects_digest(), digest64(b""));

    let tick = Frame::new(input::TICK, 7, payload_tick(16, 100));
    let key = Frame::new(input::KEY, 8, payload_key(b'a' as u32, 0));
    let eff1 = Frame::new(effect::LOG, 0, payload_log(1, "hello"));
    let eff2 = Frame::new(effect::EXIT, 0, payload_exit(0));
    let eff3 = Frame::new(effect::LOG, 0, payload_log(2, "bye"));

    log.push_input(&tick);
    log.push_effects(std::slice::from_ref(&eff1));
    log.push_input(&key);
    log.push_effects(&[eff2.clone(), eff3.clone()]);

    let encoded = log.encode();
    assert_eq!(&encoded[..5], b"SCTR\x01");
    // First record: tag 1, length = encoded input frame length.
    let tick_bytes = tick.encode();
    assert_eq!(encoded[5], 1);
    assert_eq!(&encoded[6..10], &(tick_bytes.len() as u32).to_le_bytes());
    assert_eq!(&encoded[10..10 + tick_bytes.len()], &tick_bytes[..]);
    // Second record: tag 2.
    let eff_bytes = encode_effects(&[eff1.clone()]);
    let off = 10 + tick_bytes.len();
    assert_eq!(encoded[off], 2);
    assert_eq!(
        &encoded[off + 1..off + 5],
        &(eff_bytes.len() as u32).to_le_bytes()
    );
    assert_eq!(&encoded[off + 5..off + 5 + eff_bytes.len()], &eff_bytes[..]);

    let decoded = TraceLog::decode(&encoded).unwrap();
    assert_eq!(decoded, log);
    assert_eq!(decoded.records.len(), 4);
    assert_eq!(decoded.records[0], TraceRecord::Input(tick_bytes));
    assert_eq!(decoded.records[1], TraceRecord::Effects(eff_bytes));

    // Digest is over the concatenation of all Effects record bytes only.
    let mut concat = Vec::new();
    concat.extend_from_slice(&encode_effects(&[eff1.clone()]));
    concat.extend_from_slice(&encode_effects(&[eff2.clone(), eff3.clone()]));
    assert_eq!(log.effects_digest(), digest64(&concat));
    assert_eq!(decoded.effects_digest(), digest64(&concat));

    // Input records do not affect the digest.
    let mut inputs_only = TraceLog::default();
    inputs_only.push_input(&tick);
    assert_eq!(inputs_only.effects_digest(), digest64(b""));
    let mut one_effects = TraceLog::default();
    one_effects.push_effects(&[eff1.clone()]);
    assert_eq!(
        one_effects.effects_digest(),
        digest64(&encode_effects(&[eff1]))
    );
}

#[test]
fn trace_log_decode_errors() {
    let frame = Frame::new(input::TICK, 1, payload_tick(1, 2));
    let mut log = TraceLog::default();
    log.push_input(&frame);
    log.push_effects(&[Frame::new(effect::LOG, 0, payload_log(1, "x"))]);
    let encoded = log.encode();

    // Truncated header / bad magic / bad version.
    assert!(TraceLog::decode(&[]).is_err());
    assert!(TraceLog::decode(b"SCT").is_err());
    assert!(TraceLog::decode(b"SCTR").is_err());
    assert!(TraceLog::decode(b"XCTR\x01").is_err());
    assert!(TraceLog::decode(b"SCTR\x02").is_err());
    assert!(TraceLog::decode(b"SCTR\x00").is_err());
    assert!(TraceLog::decode(b"sctr\x01").is_err());

    // Truncating inside a record is always an error; a truncation exactly at a
    // record boundary yields a shorter valid trace.
    let mut boundaries = vec![5usize];
    let mut pos = 5;
    for rec in &log.records {
        let bytes = trace_record_bytes_for_test(rec);
        pos += 5 + bytes.len();
        boundaries.push(pos);
    }
    assert_eq!(boundaries.last().copied(), Some(encoded.len()));
    for n in 0..encoded.len() {
        let res = TraceLog::decode(&encoded[..n]);
        if boundaries.contains(&n) {
            assert!(res.is_ok(), "boundary prefix {} should decode", n);
        } else {
            assert!(res.is_err(), "mid-record prefix {} accepted", n);
        }
    }

    // Unknown record tags.
    let mut bad_tag = b"SCTR\x01".to_vec();
    bad_tag.extend_from_slice(&[3, 0, 0, 0, 0]);
    assert!(TraceLog::decode(&bad_tag).is_err());
    let mut zero_tag = b"SCTR\x01".to_vec();
    zero_tag.extend_from_slice(&[0, 0, 0, 0, 0]);
    assert!(TraceLog::decode(&zero_tag).is_err());

    // Record length larger than remaining bytes.
    let mut over_len = b"SCTR\x01".to_vec();
    over_len.extend_from_slice(&[1]);
    over_len.extend_from_slice(&5u32.to_le_bytes());
    over_len.push(0);
    assert!(TraceLog::decode(&over_len).is_err());

    // Trailing partial header.
    let mut partial = encoded.clone();
    partial.extend_from_slice(&[1, 2, 3, 4]);
    assert!(TraceLog::decode(&partial).is_err());

    // Record payload that is not a valid frame / effects stream.
    let mut bad_input = b"SCTR\x01".to_vec();
    bad_input.extend_from_slice(&[1]);
    bad_input.extend_from_slice(&4u32.to_le_bytes());
    bad_input.extend_from_slice(&[0, 0, 0, 0]);
    assert!(TraceLog::decode(&bad_input).is_err());

    let mut bad_effects = b"SCTR\x01".to_vec();
    bad_effects.extend_from_slice(&[2]);
    bad_effects.extend_from_slice(&4u32.to_le_bytes());
    bad_effects.extend_from_slice(&1u32.to_le_bytes()); // declares 1 frame, none follow
    assert!(TraceLog::decode(&bad_effects).is_err());

    // Tag 2 with a valid empty effects stream is fine.
    let mut empty_effects = b"SCTR\x01".to_vec();
    empty_effects.extend_from_slice(&[2]);
    empty_effects.extend_from_slice(&4u32.to_le_bytes());
    empty_effects.extend_from_slice(&0u32.to_le_bytes());
    let t = TraceLog::decode(&empty_effects).unwrap();
    assert_eq!(t.records, vec![TraceRecord::Effects(vec![0, 0, 0, 0])]);
}

fn trace_record_bytes_for_test(rec: &TraceRecord) -> &[u8] {
    match rec {
        TraceRecord::Input(b) | TraceRecord::Effects(b) => b,
    }
}

// ---- property loop ---------------------------------------------------------

#[test]
fn property_roundtrip_2000() {
    let mut rng = Rng::new(0xC0FF_EE00_1234_5678);
    let input_kinds: Vec<u16> = (0..=12u16).collect();
    let effect_kinds: Vec<u16> = (0..=17u16).collect();

    for iter in 0..2000 {
        // boot
        let (a, b, c, d, e) = (
            rng.next_u16(),
            rng.next_u16(),
            rng.next_u64(),
            rng.next_u64(),
            rng.next_u32(),
        );
        assert_eq!(
            parse_boot(&payload_boot(a, b, c, d, e)).unwrap(),
            (a, b, c, d, e)
        );

        // tick
        let (dt, now) = (rng.next_u32(), rng.next_u64());
        assert_eq!(parse_tick(&payload_tick(dt, now)).unwrap(), (dt, now));

        // key
        let (code, mods) = (rng.next_u32(), rng.next_u32());
        assert_eq!(parse_key(&payload_key(code, mods)).unwrap(), (code, mods));

        // io_ok
        let ok = rng.bytes(32);
        assert_eq!(payload_io_ok(&ok), ok);

        // io_err
        let ierr = 1 + rng.below(7);
        let msg = rng.string(16);
        assert_eq!(
            parse_io_err(&payload_io_err(ierr, &msg)).unwrap(),
            (ierr, msg)
        );

        // budget pressure
        let level = 1 + rng.below(3) as u8;
        let free = rng.next_u64();
        assert_eq!(
            parse_budget_pressure(&payload_budget_pressure(level, free)).unwrap(),
            (level, free)
        );

        // lifecycle
        let event = 1 + rng.below(5);
        assert_eq!(parse_lifecycle(&payload_lifecycle(event)).unwrap(), event);

        // log
        let lvl = rng.next_u8();
        let log_msg = rng.string(20);
        assert_eq!(
            parse_log(&payload_log(lvl, &log_msg)).unwrap(),
            (lvl, log_msg)
        );

        // fs_read
        let path = rng.string(16);
        let (off, len) = (rng.next_u64(), rng.next_u32());
        assert_eq!(
            parse_fs_read(&payload_fs_read(&path, off, len)).unwrap(),
            (path.clone(), off, len)
        );

        // fs_write
        let off = rng.next_u64();
        let data = rng.bytes(32);
        assert_eq!(
            parse_fs_write(&payload_fs_write(&path, off, &data)).unwrap(),
            (path.clone(), off, data)
        );

        // fs_stat
        assert_eq!(parse_fs_stat(&payload_fs_stat(&path)).unwrap(), path);

        // stat reply
        let (size, kind) = (rng.next_u64(), 1 + rng.below(2) as u8);
        assert_eq!(
            parse_fs_stat_reply(&payload_fs_stat_reply(size, kind)).unwrap(),
            (size, kind)
        );

        // cancel
        let target = rng.next_u64();
        assert_eq!(parse_cancel(&payload_cancel(target)).unwrap(), target);

        // exit
        let exit_code = rng.next_i32();
        assert_eq!(parse_exit(&payload_exit(exit_code)).unwrap(), exit_code);

        // stream_out
        let fd = 1 + rng.below(2) as u8;
        let sdata = rng.bytes(24);
        assert_eq!(
            parse_stream_out(&payload_stream_out(fd, &sdata)).unwrap(),
            (fd, sdata)
        );

        // stream_in
        let (sfd, max_len) = (rng.next_u8(), rng.next_u32());
        assert_eq!(
            parse_stream_in(&payload_stream_in(sfd, max_len)).unwrap(),
            (sfd, max_len)
        );

        // tty size
        let (cols, rows) = (rng.next_u16(), rng.next_u16());
        assert_eq!(
            parse_tty_size_reply(&payload_tty_size_reply(cols, rows)).unwrap(),
            (cols, rows)
        );

        // frame
        let frame = rng.frame(&input_kinds);
        let fbytes = frame.encode();
        let (decoded, used) = Frame::decode(&fbytes).unwrap();
        assert_eq!(decoded, frame, "frame roundtrip failed at iter {}", iter);
        assert_eq!(used, fbytes.len());
        assert_eq!(decode_frame(&fbytes).unwrap(), frame);

        // effects stream
        let n_frames = rng.below(5) as usize;
        let mut frames = Vec::with_capacity(n_frames);
        for _ in 0..n_frames {
            frames.push(rng.frame(&effect_kinds));
        }
        let ebytes = encode_effects(&frames);
        assert_eq!(
            decode_effects(&ebytes).unwrap(),
            frames,
            "effects roundtrip failed at iter {}",
            iter
        );

        // trace log
        let mut log = TraceLog::default();
        let mut concat = Vec::new();
        let n_records = rng.below(4) as usize;
        for _ in 0..n_records {
            if rng.below(2) == 0 {
                let f = rng.frame(&input_kinds);
                log.push_input(&f);
            } else {
                let k = rng.below(4) as usize;
                let mut fs = Vec::with_capacity(k);
                for _ in 0..k {
                    fs.push(rng.frame(&effect_kinds));
                }
                let eb = encode_effects(&fs);
                concat.extend_from_slice(&eb);
                log.records.push(TraceRecord::Effects(eb));
            }
        }
        let encoded = log.encode();
        let decoded = TraceLog::decode(&encoded).unwrap();
        assert_eq!(decoded, log, "trace roundtrip failed at iter {}", iter);
        assert_eq!(
            decoded.effects_digest(),
            digest64(&concat),
            "digest mismatch at iter {}",
            iter
        );

        // random manifest roundtrip through to_json/parse_json
        let manifest = random_manifest(&mut rng);
        manifest.validate().unwrap();
        let text = manifest.to_json();
        assert_eq!(
            Manifest::parse_json(&text).unwrap(),
            manifest,
            "manifest roundtrip failed at iter {}",
            iter
        );
    }
}

fn random_manifest(rng: &mut Rng) -> Manifest {
    const NAME_CHARS: [char; 10] = ['a', 'k', 'i', 'l', 'o', '0', '9', '-', '"', '\\'];
    let name_len = 1 + rng.below(8) as usize;
    let name: String = (0..name_len)
        .map(|_| NAME_CHARS[rng.below(NAME_CHARS.len() as u32) as usize])
        .collect();
    let version = format!("{}.{}.{}", rng.below(10), rng.below(10), rng.below(10));
    let entry = if rng.below(2) == 0 {
        "dist/app.wasm".to_string()
    } else {
        format!("dist/{}.wasm", rng.below(1000))
    };

    // Pick distinct required profiles (at least one) and distinct optional ones.
    let mut names: Vec<&str> = PROFILE_NAMES.to_vec();
    let mut profiles = Vec::new();
    let req_count = 1 + rng.below(3) as usize;
    for _ in 0..req_count {
        let idx = rng.below(names.len() as u32) as usize;
        profiles.push(names.remove(idx).to_string());
    }
    let mut optional_profiles = Vec::new();
    let opt_count = rng.below(3) as usize;
    for _ in 0..opt_count {
        if names.is_empty() {
            break;
        }
        let idx = rng.below(names.len() as u32) as usize;
        optional_profiles.push(names.remove(idx).to_string());
    }

    let mut allow_paths = vec![".".to_string()];
    if rng.below(2) == 0 {
        allow_paths.push(format!("dir{}/sub", rng.below(5)));
    }
    let allow_net = if rng.below(2) == 0 {
        vec![format!("example.com:{}", 1 + rng.below(65535))]
    } else {
        vec![]
    };
    Manifest {
        name,
        version,
        abi_major: ABI_MAJOR,
        abi_minor: ABI_MINOR,
        personality: if rng.below(2) == 0 {
            Personality::Step
        } else {
            Personality::Posix
        },
        entry,
        profiles,
        optional_profiles,
        allow_paths,
        allow_net,
        budget_mem_bytes: 1 + rng.below(u32::MAX - 1) as u64,
        budget_step_us: 1 + rng.below(u32::MAX - 1),
    }
}

// ---- fuzz loop -------------------------------------------------------------

#[test]
fn fuzz_100k_decoders_reject_and_never_panic() {
    const INVALID_JSON_ATOMS: [&str; 31] = [
        "tru",
        "fals",
        "nul",
        "TRUE",
        "01",
        "00",
        "-",
        "1.5",
        "1e3",
        "1E3",
        "+1",
        ".5",
        "1.",
        "0x10",
        "--1",
        "\"\\x\"",
        "\"\\uD800\"",
        "\"\\uDC00\"",
        "\"\\uD800\\u0041\"",
        "\"\\u12\"",
        "\"abc",
        "[1,]",
        "{\"a\":1,}",
        "{\"a\" 1}",
        "[1 2]",
        "{1:2}",
        "{\"a\":1",
        "\"a\nb\"",
        "{\"k\":1,\"k\":2}",
        "9223372036854775808",
        "-9223372036854775809",
    ];
    const JSON_JUNK: &[u8] = b"{}[]\",:0123456789.eE+- \t\n\\uabcdfrtnlxs";

    let mut rng = Rng::new(0x5EED_0000_BEEF_1234);
    let iterations = 100_000u32;
    let mut frame_errs = 0u64;
    let mut effects_errs = 0u64;
    let mut trace_errs = 0u64;
    let mut json_errs = 0u64;

    for iter in 0..iterations {
        // --- Frame::decode: random buffer, forced truncated payload_len ---
        let len = rng.below(64) as usize;
        let mut buf: Vec<u8> = (0..len).map(|_| rng.next_u8()).collect();
        if buf.len() < FRAME_HEADER_LEN {
            assert!(
                Frame::decode(&buf).is_err(),
                "iter {}: short frame accepted: {:?}",
                iter,
                buf
            );
        } else {
            let remaining = buf.len() - FRAME_HEADER_LEN;
            let inflated = (remaining as u32) + 1;
            buf[12..16].copy_from_slice(&inflated.to_le_bytes());
            assert!(
                Frame::decode(&buf).is_err(),
                "iter {}: overlong frame accepted: {:?}",
                iter,
                buf
            );
        }
        frame_errs += 1;

        // Also truncate a freshly encoded random frame at every byte.
        let f = rng.frame(&[input::TICK, effect::LOG, 0, 0xFFFF]);
        let fbytes = f.encode();
        let cut = rng.below(fbytes.len() as u32) as usize;
        assert!(
            Frame::decode(&fbytes[..cut]).is_err(),
            "iter {}: truncated frame accepted",
            iter
        );

        // --- decode_effects: random buffer with declared count too large ---
        let len = rng.below(64) as usize;
        let mut buf: Vec<u8> = (0..len).map(|_| rng.next_u8()).collect();
        if buf.len() < EFFECTS_COUNT_LEN {
            assert!(
                decode_effects(&buf).is_err(),
                "iter {}: short effects accepted: {:?}",
                iter,
                buf
            );
        } else {
            let remaining = buf.len() - EFFECTS_COUNT_LEN;
            // Every frame is at least FRAME_HEADER_LEN bytes.
            let count = (remaining / FRAME_HEADER_LEN) as u32 + 1;
            buf[0..4].copy_from_slice(&count.to_le_bytes());
            assert!(
                decode_effects(&buf).is_err(),
                "iter {}: effects count mismatch accepted: {:?}",
                iter,
                buf
            );
        }
        effects_errs += 1;

        // Truncate a valid effects stream at a random byte.
        let n = rng.below(4) as usize;
        let mut frames = Vec::with_capacity(n);
        for _ in 0..n {
            frames.push(rng.frame(&[effect::LOG, effect::EXIT, effect::FS_READ]));
        }
        let ebytes = encode_effects(&frames);
        let cut = rng.below(ebytes.len() as u32) as usize;
        assert!(
            decode_effects(&ebytes[..cut]).is_err(),
            "iter {}: truncated effects accepted",
            iter
        );

        // --- TraceLog::decode: random short buffer with non-magic first byte ---
        let len = rng.below(16) as usize;
        let mut buf: Vec<u8> = (0..len).map(|_| rng.next_u8()).collect();
        if buf.len() >= 5 {
            buf[0] = 0x00; // never 'S'
        }
        assert!(
            TraceLog::decode(&buf).is_err(),
            "iter {}: trace with bad header accepted: {:?}",
            iter,
            buf
        );
        trace_errs += 1;

        // Truncate a valid trace strictly inside the first (input) record.
        let mut log = TraceLog::default();
        let input_frame = rng.frame(&[input::BOOT, input::TICK]);
        let input_len = input_frame.encode().len();
        log.push_input(&input_frame);
        let k = 1 + rng.below(3) as usize;
        let mut fs = Vec::with_capacity(k);
        for _ in 0..k {
            fs.push(rng.frame(&[effect::LOG, effect::FS_STAT]));
        }
        log.push_effects(&fs);
        let tbytes = log.encode();
        // First record spans bytes 5..(10 + input_len); pick 6..(9 + input_len),
        // which is never a record boundary.
        let cut = 6 + rng.below((input_len + 3) as u32) as usize;
        assert!(cut < 10 + input_len && cut > 5);
        assert!(
            TraceLog::decode(&tbytes[..cut]).is_err(),
            "iter {}: truncated trace accepted at {}",
            iter,
            cut
        );

        // --- json_parse: guaranteed-invalid atom inside an object ---
        let atom = INVALID_JSON_ATOMS[rng.below(INVALID_JSON_ATOMS.len() as u32) as usize];
        let doc = if rng.below(2) == 0 {
            format!("{{\"k\": {}}}", atom)
        } else {
            format!("[{}]", atom)
        };
        assert!(
            json_parse(&doc).is_err(),
            "iter {}: invalid JSON accepted: {:?}",
            iter,
            doc
        );
        json_errs += 1;

        // Random junk must never panic (the outcome may be Ok or Err).
        let raw_len = rng.below(24) as usize;
        let raw: String = (0..raw_len)
            .map(|_| JSON_JUNK[rng.below(JSON_JUNK.len() as u32) as usize] as char)
            .collect();
        let _ = json_parse(&raw);
        let _ = Manifest::parse_json(&raw);
    }

    assert_eq!(frame_errs, iterations as u64);
    assert_eq!(effects_errs, iterations as u64);
    assert_eq!(trace_errs, iterations as u64);
    assert_eq!(json_errs, iterations as u64);
}
