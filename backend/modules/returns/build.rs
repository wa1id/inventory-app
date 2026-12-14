#![allow(clippy::print_stdout)] // cargo reads build-script stdout

fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
