//! Rebuild when a demo migration is added (see `crates/kernel/build.rs`).

// Build scripts talk to cargo on stdout.
#![allow(clippy::print_stdout)]

fn main() {
    println!("cargo:rerun-if-changed=migrations/demo");
}
