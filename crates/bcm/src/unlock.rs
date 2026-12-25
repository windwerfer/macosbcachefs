// SPDX-License-Identifier: GPL-2.0
//! The key of a passphrase-locked filesystem. Asking for the passphrase is
//! fs/'s: without a key, its open does (request_key()). Here are the
//! passphrase file, as upstream's `mount --passphrase-file` reads one, and
//! the bound on what a damaged superblock may have scrypt do.

use crate::engine::engine_error;
use crate::host;
use crate::walk::host_shown;
use bcachefs_kernel::format::Key;
use bcachefs_kernel::opts::OptsGiven;
use bcachefs_kernel::sb::io::read_super_silent;
use bcachefs_kernel::util::prompt::without_line_ending;
use bcm_core::error::{Class, Error, Result};
use std::ffi::CString;
use std::path::Path;
use zeroize::Zeroizing;

/// scrypt's memory, N * r * 128 bytes, as a power of two: 1 GiB. Upstream's
/// format asks for 16 MiB.
const KDF_MEMORY_LOG2_MAX: u32 = 30;
/// scrypt's work, N * r * p, as a power of two: 32 times that of upstream's
/// format.
const KDF_WORK_LOG2_MAX: u32 = 26;

/// The key @file's passphrase gives, for the filesystem on @devs if it is
/// locked. None without a file: fs/ asks. @opts are those of the open to come.
pub fn user_key(devs: &[CString], opts: &OptsGiven, file: Option<&Path>) -> Result<Option<Key>> {
    let mut key = None;
    for dev in devs {
        // what is wrong with a superblock, the open says
        let Ok(handle) = read_super_silent(dev, &mut opts.clone()) else {
            continue;
        };
        let sb = handle.sb();
        let Some(crypt) = sb.crypt().filter(|c| c.key().is_encrypted()) else {
            continue;
        };
        check_kdf(crypt.scrypt_n(), crypt.scrypt_r(), crypt.scrypt_p())?;
        let Some(file) = file.filter(|_| key.is_none()) else {
            continue;
        };

        let derived = crypt
            .derive_passphrase(without_line_ending(read(file)?.as_bytes()))
            .map_err(|e| engine_error(Class::Open, "the passphrase's key", &e))?;
        let mut sb_key = crypt.key().clone();
        sb_key.chacha20(&derived, sb.nonce());
        if sb_key.is_encrypted() {
            return Err(Error::new(
                Class::Open,
                format!("{}: incorrect passphrase", host_shown(file)),
            ));
        }
        key = Some(derived);
    }
    Ok(key)
}

fn read(file: &Path) -> Result<Zeroizing<String>> {
    std::fs::read_to_string(file)
        .map(Zeroizing::new)
        .map_err(|e| host(host_shown(file), &e))
}

/// The parameters are the superblock's, as powers of two: an allocation that
/// fails aborts the process, and a derivation can take years.
fn check_kdf(n: u16, r: u16, p: u16) -> Result<()> {
    let [n, r, p] = [n, r, p].map(u32::from);
    if n + r + 7 > KDF_MEMORY_LOG2_MAX || n + r + p > KDF_WORK_LOG2_MAX {
        return Err(Error::new(
            Class::Open,
            format!(
                "the superblock's scrypt parameters (N=2^{n}, r=2^{r}, p=2^{p}) are far beyond \
                 what bcachefs uses: damaged, or made to exhaust this machine"
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_affordable_key_derivations_run() {
        // upstream's kdf_init()
        assert!(check_kdf(14, 3, 4).is_ok());
        // never set: fs/ says so
        assert!(check_kdf(0, 0, 0).is_ok());
        for (n, r, p) in [(40, 3, 0), (14, 3, 12), (0, 0, 29), (65535, 65535, 65535)] {
            assert_eq!(check_kdf(n, r, p).unwrap_err().class, Class::Open);
        }
    }
}
