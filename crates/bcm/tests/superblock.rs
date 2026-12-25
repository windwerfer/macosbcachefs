// SPDX-License-Identifier: GPL-2.0
//! `show-super` on an image whose superblock has no checksum, as `format` made
//! them before the first mount in old versions.

use std::io::Result;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The superblock of the row v1.37-empty of bcachefs-test-images: its words that
/// are not zero, each with its place, the bytes in the order of the disk.
const SUPERBLOCK: [(usize, u64); 39] = [
    (16, 0x2504_2504_0000_0000),
    (24, 0xc685_73f6_66ce_90a9),
    (32, 0xd96a_60cf_803d_f7ef),
    (40, 0xb670_d889_f6b4_465c),
    (48, 0x8c6e_485d_8c03_a50e),
    (56, 0x5018_b1dc_fc7f_4893),
    (64, 0xb004_0814_7ab6_164b),
    (OFFSET, 0x0800_0000_0000_0000),
    (120, 0x0100_0001_4200_0000),
    (128, 0x6e1e_774d_b66c_f418),
    (136, 0x0000_0000_0100_0000),
    (144, 0x0001_0880_0011_1181),
    (152, 0x0240_1201_0000_0000),
    (168, 0x0000_0000_fa00_0000),
    (176, 0x6400_0000_0100_0000),
    (184, 0x0000_1e00_0000_2504),
    (192, 0xe0c1_0000_0010_0000),
    (208, 0x80ba_0f00_0000_0000),
    (240, 0xc685_73f6_66ce_90a9),
    (248, 0xd96a_60cf_803d_f7ef),
    (256, 0x000b_0300_0000_0000),
    (264, 0x0800_0000_0000_0000),
    (272, 0x0808_0000_0000_0000),
    (280, 0x00f8_0100_0000_0000),
    (752, 0x0f00_0000_0d00_0000),
    (848, 0x0010_5028_0009_0000),
    (872, 0x2b00_0000_0b00_0000),
    (880, 0x4801_0000_0000_0000),
    (888, 0x765c_8897_a000_42c2),
    (896, 0xa813_4cf3_6806_0b65),
    (904, 0x0004_0000_0000_0000),
    (912, 0x0000_8000_0000_0000),
    (928, 0x0040_0e20_0200_0000),
    (1216, 0x0800_0000_0100_0000),
    (1224, 0x765c_8897_a000_42c2),
    (1232, 0xa813_4cf3_6806_0b65),
    (1240, 0x0004_0000_0000_0000),
    (1248, 0x0000_8000_0000_0000),
    (1264, 0x0040_0e20_0200_0000),
];

const LENGTH: usize = 1280;

/// Fields of it: the label, the sector that this copy is in, and the sequence number.
const LABEL: usize = 72;
const OFFSET: usize = 104;
const SEQ: usize = 112;

/// In its layout: the number of copies, and the sector of the first.
const NUMBER: usize = 258;
const FIRST: usize = 264;

/// The size of the image, and the sectors of the copies, as the superblock says.
const SIZE: usize = 64 << 20;
const COPIES: [usize; 3] = [8, 0x808, 0x1f800];

/// An image of superblocks alone, the last with the bits @changed at @place.
struct Made(PathBuf);

impl Made {
    fn new(name: &str, place: usize, changed: u8) -> Result<Self> {
        Self::with(name, 3, place, changed)
    }

    /// One with only the first @copies.
    fn with(name: &str, copies: u8, place: usize, changed: u8) -> Result<Self> {
        use std::os::unix::fs::FileExt;
        let mut sb = [0; LENGTH];
        for (at, word) in SUPERBLOCK {
            sb[at..at + 8].copy_from_slice(&word.to_be_bytes());
        }
        sb[NUMBER] = copies;
        let path = format!("bcm-superblock-{}-{name}", std::process::id());
        let made = Made(std::env::temp_dir().join(path));
        let file = std::fs::File::create(&made.0)?;
        file.set_len(SIZE as u64)?;
        for (n, sector) in COPIES.into_iter().take(copies.into()).enumerate() {
            sb[OFFSET..OFFSET + 8].copy_from_slice(&(sector as u64).to_le_bytes());
            if n + 1 == usize::from(copies) {
                sb[place] ^= changed;
            }
            file.write_all_at(&sb, (sector * 512) as u64)?;
        }
        Ok(made)
    }

    /// The exit code of `show-super`, its output and its messages.
    fn shown(&self) -> Result<(Option<i32>, String, String)> {
        self.asked(&["show-super"], None)
    }

    /// The same of the command @before the image, with @after it.
    fn asked(
        &self,
        before: &[&str],
        after: Option<&Path>,
    ) -> Result<(Option<i32>, String, String)> {
        let bcm = Command::new(env!("CARGO_BIN_EXE_bcm"))
            .args(before)
            .arg(&self.0)
            .args(after)
            .output()?;
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        Ok((bcm.status.code(), text(&bcm.stdout), text(&bcm.stderr)))
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

const NOTE: &str = "bcm: note: the superblock has no checksum";

#[test]
fn a_superblock_without_a_checksum_is_shown_with_a_note() {
    let (code, out, said) = Made::new("whole", 0, 0).unwrap().shown().unwrap();
    assert_eq!(code, Some(0), "{said}");
    assert!(out.contains("Internal UUID:"), "{out}");
    assert!(said.contains(NOTE), "{said}");
}

#[test]
fn a_changed_bit_in_one_copy_is_damage() {
    let made = Made::new("label", LABEL, 1 << 6).unwrap();
    let (code, out, said) = made.shown().unwrap();
    assert_eq!(code, Some(6), "{said}");
    assert!(out.contains("Internal UUID:"), "{out}");
    assert!(
        said.contains("(Damaged: the superblock: its copies differ)"),
        "{said}"
    );
}

/// `fs/` makes such a filesystem in memory, with an empty lost+found: with copies that
/// differ nothing in it can be verified.
#[test]
fn copies_that_differ_put_all_in_doubt() {
    let why = "the index that leads to it is damaged, or not all of it could be read (all of it)";
    let named = format!("bcm: not verified: /lost+found: {why}");
    for (name, changed) in [("sound", 0), ("doubted", 1 << 6)] {
        let made = Made::new(name, LABEL, changed).unwrap();
        let want = Some(if changed == 0 { 0 } else { 6 });
        let doubted = changed != 0;

        let (code, out, said) = made.asked(&["list", "-R"], None).unwrap();
        assert_eq!(code, want, "{said}");
        assert!(out.ends_with(" lost+found\n"), "{out}");
        assert_eq!(said.contains(&named), doubted, "{said}");

        let to = made.0.with_extension("export");
        let (code, _, said) = made.asked(&["export"], Some(&to)).unwrap();
        let there = to.join("lost+found").is_dir();
        let _ = std::fs::remove_dir_all(&to);
        assert_eq!(code, want, "{said}");
        assert!(there);
        assert_eq!(
            said.contains("bcm: not verified: /lost+found: "),
            doubted,
            "{said}"
        );
    }
}

/// The first copy is found where it always is, not where the changed one says.
#[test]
fn a_changed_place_of_the_first_copy_is_damage() {
    let two = Made::with("two", 2, FIRST, 0).unwrap();
    let (code, _, said) = two.shown().unwrap();
    assert_eq!(code, Some(0), "{said}");

    let moved = Made::with("moved", 2, FIRST, 1 << 3).unwrap();
    let (code, _, said) = moved.shown().unwrap();
    assert_eq!(code, Some(6), "{said}");
    assert!(said.contains("its copies differ)"), "{said}");
}

/// It looks like a newer superblock whose other copies were not written any more.
#[test]
fn a_changed_sequence_number_gets_only_the_note() {
    let made = Made::new("seq", SEQ, 1 << 2).unwrap();
    let (code, _, said) = made.shown().unwrap();
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains(NOTE), "{said}");
}
