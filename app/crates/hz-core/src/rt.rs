//! One tokio runtime for all network I/O, next to gpui's own executor.
//!
//! Everything that needs tokio (tonic, reqwest, timers) runs on it: the public async APIs of the core hop onto
//! it with [`on_rt`], so they can be awaited from gpui's executor, from a native background thread
//! ([`block_on`]) or from the runtime itself.
use std::{future::Future, sync::OnceLock};

static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

pub fn rt() -> &'static tokio::runtime::Runtime {
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(4)
            .thread_name("hz-net")
            .enable_all()
            .build()
            .expect("tokio runtime")
    })
}

/// Aborts the task when dropped: dropping the awaiting future (e.g. a gpui Task) cancels the RPC.
pub struct AbortOnDrop(pub tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Runs `f` on the runtime and awaits it from any executor (gpui's included).
pub async fn on_rt<T: Send + 'static>(f: impl Future<Output = T> + Send + 'static) -> T {
    let h = rt().spawn(f);
    let _guard = AbortOnDrop(h.abort_handle());
    match h.await {
        Ok(v) => v,
        Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
        Err(e) => panic!("network task cancelled: {e}"),
    }
}

/// Blocks the calling thread until `f` finished on the runtime. For native background entry points (an iOS
/// BGTask thread, an Android Worker): never call it from inside an async task.
pub fn block_on<T: Send + 'static>(f: impl Future<Output = T> + Send + 'static) -> T {
    futures::executor::block_on(on_rt(f))
}

/// Fire and forget on the runtime.
pub fn spawn(f: impl Future<Output = ()> + Send + 'static) {
    drop(rt().spawn(f));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_on_and_on_rt_work_from_plain_threads() {
        let v = block_on(async {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            21 * 2
        });
        assert_eq!(v, 42);
        let nested = block_on(async { on_rt(async { 7 }).await });
        assert_eq!(nested, 7);
    }
}
