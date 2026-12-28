#[cfg(not(feature = "s3-sim"))]
fn main() {}

#[cfg(feature = "s3-sim")]
fn main() {
    use std::{env, fs, path::PathBuf};
    assert_eq!(env::var("CARGO_CFG_TARGET_OS").unwrap(), "linux");
    let adapter = PathBuf::from("../../third-party/rocksdb-cloud-adapter");
    let rocks =
        PathBuf::from(env::var_os("DEP_ROCKSDB_CARGO_MANIFEST_DIR").unwrap()).join("rocksdb");
    let sdk = PathBuf::from(
        env::var_os("AWS_SDK_ROOT").expect("set AWS_SDK_ROOT to the AWS C++ SDK prefix"),
    );
    println!("cargo:rerun-if-env-changed=AWS_SDK_ROOT");
    for dir in [&adapter, &rocks, &PathBuf::from("native")] {
        println!("cargo:rerun-if-changed={}", dir.display());
    }
    // The C API has no factory for arbitrary Env instances. Use the exact
    // wrapper definitions of our pinned engine rather than transmuting handles.
    let definitions = fs::read_to_string(rocks.join("db/c.cc")).unwrap();
    let mut wrappers = String::new();
    for name in ["rocksdb_t", "rocksdb_env_t"] {
        let first = definitions.find(&format!("struct {name} {{")).unwrap();
        let last = first + definitions[first..].find("\n};").unwrap() + 3;
        wrappers.push_str(&definitions[first..last]);
        wrappers.push('\n');
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("pinned_wrappers.h"), wrappers).unwrap();
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++20")
        .pic(true)
        .warnings(false)
        .include(&adapter)
        .include(adapter.join("include"))
        .include(&rocks)
        .include(rocks.join("include"))
        .include(sdk.join("include"))
        .include(&out)
        .file("native/bridge.cc")
        .file("native/journal.cc")
        .file("native/checkpoint.cc");
    for flag in [
        "NDEBUG",
        "ROCKSDB_PLATFORM_POSIX",
        "ROCKSDB_LIB_IO_POSIX",
        "OS_LINUX",
        "USE_AWS",
    ] {
        build.define(flag, None);
    }
    for source in fs::read_to_string(adapter.join("sources.txt"))
        .unwrap()
        .lines()
    {
        build.file(adapter.join(source));
    }
    build.compile("mako_cloud");
    println!(
        "cargo:rustc-link-search=native={}",
        sdk.join("lib").display()
    );
    for lib in [
        "aws-cpp-sdk-transfer",
        "aws-cpp-sdk-s3",
        "aws-cpp-sdk-core",
        "aws-crt-cpp",
    ] {
        println!("cargo:rustc-link-lib=dylib={lib}");
    }
}
