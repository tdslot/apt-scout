fn main() {
    // The write harness is compiled in with `--cfg apt_scout_write_harness`, so rustc has to know
    // the name is expected; otherwise every `#[cfg(...)]` in the tree trips the unexpected_cfgs
    // lint, and the alternative (`#![allow(unexpected_cfgs)]`) would also hide a misspelt name in
    // the very attributes the compile-out depends on.
    println!("cargo:rustc-check-cfg=cfg(apt_scout_write_harness)");
    // The fixture launch is the second test-only cfg, and it is declared here for the same reason
    // (ADR-0017): `scripts/tui-demo.sh` sets it for one build of this crate, every other build sees
    // it off, and a misspelt name in the attribute that compiles it out must be a compile error.
    println!("cargo:rustc-check-cfg=cfg(apt_scout_offline_demo)");
}
