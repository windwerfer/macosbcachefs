// SPDX-License-Identifier: GPL-2.0
//! An image file of a test's own, and bcm asked about it.

use std::io::Result;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Gone when it is dropped.
pub struct Image(pub PathBuf);

impl Image {
    /// The path of one, which the test has to make.
    pub fn named(name: &str) -> Self {
        let name = format!("bcm-{}-{name}", std::process::id());
        Image(std::env::temp_dir().join(name))
    }

    /// The exit code of the command @before the image, with @after it, its output and its
    /// messages.
    pub fn asked(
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

impl Drop for Image {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
