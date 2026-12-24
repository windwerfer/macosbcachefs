// SPDX-License-Identifier: GPL-2.0
//! What can be read of a file around the places that cannot.

use crate::walk::{File, Tree};
use std::ops::Range;

/// How many pieces of a file are read in steps although nothing says where its
/// extents are: past that a piece is given up if nothing does at its end either.
const MAX_STEPPED: u32 = 4;

/// How many pieces before in the same file were read in steps, in a row.
#[derive(Default)]
pub struct Stepped(u32);

/// @range of @file, whose read failed, read again in parts: its data, zeroes
/// where nothing could be read, and how many bytes those are. One read for each
/// part that the image says it may be cut into, whatever is bad.
pub fn salvage(
    img: &dyn Tree,
    file: File<'_>,
    range: Range<u64>,
    stepped: &mut Stepped,
) -> (Vec<u8>, u64) {
    let len = range.end - range.start;
    let mut bounds = if let Some(cuts) = img.cuts(file, range.clone()) {
        stepped.0 = 0;
        cuts
    } else {
        let step = (img.piece() / 16).max(1);
        let last = range.end.saturating_sub(step).max(range.start);
        if stepped.0 >= MAX_STEPPED && img.cuts(file, last..range.end).is_none() {
            return (vec![0; len as usize], len);
        }
        stepped.0 += 1;
        // to come near the end of the damaged node
        range.clone().step_by(step as usize).collect()
    };
    bounds.retain(|c| range.contains(c));
    bounds.push(range.start);
    bounds.sort_unstable();
    bounds.dedup();
    let ends = bounds.iter().skip(1).copied().chain([range.end]);

    let mut data = Vec::with_capacity(len as usize);
    let mut missing = 0;
    for (start, end) in bounds.iter().copied().zip(ends) {
        match img.read(file, start..end) {
            Ok(part) => data.extend(part),
            Err(_) => missing += end - start,
        }
        data.resize((end - range.start) as usize, 0);
    }
    (data, missing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_tree::{PIECE, TestTree};
    use crate::walk::resolve;

    const EXTENT: usize = PIECE / 8;

    /// What salvage() gives of a file of @data with the extents @bad: its data,
    /// what is missing, and how many reads it took.
    fn salvaged(data: &[u8], bad: &[usize]) -> (Vec<u8>, u64, u64) {
        let img = TestTree::new().file_bad("f", data, EXTENT, bad);
        let (inum, bi) = resolve(&img, &[b"f".to_vec()]).unwrap();
        let (got, missing) = salvage(
            &img,
            (inum, &bi),
            0..data.len() as u64,
            &mut Stepped::default(),
        );
        (got, missing, img.reads())
    }

    #[test]
    fn only_the_bad_extents_are_missing_wherever_they_are() {
        let data: Vec<u8> = (0..PIECE - 100).map(|i| (i % 251) as u8 + 1).collect();
        for bad in [
            &[0][..],
            &[3],
            &[7],
            &[0, 7],
            &[1, 2, 5],
            &[0, 1, 2, 3, 4, 5, 6, 7],
        ] {
            let mut want = data.clone();
            for b in bad {
                let end = want.len().min((b + 1) * EXTENT);
                want[b * EXTENT..end].fill(0);
            }
            let zeroes = want.iter().filter(|&&b| b == 0).count() as u64;
            let (got, missing, _) = salvaged(&data, bad);
            assert_eq!(missing, zeroes, "{bad:?}");
            assert!(got == want, "{bad:?}");
        }
    }

    #[test]
    fn thousands_of_bad_places_take_one_read_for_each_part() {
        let data = vec![7; 4096 * EXTENT];
        let every_other: Vec<_> = (0..4096).step_by(2).collect();
        let (_, missing, reads) = salvaged(&data, &every_other);
        assert_eq!(missing, data.len() as u64 / 2);
        assert_eq!(reads, 4096);
    }

    #[test]
    fn cuts_that_make_no_sense_change_nothing() {
        let data = vec![7; 3 * EXTENT];
        let img = TestTree::new().file_bad("f", &data, EXTENT, &[1]).cut_at(&[
            u64::MAX,
            1024,
            0,
            1024,
            512,
            9999,
        ]);
        let (inum, bi) = resolve(&img, &[b"f".to_vec()]).unwrap();
        let (got, missing) = salvage(
            &img,
            (inum, &bi),
            0..data.len() as u64,
            &mut Stepped::default(),
        );
        assert_eq!((got.len(), missing), (data.len(), EXTENT as u64));
    }

    #[test]
    fn a_long_file_whose_extents_are_unknown_is_not_read_in_steps_to_its_end() {
        const PIECES: usize = 100;
        let data = vec![7; PIECES * PIECE];
        // what can be read again begins in the middle of a piece
        let good = (PIECES - 2) * PIECE + PIECE / 2;
        let img = TestTree::new().file_blind("f", &data, 0..good);
        let (inum, bi) = resolve(&img, &[b"f".to_vec()]).unwrap();
        let (mut stepped, mut lost) = (Stepped::default(), 0);
        for range in crate::walk::pieces(data.len() as u64, PIECE as u64) {
            if img.read((inum, &bi), range.clone()).is_err() {
                lost += salvage(&img, (inum, &bi), range, &mut stepped).1;
            }
        }
        assert_eq!(lost, good as u64);
        assert!(img.reads() < 200, "{}", img.reads());
    }
}
