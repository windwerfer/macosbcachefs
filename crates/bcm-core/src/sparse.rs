// SPDX-License-Identifier: GPL-2.0
//! A file written sparse: a block of zeroes is skipped over instead of
//! written, and the length is set at the end, so a hole in the image can stay a
//! hole. The skipped range reads back as zeroes everywhere; whether it takes no
//! space is up to the host's file system.

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};

/// The unit a run of zeroes is skipped in: the page and the usual cluster.
pub const BLOCK: usize = 4096;

pub struct SparseFile {
    file: File,
    len: u64,
}

impl SparseFile {
    pub fn new(file: File) -> Self {
        SparseFile { file, len: 0 }
    }

    /// @data at the end of what was written so far.
    pub fn write(&mut self, data: &[u8]) -> std::io::Result<()> {
        for block in data.chunks(BLOCK) {
            if block.iter().all(|&b| b == 0) {
                self.file.seek(SeekFrom::Current(block.len() as i64))?;
            } else {
                self.file.write_all(block)?;
            }
            self.len += block.len() as u64;
        }
        Ok(())
    }

    /// The file, its length set: a trailing run of zeroes was only seeked over.
    pub fn finish(self) -> std::io::Result<File> {
        self.file.set_len(self.len)?;
        Ok(self.file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("bcm-sparse-{}-{name}", std::process::id()))
    }

    #[test]
    fn content_is_exact() {
        let path = scratch("a");
        let mut want = vec![0u8; 64 * BLOCK + 100];
        want[5] = 1;
        want[40 * BLOCK + 7] = 2;
        let mut f = SparseFile::new(File::create(&path).unwrap());
        for piece in want.chunks(3 * BLOCK + 11) {
            f.write(piece).unwrap();
        }
        drop(f.finish().unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), want);
        std::fs::remove_file(&path).unwrap();
    }

    /// How much space a hole takes is up to the file system, so what is under the
    /// blocks shows here that nothing was written to them.
    #[test]
    fn blocks_of_zeroes_are_not_written() {
        let path = scratch("skipped");
        std::fs::write(&path, vec![0xff; 5 * BLOCK]).unwrap();
        let mut data = vec![0; 5 * BLOCK];
        data[5] = 1;
        data[3 * BLOCK + 7] = 2;
        let file = std::fs::OpenOptions::new().write(true).open(&path);
        let mut f = SparseFile::new(file.unwrap());
        f.write(&data).unwrap();
        drop(f.finish().unwrap());
        let mut want = data;
        for hole in [1, 2, 4] {
            want[hole * BLOCK..][..BLOCK].fill(0xff);
        }
        assert!(std::fs::read(&path).unwrap() == want);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn all_zeroes_and_empty() {
        for len in [0, 1, BLOCK, 3 * BLOCK + 1] {
            let path = scratch(&format!("z{len}"));
            let mut f = SparseFile::new(File::create(&path).unwrap());
            f.write(&vec![0; len]).unwrap();
            drop(f.finish().unwrap());
            assert_eq!(std::fs::read(&path).unwrap(), vec![0; len]);
            std::fs::remove_file(&path).unwrap();
        }
    }
}
