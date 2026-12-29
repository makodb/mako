/// Lose a handle as in a failing application. A clean drop would close its
/// session, and with it the results which the next leader has to know.
pub fn crash_handle<T>(handle: T) {
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _handle = handle;
        panic!("simulated application failure");
    }));
    assert!(failed.is_err());
}
