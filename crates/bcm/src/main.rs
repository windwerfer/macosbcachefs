// SPDX-License-Identifier: GPL-2.0
//! bcm: see lib.rs and `bcm help`.

// Windows: without the process's own exit work, which can fault under Wine
// (../winbcachefs/docs/agents/wine-exit-hang.md).
#[cfg(windows)]
use bcachefs_kernel::os::process::exit;
#[cfg(not(windows))]
use std::process::exit;

fn main() {
    if let Err(e) = bcm::stderr::start() {
        eprintln!("bcm: standard error: {e}");
        exit(bcm_core::error::Class::HostIo.exit_code());
    }
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let code = bcm::run(&args, &mut std::io::stdout().lock(), &mut std::io::stderr());
    bcm::engine::settle();
    bcm::stderr::finish();
    exit(code);
}
