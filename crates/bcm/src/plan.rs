// SPDX-License-Identifier: GPL-2.0
//! What an export is to give: every entry of the image below one directory. Each is
//! held with its own name and the number of its directory, not with its path: the
//! paths of a deep tree take more memory than a computer has.

use crate::doubt::Evidence;
use crate::walk::{Entry, File, Memory};
use bcachefs_kernel::posix::inode::InodeUnpacked;
use bcachefs_kernel::snapshots::subvolume::SubvolInum;
use bcm_core::error::Result;
use bcm_core::listing::Kind;

/// The number of the directory that the export starts from.
pub const TOP: usize = 0;

/// About what the export itself notes of an entry, in bytes.
const NOTES: usize = 256;

pub struct Planned {
    pub nth: usize,
    /// The number of the directory it is in, a smaller one; the top is in itself.
    pub above: usize,
    pub name: Vec<u8>,
    pub inum: SubvolInum,
    pub inode: InodeUnpacked,
    pub kind: Kind,
    /// The kind that its directory says it has.
    pub listed: Option<Kind>,
    /// What there is against the entry itself.
    pub entry: Evidence,
    /// How many of the entries that are not left out are below it.
    pub inside: u64,
    left_out: bool,
}

pub struct Plan {
    all: Vec<Planned>,
    memory: Memory,
}

impl Plan {
    /// Only @top, with room for what takes @memory bytes.
    pub fn new((inum, inode): File<'_>, memory: u64) -> Self {
        let top = Planned {
            nth: TOP,
            above: TOP,
            name: Vec::new(),
            inum,
            inode: *inode,
            kind: Kind::Dir,
            listed: None,
            entry: Evidence::default(),
            inside: 0,
            left_out: false,
        };
        Plan {
            all: vec![top],
            memory: Memory::new(memory),
        }
    }

    /// @e, the next that walk() gives: its number is the one walk() counts.
    pub fn add(&mut self, e: &Entry) -> Result<()> {
        let name = e.name().to_vec();
        self.memory
            .take(size_of::<Planned>() + name.len() + NOTES)?;
        self.all.push(Planned {
            nth: self.all.len(),
            above: e.above,
            name,
            inum: e.inum,
            inode: e.inode,
            kind: e.kind,
            listed: e.listed,
            entry: e.entry.clone(),
            inside: 0,
            left_out: false,
        });
        Ok(())
    }

    /// The entry with this number.
    pub fn get(&self, nth: usize) -> &Planned {
        &self.all[nth]
    }

    /// All but the top and what is left out, each after the directory it is in.
    pub fn entries(&self) -> impl Iterator<Item = &Planned> {
        self.all.iter().skip(1).filter(|e| !e.left_out)
    }

    pub fn leave_out(&mut self, nth: usize) {
        self.all[nth].left_out = true;
    }

    /// Counts what is inside each directory.
    pub fn count(&mut self) {
        for nth in (1..self.all.len()).rev() {
            let e = &self.all[nth];
            if !e.left_out {
                let (above, with_it) = (e.above, e.inside + 1);
                self.all[above].inside += with_it;
            }
        }
    }

    /// Where the entry with this number is, from the top.
    pub fn path(&self, mut nth: usize) -> Vec<u8> {
        let mut names = Vec::new();
        while nth != TOP {
            let e = self.get(nth);
            names.push(&*e.name);
            nth = e.above;
        }
        names.reverse();
        names.join(&b'/')
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ended;
    use crate::test_tree::TestTree;
    use crate::walk::{Tree, walk};

    /// The plan of all of @img, and the paths walk() gave.
    fn planned(img: &TestTree) -> (Plan, Vec<Vec<u8>>) {
        let top = (SubvolInum::ROOT, img.inode(SubvolInum::ROOT).unwrap());
        let mut plan = Plan::new((top.0, &top.1), u64::MAX);
        let mut paths = Vec::new();
        ended(|report| {
            walk(img, &[], top, true, report, &mut |e| {
                paths.push(e.path.clone());
                plan.add(e).map(|()| Evidence::default())
            })
        });
        plan.count();
        (plan, paths)
    }

    #[test]
    fn a_path_is_put_together_as_walk_gave_it() {
        let img = TestTree::new()
            .dir("b")
            .dir("b/c")
            .no_inode("b/bad")
            .file("b/c/f", b"1")
            .dir("w")
            .file("w/f", b"1")
            .wrong_entry("w")
            .file("a", b"1")
            .dir("z")
            .loop_to("z/again", "b")
            .file("z/f", b"1");
        let (mut plan, paths) = planned(&img);
        assert_eq!(paths.len(), 9);
        let put: Vec<_> = plan.entries().map(|e| plan.path(e.nth)).collect();
        assert_eq!(put, paths);
        assert_eq!(plan.path(TOP), b"");
        assert_eq!(plan.get(TOP).inside, 9);

        let nth = |plan: &Plan, path: &[u8]| {
            let mut all = plan.entries();
            all.find(|e| plan.path(e.nth) == path).unwrap().nth
        };
        let b = nth(&plan, b"b");
        assert_eq!(plan.get(b).inside, 2);
        let f = nth(&plan, b"b/c/f");
        plan.leave_out(f);
        assert_eq!(plan.entries().count(), 8);
    }

    #[test]
    fn a_deep_tree_takes_no_memory_for_paths() {
        let mut img = TestTree::new();
        let mut path = "d".repeat(200);
        for _ in 0..50 {
            img = img.dir(&path);
            path = format!("{path}/{}", "d".repeat(200));
        }
        let (plan, _) = planned(&img);
        let held: usize = plan.entries().map(|e| e.name.len()).sum();
        assert_eq!(held, 50 * 200);
    }
}
