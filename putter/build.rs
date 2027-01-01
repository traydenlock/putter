//! Gives the Windows program its icon and version.
fn main() {
    println!("cargo:rerun-if-changed=../packaging/windows/putter.rc");
    println!("cargo:rerun-if-changed=../packaging/windows/putter.ico");
    #[cfg(windows)]
    embed_resource::compile("../packaging/windows/putter.rc", embed_resource::NONE)
        .manifest_optional()
        .expect("the icon and version resource");
}
