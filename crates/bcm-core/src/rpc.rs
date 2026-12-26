// SPDX-License-Identifier: GPL-2.0
//! Remote procedure calls as a server of them sees them: XDR (RFC 4506), and
//! ONC RPC (RFC 5531) over a stream. All that comes in is hostile: every
//! length is checked against what is there and against a limit.

use std::io::{self, Read, Write};

/// What is left of a message that is being read. Each part is None if the message
/// ends before it does.
#[derive(Clone, Copy)]
pub struct Reader<'a> {
    left: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(message: &'a [u8]) -> Self {
        Reader { left: message }
    }

    pub fn fixed<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (first, left) = self.left.split_first_chunk()?;
        self.left = left;
        Some(*first)
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.fixed().map(u32::from_be_bytes)
    }

    pub fn u64(&mut self) -> Option<u64> {
        self.fixed().map(u64::from_be_bytes)
    }

    /// Bytes with their length before them, at most @max, and then zeroes up to a
    /// multiple of four.
    pub fn opaque(&mut self, max: usize) -> Option<&'a [u8]> {
        let len = usize::try_from(self.u32()?).ok().filter(|&n| n <= max)?;
        let (padded, left) = self.left.split_at_checked(len.next_multiple_of(4))?;
        self.left = left;
        padded.get(..len)
    }
}

/// A message being written.
#[derive(Default)]
pub struct Writer {
    out: Vec<u8>,
}

impl Writer {
    pub fn u32(&mut self, v: u32) {
        self.out.extend_from_slice(&v.to_be_bytes());
    }

    pub fn u64(&mut self, v: u64) {
        self.out.extend_from_slice(&v.to_be_bytes());
    }

    pub fn bool(&mut self, v: bool) {
        self.u32(v.into());
    }

    /// @bytes as Reader::opaque() reads them. None of ours has 4 GiB.
    pub fn opaque(&mut self, bytes: &[u8]) {
        self.u32(u32::try_from(bytes.len()).unwrap_or(u32::MAX));
        self.out.extend_from_slice(bytes);
        self.out.resize(self.out.len().next_multiple_of(4), 0);
    }

    pub fn append(&mut self, other: &Writer) {
        self.out.extend_from_slice(&other.out);
    }

    pub fn len(&self) -> usize {
        self.out.len()
    }

    pub fn is_empty(&self) -> bool {
        self.out.is_empty()
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.out
    }
}

/// In a fragment's header: no other follows it in this message. The rest is its length.
const LAST: u32 = 1 << 31;

/// The next message of @from, None at its end. One of more than @max bytes is an error:
/// what follows it cannot be found without reading it.
pub fn read_message(from: &mut impl Read, max: usize) -> io::Result<Option<Vec<u8>>> {
    let mut message = Vec::new();
    loop {
        let mut header = [0; 4];
        if message.is_empty() && from.read(&mut header[..1])? == 0 {
            return Ok(None);
        }
        let had = usize::from(message.is_empty());
        from.read_exact(&mut header[had..])?;
        let header = u32::from_be_bytes(header);
        let len = (header & !LAST) as usize;
        // an empty one could be followed by any number of them
        if len == 0 || len > max.saturating_sub(message.len()) {
            let why = format!("a message with a part of {len} bytes, or of more than {max}");
            return Err(io::Error::new(io::ErrorKind::InvalidData, why));
        }
        let start = message.len();
        message.resize(start + len, 0);
        from.read_exact(&mut message[start..])?;
        if header & LAST != 0 {
            return Ok(Some(message));
        }
    }
}

/// @message to @to, in one part.
pub fn write_message(to: &mut impl Write, message: &[u8]) -> io::Result<()> {
    let len = u32::try_from(message.len()).ok().filter(|n| n & LAST == 0);
    let len = len.ok_or(io::ErrorKind::InvalidInput)?;
    to.write_all(&(LAST | len).to_be_bytes())?;
    to.write_all(message)
}

const CALL: u32 = 0;
const REPLY: u32 = 1;
const RPC_VERSION: u32 = 2;
const AUTH_NONE: u32 = 0;
pub const AUTH_SYS: u32 = 1;
/// The most bytes of a credential (RFC 5531, section 8.2).
const MAX_AUTH: usize = 400;
const MAX_MACHINE_NAME: usize = 255;

/// A call that came in.
pub struct Call<'a> {
    id: u32,
    pub program: u32,
    pub version: u32,
    pub procedure: u32,
    /// The user that the caller says it is, if it says so.
    pub uid: Option<u32>,
    pub args: Reader<'a>,
}

/// Why a call was not done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    NoProgram,
    /// Only this version is there.
    Version(u32),
    NoProcedure,
    /// The arguments are not those of the procedure.
    Garbage,
}

/// What is wrong with a message that is no call.
#[derive(Debug, PartialEq, Eq)]
pub enum NoCall {
    /// To be answered with this.
    Denied(Vec<u8>),
    /// Nothing is known of it, not even whom to answer.
    Noise,
}

impl<'a> Call<'a> {
    pub fn parse(message: &'a [u8]) -> Result<Self, NoCall> {
        let mut args = Reader::new(message);
        let mut next = || args.u32().ok_or(NoCall::Noise);
        let (id, kind, rpc) = (next()?, next()?, next()?);
        if kind != CALL {
            return Err(NoCall::Noise);
        }
        if rpc != RPC_VERSION {
            // 0: the version of RPC is not known; the lowest and the highest that is
            return Err(denied(id, &[0, RPC_VERSION, RPC_VERSION]));
        }
        let (program, version, procedure) = (next()?, next()?, next()?);
        // 1: refused for the credential; 1: it is broken
        let broken = || denied(id, &[1, 1]);
        let flavor = args.u32().ok_or_else(broken)?;
        let credential = args.opaque(MAX_AUTH).ok_or_else(broken)?;
        let uid = match flavor {
            AUTH_NONE => None,
            AUTH_SYS => Some(uid(credential).ok_or_else(broken)?),
            // 1: refused for the credential; 5: it is too weak, for want of a better word
            _ => return Err(denied(id, &[1, 5])),
        };
        let _verifier = args.u32().ok_or_else(broken)?;
        args.opaque(MAX_AUTH).ok_or_else(broken)?;
        Ok(Call {
            id,
            program,
            version,
            procedure,
            uid,
            args,
        })
    }

    /// The message that answers it with @result.
    pub fn reply(&self, result: Result<Writer, Refusal>) -> Vec<u8> {
        let mut out = Writer::default();
        // accepted, with an empty verifier
        for v in [self.id, REPLY, 0, AUTH_NONE, 0] {
            out.u32(v);
        }
        match result {
            Ok(result) => {
                out.u32(0);
                out.append(&result);
            }
            Err(Refusal::NoProgram) => out.u32(1),
            Err(Refusal::Version(only)) => [2, only, only].into_iter().for_each(|v| out.u32(v)),
            Err(Refusal::NoProcedure) => out.u32(3),
            Err(Refusal::Garbage) => out.u32(4),
        }
        out.into_bytes()
    }
}

fn denied(id: u32, why: &[u32]) -> NoCall {
    let mut out = Writer::default();
    [id, REPLY, 1].iter().chain(why).for_each(|&v| out.u32(v));
    NoCall::Denied(out.into_bytes())
}

/// The user of the AUTH_SYS credential @c. Its groups are not needed.
fn uid(c: &[u8]) -> Option<u32> {
    let mut c = Reader::new(c);
    let _stamp = c.u32()?;
    c.opaque(MAX_MACHINE_NAME)?;
    c.u32()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_be_bytes()).collect()
    }

    #[test]
    fn what_is_written_is_read_again() {
        let mut w = Writer::default();
        w.u32(7);
        w.opaque(b"hello");
        w.u64(1 << 40);
        w.bool(true);
        w.opaque(b"");
        assert_eq!((w.len(), w.is_empty()), (4 + 4 + 8 + 8 + 4 + 4, false));
        let message = w.into_bytes();
        let mut r = Reader::new(&message);
        assert_eq!(r.u32(), Some(7));
        assert_eq!(r.opaque(5), Some(&b"hello"[..]));
        assert_eq!((r.u64(), r.u32()), (Some(1 << 40), Some(1)));
        assert_eq!((r.opaque(0), r.u32()), (Some(&b""[..]), None));
    }

    #[test]
    fn a_length_is_checked_against_the_limit_and_the_message() {
        let of = |message: &[u8], max| Reader::new(message).opaque(max).map(<[u8]>::len);
        let hello = [&words(&[5])[..], b"hello\0\0\0"].concat();
        assert_eq!(of(&hello, 5), Some(5));
        assert_eq!(of(&hello, 4), None);
        assert_eq!(of(&hello[..11], 5), None, "without its padding");
        assert_eq!(of(&words(&[u32::MAX, 0]), usize::MAX), None);
        assert_eq!(of(b"\0\0", 9), None);
    }

    #[test]
    fn a_message_comes_in_parts() {
        let mut stream = Vec::new();
        stream.extend(words(&[2]));
        stream.extend(b"ab");
        stream.extend(words(&[LAST | 1]));
        stream.extend(b"c");
        write_message(&mut stream, b"next").unwrap();
        let mut from = &stream[..];
        let mut next = || read_message(&mut from, 4).unwrap();
        assert_eq!(next().as_deref(), Some(&b"abc"[..]));
        assert_eq!(next().as_deref(), Some(&b"next"[..]));
        assert_eq!(next(), None);
    }

    #[test]
    fn a_message_too_long_empty_or_cut_is_an_error() {
        for (stream, what) in [
            (words(&[LAST | 5, 0, 0]), "too long"),
            (words(&[4, 0, LAST | 1, 0]), "too long in all"),
            (words(&[u32::MAX, 0]), "the longest there is"),
            (words(&[0, 0, 0]), "empty parts"),
            (words(&[LAST | 4]), "no body"),
            (vec![0x80, 0], "half a header"),
        ] {
            assert!(read_message(&mut &stream[..], 4).is_err(), "{what}");
        }
    }

    /// A call with the credential @flavor, @body.
    fn call(flavor: u32, body: &[u8]) -> Vec<u8> {
        let mut w = Writer::default();
        [9, CALL, RPC_VERSION, 100, 3, 6, flavor]
            .into_iter()
            .for_each(|v| w.u32(v));
        w.opaque(body);
        w.u32(AUTH_NONE);
        w.opaque(b"");
        w.u32(77);
        w.into_bytes()
    }

    fn sys(uid: u32) -> Vec<u8> {
        let mut w = Writer::default();
        w.u32(1);
        w.opaque(b"a-mac");
        [uid, 20, 0].into_iter().for_each(|v| w.u32(v));
        w.into_bytes()
    }

    #[test]
    fn a_call_says_who_wants_what() {
        let message = call(AUTH_SYS, &sys(501));
        let mut c = Call::parse(&message).ok().unwrap();
        assert_eq!((c.program, c.version, c.procedure), (100, 3, 6));
        assert_eq!(
            (c.uid, c.args.u32(), c.args.u32()),
            (Some(501), Some(77), None)
        );
        assert_eq!(Call::parse(&call(AUTH_NONE, b"")).ok().unwrap().uid, None);

        let mut result = Writer::default();
        result.u32(5);
        assert_eq!(c.reply(Ok(result)), words(&[9, 1, 0, 0, 0, 0, 5]));
        assert_eq!(c.reply(Err(Refusal::Garbage)), words(&[9, 1, 0, 0, 0, 4]));
        let version = c.reply(Err(Refusal::Version(3)));
        assert_eq!(version, words(&[9, 1, 0, 0, 0, 2, 3, 3]));
    }

    #[test]
    fn what_is_no_call_is_denied_or_noise() {
        let of = |message: &[u8]| Call::parse(message).err();
        let denied = |why: &[u32]| {
            let head = [9, 1, 1].iter().chain(why).copied().collect::<Vec<_>>();
            Some(NoCall::Denied(words(&head)))
        };
        assert_eq!(of(b""), Some(NoCall::Noise));
        assert_eq!(of(&words(&[9, 0])), Some(NoCall::Noise));
        assert_eq!(of(&words(&[9, REPLY, 2, 0, 0, 0])), Some(NoCall::Noise));
        assert_eq!(of(&words(&[9, CALL, 3])), denied(&[0, 2, 2]));
        // Kerberos
        assert_eq!(of(&call(6, b"")), denied(&[1, 5]));
        assert_eq!(of(&call(AUTH_SYS, b"")), denied(&[1, 1]));
        assert_eq!(of(&call(AUTH_SYS, &[0; 401])), denied(&[1, 1]));
        // however short it is cut, it is no call and no crash
        let whole = call(AUTH_SYS, &sys(501));
        let head = whole.len() - 4;
        assert!((0..head).all(|n| of(&whole[..n]).is_some()));
        assert!(of(&whole[..head]).is_none());
    }
}
