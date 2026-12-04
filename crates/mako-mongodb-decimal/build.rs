use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf};

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../../third-party/IntelRDFPMathLib20U1");
    for name in ["SOURCES.sha256", "compiled-sources.txt"] {
        println!("cargo:rerun-if-changed={}", root.join(name).display());
    }
    for line in fs::read_to_string(root.join("SOURCES.sha256"))
        .unwrap()
        .lines()
    {
        let (expected, name) = line.split_once("  ").expect("source digest entry");
        let path = root.join(name);
        let actual = format!("{:x}", Sha256::digest(fs::read(&path).unwrap()));
        assert_eq!(actual, expected, "pinned decimal source {name}");
        println!("cargo:rerun-if-changed={}", path.display());
    }
    assert_eq!(env::var("CARGO_CFG_TARGET_OS").unwrap(), "linux");
    assert_eq!(env::var("CARGO_CFG_TARGET_POINTER_WIDTH").unwrap(), "64");
    assert_eq!(env::var("CARGO_CFG_TARGET_ENDIAN").unwrap(), "little");
    let mut build = cc::Build::new();
    build
        .std("c11")
        .opt_level(2)
        .debug(false)
        .warnings(false)
        .flag("-fvisibility=hidden")
        .include(root.join("LIBRARY/src"))
        .include(root.join("LIBRARY/float128"));
    for (name, value) in [
        ("DECIMAL_CALL_BY_REFERENCE", "0"),
        ("DECIMAL_GLOBAL_ROUNDING", "0"),
        ("DECIMAL_GLOBAL_EXCEPTION_FLAGS", "0"),
        ("UNCHANGED_BINARY_STATUS_FLAGS", "0"),
        ("USE_COMPILER_F128_TYPE", "0"),
        ("USE_COMPILER_F80_TYPE", "0"),
        ("USE_NATIVE_QUAD_TYPE", "0"),
        ("LINUX", "1"),
        ("linux", "1"),
        ("efi2", "1"),
        ("EFI2", "1"),
        ("gcc", "1"),
    ] {
        build.define(name, value);
    }
    for name in fs::read_to_string(root.join("compiled-sources.txt"))
        .unwrap()
        .lines()
    {
        build.file(root.join(name));
    }
    build.file("src/bridge.c").compile("mako_decimal");
    println!("cargo:rustc-link-lib=m");
    println!("cargo:rerun-if-changed=src/bridge.c");
}
