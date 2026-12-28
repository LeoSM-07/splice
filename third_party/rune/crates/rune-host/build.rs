fn main() {
    println!("cargo:rustc-check-cfg=cfg(splice_dev)");
    println!("cargo:rerun-if-env-changed=SPLICE_EDITION");
    if std::env::var("SPLICE_EDITION").as_deref() == Ok("dev") {
        println!("cargo:rustc-cfg=splice_dev");
    }
}
