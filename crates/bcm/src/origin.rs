// SPDX-License-Identifier: GPL-2.0
//! Whether the btree nodes that say something of a file are damaged. `fs/` uses
//! a node whose checksum is wrong, or that lost keys, as it is, and notes only
//! that the node is to be written anew: what it says may be wrong, however good
//! it looks. A node of which another copy is good is not noted so.

use bcachefs_kernel::btree::iter::{BtreeIter, BtreeIterFlags};
use bcachefs_kernel::errcode::BchError;
use bcachefs_kernel::format::Bpos;
use bcachefs_kernel::format::{BTREE_MAX_DEPTH, Btree};
use bcachefs_kernel::fs::Fs;
use std::ops::{ControlFlow, RangeInclusive};
use std::sync::atomic::Ordering::Relaxed;

/// Whether any node of @btree on the way to a key in @keys is damaged, or
/// cannot be read. Each is looked at while it is held, so that none that left
/// the memory meanwhile is missed: it is read again.
pub fn damaged(fs: &Fs, btree: Btree, keys: &RangeInclusive<Bpos>) -> bool {
    (0..BTREE_MAX_DEPTH)
        .try_fold(false, |bad, level| {
            Ok::<_, BchError>(bad || level_damaged(fs, btree, keys, level)?)
        })
        .unwrap_or(true)
}

fn level_damaged(
    fs: &Fs,
    btree: Btree,
    keys: &RangeInclusive<Bpos>,
    level: u32,
) -> Result<bool, BchError> {
    let trans = bcachefs_kernel::btree_trans!(fs);
    let mut at = *keys.start();
    loop {
        let node = trans.lockrestart_do(|t| {
            // no BtreeNodeIter: it asserts what a damaged interior node breaks
            let flags = BtreeIterFlags::empty();
            let mut iter = BtreeIter::new_level(t, btree, at, level, flags);
            iter.traverse(t)?;
            let node = iter.node(t);
            Ok(node.map(|n| (n.node().flags.need_rewrite_error(Relaxed), n.key().k.p)))
        })?;
        match node {
            // above the root; the leaves are never
            None => return Ok(level == 0),
            Some((true, _)) => return Ok(true),
            Some((false, last)) => match after(last, at, *keys.end()) {
                ControlFlow::Break(damaged) => return Ok(damaged),
                ControlFlow::Continue(next) => at = next,
            },
        }
    }
}

/// After a good node that ends at @last, got for the key @at, if the keys up to
/// @end matter: the key to go on with, or whether they are damaged. A node that
/// ends before the key looked for shows a gap: a damaged parent names none for it.
fn after(last: Bpos, at: Bpos, end: Bpos) -> ControlFlow<bool, Bpos> {
    if last < at {
        ControlFlow::Break(true)
    } else if last >= end {
        ControlFlow::Break(false)
    } else {
        ControlFlow::Continue(last.successor())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bcachefs_kernel::btree::bkey::spos;
    use std::ops::ControlFlow::{Break, Continue};

    #[test]
    fn a_gap_between_two_nodes_is_damage() {
        let (at, end) = (spos(1, 10, 0), spos(1, 20, u32::MAX));
        assert_eq!(after(spos(1, 9, u32::MAX), at, end), Break(true));
        assert_eq!(after(at, at, end), Continue(at.successor()));
        assert_eq!(after(spos(1, 20, 0), at, end), Continue(spos(1, 20, 1)));
        assert_eq!(after(end, at, end), Break(false));
        assert_eq!(after(spos(2, 0, 0), at, end), Break(false));
    }
}
