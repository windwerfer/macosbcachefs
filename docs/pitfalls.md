# Pitfalls

What broke, or will if nobody knows. Short entries: what, why, what to do. Newest first within a section.

## Engine and macOS

- **A damaged journal opens without an error, and files are missing.** If the newest flush has a wrong checksum, `fs/` goes
  back to the one before it, and skips what the btree nodes got after that. A disk pulled out while in use leaves the same, and
  that is no damage: a note, exit code 0. `crates/bcm/src/journal.rs` counts the flushes that were left out; two, or a
  whole one, or a bucket that cannot be read, is damage, exit code 6. An entry with `no_flush` and no `last_seq` never was a
  flush, but on an encrypted disk that field is encrypted, so there it is never 0. A newer entry that is whole proves nothing
  about the flush before it: writes land in any order. A missing number is most often an entry that was never flushed, so it
  gives the note alone.
- **A disk pulled out during a truncate is sound, and does not look so.** `fs/` stores the operation in `logged_ops`, then sets the new size,
  then removes the extents past it, each in commits of its own; the next mount finishes it. Until then a reader sees the old size, or the
  new one with data past the end, and `i_size_dirty` is not set. `bcm` takes the size from the operation (`finished()` in `trust.rs`).
  Bytes past the end in the last block never show, as reads end at the size. An insert or a collapse moves data one extent at a time:
  until it is finished the file is neither the old nor the new one, exit code 6.
- **`fs/` does not see all of a journal.** An entry whose header is damaged is not kept, nor is what comes after it in its
  bucket. In a journal of more than 32 buckets it looks for the newest one by halves, and a bucket without a header sends it the
  wrong way: whole newer buckets are not read, and nothing is said. So `journal.rs`
  looks at the first block of each bucket behind the newest known one, until 32 in a row are older. A bucket without a header must not
  end that search: space never written, or discarded, looks like a destroyed beginning.
- **A torn flush stays in the journal after the next mount,** and its number is then in the superblock's list of numbers to
  skip. It was lost before the last use, so `journal.rs` leaves such numbers out of every count.
- **The time of the last mount can be newer than all of the journal:** a mount that was cut off before it wrote an entry leaves
  that. An entry older than the last mount is from an earlier use only if a newer one is there.
- **A disk can be marked clean though it was not removed safely:** the mark stays for some seconds after a mount, and a disk
  pulled out then has lost what was changed. `fs/` reads the clean state and says nothing. `used_since_clean()` in `journal.rs`
  looks for newer entries. A higher number alone proves nothing: entries of an earlier use stay behind the end of the journal
  until they are written over. Only one written after the last mount counts.
- **Finder writes a `.DS_Store` into any folder whose window is open,** also into the target of a running export. It must not
  count as "this folder is not empty", nor be replaced: `FINDERS` in `crates/bcm/src/export.rs`.
- **A name or label of an image can hold what a terminal obeys** (colours, its title, text over other text). Our own messages
  escape names; the engine's log does not. Everything on stderr passes `crates/bcm/src/stderr.rs`, so write there only with
  the usual `eprint!` or `io::stderr()`; text for stdout that the engine made goes through `names::printable()`.
- **An inode looked up through the key cache can be an old one:** on a disk that was not shut down and has a snapshot, a
  change made shortly before the snapshot is in the journal under the snapshot above, and the cache looks only at the exact
  place. `bcm` does not replay the journal into the btrees, so it takes every inode with `newest_inode()` in `engine.rs`;
  `tests/read_only.rs` refuses the other ways. Subvolumes are looked up through the cache too: their keys have no snapshot.
- **Error numbers differ between Linux and macOS** (`EAGAIN` is 35 here, 11 on Linux; 35 is `EDEADLK` on
  Linux), and the compiler cannot notice a mix-up. The engine expects Linux's, so our layer translates. Make an engine error
  from a `std` or `rustix` error with `?` or `Errno::from`, which use the one table, `os/macos_user/errno.rs`;
  never with `Errno::new(e.raw_os_error())`. The other way has no table: an engine errno given to
  `io::Error::from_raw_os_error`, or to macOS as a return value, means something else there. To find who uses the raw conversions, remove the four `impl From<...>` in a scratch copy
  and build for a Mac: the compiler names every user.
- **`cargo check` is not enough.** The engine has constants that are only evaluated during code generation
  (RCU traits). Check with `cargo build`; no Mac or linker is needed for the library.
- **`os_sync_*` needs macOS 14.4** and takes 4 or 8 bytes, not single bytes. The older `__ulock_*` calls
  are private. The calls are linked directly, so an older macOS should refuse to start the program.
- **A raw disk takes only whole blocks of its own**, and the engine reads single 512-byte sectors. `source.rs`
  reads a disk through a buffer of whole blocks; do not bypass it.
- **Opening a named pipe waits for its other end,** and a serial `/dev/tty.*` for a carrier. Look at what a path is
  before opening it, and open with `O_NONBLOCK`: another file can take its place in between. The flag is harmless on
  a disk, whose driver ignores it, but `fcntl(F_SETFL)` fails there with `ENOTTY` (from Apple's sources, not tried).
- **`hw.pagesize` is the process's page size, not the kernel's:** 4 KiB under Rosetta, where the kernel counts pages of
  16 KiB. The page counts of `sysctl` go with `vm.pagesize`.
- **`backtrace::resolve()` looks up the byte before the address it is given,** and a symbol's `addr()` is the address
  looked up, not where the function starts. `stacktrace.rs` adds the byte and asks `dladdr` for the start.
- **`shim_bindings.rs` is written by hand.** After moving the pin, compare it with what bindgen makes on Linux.
- **Without a passphrase the open of an encrypted image waits for one.** Read the superblock first and refuse, or
  pass the passphrase.
- **Threads and RCU:** the engine's work belongs on one main thread that registers properly; test harness
  threads caused trouble in `androidbcachefs` (`docs/pitfalls.md` there).

- **Git run in a damaged `bcachefs-tools/` acts on this repository**, because git looks for a repository in
  the parent folders. Scripts source `scripts/lib.sh`, which stops that; by hand, check
  `git -C bcachefs-tools rev-parse --show-toplevel`.

## Mounting with macOS's NFS client

The sources are Apple's: NFS-327.140.2, xnu-11417.140.69, Libc-1725.40.4, file_cmds-457.140.3, copyfile-224 and libarchive-151.140.2 in
apple-oss-distributions.

- **`soft` gives up after seconds, whatever `timeo` and `retrans` say.** `nfs_request_timer()` allows a call 60 s, divided by one more than
  the timeouts before it, and with `soft` half of that: 30 s at most, 4 to 8 s after a few. A disk that has to start takes longer, and
  `cp` then leaves out a good file. `bcm mount` has no `soft`; `deadtimeout` ends the waiting. From the source, not tried.
- **A forced unmount tells the server nothing:** no UMNT call, only the connection closes. `bcm mount` looks into the output of `mount`. It
  unmounts by the name of its socket, never by the folder, where something else may be mounted by then: `umount` looks for a name in
  the list of mounts first (`umount.c` in diskdev_cmds).
- **It takes "bad cookie" for the end of a folder,** without an error: `nfs_vnop_readdir()` sets the end and drops `NFSERR_BAD_COOKIE`. So
  `nfs.rs` answers with an I/O error if a folder's names changed between two parts of a listing, though RFC 1813 has the other. From the
  source, not tried.
- **It cuts a link target after 1023 bytes, without an error** (seen on macOS 15; `nfs3_readlink_rpc()`, the same in
  NFS-343.100.5). Linux allows 4095. So `nfs.rs` refuses a longer one with the number of `ENAMETOOLONG`, which the client hands on.
- **An entry that gives an error can vanish without a word.** `ls`, `cp -R` and other programs over `fts(3)` read folders with
  `getattrlistbulk(2)`. NFS has none of its own, and xnu's stand-in, `readdirattr()`, leaves out each entry whose lookup fails: `ls -la`
  did not show the damaged one of `damaged-dirent`, and gave no error. `readdir(3)` shows the name. So `nfs.rs` never refuses the
  look-up of an entry that is there: it gives a stand-in ([G46](gaps.md)).
- **What makes a program fail is the answer to ACCESS, not the mode:** an open asks for it (`vnode_authorize_opaque()`, `nfs_vnop_access()`)
  and hands its error on, while the kernel leaves the mode bits to the server. `cp` (`copy_file()`) and `copyfile(3)`
  (`copyfile_open()`) open also an empty file. The source of `ditto` and Finder is not published.
- **`tar` does not open a file of size 0,** and stores it as if it were right (`write_entry()` in `tar/write.c`). So a stand-in has size 1.
  If an open fails, `tar` ends there, exit code 1, with the rest of the tree missing, and prints the wrong object's message
  (`copy_file_data_block()`): only `tar -v` shows at which file. Seen on macOS 15: exit code 1, no name.
- **`ls -l` and `tar` ask for the extended attributes of each file,** and for them xnu looks up `._NAME` (`open_xattrfile()`).
  The client spares that if it holds the whole listing, but looks through no more than 100 buffers of 4 KiB
  (`nfs_dir_buf_cache_lookup()`), each entry taking some 300 bytes: a folder of 5000 files costs a LOOKUP for each. From the source, not tried.
- **`ls` ends with "fts_read: Illegal byte sequence", exit code 1, if a name is not UTF-8,** after it has listed everything (22 of 22
  names). By the source it is `strcoll()`'s errno, left over from sorting; no entry is missing.
- **`nc -U` says nothing when it cannot connect,** only its exit code differs. To know why, take a program that prints the errno.

## Writing files on macOS

- **On a disk that ignores case a link can stand where a directory is wanted:** with `A -> /elsewhere` and `a/` in one image,
  a writer that goes by whole paths writes to `/elsewhere`. Open each directory from the one above it without
  following links, and make links last. `host.rs` does both; make nothing on the host past it.
- **A name's limit is not 255 bytes everywhere:** APFS took 200 times `é`, 400 bytes. A test that needs a name no system
  takes uses more than 255 characters.
- **How much space a hole takes is up to the file system:** a test of allocated blocks passed on Linux and failed on macOS 26
  on Apple Silicon. Test that the zeroes were not written, not what `st_blocks` says.
- **A program may have only 256 files open by default,** so tests that hold many directories open can fail each other.
## Test images
- **`bcachefs format` refuses a libblkid older than 2.40.1**, when it runs, not when it is built; Ubuntu 24.04 has
  2.39.3. Nothing else needs the newer one. `scripts/images/libblkid.sh` builds it where it is missing, and only
  the generator runs with it.
- **The row `unclean` depends on the computer's speed:** the generator kills a format after 0.4 seconds, and
  fails if that had already finished. Record it; a faster computer needs a change in `bcachefs-test-images`.

## Testing on Macs

- **A test file can be missing from the Mac's build without a word:** `portable.rs` brings tests into Linux's build, and those of the RCU
  were nowhere else. `scripts/test-macos.sh` now fails if a test in `os/macos_user/` is not in what it runs.
- **A name that selects no test passes,** and `! COMMAND` is also true when the build fails: look for the line that proves it.
- **The owner's Macs are Intel machines patched with OpenCore Legacy Patcher**, which can relax system
  security. A mount that works there may be refused on a normal Mac.
- **macOS 26 is the last version for Intel.** Most users will have Apple Silicon, which we can only test in
  GitHub's hosted CI.
- **macOS offers to initialize a bcachefs disk.** Initializing erases it: Ignore or Eject.
