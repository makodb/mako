use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf};

fn main() {
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../../third-party/timelib-2026.02");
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
        assert_eq!(actual, expected, "pinned calendar source {name}");
        println!("cargo:rerun-if-changed={}", path.display());
    }
    assert_eq!(env::var("CARGO_CFG_TARGET_OS").unwrap(), "linux");
    assert_eq!(env::var("CARGO_CFG_TARGET_POINTER_WIDTH").unwrap(), "64");
    let mut build = cc::Build::new();
    build
        .std("c11")
        .opt_level(2)
        .debug(false)
        .warnings(false)
        .flag("-fvisibility=hidden")
        .include(&root);
    for name in [
        "HAVE_GETTIMEOFDAY",
        "HAVE_STRING_H",
        "HAVE_DIRENT_H",
        "HAVE_SYS_TIME_H",
        "HAVE_UNISTD_H",
        "_GNU_SOURCE",
    ] {
        build.define(name, None);
    }
    for name in fs::read_to_string(root.join("compiled-sources.txt"))
        .unwrap()
        .lines()
    {
        build.file(root.join(name));
    }
    build.file("src/bridge.c").compile("mako_calendar");
    println!("cargo:rustc-link-lib=m");
    println!("cargo:rerun-if-changed=src/bridge.c");
}
