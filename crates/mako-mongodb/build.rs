fn main() {
    println!("cargo:rerun-if-env-changed=PCRE2_SYS_STATIC");
    assert_ne!(
        std::env::var("PCRE2_SYS_STATIC").as_deref(),
        Ok("1"),
        "use scripts/mongodb_container.sh to build with the pinned PCRE2 engine"
    );
    pkg_config::Config::new()
        .exactly_version("10.40")
        .cargo_metadata(false)
        .probe("libpcre2-8")
        .expect("PCRE2 10.40 is required; build through scripts/mongodb_container.sh");
}
