// SPDX-License-Identifier: GPL-2.0
//! bcm stays a reader: its sources call none of fs/'s namespace writes or
//! commits, and open nothing read-write. The fixture writer, which does, is
//! bc-fixture in bcachefs-test-images (fixture/, pinned by CORPUS).

const SOURCES: [(&str, &str); 23] = [
    ("damage.rs", include_str!("../src/damage.rs")),
    ("doubt.rs", include_str!("../src/doubt.rs")),
    ("ending.rs", include_str!("../src/ending.rs")),
    ("engine.rs", include_str!("../src/engine.rs")),
    ("export.rs", include_str!("../src/export.rs")),
    ("host.rs", include_str!("../src/host.rs")),
    ("journal.rs", include_str!("../src/journal.rs")),
    ("left.rs", include_str!("../src/left.rs")),
    ("lib.rs", include_str!("../src/lib.rs")),
    ("lost.rs", include_str!("../src/lost.rs")),
    ("main.rs", include_str!("../src/main.rs")),
    ("mount.rs", include_str!("../src/mount.rs")),
    ("nfs.rs", include_str!("../src/nfs.rs")),
    ("origin.rs", include_str!("../src/origin.rs")),
    ("out.rs", include_str!("../src/out.rs")),
    ("plan.rs", include_str!("../src/plan.rs")),
    ("report.rs", include_str!("../src/report.rs")),
    ("rescue.rs", include_str!("../src/rescue.rs")),
    ("stderr.rs", include_str!("../src/stderr.rs")),
    ("test_tree.rs", include_str!("../src/test_tree.rs")),
    ("trust.rs", include_str!("../src/trust.rs")),
    ("unlock.rs", include_str!("../src/unlock.rs")),
    ("walk.rs", include_str!("../src/walk.rs")),
];

const WRITES: [&str; 8] = [
    "create_trans",
    "link_trans",
    "unlink_trans",
    "rename_trans",
    "trans_commit_do",
    "inode::rm(",
    "set_read_only(false)",
    "set_nochanges(false)",
];

/// Lookups that can give an older state of an inode (docs/pitfalls.md).
const OLD_INODE: [&str; 6] = [
    "find_by_inum(fs",
    "find_by_inum(self",
    "find_by_inum_trans(",
    "find_by_inum_nowarn_trans(",
    "find_by_inum_in_snapshot(",
    "BtreeIterFlags::CACHED",
];

fn none_mentions(words: &[&str]) {
    for (file, text) in SOURCES {
        for w in words {
            assert!(!text.contains(w), "crates/bcm/src/{file} mentions {w}");
        }
    }
}

#[test]
fn no_source_calls_a_write() {
    none_mentions(&WRITES);
}

#[test]
fn no_source_may_get_an_old_inode() {
    none_mentions(&OLD_INODE);
}

/// The two options without which fs/ writes to an image it opens.
#[test]
fn every_image_is_opened_without_changes() {
    let engine = include_str!("../src/engine.rs");
    let (_, options) = engine.split_once("\nfn read_only_opts() ").unwrap();
    let (options, _) = options.split_once("\n}\n").unwrap();
    let set: Vec<_> = options.lines().map(str::trim).collect();
    for option in ["o.set_nochanges(true);", "o.set_read_only(true);"] {
        assert!(set.contains(&option), "{option}");
    }
    // and no other options are ever made
    let made: usize = SOURCES
        .iter()
        .map(|(_, text)| text.matches("OptsGiven::default()").count())
        .sum();
    assert_eq!(made, 1);
}

/// Every source file is one SOURCES checks; read from the tree, so only where
/// the tree is the host's.
#[cfg(not(windows))]
#[test]
fn every_source_is_checked() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    found.sort();
    let listed: Vec<&str> = SOURCES.iter().map(|(f, _)| *f).collect();
    assert_eq!(found, listed);
}
