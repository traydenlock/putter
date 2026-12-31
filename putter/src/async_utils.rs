//! Tokio runtime access for worker threads.
use std::cell::RefCell;
thread_local! {
    static TOKIO_RUNTIME: RefCell<Option<tokio::runtime::Runtime>> = const { RefCell::new(None) };
}
/// Runs `f` with this thread's Tokio runtime. Meant for worker threads.
pub fn with_runtime<F, R>(f: F) -> Result<R, String>
where
    F: FnOnce(&tokio::runtime::Runtime) -> R,
{
    TOKIO_RUNTIME.with(|rt| {
        let mut rt_ref = rt.borrow_mut();
        if rt_ref.is_none() {
            *rt_ref = Some(
                tokio::runtime::Runtime::new().map_err(|e| format!("Failed to create runtime: {e}"))?,
            );
        }
        rt_ref
            .as_ref()
            .map(f)
            .ok_or_else(|| "thread-local Tokio runtime unavailable".to_string())
    })
}
