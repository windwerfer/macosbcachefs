// SPDX-License-Identifier: GPL-2.0
//! `bcm mount`: an image as a folder of this Mac. macOS mounts it with its own NFS
//! client; nfs.rs answers that over a local socket, so no network is involved and
//! nothing has to be installed.
//!
//! Only the thread that opened the image touches it. The others carry messages: one
//! takes connections, one for each connection reads calls and writes answers, one
//! waits for Ctrl-C, one runs mount_nfs and umount and looks whether the mount is there.
//!
//! Who gets in: the socket is in a new folder that only its owner may enter, and
//! what the kernel says of the user behind a call is checked by nfs.rs.

use crate::nfs::{MAX_CALL, Owner, Server};
use crate::report::Report;
use crate::walk::{Tree, host_shown};
use crate::{host, write_out};
use bcm_core::error::{Class, Error, Result};
use bcm_core::rpc::{read_message, write_message};
use nix::sys::signal::{SigSet, Signal, raise};
use rustix::process::{getgid, getpgrp, getuid};
use rustix::termios::{LocalModes, OptionalActions, Termios, tcgetattr, tcgetpgrp, tcsetattr};
use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::fs::{DirBuilder, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::thread;
use std::time::{Duration, Instant};

/// How the kernel mounts it. Not `soft`: a call then fails after 30 s at most, and after
/// ever less, down to 3 s, the more calls had to wait (`maxtime` in nfs_request_timer(),
/// nfs_socket.c, NFS-327.140.2), so a disk that has to start would make good files
/// fail. `deadtimeout` is what ends the waiting when bcm is gone: 5 s without an answer
/// and then this many without any more, and macOS gives the mount up. `intr`: a program that
/// waits can be ended. `locallocks`: the server has no locks. `actimeo`: the image does
/// not change, so what was once asked stays right.
const OPTIONS: &str = "vers=3,proto=ticotsord,ro,intr,locallocks,nosuid,nodev,\
                       retrycnt=0,deadtimeout=120,actimeo=3600,rsize=262144";

/// The kernel uses one connection, and mount_nfs and umount short ones.
const MAX_CONNECTIONS: usize = 8;

/// How long a new connection may be silent before its first call: it keeps others out.
/// One of the kernel's begins with a call, and may be silent for hours after it.
const FIRST_CALL: Duration = Duration::from_secs(10);

/// How long there may still be calls after the client said that it unmounted.
const AFTER_UNMOUNT: Duration = Duration::from_secs(2);

/// The longest path of a socket on macOS, without the zero at its end.
const MAX_SOCKET_PATH: usize = 103;

/// What the thread with the image waits for.
enum Event {
    /// A call, and where its answer goes.
    Call(Vec<u8>, SyncSender<Option<Vec<u8>>>),
    /// The mount failed, or is over.
    End(Result<()>),
    /// The mount is not there any more: this error, if the client did not say so.
    Gone(Error),
}

/// The signals that end the mount. A thread that does not wait for them must have them
/// blocked, or the first one ends the process and leaves the mount without a server.
pub fn signals() -> SigSet {
    let mut set = SigSet::empty();
    for s in [Signal::SIGINT, Signal::SIGTERM, Signal::SIGHUP] {
        set.add(s);
    }
    set
}

/// Takes signals() for the whole process on a thread of its own, as all others have them
/// blocked.
struct Stops {
    /// Who gets them. As long as nobody does, one ends the process.
    to: Arc<Mutex<Option<Sender<Signal>>>>,
}

impl Stops {
    /// Blocks signals(), also for the threads that the engine starts later. That one still
    /// ends the process at once is for the open: it can take long, or ask for a passphrase.
    fn new() -> Result<Self> {
        let blocked = signals().thread_block();
        blocked.map_err(|e| host("signals", &e.into()))?;
        let to = Arc::new(Mutex::new(None::<Sender<Signal>>));
        let (shared, terminal) = (to.clone(), Terminal::now());
        start("signals", move || {
            while let Ok(signal) = signals().wait() {
                // held until the process has ended: no mount begins in between
                match &*shared.lock().unwrap_or_else(PoisonError::into_inner) {
                    Some(to) => {
                        // an error: the mount is over, and so is the process soon
                        let _ = to.send(signal);
                    }
                    None => end_process(signal, &terminal),
                }
            }
        })?;
        Ok(Stops { to })
    }

    /// From here on they come here.
    fn take(&self) -> Receiver<Signal> {
        let (to, stops) = channel();
        *self.to.lock().unwrap_or_else(PoisonError::into_inner) = Some(to);
        stops
    }
}

/// Ends the process as @signal does where it is not blocked. Comes back if it is ignored,
/// as SIGHUP is after `nohup`.
fn end_process(signal: Signal, terminal: &Terminal) {
    terminal.restore();
    let mut only = SigSet::empty();
    only.add(signal);
    if only.thread_unblock().is_ok() {
        let _ = raise(signal);
        let _ = only.thread_block();
    }
}

/// The settings of the terminal on stdin, if it is one.
struct Terminal(Option<Termios>);

impl Terminal {
    fn now() -> Self {
        Terminal(tcgetattr(io::stdin()).ok())
    }

    /// Sets them again if a prompt for a passphrase turned the echo off. Not from the
    /// background, where they are another program's.
    fn restore(&self) {
        let Some(old) = &self.0 else {
            return;
        };
        let echo = |t: &Termios| t.local_modes.contains(LocalModes::ECHO);
        let quiet = Self::now().0.is_some_and(|now| echo(old) && !echo(&now));
        if quiet && tcgetpgrp(io::stdin()).is_ok_and(|group| group == getpgrp()) {
            let _ = tcsetattr(io::stdin(), OptionalActions::Flush, old);
        }
    }
}

/// What `bcm mount` can do before it opens the image.
pub struct Mount {
    /// Where the image is to appear; None if someone else mounts it.
    folder: Option<PathBuf>,
    stops: Stops,
}

impl Mount {
    /// To be made before the engine starts a thread: see Stops.
    pub fn new(folder: Option<PathBuf>) -> Result<Self> {
        let folder = match folder {
            Some(_) if !cfg!(target_os = "macos") => {
                let why = "bcm mounts on macOS only; without a folder it serves the image";
                return Err(Error::new(Class::Usage, why));
            }
            Some(f) => Some(f.canonicalize().map_err(|e| host(host_shown(&f), &e))?),
            None => None,
        };
        let stops = Stops::new()?;
        Ok(Mount { folder, stops })
    }

    /// Serves @img until it is unmounted or a signal comes.
    pub fn serve(self, img: &dyn Tree, out: &mut dyn Write, report: &mut Report<'_>) -> Result<()> {
        // before there is anything to remove
        let stops = self.stops.take();
        let (secret, socket) = (random()?, Socket::new(&std::env::temp_dir())?);
        let (to, events, open) = socket.listen()?;
        if self.folder.is_none() {
            let args = socket.mount_args(Path::new("FOLDER"));
            let args: Vec<_> = args.iter().map(|a| quoted(a)).collect();
            write_out(out, format!("{MOUNT_NFS} {}\n", args.join(" ")).as_bytes())?;
            out.flush().map_err(|e| host("standard output", &e))?;
        }
        let mounting = self.folder.map(|folder| Mounting {
            args: socket.mount_args(&folder),
            source: socket.source(),
            folder,
        });
        start("mount", move || {
            let over = keep(&ThisMac::default(), mounting, &stops, &open);
            let _ = to.send(over.unwrap_or_else(|e| Event::End(Err(e))));
        })?;
        let owner = Owner {
            uid: getuid().as_raw(),
            gid: getgid().as_raw(),
        };
        answer_all(&mut Server::new(img, owner, secret, report), &events)
    }
}

/// Answers calls until the mount is over.
fn answer_all(server: &mut Server<'_, '_>, events: &Receiver<Event>) -> Result<()> {
    let mut end: Option<Instant> = None;
    loop {
        let event = match end.map(|t| t.saturating_duration_since(Instant::now())) {
            None => events.recv().ok(),
            Some(left) if left.is_zero() => None,
            Some(left) => events.recv_timeout(left).ok(),
        };
        match event {
            Some(Event::Call(call, answer)) => {
                // it is not waited for if its connection has ended
                let _ = answer.send(server.answer(&call));
                if server.unmounted() && end.is_none() {
                    end = Some(Instant::now() + AFTER_UNMOUNT);
                }
            }
            Some(Event::End(end)) => return end,
            Some(Event::Gone(_)) if server.unmounted() => return Ok(()),
            Some(Event::Gone(why)) => return Err(why),
            None => return Ok(()),
        }
    }
}

/// Random bytes from the kernel.
fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    let read = File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes));
    read.map_err(|e| host("/dev/urandom", &e))?;
    Ok(bytes)
}

fn start(name: &str, run: impl FnOnce() + Send + 'static) -> Result<()> {
    let thread = thread::Builder::new().name(name.into()).spawn(run);
    thread.map(|_| ()).map_err(|e| host("a new thread", &e))
}

/// A socket in a folder of its own; both are removed at the end.
struct Socket {
    folder: PathBuf,
    /// Its path, as text: mount_nfs takes it as a part of its arguments.
    path: String,
}

impl Socket {
    fn new(parent: &Path) -> Result<Self> {
        let name = format!("bcm-{:016x}", u64::from_ne_bytes(random()?));
        let folder = parent.join(name);
        let path = folder.join("nfs");
        // `,` and `:` end a path in mount_nfs's arguments
        let usable = |p: &&str| p.len() <= MAX_SOCKET_PATH && !p.contains([',', ':', '<', '>']);
        let path = path.to_str().filter(usable).ok_or_else(|| {
            let why = "too long for a socket, or has a character that mount_nfs does not take: \
                       set TMPDIR to another folder";
            Error::new(Class::HostIo, format!("{}: {why}", host_shown(&path)))
        })?;
        let path = path.to_owned();
        // an error if it is there
        let made = DirBuilder::new().mode(0o700).create(&folder);
        made.map_err(|e| host(host_shown(&folder), &e))?;
        Ok(Socket { folder, path })
    }

    /// The calls that come in, a way to add other events, and what counts the open
    /// connections, and one more.
    fn listen(&self) -> Result<(SyncSender<Event>, Receiver<Event>, Weak<()>)> {
        let listener = UnixListener::bind(&self.path);
        let listener = listener.map_err(|e| host(host_shown(Path::new(&self.path)), &e))?;
        let (to, events) = sync_channel(MAX_CONNECTIONS);
        let (calls, open) = (to.clone(), Arc::new(()));
        let count = Arc::downgrade(&open);
        start("connections", move || accept(&listener, &calls, &open))?;
        Ok((to, events, count))
    }

    /// What the kernel calls this server.
    fn source(&self) -> String {
        format!("<{}>:/", self.path)
    }

    /// What mount_nfs is to be given to mount it at @folder.
    fn mount_args(&self, folder: &Path) -> Vec<OsString> {
        let path = &self.path;
        vec![
            "-o".into(),
            format!("{OPTIONS},port={path},mountport={path}").into(),
            self.source().into(),
            folder.into(),
        ]
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_dir(&self.folder);
    }
}

/// @arg as a shell takes it.
fn quoted(arg: &OsStr) -> String {
    format!("'{}'", arg.to_string_lossy().replace('\'', r"'\''"))
}

/// Takes connections, for as long as the process lives. Each has a part in @open.
fn accept(listener: &UnixListener, events: &SyncSender<Event>, open: &Arc<()>) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            // too many open files, say: that can pass
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        if Arc::strong_count(open) > MAX_CONNECTIONS {
            continue;
        }
        let (counted, events) = (open.clone(), events.clone());
        // without a thread it is closed, and the client tries again
        let _ = start("connection", move || {
            // whatever ended it, there is nobody to tell
            let _ = connection(&stream, &events, FIRST_CALL);
            drop(counted);
        });
    }
}

/// Carries the calls of @stream to @events and the answers back, one after the other. An
/// error if the first does not come within @first.
fn connection(stream: &UnixStream, events: &SyncSender<Event>, first: Duration) -> io::Result<()> {
    // macOS refuses to set it if the other end has closed: then there is nothing to wait for
    let _ = stream.set_read_timeout(Some(first));
    let mut called = false;
    let (mut from, mut to) = (BufReader::new(stream), BufWriter::new(stream));
    while let Some(call) = read_message(&mut from, MAX_CALL)? {
        let gone = || io::Error::from(io::ErrorKind::BrokenPipe);
        let (answer_to, answer) = sync_channel(1);
        let sent = events.send(Event::Call(call, answer_to));
        sent.map_err(|_| gone())?;
        // no answer: it was no call
        let answer = answer.recv().ok().flatten().ok_or_else(gone)?;
        write_message(&mut to, &answer)?;
        to.flush()?;
        if !called {
            let _ = stream.set_read_timeout(None);
            called = true;
        }
    }
    Ok(())
}

const MOUNT_NFS: &str = "/sbin/mount_nfs";
const UMOUNT: &str = "/sbin/umount";
const MOUNT: &str = "/sbin/mount";

/// What keep() needs of macOS. A test has another.
trait Mac {
    /// How long until it is looked again whether the mount is still there: without a
    /// connection, of which the kernel holds one as long as it is mounted, and with one.
    const OFTEN: Duration;
    const SELDOM: Duration;

    /// Runs @program to its end.
    fn run(&self, program: &str, args: &[OsString]) -> Result<ExitStatus>;

    /// What /sbin/mount prints; None if it does not say.
    fn mounts(&self) -> Option<Vec<u8>>;
}

/// This one, with the answer of /sbin/mount that is still to come.
#[derive(Default)]
struct ThisMac {
    asked: RefCell<Option<Receiver<io::Result<Output>>>>,
}

/// How long /sbin/mount may take. It asks each mount something, and one can hang.
const TABLE: Duration = Duration::from_secs(5);

impl Mac for ThisMac {
    const OFTEN: Duration = Duration::from_secs(5);
    const SELDOM: Duration = Duration::from_secs(60);

    /// The program has signals() blocked too: Ctrl-C does not end it half way.
    fn run(&self, program: &str, args: &[OsString]) -> Result<ExitStatus> {
        let status = Command::new(program).args(args).status();
        status.map_err(|e| host(program, &e))
    }

    fn mounts(&self) -> Option<Vec<u8>> {
        let mut asked = self.asked.borrow_mut();
        if asked.is_none() {
            let (to, answer) = channel();
            let started = start("mount table", move || {
                let _ = to.send(Command::new(MOUNT).output());
            });
            started.ok()?;
            *asked = Some(answer);
        }
        let answer = asked.as_ref()?.recv_timeout(TABLE);
        if !matches!(answer, Err(RecvTimeoutError::Timeout)) {
            *asked = None;
        }
        let table = answer.ok()?.ok()?;
        table.status.success().then_some(table.stdout)
    }
}

/// What is known of our mount.
#[derive(Debug, PartialEq, Eq)]
enum Place {
    There,
    /// Something else is mounted over it, and umount would take that.
    Covered,
    Gone,
}

/// Where the mount of @source is in @table: a line `SOURCE on FOLDER (KIND, ...)` for each
/// mount, a later one over an earlier one. No other has our @source: its socket's name is
/// a random number.
fn place(table: &[u8], source: &str) -> Place {
    let mut lines = table.split(|&b| b == b'\n');
    let ours = lines.find_map(|l| {
        let at = l.strip_prefix(source.as_bytes())?;
        at.starts_with(b" on ").then_some(at)
    });
    let Some(ours) = ours else {
        return Place::Gone;
    };
    // ` on FOLDER (`
    let end = ours.windows(2).rposition(|w| w == b" (");
    let folder = end.map_or(ours, |n| &ours[..n + 2]);
    match lines.any(|l| l.windows(folder.len()).any(|w| w == folder)) {
        true => Place::Covered,
        false => Place::There,
    }
}

/// What is to be mounted.
struct Mounting {
    /// For mount_nfs.
    args: Vec<OsString>,
    /// What the kernel calls the server.
    source: String,
    folder: PathBuf,
}

/// Mounts, and unmounts when one of @stops comes; without a mount it only waits for one.
/// Gives what the server is to be told. @open counts the connections, and one more.
fn keep<M: Mac>(
    mac: &M,
    mounting: Option<Mounting>,
    stops: &Receiver<Signal>,
    open: &Weak<()>,
) -> Result<Event> {
    let over = Event::End(Ok(()));
    let Some(mounting) = mounting else {
        // an error: none can come any more
        let _ = stops.recv();
        return Ok(over);
    };
    if stops.try_recv().is_ok() {
        return Ok(over);
    }
    let Mounting { args, source, .. } = mounting;
    let folder = host_shown(&mounting.folder);
    let error = |why: String| Error::new(Class::HostIo, format!("{folder}: {why}"));
    let status = mac.run(MOUNT_NFS, &args)?;
    if !status.success() {
        return Err(error(format!("{MOUNT_NFS}: {status}")));
    }
    say(&format!(
        "mounted at {folder}, read-only; Ctrl-C or ejecting it in Finder ends it"
    ));
    let mut asked = false;
    let mut looked = Instant::now();
    loop {
        let stop = match stops.recv_timeout(M::OFTEN) {
            Ok(signal) => Some(signal),
            Err(RecvTimeoutError::Timeout) => {
                if open.strong_count() > 1 && looked.elapsed() < M::SELDOM {
                    continue;
                }
                None
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(error("no signal can end it any more".into()));
            }
        };
        let place = mac.mounts().map(|table| place(&table, &source));
        looked = Instant::now();
        if place == Some(Place::Gone) {
            return Ok(Event::Gone(error(
                "no longer mounted: it was unmounted by force, or macOS gave it up".into(),
            )));
        }
        let Some(stop) = stop else {
            continue;
        };
        let force = asked || stop != Signal::SIGINT;
        asked = true;
        if place == Some(Place::Covered) {
            let why = "something else is mounted over it: unmount that first";
            if force {
                let left = "it stays there, without what is in it, until you unmount it too";
                return Err(error(format!("{why}; {left}")));
            }
            say(&format!("{folder}: {why}, then press Ctrl-C again"));
            continue;
        }
        // Not the folder: if the mount has just gone, that could be another's. umount looks
        // for this name first, in the list of all mounts (umountfs() in umount.c)
        let mut args = vec![OsString::from(&source)];
        if force {
            args.insert(0, "-f".into());
        }
        let status = mac.run(UMOUNT, &args)?;
        if status.success() {
            return Ok(over);
        }
        if force {
            return Err(error(format!("{UMOUNT}: {status}")));
        }
        say("still in use: close what uses it and press Ctrl-C again; that ends it in any case");
    }
}

/// A line on stderr. Nothing depends on whether it could be written.
fn say(what: &str) {
    let _ = writeln!(io::stderr(), "bcm: {what}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ended;
    use crate::test_tree::TestTree;
    use bcm_core::rpc::{Reader, Writer};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::ExitStatusExt;

    /// Ends the server if its client fails: the test would wait for ever.
    struct Panicking(SyncSender<Event>);

    impl Drop for Panicking {
        fn drop(&mut self) {
            if thread::panicking() {
                let _ = self.0.send(Event::End(Ok(())));
            }
        }
    }

    /// A server of a small tree, what @client does with it on another thread, and how the
    /// server ended.
    fn served(client: impl FnOnce(&str, &SyncSender<Event>) + Send + 'static) -> (i32, String) {
        let img = TestTree::new().file("f", b"hello");
        let socket = Socket::new(&std::env::temp_dir()).unwrap();
        let (to, events, _) = socket.listen().unwrap();
        let path = socket.path.clone();
        let client = thread::spawn(move || {
            let to = Panicking(to);
            client(&path, &to.0);
        });
        let ended = ended(|report| {
            let owner = Owner { uid: 501, gid: 20 };
            answer_all(&mut Server::new(&img, owner, [7; 16], report), &events)
        });
        client.join().unwrap();
        ended
    }

    /// A call of the user 501 without arguments, or with those in @args.
    fn call(program: u32, version: u32, procedure: u32, args: &[u8]) -> Vec<u8> {
        let mut user = Writer::default();
        [0, 0, 501, 20, 0].into_iter().for_each(|v| user.u32(v));
        let mut w = Writer::default();
        let head = [5, 0, 2, program, version, procedure, 1];
        head.into_iter().for_each(|v| w.u32(v));
        w.opaque(&user.into_bytes());
        [0, 0].into_iter().for_each(|v| w.u32(v));
        [&w.into_bytes()[..], args].concat()
    }

    /// The answer to @call on @stream after its head, if there is one.
    fn ask(mut stream: &UnixStream, call: &[u8]) -> Option<Vec<u8>> {
        write_message(&mut stream, call).ok()?;
        let answer = read_message(&mut stream, usize::MAX).ok()??;
        assert_eq!(Reader::new(&answer).u32(), Some(5));
        Some(answer[24..].to_vec())
    }

    #[test]
    fn it_serves_several_connections_until_it_is_unmounted() {
        let (code, said) = served(|path, _| {
            let of = || UnixStream::connect(path).unwrap();
            let (one, two) = (of(), of());
            let mut root = Writer::default();
            root.opaque(b"/");
            let mounted = ask(&one, &call(100_005, 3, 1, &root.into_bytes())).unwrap();
            let handle = &mounted[4..36];
            for stream in [&two, &one, &two] {
                let attributes = ask(stream, &call(100_003, 3, 1, handle)).unwrap();
                assert_eq!(attributes[..8], [0, 0, 0, 0, 0, 0, 0, 2]);
            }
            ask(&one, &call(100_005, 1, 3, b"")).unwrap();
            // a last call is still answered
            ask(&two, &call(100_003, 3, 0, b"")).unwrap();
        });
        assert_eq!((code, said.as_str()), (0, ""));
    }

    #[test]
    fn a_bad_connection_ends_and_the_others_go_on() {
        let (code, _) = served(|path, to| {
            let good = UnixStream::connect(path).unwrap();
            let null = call(100_003, 3, 0, b"");
            ask(&good, &null).unwrap();
            for bad in [vec![0; MAX_CALL + 1], b"no call".to_vec()] {
                let stream = UnixStream::connect(path).unwrap();
                assert_eq!(ask(&stream, &bad), None);
            }
            // cut in the middle
            let cut = UnixStream::connect(path).unwrap();
            (&cut).write_all(&[0x80, 0, 1, 0, 1, 2]).unwrap();
            drop(cut);
            // more than there may be: some are closed at once, and none does harm
            let many: Vec<_> = (0..MAX_CONNECTIONS * 2)
                .map(|_| UnixStream::connect(path).unwrap())
                .collect();
            let answered = many.iter().filter(|s| ask(s, &null).is_some()).count();
            assert!(answered < MAX_CONNECTIONS, "{answered}");
            drop(many);
            ask(&good, &null).unwrap();
            to.send(Event::End(Ok(()))).unwrap();
        });
        assert_eq!(code, 0);
    }

    #[test]
    fn a_mount_that_fails_ends_the_server() {
        let (code, said) = served(|_, to| {
            let failed = Error::new(Class::HostIo, "mount_nfs: exit status: 1");
            to.send(Event::End(Err(failed))).unwrap();
        });
        assert_eq!(
            (code, said.as_str()),
            (3, "bcm: mount_nfs: exit status: 1\n")
        );
    }

    #[test]
    fn a_mount_that_is_gone_is_an_error_unless_the_client_said_so() {
        let gone = || Event::Gone(Error::new(Class::HostIo, "/m: no longer mounted"));
        let (code, said) = served(move |_, to| to.send(gone()).unwrap());
        assert_eq!((code, said.as_str()), (3, "bcm: /m: no longer mounted\n"));
        let (code, said) = served(move |path, to| {
            let stream = UnixStream::connect(path).unwrap();
            ask(&stream, &call(100_005, 3, 3, b"")).unwrap();
            to.send(gone()).unwrap();
        });
        assert_eq!((code, said.as_str()), (0, ""));
    }

    #[test]
    fn a_connection_may_be_silent_only_after_its_first_call() {
        const LIMIT: Duration = Duration::from_millis(50);
        let (to, events) = sync_channel(1);
        let (_client, stream) = UnixStream::pair().unwrap();
        let e = connection(&stream, &to, LIMIT).unwrap_err();
        // which of them depends on the system
        let timeouts = [io::ErrorKind::WouldBlock, io::ErrorKind::TimedOut];
        assert!(timeouts.contains(&e.kind()), "{e}");

        let (client, stream) = UnixStream::pair().unwrap();
        let served = thread::spawn(move || connection(&stream, &to, LIMIT));
        for _ in 0..2 {
            write_message(&mut &client, b"call").unwrap();
            let Ok(Event::Call(_, answer)) = events.recv() else {
                panic!("no call");
            };
            answer.send(Some(b"answer".to_vec())).unwrap();
            let answer = read_message(&mut &client, 9).unwrap();
            assert_eq!(answer.as_deref(), Some(&b"answer"[..]));
            thread::sleep(LIMIT * 3);
        }
        drop(client);
        served.join().unwrap().unwrap();
    }

    const SOURCE: &str = "</tmp/bcm-1/nfs>:/";
    const ROOT: &str = "/dev/disk1s1 on / (apfs, sealed, local, read-only, journaled)\n";
    const OURS: &str = "</tmp/bcm-1/nfs>:/ on /Volumes/a (b) (nfs, nodev, nosuid, read-only)\n";
    const OTHER: &str = "</tmp/bcm-2/nfs>:/ on /Volumes/a (b) (nfs, nodev, nosuid, read-only)\n";

    #[test]
    fn our_mount_is_found_by_its_source() {
        for (table, want) in [
            (vec![ROOT, OURS], Place::There),
            (vec![ROOT], Place::Gone),
            (vec![], Place::Gone),
            // another one at the same folder, instead of ours and over it
            (vec![ROOT, OTHER], Place::Gone),
            (vec![ROOT, OURS, OTHER], Place::Covered),
            (vec![ROOT, OTHER, OURS], Place::There),
            (vec![OURS, "/dev/disk4 on /Volumes/a (hfs)\n"], Place::There),
        ] {
            assert_eq!(place(table.concat().as_bytes(), SOURCE), want, "{table:?}");
        }
        assert_eq!(place(OURS.as_bytes(), "</tmp/bcm-1/nfs>:"), Place::Gone);
    }

    /// A Mac with these mounts, on which the first umounts @fail. The @signals come while
    /// it mounts.
    struct Fake {
        mounts: Option<String>,
        fail: usize,
        signals: Vec<Signal>,
        to: Sender<Signal>,
        ran: RefCell<Vec<String>>,
    }

    impl Mac for Fake {
        const OFTEN: Duration = Duration::from_millis(1);
        const SELDOM: Duration = Duration::from_secs(3600);

        fn run(&self, program: &str, args: &[OsString]) -> Result<ExitStatus> {
            if program == MOUNT_NFS {
                self.signals.iter().for_each(|&s| self.to.send(s).unwrap());
            }
            let args: Vec<_> = args.iter().map(|a| a.to_str().unwrap()).collect();
            let mut ran = self.ran.borrow_mut();
            let fails = program == UMOUNT && ran.len() <= self.fail;
            ran.push(format!("{program} {}", args.join(" ")));
            Ok(ExitStatus::from_raw(i32::from(fails) << 8))
        }

        fn mounts(&self) -> Option<Vec<u8>> {
            self.mounts.clone().map(String::into_bytes)
        }
    }

    /// What keep() comes to on a Mac with @mounts when @signals come, "" if all is well,
    /// and the umounts it ran.
    fn kept(mounts: Option<&[&str]>, fail: usize, signals: &[Signal]) -> (String, Vec<String>) {
        let (to, stops) = channel();
        let mac = Fake {
            mounts: mounts.map(|m| m.concat()),
            fail,
            signals: signals.to_vec(),
            to,
            ran: RefCell::default(),
        };
        let mounting = Mounting {
            args: vec!["mounted".into()],
            source: SOURCE.into(),
            folder: "/m".into(),
        };
        // without a signal there is no connection either
        let open = Arc::new(());
        let _connection = (!signals.is_empty()).then(|| open.clone());
        let over = keep(&mac, Some(mounting), &stops, &Arc::downgrade(&open));
        let said = match over {
            Ok(Event::End(Ok(()))) => String::new(),
            Ok(Event::Gone(e)) => format!("gone: {}", e.msg),
            Ok(_) => "another event".into(),
            Err(e) => e.msg,
        };
        let mut ran = mac.ran.into_inner();
        assert_eq!(ran.remove(0), "/sbin/mount_nfs mounted");
        (said, ran)
    }

    #[test]
    fn a_signal_unmounts_our_mount_and_no_other() {
        use Signal::{SIGHUP, SIGINT, SIGTERM};
        let plain = format!("/sbin/umount {SOURCE}");
        let force = format!("/sbin/umount -f {SOURCE}");
        let well = |ran: &[&String]| -> (String, Vec<String>) {
            (String::new(), ran.iter().copied().cloned().collect())
        };
        let ours = Some(&[ROOT, OURS][..]);
        assert_eq!(kept(ours, 0, &[SIGINT]), well(&[&plain]));
        assert_eq!(kept(ours, 1, &[SIGINT, SIGINT]), well(&[&plain, &force]));
        assert_eq!(kept(ours, 0, &[SIGTERM]), well(&[&force]));
        assert_eq!(kept(ours, 0, &[SIGHUP]), well(&[&force]));
        // not known what is mounted: by its name it is no other
        assert_eq!(kept(None, 0, &[SIGTERM]), well(&[&force]));
        let (said, ran) = kept(ours, 1, &[SIGTERM]);
        assert_eq!(said, "/m: /sbin/umount: exit status: 1");
        assert_eq!(ran, [force]);

        let (said, ran) = kept(Some(&[ROOT, OTHER]), 0, &[SIGTERM]);
        assert!(said.starts_with("gone: /m: no longer mounted"), "{said}");
        assert!(ran.is_empty(), "{ran:?}");
        let (said, ran) = kept(Some(&[ROOT, OURS, OTHER]), 0, &[SIGINT, SIGINT]);
        assert!(
            said.starts_with("/m: something else is mounted over it"),
            "{said}"
        );
        assert!(ran.is_empty(), "{ran:?}");
    }

    #[test]
    fn a_mount_that_someone_else_ended_is_noticed_without_a_signal() {
        let (said, ran) = kept(Some(&[ROOT]), 0, &[]);
        assert!(said.starts_with("gone: /m: no longer mounted"), "{said}");
        assert!(ran.is_empty(), "{ran:?}");
    }

    #[test]
    fn a_signal_before_the_mount_spares_it() {
        for folder in [Some("/m"), None] {
            let mounting = folder.map(|folder| Mounting {
                args: Vec::new(),
                source: SOURCE.into(),
                folder: folder.into(),
            });
            let (to, stops) = channel();
            to.send(Signal::SIGTERM).unwrap();
            let mac = Fake {
                mounts: None,
                fail: 0,
                signals: Vec::new(),
                to,
                ran: RefCell::default(),
            };
            let over = keep(&mac, mounting, &stops, &Weak::new());
            assert!(matches!(over, Ok(Event::End(Ok(())))));
            assert!(mac.ran.into_inner().is_empty());
        }
    }

    #[test]
    fn only_its_owner_gets_to_the_socket_and_nothing_is_left_of_it() {
        let socket = Socket::new(&std::env::temp_dir()).unwrap();
        let _events = socket.listen().unwrap();
        let folder = socket.folder.clone();
        let mode = folder.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        assert!(folder.join("nfs").exists());
        drop(socket);
        assert!(!folder.exists());
    }

    #[test]
    fn a_path_that_mount_nfs_cannot_take_is_refused() {
        for parent in [
            "/tmp/a,b".to_owned(),
            "/tmp/a:b".to_owned(),
            "/x".repeat(60),
        ] {
            let e = Socket::new(Path::new(&parent)).err().unwrap();
            assert!(e.msg.contains("set TMPDIR"), "{}", e.msg);
        }
        assert_eq!(quoted("a 'b'".as_ref()), r"'a '\''b'\'''");
    }
}
