# Architecture

What exists today: `os/macos_user`, whose tests ran on Intel and Apple Silicon Macs; what they did not cover is in
[works](works.md); and the command-line reader `bcm`, winbcachefs's but for the writer of `export`. Of the mount there is a first
experiment, at the end of this page.

```text
front ends (command line, later the mount)  ->  fs/ (engine)  ->  crate::os  ->  os/macos_user  ->  macOS
```

- **`bcachefs-tools/`** is a git-ignored clone, rebuilt from `UPSTREAM` + `patches/`. The patches are the
  source of truth.
- **`os/macos_user/`** holds everything macOS-specific below the engine. The engine never learns about
  macOS.
- **Front ends** live in `crates/`. Names, attributes and everything a Mac user sees are their job.
- **`crates/`** is one workspace: `bcm`, the reader, and `bcm-core`, its logic that needs no filesystem. They began as
  a copy of winbcachefs's `bcw`. `crates/ORIGIN` pairs the files, and `scripts/import-reader.sh COMMIT` merges the
  sibling's later changes: so keep its file names and the order of functions, and put code for macOS in new files.
  `scripts/import-reader.sh --name NAME` renames the program.
- **`crates/bcm/src/host.rs`** makes every change `export` makes on the host: by a single name in an open directory, never
  through a link and never over something that is there. It has nothing that only a Mac has, so Linux tests it.
  `export.rs` decides what is written; links come last, then the directories' modes and times.
- The Linux build of the same engine is the reference: same image, same result.

## The OS layer, module by module

The Windows port already made most of upstream's `os/linux_user` portable. Take its patches as a start,
with the origin recorded; after that the copies are ours and move on their own
([decision](agents/decisions.md)).

| Part | On macOS | Source |
|---|---|---|
| Most modules (alloc, bio, percpu, sched, workqueue, crypto, ...) | `os/linux_user`'s files by `#[path]`: `mod.rs` | winbcachefs patches 0001 and 0002, now ours |
| Fixes in `fs/` for damaged input | same | winbcachefs patches 0004 to 0013, now ours as 0003, 0004 and 0015 to 0022; androidbcachefs patch 0021, now ours as 0023 |
| RCU (upstream uses liburcu) | `urcu.rs`, `urcu_core.rs`: the Windows port's Rust RCU | patch 0008 |
| What upstream's bindgen makes from C headers | `shim_bindings.rs`, by hand; `os/linux_user/shim/build.rs` copies it | patches 0007, 0008 |
| lz4, zlib, zstd | `compress.rs`: the Windows port's Rust decompressors; compressing stays a loud stub | patch 0011 |
| Keyring | `keyring.rs`, none: a key is never found, the passphrase is asked for | patches 0007, 0013 |
| Futex | `futex.rs`: `os_sync_wait_on_address` and `os_sync_wake_by_address_*`. Upstream's `futex/user.rs` keeps its buckets for bytes and takes only the calls from it | new |
| Error numbers | `errno.rs`: the table from macOS's to Linux's, built into the errno crate, whose conversions use it | new |
| Clocks, thread id, memory size, `mmap` | `sys.rs`: `clock_gettime`, `pthread_threadid_np`, `sysctlbyname`, rustix's `mmap` | new, under the names of `linux_user`'s `sys` |
| Block device | `blkdev.rs` opens and answers bios; `source.rs` reads the image file or raw disk and decides which bios are taken | modelled on patch 0010 |
| Stack traces | `stacktrace.rs`: the thread's own only ([G7](gaps.md)) | new, small |
| Module start-up | `module.rs`: a constructor in `__DATA,__mod_init_func,mod_init_funcs` | modelled on patch 0012 |
| Passphrase prompt | `prompt.rs`: a terminal with echo off, which Ctrl-C leaves as it was, a pipe or a file | modelled on patch 0013 |

`portable.rs` brings `source.rs`, `compress.rs`, `prompt.rs` and the RCU into Linux's test build, and the futex
crate's tests run there over Linux's futex; the errno crate's tests check the error table. So
`scripts/build-linux.sh` tests those parts. `blkdev.rs`, `sys.rs`, `stacktrace.rs` and `module.rs` have tests that
can run only on a Mac. `keyring.rs` has none: it holds no logic, every request for a key fails.

Outside `os/macos_user` the port changes 21 upstream files. Eight are changed by patches 0001 to 0004, for every
system: `fs/journal/read.rs` and `fs/sb/io.rs` are fixes, and `kernel.rs`, `mod.rs`, `percpu.rs`, `sched.rs`,
`shrinker.rs` and `spinlock.rs` in `os/linux_user/` let its files be reused. Thirteen are changed by a few lines each,
only to select the port:
`Cargo.lock`, `errno/Cargo.toml`, `errno/lib.rs`, `fs/Cargo.toml`, `fs/errcode.rs`, `fs/mod.rs`, `fs/posix/dev.rs`,
`fs/util/mod.rs`, `fs/util/prompt.rs`, `futex/lib.rs`, `futex/user.rs`, `os/linux_user/shim/build.rs`,
`os/linux_user/workqueue.rs`.

## Design rules

- Offsets, sizes and inode numbers are `u64`. Sector size is read from the device, never assumed.
- Names are bytes. macOS file systems often want valid UTF-8; the front end decides, not the engine.
- A stub fails loudly and names itself.
- Any device layer sits behind one read-only interface, so that an image file, a raw disk and a disk handed
  over by FSKit are interchangeable. `androidbcachefs` has such a design:
  `../androidbcachefs/docs/contracts/block-source.md`.

## Mounting: the two candidates

| | Local NFS server | FSKit extension |
|---|---|---|
| Needs | macOS's own NFS client and a process of ours; no install, no Swift | macOS 15.4 or newer, a Swift part, a restricted entitlement |
| Signing | nothing special expected | a paid Apple Developer account, even for local tests, according to Apple's forum |
| Root | not needed for a folder of the user's own: seen on macOS 15, and in the kernel's source (`prepare_coveredvp()` in xnu's `vfs_syscalls.c`) | not looked at yet |
| Main risk | other users of the Mac reaching the server: answered by a local socket, below. That way is in Apple's source, not in its man page | permission errors on physical disks are reported |
| Used by others | EdenFS (Meta, NFS version 3) and Buildbarn (version 4), both over a local socket on macOS, by their sources | not looked at yet |
| Damage in a file | an I/O error, but what was read before it was found is already with the program ([G30](gaps.md)); a damaged entry of a folder is shown as a file that cannot be opened ([G46](gaps.md)) | not looked at yet |
| State | `bcm mount`, an experiment: ran on macOS 15 on Intel, [with these results](works.md); small files are slow ([G47](gaps.md)); not run on macOS 26 or Apple Silicon | untested |

macFUSE is the fallback; its kernel extension is closed source, so its licence has to be checked first.

### `bcm mount`, the NFS experiment

```text
program -> macOS's NFS client -> local socket -> mount.rs -> nfs.rs -> the engine (one thread)
```

- **`bcm-core/src/rpc.rs`** takes messages apart and puts them together, every length bounded. **`bcm/src/nfs.rs`** answers
  one call at a time: NFS version 3 and its MOUNT protocol, read-only, by the reader's own rules for damage.
  **`bcm/src/mount.rs`** has the socket, the threads, `mount_nfs` and `umount`. Only the thread that opened the image calls the engine.
- **Who gets in:** there is no network port. The socket is in a new folder of mode 0700, so only its owner and root can connect. The
  kernel sends the user of each call; all but the owner and root are refused, which keeps other users out of the mounted folder.
  A handle has 16 random bytes of this run. On TCP every user of the Mac could connect, and a secret in the path would stand in the output of `mount`.
- Sources: `mount_nfs(8)`, `mount_nfs.c` and `nfs_vfsops.c`, `nfs_socket.c`, `nfs_vnops.c` in apple-oss-distributions/NFS;
  `PrivHelperServer.cpp` of EdenFS; `nfsv4_mount_darwin.go` of bb-remote-execution; RFC 1813, 5531, 4506.
