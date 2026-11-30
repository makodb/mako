//! Run the pinned upstream SQL parser/runner through Mako storage.
#![forbid(unsafe_code)]
mod backend;
use async_trait::async_trait;
use sqltest::{
    cli::{BackendRun, Flavor},
    BackendError, FileResult,
};
use std::process::ExitCode;

struct MakoFlavor;
#[async_trait(?Send)]
impl Flavor for MakoFlavor {
    fn bin_name(&self) -> &'static str {
        "mako_sqltest"
    }
    fn extra_backends(&self) -> &'static [&'static str] {
        &["mako"]
    }
    fn default_backend(&self) -> &'static str {
        "mako"
    }
    async fn run_backend(
        &self,
        name: &str,
        run: BackendRun<'_>,
    ) -> Option<Result<Vec<FileResult>, BackendError>> {
        if name != "mako" {
            return None;
        }
        if run.mvcc {
            return Some(Err(BackendError::NotAvailable(
                "Turso MVCC is not Mako's transaction authority".into(),
            )));
        }
        let backend = match backend::Mako::new(run.timeout) {
            Ok(backend) => backend,
            Err(error) => return Some(Err(error)),
        };
        Some(run.run(backend).await)
    }
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    // Upstream silently omits a requested file check if close returns no file.
    // Mako has no SQLite file to hand to that checker, so refuse the option.
    if std::env::args_os().any(|arg| {
        let arg = arg.to_string_lossy();
        arg == "--cross-check-binary" || arg.starts_with("--cross-check-binary=")
    }) {
        eprintln!("Mako corpus storage has no SQLite file for --cross-check-binary");
        return ExitCode::from(2);
    }
    srpc::logging::Log::set_level(srpc::logging::Log::WARN);
    sqltest::cli::run(&MakoFlavor).await
}
