//! Stage the lockfile that pins this build's dependencies, so the validator
//! manifest can digest it without assuming where a source package puts it.
//!
//! A checkout and the crates.io package carry the core `Cargo.lock` at the root.
//! The Python source package is built from `bindings/python`, whose own lock is
//! the one Cargo resolves there; maturin 1.17 stopped shipping the root copy.
use std::path::Path;

/// First match wins. `scripts/check-python-sdist.py` reads this list.
const LOCKS: [&str; 2] = ["Cargo.lock", "bindings/python/Cargo.lock"];

pub fn stage() {
    let staged = Path::new(&std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"))
        .join("dependency.lock");
    if let Some(lock) = LOCKS.iter().find(|lock| Path::new(lock).is_file()) {
        println!("cargo:rerun-if-changed={lock}");
        // Read then write: copying would carry over a read-only source mode and
        // make the next staging of the same file fail.
        let bytes = std::fs::read(lock).unwrap_or_else(|e| panic!("read {lock}: {e}"));
        std::fs::write(&staged, bytes).expect("stage dependency.lock");
        return;
    }
    // Only the Linux validator identity embeds the lock; never invent one.
    let linux = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "linux");
    assert!(
        !linux,
        "no dependency lockfile in this source package; looked for {LOCKS:?}"
    );
}
