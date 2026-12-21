//! A dedicated tokio runtime for process and file I/O. gpui runs its own executor,
//! so tokio work is spawned here and awaited from gpui tasks (join handles and
//! tokio channels are executor-agnostic). Never block gpui's thread on this runtime.
use std::future::Future;
use std::sync::OnceLock;
use tokio::runtime::Runtime;

fn runtime() -> &'static Runtime {
    static RT: OnceLock<Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("sennit-io")
            .build()
            .expect("start tokio runtime")
    })
}

/// Runs `fut` on the tokio runtime; awaiting the result from gpui is fine.
/// A panic inside `fut` is reported as an error string.
pub async fn run<F, T>(fut: F) -> Result<T, String>
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    runtime().spawn(fut).await.map_err(|e| e.to_string())
}

/// Enters the runtime so code that calls `tokio::spawn` (like agent backends) works.
pub fn enter() -> tokio::runtime::EnterGuard<'static> {
    runtime().enter()
}
