fn main() {
    build_metadata();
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

fn command(program: &str, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new(program)
        .args(args)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn build_metadata() {
    println!("cargo:rerun-if-env-changed=MAKO_MONGODB_SOURCE_REVISION");
    println!("cargo:rerun-if-env-changed=RUSTC");
    for path in [
        "src",
        "tests",
        "build.rs",
        "Cargo.toml",
        "../Cargo.toml",
        "../Cargo.lock",
        "../sto-rocksdb/src",
        "../sto-core/src",
        "../mrx-rocks/src",
        "../mrx-core/src",
        "../mako-engine-sto/src",
        "../mako-engine/src",
        "../../third-party/bson-2.15.0/src",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    for name in [
        Some("HEAD".to_owned()),
        command("git", &["symbolic-ref", "-q", "HEAD"]),
        Some("packed-refs".to_owned()),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(path) = command(
            "git",
            &["rev-parse", "--path-format=absolute", "--git-path", &name],
        ) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    let revision = std::env::var("MAKO_MONGODB_SOURCE_REVISION")
        .ok()
        .or_else(|| {
            let mut revision = command("git", &["rev-parse", "HEAD"])?;
            // New reference cases often precede Rust edits. Any local change
            // in the endpoint or its tests proves the worktree is dirty and
            // avoids a full submodule scan over a network filesystem.
            let status = command(
                "git",
                &[
                    "status",
                    "--porcelain",
                    "--untracked-files=normal",
                    "--",
                    ".",
                    "../../tests/mongodb",
                    "../../scripts/test_mongodb.sh",
                ],
            )
            .filter(|local| !local.is_empty())
            .or_else(|| {
                command(
                    "git",
                    &["status", "--porcelain", "--untracked-files=normal"],
                )
            });
            match status {
                Some(status) if status.is_empty() => (),
                Some(_) => revision.push_str("-dirty"),
                None => revision.push_str("-unverified"),
            }
            Some(revision)
        })
        .unwrap_or_else(|| "unknown".into());
    let rustc = command(
        &std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into()),
        &["--version"],
    )
    .expect("rustc version is available during compilation");
    let target = std::env::var("TARGET").expect("Cargo target");
    for (name, value) in [("REVISION", revision), ("RUSTC", rustc), ("TARGET", target)] {
        assert!(
            !value.contains(['\r', '\n']),
            "build metadata must fit on one line"
        );
        println!("cargo:rustc-env=MAKO_MONGODB_BUILD_{name}={value}");
    }
}
