fn main() {
    for (name, version) in [
        ("zlib", "1.2.11"),
        ("snappy", "1.1.7"),
        ("libzstd", "1.4.0"),
    ] {
        pkg_config::Config::new()
            .atleast_version(version)
            .probe(name)
            .unwrap_or_else(|error| panic!("native wire compressor {name}: {error}"));
    }
}
