// SPDX-License-Identifier: GPL-2.0
//! stderr of the whole program, which goes through src/stderr.rs.

use std::process::Command;

#[test]
fn all_messages_arrive_before_the_program_ends() {
    let image = "bcm-test-no-such-image.img";
    for _ in 0..20 {
        let bcm = Command::new(env!("CARGO_BIN_EXE_bcm"))
            .args(["show-super", image])
            .output()
            .unwrap();
        let said = String::from_utf8(bcm.stderr).unwrap();
        assert_eq!(bcm.status.code(), Some(3), "{said}");
        assert!(said.starts_with("bcm: "), "{said}");
        assert!(said.contains(image) && said.ends_with('\n'), "{said}");
    }
}
