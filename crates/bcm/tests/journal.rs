// SPDX-License-Identifier: GPL-2.0
//! bcm on a filesystem that was not shut down, whose journal is damaged: one flush back is a
//! note, more is an error, and neither is ever silent.

mod common;

use common::Image;
use std::io::Result;
use std::os::unix::fs::FileExt;

/// The superblock of the row `unclean` of bcachefs-test-images: its words that are not zero,
/// each with its place, the bytes in the order of the disk. Its other copies are not made.
const SUPERBLOCK: &str = "0:cd8c699b00000000 16:2804280400000000 24:c68573f666ce90a9 32:d96a60cf803df7ef \
    40:228d83d6ef7747bf 48:91d4a298e0bfa468 56:55272ab02a5b4c3e 64:bad644292f7718cd \
    104:0800000000000000 112:1a00000000000000 120:010000014f030000 128:b0108c6ab76cf418 \
    136:0000000001000000 144:0501088000111181 152:0240120100000000 168:00000000fa000000 \
    176:6400000001000000 184:28041e0024042804 192:e0c1000000100000 200:36132e6b00000000 \
    208:80ba0f0000000000 224:7f00000000000000 240:c68573f666ce90a9 248:d96a60cf803df7ef \
    256:000b030000000000 264:0800000000000000 272:0808000000000000 280:00f8010000000000 \
    752:0f0000000d000000 848:0010502800090000 872:2b0000000b000000 880:4801000000000000 \
    888:045c58868cef4db6 896:80d606fbd248a80e 904:0004000000000000 912:0000800007000000 \
    920:36132e6b00000000 928:00400e6002000000 1008:1a00000000000000 1016:0000000000fe3f00 \
    1024:0000000080000000 1032:756e636c65616e2e 1040:696d670000000000 1216:7002000006000000 \
    1240:0100020005000000 1256:0200000007000000 1280:0200000007000000 1288:0100000000000000 \
    6208:940000000a000000 6224:4d00000000000000 6256:1800000000000000 6296:1d00000000000000 \
    6312:1d00000000000000 6320:2c00000000000000 6336:0d00000000000000 6368:0d00000000000000 \
    6376:2700000000000000 6384:0d00000000000000 6392:0700000000000000 6432:5000000000000000 \
    6440:5100000000000000 6448:0500000000000000 6536:0200000000000000 6584:0700000000000000 \
    6656:2300000000000000 6752:0200000000000000 6784:8b02000000000000 6792:1001000000000000 \
    6800:1a00000000000000 6840:0700000000000000 6864:4f00000000000000 6960:3300000000000000 \
    6968:1e00000000000000 7056:0c00000000000000 7072:7700000000000000 7080:0400000000000000 \
    7224:cd07000000000000 7296:0200000000000000 7392:080000000e000000 7400:2604000400000000 \
    7416:000003007c007200 7424:7b00270420880000 7440:0000000003008300 7448:6900100100000000 \
    7456:0300000010000000 7464:0101020301010101 7472:0100000000000000 7480:0100000011000000 \
    7488:0300000009000000 7496:2100000000000000 7504:0800000000000000 7512:0200000003000000 \
    7520:0301000201000000";
const SUPERBLOCK_LENGTH: usize = 7528;
const SUPERBLOCK_AT: u64 = 4096;

/// The keys of the filesystem as `format` left it, as entries of the journal: the snapshot,
/// the subvolume, the root directory, and lost+found in it.
const KEYS: &str = "0:06000f0000000000 8:06011f0000000000 32:0100000000000000 48:01000000ffffffff \
    56:0d00090000000000 64:0d01160000000000 88:ffffffff00000000 104:0200000000000000 \
    120:0100000001000000 160:a2477c7500000000 168:0b00080000000000 176:0b01150000000000 \
    200:0100000000000000 216:00000000ffffffff 224:0010000000000000 256:7e44d54a00000000 \
    264:1200010000000000 272:12011d0000000000 288:00000000ffffffff 296:0000008000000000 \
    312:0400000000000000 320:334c4c64716c86e0 328:00003019031c0400 360:27f4dbad0027f4db \
    368:ad0027f4dbad0027 376:f4dbad0000000000 392:0000000140ffe925 400:d0e9f6e053260000 \
    408:0002000000000000 416:1000010000000000 424:10011d0000000000 440:00000000ffffffff \
    448:0010000000000000 464:0400000000000000 472:78a6a6ff532bd070 480:00003016d31e0400 \
    512:07ae46a50027f4db 520:ad0027f4dbad0007 528:ae46a50000000200 544:0000000000020000 \
    552:0800020000000000 560:08010a0000000000 576:00000000ffffffff 584:e925d0e9f6e05326 \
    592:0010000000000000 600:0000008000000000 608:046c6f73742b666f 616:756e640000000000";
const KEYS_LENGTH: usize = 624;

/// And of the folder d0, made after that.
const NEWER_KEYS: &str = "0:0700020000000000 8:07010a0000000000 24:00000000ffffffff 32:1ff4210c139bf652 \
    40:0010000000000000 48:0100008000000000 56:0464300000000000 64:1000010000000000 \
    72:10011d0000000000 88:00000000ffffffff 96:0010000000000000 112:0500000000000000 \
    120:78a6a6ff532bd070 128:00003016d31e0400 160:07ae46a500173378 168:ca0027f4dbad0007 \
    176:ae46a50000000200 192:0000000000020000 200:1200010000000000 208:12011d0000000000 \
    224:00000000ffffffff 232:0100008000000000 248:0500000000000000 256:87006e923a7a73d8 \
    264:00003019d31e0400 296:d79f54cd00d79f54 304:cd00d79f54cd00d7 312:9f54cd00a10fa10f \
    328:00000000000140ff 336:1ff4210c139bf652 344:0000000200000000";
const NEWER_KEYS_LENGTH: usize = 352;

/// The size of the image, and its journal, by the superblock.
const SIZE: u64 = 64 << 20;
const JOURNAL_AT: u64 = 34 * BUCKET;
const BUCKET: u64 = 64 << 10;

/// In the header of a journal entry (`Jset`), in bytes.
const MAGIC: usize = 16;
const SEQ: usize = 24;
const HEADER: usize = 56;

/// The internal UUID's place in the superblock, and what makes the magic of its first half
/// (fs/sb/io.rs).
const UUID: usize = 40;
const JSET_MAGIC: u64 = 0x2452_35c1_a362_5032;

/// The first journal entry's number, and the place after it for the next.
const FIRST: u64 = 10;
const SECOND_AT: u64 = 1024;
const THIRD_AT: u64 = SECOND_AT + 512;

fn unpacked(words: &str, length: usize) -> Vec<u8> {
    let mut bytes = vec![0; length];
    for word in words.split_whitespace() {
        let (at, word) = word.split_once(':').unwrap_or_default();
        let at = at.parse().unwrap_or(length);
        let word = u64::from_str_radix(word, 16).unwrap_or_default();
        bytes[at..at + 8].copy_from_slice(&word.to_be_bytes());
    }
    bytes
}

fn crc32c(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |c, _| {
            (c >> 1) ^ if c & 1 == 0 { 0 } else { 0x82f6_3b78 }
        })
    })
}

/// The journal entry @seq with @keys: a flush that needs all from FIRST on, or none.
fn entry(seq: u64, flush: bool, keys: &[u8]) -> Vec<u8> {
    let superblock = unpacked(SUPERBLOCK, SUPERBLOCK_LENGTH);
    let mut uuid = [0; 8];
    uuid.copy_from_slice(&superblock[UUID..UUID + 8]);
    let magic = u64::from_le_bytes(uuid) ^ JSET_MAGIC;
    // crc32c, and little endian; no_flush
    let flags: u32 = 0x41 | if flush { 0 } else { 0x20 };
    let last_seq = if flush { FIRST.min(seq) } else { 0 };
    let mut e = vec![0_u8; MAGIC];
    e.extend(magic.to_le_bytes());
    e.extend(seq.to_le_bytes());
    e.extend(0x428_u32.to_le_bytes()); // version 1.40
    e.extend(flags.to_le_bytes());
    e.extend((keys.len() as u32 / 8).to_le_bytes());
    e.extend([0; 4]);
    e.extend(last_seq.to_le_bytes());
    assert_eq!(e.len(), HEADER);
    e.extend(keys);
    let sum = crc32c(&e[MAGIC..]);
    e[..4].copy_from_slice(&sum.to_le_bytes());
    e
}

/// The flush that made d0, with @damage done to it.
fn newest(damage: impl FnOnce(&mut [u8])) -> Vec<u8> {
    let mut e = entry(FIRST + 1, true, &unpacked(NEWER_KEYS, NEWER_KEYS_LENGTH));
    damage(&mut e);
    e
}

/// An entry after that, never flushed.
fn unflushed(damage: impl FnOnce(&mut [u8])) -> Vec<u8> {
    let mut e = entry(FIRST + 2, false, &unpacked(NEWER_KEYS, NEWER_KEYS_LENGTH));
    damage(&mut e);
    e
}

fn whole(_: &mut [u8]) {}

/// One bit of its keys is wrong.
fn flipped(e: &mut [u8]) {
    e[HEADER + 100] ^= 1;
}

fn without_magic(e: &mut [u8]) {
    e[MAGIC] ^= 1 << 2;
}

/// An image with the first flush, and @entries at their places in the journal.
fn image(name: &str, entries: &[(u64, Vec<u8>)]) -> Result<Image> {
    let image = Image::named(&format!("journal-{name}"));
    let file = std::fs::File::create(&image.0)?;
    file.set_len(SIZE)?;
    let superblock = unpacked(SUPERBLOCK, SUPERBLOCK_LENGTH);
    file.write_all_at(&superblock, SUPERBLOCK_AT)?;
    let first = entry(FIRST, true, &unpacked(KEYS, KEYS_LENGTH));
    file.write_all_at(&first, JOURNAL_AT)?;
    for (at, e) in entries {
        file.write_all_at(e, JOURNAL_AT + at)?;
    }
    Ok(image)
}

/// The names in the root directory of @image, the exit code and the messages.
fn listed(image: &Image) -> Result<(Vec<String>, Option<i32>, String)> {
    let (code, out, said) = image.asked(&["list", "-R"], None)?;
    let names = out.lines().filter_map(|l| l.split(' ').next_back());
    Ok((names.map(str::to_owned).collect(), code, said))
}

const OLDER: &str = "this is an older state of the image";
const NOTE: &str = "bcm: note: This disk was not removed safely. ";
/// The time of the last mount in the superblock: 2026-12-25 06:54:46 UTC.
const MOUNTED: u64 = 1_798_181_686;

/// The state that is read of the image with @entries after the first flush.
fn assert_state(name: &str, entries: &[(u64, Vec<u8>)], newest: bool, code: i32) -> Result<()> {
    let (names, got, said) = listed(&image(name, entries)?)?;
    let want: &[_] = if newest {
        &["d0", "lost+found"]
    } else {
        &["lost+found"]
    };
    assert_eq!(names, want, "{name}: {said}");
    assert_eq!(got, Some(code), "{name}: {said}");
    assert_eq!(said.contains(OLDER), code != 0, "{name}: {said}");
    assert_eq!(said.contains(NOTE), code == 0, "{name}: {said}");
    Ok(())
}

#[test]
fn the_newest_flush_is_read() {
    for (name, third) in [
        ("sound", None),
        // no program was told that it is stored
        ("unflushed", Some(unflushed(whole))),
        ("cut-off", Some(unflushed(flipped))),
        // from before the ring of buckets came round
        ("stale", Some(entry(3, true, &unpacked(KEYS, KEYS_LENGTH)))),
    ] {
        let mut entries = vec![(SECOND_AT, newest(whole))];
        entries.extend(third.map(|e| (THIRD_AT, e)));
        assert_state(name, &entries, true, 0).unwrap();
    }
}

#[test]
fn one_flush_back_is_a_note() {
    let half = |e: &mut [u8]| {
        let half = e.len() / 2;
        e[half..].fill(0);
    };
    for (name, entries) in [
        ("flipped", vec![(SECOND_AT, newest(flipped))]),
        ("half", vec![(SECOND_AT, newest(half))]),
        (
            "followed",
            vec![(SECOND_AT, newest(flipped)), (THIRD_AT, unflushed(whole))],
        ),
        // without its magic: found on the disk, or its number is missing
        ("magic", vec![(SECOND_AT, newest(without_magic))]),
        (
            "magic-followed",
            vec![
                (SECOND_AT, newest(without_magic)),
                (THIRD_AT, unflushed(whole)),
            ],
        ),
        ("magic-next", vec![(BUCKET, newest(without_magic))]),
        (
            "header",
            vec![(SECOND_AT, newest(destroyed)), (BUCKET, unflushed(whole))],
        ),
    ] {
        assert_state(name, &entries, false, 0).unwrap();
    }
}

fn destroyed(e: &mut [u8]) {
    e[..HEADER].fill(0xff);
}

#[test]
fn r1_further_back_or_nobody_knows_how_far_is_an_error() {
    let lowered = |e: &mut [u8]| e[SEQ] ^= 8;
    let later = |seq, damage: fn(&mut [u8])| {
        let mut e = entry(seq, true, &unpacked(NEWER_KEYS, NEWER_KEYS_LENGTH));
        damage(&mut e);
        e
    };
    for (name, entries) in [
        (
            "two",
            vec![
                (SECOND_AT, newest(without_magic)),
                (THIRD_AT, later(FIRST + 2, flipped)),
            ],
        ),
        // a whole one behind damage
        (
            "behind",
            vec![
                (SECOND_AT, newest(destroyed)),
                (THIRD_AT, later(FIRST + 2, whole)),
            ],
        ),
        // two numbers are missing
        ("missing", vec![(BUCKET, entry(FIRST + 3, false, &[]))]),
        ("lowered", vec![(SECOND_AT, newest(lowered))]),
    ] {
        assert_state(name, &entries, false, 6).unwrap();
    }
}

/// What each command says of @made, in which d0 is missing: the exit code @code, and
/// @last at the end of an export.
fn assert_commands(made: &Image, code: i32, words: &str, last: &str) -> Result<()> {
    for options in [&["export"][..], &["export", "--rescue"]] {
        let to = made.0.with_extension("export");
        let (got, _, said) = made.asked(options, Some(&to))?;
        let there = to.join("d0").exists();
        let _ = std::fs::remove_dir_all(&to);
        assert_eq!(got, Some(code), "{said}");
        assert!(!there);
        assert!(said.contains(words), "{said}");
        assert!(said.contains(last), "{said}");
    }
    let (got, out, said) = made.asked(&["cat"], Some("/d0/f".as_ref()))?;
    let want = if code == 0 { 5 } else { code };
    assert_eq!((got, out.as_str()), (Some(want), ""), "{said}");
    assert!(said.contains(words), "{said}");
    let (got, _, said) = made.asked(&["subvolumes"], None)?;
    assert_eq!(got, Some(code), "{said}");
    assert!(said.contains(words), "{said}");
    Ok(())
}

#[test]
fn each_command_says_that_the_state_is_older() {
    let made = image("note", &[(SECOND_AT, newest(flipped))]).unwrap();
    let last = "\n  This disk was not removed safely: newer or changed files may be missing";
    assert_commands(&made, 0, NOTE, last).unwrap();

    let entries = [
        (SECOND_AT, newest(without_magic)),
        (THIRD_AT, unflushed(whole)),
        (BUCKET, entry(FIRST + 4, false, &[])),
    ];
    let made = image("error", &entries).unwrap();
    let last = format!("bcm: Export finished, but {OLDER}: newer files or changes");
    assert_commands(&made, 6, OLDER, &last).unwrap();
}

#[test]
fn the_time_of_the_last_mount_is_said_unless_the_journal_is_older() {
    let time = "Everything that was on it at 06:54 UTC";
    let vague = "The last changes may be lost; what was saved before them is not affected.";
    for (name, written, text) in [("time", MOUNTED, time), ("older", MOUNTED - 1, vague)] {
        let mut keys = unpacked(NEWER_KEYS, NEWER_KEYS_LENGTH);
        // an entry of one word, of the type datetime (JsetEntryType)
        keys.extend([1, 0, 0, 0, 12, 0, 0, 0]);
        keys.extend(written.to_le_bytes());
        let made = image(name, &[(SECOND_AT, entry(FIRST + 1, true, &keys))]).unwrap();
        let (names, code, said) = listed(&made).unwrap();
        assert_eq!(names, ["d0", "lost+found"], "{said}");
        assert_eq!(code, Some(0), "{said}");
        assert!(said.contains(&format!("{NOTE}{text}")), "{said}");
    }
}
