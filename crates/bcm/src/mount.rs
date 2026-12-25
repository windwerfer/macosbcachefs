// SPDX-License-Identifier: GPL-2.0
//! `bcm mount`: an image as a folder of this Mac. macOS mounts it with its own NFS
//! client; nfs.rs answers that over a local socket, so no network is involved and
//! nothing has to be installed.
//!
//! Only the thread that opened the image touches it. The others carry messages: one
//! takes connections, one for each connection reads calls and writes answers, one
//! runs mount_nfs and waits for Ctrl-C.
//!
//! Who gets in: the socket is in a new folder that only its owner may enter, and
//! what the kernel says of the user behind a call is checked by nfs.rs.

use crate::nfs::{MAX_CALL, Owner, Server};
use crate::report::Report;
use crate::walk::{Tree, host_shown};
use crate::{host, write_out};
use bcm_core::error::{Class, Error, Result};
use bcm_core::rpc::{read_message, write_message};
use nix::sys::signal::{SigSet, Signal};
use rustix::process::{getgid, getuid};
use std::fs::{DirBuilder, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

/// How the kernel mounts it. `soft`: when bcm is gone, an access ends with an error
/// instead of waiting for ever. `locallocks`: the server has no locks. `actimeo`: the
/// image does not change, so what was once asked stays right.
const OPTIONS: &str = "vers=3,proto=ticotsord,ro,soft,intr,locallocks,nosuid,nodev,\
                       retrycnt=0,deadtimeout=60,actimeo=3600,rsize=1048576";

/// The kernel uses one connection, and mount_nfs and umount short ones.
const MAX_CONNECTIONS: usize = 8;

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

/// What `bcm mount` can check before it opens the image.
pub struct Mount {
    /// Where the image is to appear; None if someone else mounts it.
    folder: Option<PathBuf>,
}

impl Mount {
    /// Blocks signals(), also for the threads that the engine starts later.
    pub fn new(folder: Option<PathBuf>) -> Result<Self> {
        let folder = match folder {
            Some(_) if !cfg!(target_os = "macos") => {
                let why = "bcm mounts on macOS only; without a folder it serves the image";
                return Err(Error::new(Class::Usage, why));
            }
            Some(f) => Some(f.canonicalize().map_err(|e| host(host_shown(&f), &e))?),
            None => None,
        };
        let blocked = signals().thread_block();
        blocked.map_err(|e| host("signals", &e.into()))?;
        Ok(Mount { folder })
    }

    /// Serves @img until it is unmounted or a signal comes.
    pub fn serve(self, img: &dyn Tree, out: &mut dyn Write, report: &mut Report<'_>) -> Result<()> {
        let (secret, socket) = (random()?, Socket::new(&std::env::temp_dir())?);
        let events = socket.listen()?;
        if self.folder.is_none() {
            let args = socket.mount_args(Path::new("FOLDER"));
            let args: Vec<_> = args.iter().map(|a| quoted(a)).collect();
            write_out(out, format!("{MOUNT_NFS} {}\n", args.join(" ")).as_bytes())?;
            out.flush().map_err(|e| host("standard output", &e))?;
        }
        let args = self.folder.map(|f| (socket.mount_args(&f), f));
        let to = events.0;
        start("mount", move || {
            let _ = to.send(Event::End(keep(args)));
        })?;
        let owner = Owner {
            uid: getuid().as_raw(),
            gid: getgid().as_raw(),
        };
        answer_all(&mut Server::new(img, owner, secret, report), &events.1)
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

    /// The calls that come in, and a way to add other events.
    fn listen(&self) -> Result<(SyncSender<Event>, Receiver<Event>)> {
        let listener = UnixListener::bind(&self.path);
        let listener = listener.map_err(|e| host(host_shown(Path::new(&self.path)), &e))?;
        let (to, events) = sync_channel(MAX_CONNECTIONS);
        let calls = to.clone();
        start("connections", move || accept(&listener, &calls))?;
        Ok((to, events))
    }

    /// What mount_nfs is to be given to mount it at @folder.
    fn mount_args(&self, folder: &Path) -> Vec<std::ffi::OsString> {
        let path = &self.path;
        vec![
            "-o".into(),
            format!("{OPTIONS},port={path},mountport={path}").into(),
            format!("<{path}>:/").into(),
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
fn quoted(arg: &std::ffi::OsStr) -> String {
    format!("'{}'", arg.to_string_lossy().replace('\'', r"'\''"))
}

/// Takes connections, for as long as the process lives.
fn accept(listener: &UnixListener, events: &SyncSender<Event>) {
    let open = Arc::new(());
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            // too many open files, say: that can pass
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        if Arc::strong_count(&open) > MAX_CONNECTIONS {
            continue;
        }
        let (counted, events) = (open.clone(), events.clone());
        // without a thread it is closed, and the client tries again
        let _ = start("connection", move || {
            // whatever ended it, there is nobody to tell
            let _ = connection(&stream, &events);
            drop(counted);
        });
    }
}

/// Carries the calls of @stream to @events and the answers back, one after the other.
fn connection(stream: &UnixStream, events: &SyncSender<Event>) -> io::Result<()> {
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
    }
    Ok(())
}

const MOUNT_NFS: &str = "/sbin/mount_nfs";
const UMOUNT: &str = "/sbin/umount";

/// Mounts, with these arguments for mount_nfs and at this folder, and unmounts when a
/// signal comes; without them it only waits for one. A program started here has the
/// signals blocked too: Ctrl-C does not end it half way.
fn keep(mount: Option<(Vec<std::ffi::OsString>, PathBuf)>) -> Result<()> {
    let wait = || signals().wait().map_err(|e| host("signals", &e.into()));
    let Some((args, folder)) = mount else {
        return wait().map(|_| ());
    };
    let run = |program: &str, command: &mut Command| -> Result<ExitStatus> {
        command.status().map_err(|e| host(program, &e))
    };
    let failed = |program: &str, status: ExitStatus| {
        let folder = host_shown(&folder);
        Error::new(Class::HostIo, format!("{folder}: {program}: {status}"))
    };
    let status = run(MOUNT_NFS, Command::new(MOUNT_NFS).args(args))?;
    if !status.success() {
        return Err(failed(MOUNT_NFS, status));
    }
    let shown = host_shown(&folder);
    say(&format!(
        "mounted at {shown}, read-only; Ctrl-C or ejecting it in Finder ends it"
    ));
    if wait()? == Signal::SIGINT {
        if run(UMOUNT, Command::new(UMOUNT).arg(&folder))?.success() {
            return Ok(());
        }
        say("still in use: close what uses it and press Ctrl-C again; that ends it in any case");
        wait()?;
    }
    let status = run(UMOUNT, Command::new(UMOUNT).arg("-f").arg(&folder))?;
    match status.success() {
        true => Ok(()),
        false => Err(failed(UMOUNT, status)),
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
        let (to, events) = socket.listen().unwrap();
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
