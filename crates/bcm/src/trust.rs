// SPDX-License-Identifier: GPL-2.0
//! Whether what an image says in two places agrees: an entry of a directory
//! with the inode it leads to, a file with the changes that were cut off, a
//! symlink's target with its size.

use crate::doubt::{Doubt, Evidence};
use crate::walk::{File, Tree};
use bcachefs_kernel::posix::dirent::DType;
use bcachefs_kernel::posix::inode::InodeUnpacked;
use bcachefs_kernel::posix::inode_format::InodeFlags;
use bcachefs_kernel::snapshots::subvolume::SubvolInum;
use bcm_core::error::{Class, Error, Result};
use std::collections::{HashMap, HashSet};

/// Where an entry is in the btree of entries: its directory's inode number, and
/// its offset there.
pub type Place = (u64, u64);

/// What an inode says of an entry that leads to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Named {
    Right,
    Wrong,
    /// The entry says that it leads to something of another kind.
    OtherKind,
    /// It is right if the entry at the place the inode remembers leads to the
    /// same inode: a file with more than one name remembers one of them.
    IfRemembered,
}

/// What the inode @bi says of the entry @at, which says that it leads to a
/// @d_type: an inode by its number, or a subvolume, whose root is a directory.
/// The rules are those of fsck in the engine's fs/posix/:
/// check_inode_dirent_inode() in check_inodes.rs, check_dirent_inode_dirent()
/// and __check_dirent_target() in namei.rs, there also for the kinds.
pub fn named(at: Place, d_type: DType, bi: &InodeUnpacked) -> Named {
    let root = bi.bi_subvol != 0;
    if d_type != bi.d_type() || (root && !bi.is_dir()) {
        return Named::OtherKind;
    }
    if (bi.bi_dir, bi.bi_dir_offset) == at {
        return Named::Right;
    }
    // these have one name, and always remember it
    if bi.is_dir() || root || bi.flag(InodeFlags::unlinked) {
        return Named::Wrong;
    }
    // the name it remembered was removed, and another is left
    if !bi.has_backpointer() {
        return Named::Right;
    }
    // bi_nlink counts the names after the first
    match bi.bi_nlink {
        0 => Named::Wrong,
        _ => Named::IfRemembered,
    }
}

/// Against an entry that its inode does not know.
pub fn wrong_entry() -> Evidence {
    against("its inode names another place as its own, so this name may lead to the wrong file")
}

/// Against an entry whose inode is of another kind.
pub fn other_kind() -> Evidence {
    against(
        "its directory and its inode disagree on what it is, a file, a folder or something else",
    )
}

fn against(why: &str) -> Evidence {
    Evidence {
        damage: Some(Doubt {
            why: why.into(),
            missing: 0,
        }),
        ..Evidence::default()
    }
}

/// The most files kept of those with a change that was cut off. The engine has
/// few such changes at a time; a damaged image can hold any number.
const MAX_CUT_OFF: usize = 1 << 16;

/// The files whose length was being changed when the filesystem stopped, by subvolume
/// and inode number.
#[derive(Default)]
pub struct CutOff {
    /// Data of these was being moved.
    files: HashSet<(u32, u64)>,
    /// These were being cut, to this size.
    cut: HashMap<(u32, u64), u64>,
    /// There may be more.
    incomplete: bool,
}

impl CutOff {
    /// Data of file @inum of @subvol was being moved; whether there was room for it.
    pub fn add(&mut self, subvol: u32, inum: u64) -> bool {
        let room = self.room();
        if room {
            self.files.insert((subvol, inum));
        }
        room
    }

    /// File @inum of @subvol was being cut to @size; whether there was room for it.
    pub fn add_cut(&mut self, subvol: u32, inum: u64, size: u64) -> bool {
        let room = self.room();
        if room {
            self.cut.insert((subvol, inum), size);
        }
        room
    }

    fn room(&mut self) -> bool {
        let room = self.files.len() + self.cut.len() < MAX_CUT_OFF;
        self.incomplete |= !room;
        room
    }

    /// The inode @bi of @file as recovery leaves it: a truncate only sets the size, and
    /// then removes what is past it (__resume_truncate() in fs/data/io_misc.rs). Until
    /// that is done, data past the end is no damage, which i_size_dirty says.
    pub fn finished(&self, file: SubvolInum, mut bi: InodeUnpacked) -> InodeUnpacked {
        if let Some(&size) = self.cut.get(&(file.subvol, file.inum))
            && bi.bi_mode.is_reg()
        {
            bi.bi_size = size;
            bi.set_flag(InodeFlags::i_size_dirty, true);
        }
        bi
    }

    /// Not all of them could be read.
    pub fn incomplete(&mut self) {
        self.incomplete = true;
    }

    pub fn evidence(&self, file: SubvolInum) -> Evidence {
        if self.files.contains(&(file.subvol, file.inum)) {
            return against("a change of its length was cut off, so its data may be out of place");
        }
        Evidence {
            index: self.incomplete.then(|| "logged_ops".into()),
            ..Evidence::default()
        }
    }
}

/// The target of the symlink @file of @img.
pub fn link(img: &dyn Tree, file: File<'_>) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    img.read_file(file, &mut |d| {
        data.extend_from_slice(d);
        Ok(())
    })?;
    let target = target(data, file.1.bi_size)?;
    match img.evidence(file).damage {
        Some(d) => Err(Error::new(Class::Read, d.why)),
        None => Ok(target),
    }
}

/// @data as the target of a symlink whose inode says @size. No target holds a
/// zero, but one can end it; lost data reads as zeroes throughout.
fn target(mut data: Vec<u8>, size: u64) -> Result<Vec<u8>> {
    let whole = data.len() as u64 == size;
    if data.last() == Some(&0) {
        data.pop();
    }
    match whole && !data.is_empty() && !data.contains(&0) {
        true => Ok(data),
        false => Err(Error::new(
            Class::Read,
            "the target of this symlink is lost, or part of it",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bcachefs_kernel::posix::mode::umode_t;

    const AT: Place = (4096, 77);
    const ELSEWHERE: Place = (4096, 78);

    fn inode(mode: u16, (dir, offset): Place, nlink: u32) -> InodeUnpacked {
        InodeUnpacked {
            bi_mode: umode_t(mode),
            bi_dir: dir,
            bi_dir_offset: offset,
            bi_nlink: nlink,
            ..InodeUnpacked::default()
        }
    }

    const DIR: u16 = 0o040_755;
    const FILE: u16 = 0o100_644;
    const LINK: u16 = 0o120_777;

    /// named(), for an entry of the kind that @bi has.
    fn same_kind(at: Place, bi: &InodeUnpacked) -> Named {
        named(at, bi.d_type(), bi)
    }

    #[test]
    fn an_entry_and_its_inode_are_of_one_kind() {
        for (d_type, mode) in [
            (DType::dir, FILE),
            (DType::subvol, DIR),
            (umode_t(LINK).d_type(), FILE),
            (umode_t(FILE).d_type(), DIR),
            (umode_t(FILE).d_type(), LINK),
        ] {
            let bi = inode(mode, AT, 0);
            assert_eq!(named(AT, d_type, &bi), Named::OtherKind);
            assert_eq!(same_kind(AT, &bi), Named::Right);
        }
        let no_folder = InodeUnpacked {
            bi_subvol: 2,
            ..inode(FILE, AT, 0)
        };
        assert_eq!(same_kind(AT, &no_folder), Named::OtherKind);
    }

    #[test]
    fn an_entry_that_its_inode_remembers_is_right() {
        for mode in [DIR, FILE, LINK] {
            assert_eq!(same_kind(AT, &inode(mode, AT, 0)), Named::Right);
        }
        assert_eq!(same_kind(AT, &inode(FILE, AT, 3)), Named::Right);
    }

    #[test]
    fn a_file_with_one_name_has_no_other() {
        for mode in [FILE, LINK] {
            assert_eq!(same_kind(AT, &inode(mode, ELSEWHERE, 0)), Named::Wrong);
        }
        // the same name in another directory
        let there = (4097, AT.1);
        assert_eq!(same_kind(AT, &inode(FILE, there, 0)), Named::Wrong);
    }

    #[test]
    fn a_directory_has_one_name_whatever_it_counts() {
        for (remembered, nlink) in [(ELSEWHERE, 0), (ELSEWHERE, 5), ((0, 0), 0)] {
            let dir = inode(DIR, remembered, nlink);
            assert_eq!(same_kind(AT, &dir), Named::Wrong);
        }
    }

    #[test]
    fn another_name_of_a_hard_linked_file_depends_on_the_one_it_remembers() {
        let file = inode(FILE, ELSEWHERE, 1);
        assert_eq!(same_kind(AT, &file), Named::IfRemembered);
    }

    #[test]
    fn the_name_that_is_left_after_the_remembered_one_was_removed_is_right() {
        for nlink in [0, 1] {
            let file = inode(FILE, (0, 0), nlink);
            assert_eq!(same_kind(AT, &file), Named::Right);
        }
    }

    #[test]
    fn a_removed_file_has_no_name() {
        let mut file = inode(FILE, (0, 0), 0);
        file.set_flag(InodeFlags::unlinked, true);
        assert_eq!(same_kind(AT, &file), Named::Wrong);
    }

    #[test]
    fn the_root_of_a_subvolume_is_named_by_its_subvolume_only() {
        let root = |at| InodeUnpacked {
            bi_subvol: 2,
            bi_parent_subvol: 1,
            ..inode(DIR, at, 0)
        };
        assert_eq!(same_kind(AT, &root(AT)), Named::Right);
        assert_eq!(same_kind(AT, &root(ELSEWHERE)), Named::Wrong);
        assert_eq!(named(AT, DType::dir, &root(AT)), Named::OtherKind);
    }

    const fn file(subvol: u32, inum: u64) -> SubvolInum {
        SubvolInum { subvol, inum }
    }

    #[test]
    fn only_the_file_of_a_cut_off_change_is_in_doubt() {
        let mut cut_off = CutOff::default();
        assert!(cut_off.add(1, 5000));
        assert!(cut_off.evidence(file(1, 5000)).damage.is_some());
        for other in [file(1, 5001), file(2, 5000)] {
            assert_eq!(cut_off.evidence(other).verdict(), None);
        }
    }

    #[test]
    fn a_file_that_was_being_cut_is_the_shorter_one() {
        let mut cut_off = CutOff::default();
        assert!(cut_off.add_cut(1, 5000, 100));
        assert_eq!(cut_off.evidence(file(1, 5000)).verdict(), None);
        let old = |mode| InodeUnpacked {
            bi_size: 9000,
            ..inode(mode, AT, 0)
        };
        let cut = cut_off.finished(file(1, 5000), old(FILE));
        assert_eq!(cut.bi_size, 100);
        assert!(cut.flag(InodeFlags::i_size_dirty));
        for (other, mode) in [
            (file(1, 5001), FILE),
            (file(2, 5000), FILE),
            (file(1, 5000), DIR),
            (file(1, 5000), LINK),
        ] {
            let same = cut_off.finished(other, old(mode));
            assert_eq!(same.bi_size, 9000);
            assert!(!same.flag(InodeFlags::i_size_dirty));
        }
    }

    #[test]
    fn past_the_most_changes_kept_no_file_is_verified() {
        let mut cut_off = CutOff::default();
        let added = (0..u64::MAX).take_while(|&i| cut_off.add(1, i)).count();
        assert_eq!(added, MAX_CUT_OFF);
        assert!(cut_off.evidence(file(1, 0)).damage.is_some());
        let other = cut_off.evidence(file(1, u64::MAX));
        assert_eq!(other.index.as_deref(), Some("logged_ops"));
        assert!(!cut_off.add_cut(2, 0, 0), "both kinds share the room");

        let mut unread = CutOff::default();
        unread.incomplete();
        assert!(unread.evidence(file(1, 0)).index.is_some());
    }

    #[test]
    fn a_target_that_is_lost_or_cut_is_an_error() {
        let of = |data: &[u8], size| target(data.to_vec(), size);
        assert_eq!(of(b"a/b", 3), Ok(b"a/b".to_vec()));
        assert_eq!(of(b"a/b\0", 4), Ok(b"a/b".to_vec()), "one that ends it");
        for (data, size) in [
            (&b""[..], 0),
            (b"", 3),
            (b"a/", 3),
            (b"\0\0\0", 3),
            (b"a\0b", 3),
            (b"\0", 1),
            (b"a/b\0", 5),
            (b"a/b\0\0", 5),
            (b"a\0b\0", 4),
        ] {
            let e = of(data, size).unwrap_err();
            assert_eq!(e.class, Class::Read, "{data:?}");
        }
    }
}
