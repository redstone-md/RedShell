//! The tokio runtime server clients run on: one thread, started on first
//! use, for the rest of the process. Requests and WebSockets need tokio,
//! which GPUI's executors are not; their results come back as ordinary
//! futures any executor can await.

use std::future::Future;
use std::sync::OnceLock;

use tokio::runtime::{Builder, Handle};

fn handle() -> &'static Handle {
    static HANDLE: OnceLock<Handle> = OnceLock::new();
    HANDLE.get_or_init(|| {
        let runtime = Builder::new_current_thread().enable_all().build().expect("starting the server client runtime");
        let handle = runtime.handle().clone();
        std::thread::Builder::new()
            .name("redshell-servers".into())
            .spawn(move || runtime.block_on(std::future::pending::<()>()))
            .expect("starting the server client thread");
        handle
    })
}

/// Runs `future` on the runtime; the result can be awaited anywhere.
pub fn spawn<T: Send + 'static>(future: impl Future<Output = T> + Send + 'static) -> impl Future<Output = T> {
    let task = handle().spawn(future);
    async move {
        match task.await {
            Ok(value) => value,
            // Tasks are never cancelled, so this is a panic: pass it on.
            Err(err) => std::panic::resume_unwind(err.into_panic()),
        }
    }
}

/// Starts `future` on the runtime and lets it run on its own.
pub fn detach(future: impl Future<Output = ()> + Send + 'static) {
    handle().spawn(future);
}
