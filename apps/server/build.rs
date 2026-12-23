//! 表の変更を足したら、作り直す。

fn main() {
    println!("cargo::rerun-if-changed=migrations");
}
