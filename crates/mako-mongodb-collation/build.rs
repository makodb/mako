fn main() {
    let icu = pkg_config::Config::new()
        .exactly_version("57.1")
        .statik(true)
        .cargo_metadata(false)
        .probe("icu-i18n")
        .expect("build ICU 57.1 through scripts/mongodb_container.sh");
    for dir in icu.link_paths {
        println!("cargo:rustc-link-search=native={}", dir.display());
    }
    for lib in ["icui18n", "icuuc", "icudata"] {
        println!("cargo:rustc-link-lib=static={lib}");
    }
    println!("cargo:rustc-link-lib=stdc++");
}
