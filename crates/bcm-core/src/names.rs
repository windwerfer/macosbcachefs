// SPDX-License-Identifier: GPL-2.0
//! bcachefs names are bytes. Shown to a user they are escaped losslessly:
//! printable UTF-8 as itself, `\` as `\\`, and every other byte (invalid
//! UTF-8, control characters, whitespace other than a space, characters that
//! are invisible or turn the text around them) as `\xHH`.
//! `unescape` reverses it, so a name `list` prints can be passed back to
//! `cat`.

use std::path::Path;

/// Whether @c is a format character that shows nothing itself: a name with one
/// can look like another, or, reversed in part, end in another extension.
fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{61c}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

/// The lossless, printable form of @name.
pub fn escape(name: &[u8]) -> String {
    escaped(name, |c| match c {
        '\\' => Some("\\\\"),
        ' ' => Some(" "),
        _ => None,
    })
}

/// @text of several lines, with names in it that the image chose, for a terminal:
/// what escape() does, but that a tab, a newline and a `\` stay as they are.
pub fn printable(text: &[u8]) -> String {
    escaped(text, |c| match c {
        '\\' => Some("\\"),
        ' ' => Some(" "),
        '\t' => Some("\t"),
        '\n' => Some("\n"),
        _ => None,
    })
}

/// @bytes, each character that @known gives a form for in that one.
fn escaped(bytes: &[u8], known: impl Fn(char) -> Option<&'static str>) -> String {
    let mut out = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            if let Some(form) = known(c) {
                out.push_str(form);
            } else if c.is_control() || c.is_whitespace() || invisible(c) {
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).bytes() {
                    out.push_str(&format!("\\x{b:02x}"));
                }
            } else {
                out.push(c);
            }
        }
        for b in chunk.invalid() {
            out.push_str(&format!("\\x{b:02x}"));
        }
    }
    out
}

/// @path of the host as escape() shows a name, a file name the image chose may
/// be in it. On Windows `\` separates names and is in none: it stays as it is.
pub fn escape_host(path: &Path) -> String {
    let bytes = path.as_os_str().as_encoded_bytes();
    if cfg!(windows) {
        let names: Vec<_> = bytes.split(|&b| b == b'\\').map(escape).collect();
        names.join("\\")
    } else {
        escape(bytes)
    }
}

/// The most characters shorten() leaves of a path, besides the note.
const MAX_SHOWN: usize = 1024;

/// @path, escaped, for a message: one of a hostile image can have megabytes,
/// so the middle of a long one is left out.
pub fn shorten(path: String) -> String {
    let chars = path.chars().count();
    if chars <= MAX_SHOWN {
        return path;
    }
    let at = |n: usize| path.char_indices().nth(n).map_or(path.len(), |(i, _)| i);
    let left_out = chars - MAX_SHOWN;
    format!(
        "{}[... {left_out} characters ...]{}",
        &path[..at(MAX_SHOWN / 2)],
        &path[at(MAX_SHOWN / 2 + left_out)..]
    )
}

/// The bytes @s names, as escape() wrote them.
pub fn unescape(s: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' {
            out.push(b[i]);
            i += 1;
            continue;
        }
        match b.get(i + 1) {
            Some(b'\\') => {
                out.push(b'\\');
                i += 2;
            }
            Some(b'x') => {
                let hex = s
                    .get(i + 2..i + 4)
                    .ok_or_else(|| format!("`\\x` needs two hex digits in {s:?}"))?;
                let v = u8::from_str_radix(hex, 16)
                    .map_err(|_| format!("`\\x{hex}` is not a hex byte in {s:?}"))?;
                out.push(v);
                i += 4;
            }
            _ => {
                return Err(format!(
                    "a lone `\\` in {s:?}: write `\\\\` for a backslash"
                ));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_names_are_themselves() {
        assert_eq!(escape(b"hello world.txt"), "hello world.txt");
        assert_eq!(escape("café ☕".as_bytes()), "café ☕");
    }

    #[test]
    fn everything_else_is_escaped() {
        assert_eq!(escape(b"a\\b"), "a\\\\b");
        assert_eq!(escape(b"tab\there\n"), "tab\\x09here\\x0a");
        assert_eq!(escape(b"bad\xff\xfeutf8"), "bad\\xff\\xfeutf8");
        assert_eq!(escape(b"\x7f"), "\\x7f");
        // a C1 control character, valid UTF-8 but not printable
        assert_eq!(escape("x\u{85}".as_bytes()), "x\\xc2\\x85");
    }

    #[test]
    fn a_text_keeps_its_lines_and_no_other_control_character() {
        let plain = "Label:\tcaf\u{e9} \\ x\n  next\n";
        assert_eq!(printable(plain.as_bytes()), plain);
        assert_eq!(
            printable(b"a\x1b]0;b\x07\rc\x7f\xc2\x9b\xff"),
            "a\\x1b]0;b\\x07\\x0dc\\x7f\\xc2\\x9b\\xff"
        );
        for b in (0..=255u8).filter(|b| !b"\t\n".contains(b)) {
            assert!(!printable(&[b]).contains(char::is_control), "{b}");
        }
    }

    #[test]
    fn what_hides_in_a_name_is_escaped() {
        // shown as `invoiceexe.pdf` by a terminal that obeys it
        let reversed = "invoice\u{202e}fdp.exe";
        assert_eq!(escape(reversed.as_bytes()), "invoice\\xe2\\x80\\xaefdp.exe");
        let hidden = [
            '\u{ad}',
            '\u{61c}',
            '\u{200b}',
            '\u{200f}',
            '\u{2028}',
            '\u{202a}',
            '\u{202e}',
            '\u{2060}',
            '\u{2066}',
            '\u{2069}',
            '\u{feff}',
            '\u{e0041}',
        ];
        for c in hidden {
            let name = format!("a{c}b");
            let shown = escape(name.as_bytes());
            assert!(shown.is_ascii(), "{c:?}: {shown}");
            assert_eq!(unescape(&shown), Ok(name.into_bytes()));
        }
        let visible = "\u{2010}\u{2027}\u{2030}\u{5d0}\u{627}\u{fffd}";
        assert_eq!(escape(visible.as_bytes()), visible);
    }

    #[test]
    fn a_host_path_holds_no_control_characters() {
        let sep = std::path::MAIN_SEPARATOR;
        let path: std::path::PathBuf = ["out", "a\u{9b}31m\u{7f}\u{202e}\u{e9}"].iter().collect();
        assert_eq!(
            escape_host(&path),
            format!("out{sep}a\\xc2\\x9b31m\\x7f\\xe2\\x80\\xae\u{e9}")
        );
    }

    #[test]
    fn a_long_path_loses_its_middle() {
        let whole = "\u{e9}".repeat(1024);
        assert_eq!(shorten(whole.clone()), whole);
        let long = format!("/{}{}z", "a".repeat(511), "\u{e9}".repeat(100_000));
        let short = shorten(long);
        assert_eq!(
            short,
            format!(
                "/{}[... 99489 characters ...]{}z",
                "a".repeat(511),
                "\u{e9}".repeat(511)
            )
        );
    }

    #[test]
    fn round_trips() {
        let names: [&[u8]; 6] = [
            b"plain",
            b"back\\slash",
            b"\xff\x00\x01",
            "ünï cødé".as_bytes(),
            b"x\\xff literal",
            b"",
        ];
        for n in names {
            assert_eq!(unescape(&escape(n)).as_deref(), Ok(n), "{n:?}");
        }
        for b in 0..=255u8 {
            assert_eq!(unescape(&escape(&[b])), Ok(vec![b]));
        }
    }

    #[test]
    fn unescape_rejects_bad_escapes() {
        assert!(unescape("a\\").is_err());
        assert!(unescape("a\\q").is_err());
        assert!(unescape("a\\x4").is_err());
        assert!(unescape("a\\xzz").is_err());
        assert_eq!(unescape("a\\x41"), Ok(b"aA".to_vec()));
    }
}
