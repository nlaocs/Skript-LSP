fn main() {
    // Macro expansion tracks files it has already seen. Also invalidate the
    // bindings when the set of WIT files in the package changes.
    println!("cargo::rerun-if-changed=wit");
}
