//! Headless script language: drives the runtime with deterministic inputs.
//!
//! Lines:
//!   arg TEXT            add argv entry (POSIX personality, after argv[0])
//!   type "TEXT"         console input bytes (POSIX) / IN_TEXT (step cores)
//!   key NAME            one key: printable char or enter/esc/tab/up/down/left/
//!                       right/backspace/del/home/end/pgup/pgdn/space
//!   tick MS             advance virtual clock by MS (step cores get IN_TICK)
//!   eof                 console EOF
//!   pressure LEVEL      IN_BUDGET_PRESSURE (low|medium|critical)
//!   lifecycle EVENT     IN_LIFECYCLE (pause|resume|terminate|focus_lost|focus_gain)
//!   pointer move|down|up X Y  IN_POINTER at pixel (x,y) (down = left button)
//!   click X Y           IN_POINTER move + down + up at (x,y)
//!   wheel DY            IN_POINTER wheel (dy>0 = up)
//! Escapes in TEXT/KEY: \n \r \t \e \xNN \\ \" ; optional surrounding quotes.

use stepcore_abi::key as keycodes;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Arg(String),
    Bytes(Vec<u8>),
    Key(String),
    Tick(u32),
    Eof,
    Pressure(u8),
    Lifecycle(u32),
    Pointer { event: u8, buttons: u8, x: i32, y: i32, dx: i32, dy: i32 },
}

pub fn unescape(s: &str) -> Result<Vec<u8>, String> {
    let s = s.trim();
    let inner = if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        &s[1..s.len() - 1]
    } else {
        s
    };
    let b = inner.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' {
            if i + 1 >= b.len() {
                return Err("dangling backslash".into());
            }
            match b[i + 1] {
                b'n' => {
                    out.push(b'\n');
                    i += 2;
                }
                b'r' => {
                    out.push(b'\r');
                    i += 2;
                }
                b't' => {
                    out.push(b'\t');
                    i += 2;
                }
                b'e' => {
                    out.push(0x1b);
                    i += 2;
                }
                b'\\' => {
                    out.push(b'\\');
                    i += 2;
                }
                b'"' => {
                    out.push(b'"');
                    i += 2;
                }
                b'0' => {
                    out.push(0);
                    i += 2;
                }
                b'x' => {
                    if i + 3 >= b.len() {
                        return Err("short \\xNN escape".into());
                    }
                    let h = std::str::from_utf8(&b[i + 2..i + 4]).map_err(|e| e.to_string())?;
                    let v = u8::from_str_radix(h, 16).map_err(|e| format!("bad \\x{h}: {e}"))?;
                    out.push(v);
                    i += 4;
                }
                other => return Err(format!("unknown escape \\{}", other as char)),
            }
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Ok(out)
}

pub fn key_to_bytes(name: &str) -> Option<Vec<u8>> {
    let n = name.trim();
    match n {
        "enter" | "return" => Some(vec![b'\r']),
        "tab" => Some(vec![b'\t']),
        "esc" => Some(vec![0x1b]),
        "backspace" => Some(vec![0x7f]),
        "space" => Some(vec![b' ']),
        "up" => Some(b"\x1b[A".to_vec()),
        "down" => Some(b"\x1b[B".to_vec()),
        "right" => Some(b"\x1b[C".to_vec()),
        "left" => Some(b"\x1b[D".to_vec()),
        "home" => Some(b"\x1b[H".to_vec()),
        "end" => Some(b"\x1b[F".to_vec()),
        "del" => Some(b"\x1b[3~".to_vec()),
        "pgup" => Some(b"\x1b[5~".to_vec()),
        "pgdn" => Some(b"\x1b[6~".to_vec()),
        // SDL-only control keys (bytes 0x80..0x85 are decoded by sdk/sdl-shim)
        "lctrl" => Some(vec![0x80]),
        "rctrl" => Some(vec![0x81]),
        "lshift" => Some(vec![0x82]),
        "rshift" => Some(vec![0x83]),
        "lalt" => Some(vec![0x84]),
        "ralt" => Some(vec![0x85]),
        _ => {
            let u = unescape(n).ok()?;
            if u.len() == 1 {
                Some(u)
            } else {
                None
            }
        }
    }
}

pub fn key_to_code(name: &str) -> Option<u32> {
    let n = name.trim();
    match n {
        "esc" => Some(keycodes::ESC),
        "enter" | "return" => Some(keycodes::ENTER),
        "backspace" => Some(keycodes::BACKSPACE),
        "tab" => Some(keycodes::TAB),
        "up" => Some(keycodes::UP),
        "down" => Some(keycodes::DOWN),
        "left" => Some(keycodes::LEFT),
        "right" => Some(keycodes::RIGHT),
        "del" => Some(keycodes::DEL),
        "home" => Some(keycodes::HOME),
        "end" => Some(keycodes::END),
        "pgup" => Some(keycodes::PGUP),
        "pgdn" => Some(keycodes::PGDN),
        "space" => Some(' ' as u32),
        _ => {
            let u = unescape(n).ok()?;
            let s = String::from_utf8(u).ok()?;
            let mut chars = s.chars();
            let c = chars.next()?;
            if chars.next().is_none() {
                Some(c as u32)
            } else {
                None
            }
        }
    }
}

pub fn parse_script(text: &str) -> Result<Vec<Cmd>, String> {
    let mut out = Vec::new();
    for (lineno, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (cmd, rest) = match line.split_once(char::is_whitespace) {
            Some((c, r)) => (c, r.trim()),
            None => (line, ""),
        };
        let err = |m: String| format!("script line {}: {}", lineno + 1, m);
        let c = match cmd {
            "arg" => {
                let s = rest.trim_matches('"').to_string();
                Cmd::Arg(s)
            }
            "type" | "text" => Cmd::Bytes(unescape(rest).map_err(err)?),
            "key" => {
                if rest.is_empty() {
                    return Err(err("key needs a name".into()));
                }
                if key_to_code(rest).is_none() && key_to_bytes(rest).is_none() {
                    return Err(err(format!("unknown key '{rest}'")));
                }
                Cmd::Key(rest.to_string())
            }
            "tick" => Cmd::Tick(
                rest.parse::<u32>()
                    .map_err(|e| err(format!("bad tick '{rest}': {e}")))?,
            ),
            "eof" => Cmd::Eof,
            "pressure" => {
                let lvl = match rest {
                    "low" => 1,
                    "medium" => 2,
                    "critical" => 3,
                    _ => return Err(err(format!("bad pressure '{rest}'"))),
                };
                Cmd::Pressure(lvl)
            }
            "lifecycle" => {
                let ev = match rest {
                    "pause" => 1,
                    "resume" => 2,
                    "terminate" => 3,
                    "focus_lost" => 4,
                    "focus_gain" => 5,
                    _ => return Err(err(format!("bad lifecycle '{rest}'"))),
                };
                Cmd::Lifecycle(ev)
            }
            "pointer" => {
                let mut it = rest.split_whitespace();
                let kind = it.next().unwrap_or("");
                let x: i32 = it
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| err(format!("pointer {kind} needs X")))?;
                let y: i32 = it
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| err(format!("pointer {kind} needs Y")))?;
                let (event, buttons) = match kind {
                    "move" => (stepcore_abi::pointer::MOVE, 0),
                    "down" => (stepcore_abi::pointer::DOWN, stepcore_abi::pointer::BUTTON_LEFT),
                    "up" => (stepcore_abi::pointer::UP, 0),
                    _ => return Err(err(format!("bad pointer kind '{kind}' (move|down|up)"))),
                };
                Cmd::Pointer { event, buttons, x, y, dx: 0, dy: 0 }
            }
            "click" => {
                let mut it = rest.split_whitespace();
                let x: i32 = it
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| err("click needs X".into()))?;
                let y: i32 = it
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| err("click needs Y".into()))?;
                let b = stepcore_abi::pointer::BUTTON_LEFT;
                out.push(Cmd::Pointer { event: stepcore_abi::pointer::MOVE, buttons: 0, x, y, dx: 0, dy: 0 });
                out.push(Cmd::Pointer { event: stepcore_abi::pointer::DOWN, buttons: b, x, y, dx: 0, dy: 0 });
                out.push(Cmd::Pointer { event: stepcore_abi::pointer::UP, buttons: 0, x, y, dx: 0, dy: 0 });
                continue;
            }
            "wheel" => {
                let dy: i32 = rest
                    .parse()
                    .map_err(|e| err(format!("bad wheel dy '{rest}': {e}")))?;
                Cmd::Pointer { event: stepcore_abi::pointer::WHEEL, buttons: 0, x: 0, y: 0, dx: 0, dy }
            }
            other => return Err(err(format!("unknown command '{other}'"))),
        };
        out.push(c);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_escapes() {
        assert_eq!(unescape(r"a\nb").unwrap(), b"a\nb");
        assert_eq!(unescape(r"\x1b[A").unwrap(), b"\x1b[A");
        assert_eq!(unescape(r#""hello""#).unwrap(), b"hello");
        assert!(unescape(r"\q").is_err());
        assert!(unescape(r"\x1").is_err());
    }

    #[test]
    fn parses_script() {
        let s = "# comment\narg doc.txt\nkey i\ntype \"ab\\n\"\nkey esc\ntick 16\neof\npressure low\nlifecycle pause\n";
        let c = parse_script(s).unwrap();
        assert_eq!(c.len(), 8);
        assert_eq!(c[0], Cmd::Arg("doc.txt".into()));
        assert_eq!(c[1], Cmd::Key("i".into()));
        assert_eq!(c[2], Cmd::Bytes(b"ab\n".to_vec()));
        assert_eq!(c[4], Cmd::Tick(16));
        assert_eq!(c[5], Cmd::Eof);
        assert_eq!(c[6], Cmd::Pressure(1));
        assert_eq!(c[7], Cmd::Lifecycle(1));
    }

    #[test]
    fn unknown_command_rejected() {
        assert!(parse_script("frobnicate x").is_err());
        assert!(parse_script("key nosuchkey").is_err());
    }

    #[test]
    fn key_codes() {
        assert_eq!(key_to_code("a"), Some('a' as u32));
        assert_eq!(key_to_code("enter"), Some(keycodes::ENTER));
        assert_eq!(key_to_bytes("left").unwrap(), b"\x1b[D");
    }
}
