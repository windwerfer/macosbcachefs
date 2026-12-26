// SPDX-License-Identifier: GPL-2.0
//! What reaches stderr. The engine writes its log there itself, with names and
//! labels as the image has them, and a terminal obeys what such a name holds. So
//! all of stderr goes through a pipe, and comes out as `printable` makes it.

use crate::mount::signals;
use bcm_core::names::printable;
use rustix::stdio::dup2_stderr;
use std::fs::File;
use std::io::{self, PipeReader, Read, Write};
use std::os::fd::AsFd;
use std::sync::{Mutex, PoisonError};
use std::thread::{self, JoinHandle};

/// stderr as it was before start(), and the thread that writes to it.
struct Cleaned {
    real: File,
    pump: JoinHandle<()>,
}

static CLEANED: Mutex<Option<Cleaned>> = Mutex::new(None);

/// From here on all that this process writes to stderr is made printable, until
/// finish(). A panic, which ends the process, finishes it too.
pub fn start() -> io::Result<()> {
    let (from, to) = io::pipe()?;
    let real = File::from(io::stderr().as_fd().try_clone_to_owned()?);
    let shown = real.try_clone()?;
    let pump = thread::Builder::new()
        .name("stderr".into())
        .spawn(move || {
            // for `bcm mount`, which waits for them on another thread
            let _ = signals().thread_block();
            pump(from, shown);
        })?;
    dup2_stderr(&to)?;
    *CLEANED.lock().unwrap_or_else(PoisonError::into_inner) = Some(Cleaned { real, pump });
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        before(info);
        finish();
    }));
    Ok(())
}

/// Waits until all that was written to stderr is out.
pub fn finish() {
    let cleaned = CLEANED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    let Some(Cleaned { real, pump }) = cleaned else {
        return;
    };
    // that closes the pipe's last writing end, and so ends the thread
    if dup2_stderr(&real).is_ok() && pump.thread().id() != thread::current().id() {
        let _ = pump.join();
    }
}

/// All of @from to @shown, made printable. If that takes no more it is still read,
/// or a full pipe would stop the process.
fn pump(mut from: PipeReader, mut shown: impl Write) {
    let mut cleaner = Cleaner::default();
    let mut buf = [0; 8192];
    loop {
        match from.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let _ = shown.write_all(cleaner.next(&buf[..n]).as_bytes());
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    let _ = shown.write_all(cleaner.rest().as_bytes());
}

/// Makes a text printable that comes in pieces, which can end inside a character.
#[derive(Default)]
struct Cleaner {
    /// The start of a character whose end has not come yet.
    begun: Vec<u8>,
}

impl Cleaner {
    fn next(&mut self, piece: &[u8]) -> String {
        let mut text = std::mem::take(&mut self.begun);
        text.extend_from_slice(piece);
        let last = text.utf8_chunks().last().map_or(&[][..], |c| c.invalid());
        // no length of an error: only the end is missing
        let begun = std::str::from_utf8(last).is_err_and(|e| e.error_len().is_none());
        let end = text.len() - last.len();
        if begun {
            self.begun = text.split_off(end);
        }
        printable(&text)
    }

    fn rest(&mut self) -> String {
        printable(&std::mem::take(&mut self.begun))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &[u8] = b"caf\xc3\xa9 \xe2\x98\x95\t\x1b[31m\xc2\x9b\x7f\xff\r\n\xf0\x9f";
    const CLEAN: &str = "caf\u{e9} \u{2615}\t\\x1b[31m\\xc2\\x9b\\x7f\\xff\\x0d\n\\xf0\\x9f";

    #[test]
    fn a_text_in_pieces_comes_out_as_in_one() {
        for len in 1..=TEXT.len() {
            let mut cleaner = Cleaner::default();
            let mut out: String = TEXT.chunks(len).map(|p| cleaner.next(p)).collect();
            out += &cleaner.rest();
            assert_eq!(out, CLEAN, "pieces of {len}");
        }
    }

    #[test]
    fn a_question_without_a_newline_is_not_held_back() {
        assert_eq!(Cleaner::default().next(b"Passphrase: "), "Passphrase: ");
    }

    /// Takes nothing.
    struct Closed;

    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn all_of_the_pipe_is_read_and_written() {
        // more than a pipe holds
        let text = TEXT.repeat(20_000);
        let through = |shown: &mut (dyn Write + Send)| {
            let (from, mut to) = io::pipe().unwrap();
            thread::scope(|s| {
                s.spawn(move || pump(from, shown));
                to.write_all(&text).unwrap();
                drop(to);
            });
        };
        let mut out = Vec::new();
        through(&mut out);
        assert!(out == printable(&text).as_bytes());
        through(&mut Closed);
    }
}
