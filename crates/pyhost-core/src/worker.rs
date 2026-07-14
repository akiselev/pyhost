use std::future::Future;

use crate::error::{CoreError, Result};

/// The default minimum stack size uv requires; mirrors `uv_configuration::min_stack_size`.
const UV_DEFAULT_STACK_SIZE: usize = 4 * 1024 * 1024;
const UV_MIN_STACK_SIZE: usize = 1024 * 1024;

/// Run a provisioning future the way uv's own entry point runs its command loop.
///
/// uv's resolver and installer overflow Rust's default 2 MiB thread stack; upstream
/// normalizes this by executing on a dedicated thread with a configurable >= 4 MiB
/// stack, a current-thread Tokio runtime whose worker stack matches, and a boxed
/// root future. Every in-process uv invocation must go through this entry point:
/// calling `EnvironmentManager::prepare` or `UvBackend` methods on an ordinary
/// thread or runtime is unsound sizing, even when it appears to work.
pub fn block_on_provisioning<T, F, Fut>(f: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = T>,
{
    let stack_size = uv_stack_size();
    let thread = std::thread::Builder::new()
        .name("pyhost-provision".to_owned())
        .stack_size(stack_size)
        .spawn(move || {
            let runtime =
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .thread_stack_size(stack_size)
                    .build()
                    .map_err(|error| {
                        CoreError::Internal(anyhow::Error::from(error).context(
                            "failed to build the Tokio runtime for environment provisioning",
                        ))
                    })?;
            let result = runtime.block_on(Box::pin(f()));
            // Mirror uv's shutdown: the resolver may hold speculative requests whose
            // completion nothing needs; waiting for them can hang the caller.
            runtime.shutdown_background();
            Ok(result)
        })
        .map_err(|error| CoreError::io("<pyhost-provision-thread>", error))?;
    thread
        .join()
        .map_err(|_| CoreError::Internal(anyhow::anyhow!("provisioning thread panicked")))?
}

/// Mirrors uv's stack sizing: `UV_STACK_SIZE`, then `RUST_MIN_STACK`, then the uv
/// default, never below uv's hard minimum.
fn uv_stack_size() -> usize {
    let configured = std::env::var("UV_STACK_SIZE")
        .ok()
        .or_else(|| std::env::var("RUST_MIN_STACK").ok())
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(UV_DEFAULT_STACK_SIZE);
    if configured < UV_MIN_STACK_SIZE {
        UV_DEFAULT_STACK_SIZE
    } else {
        configured
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_futures_and_returns_their_output() {
        let value = block_on_provisioning(|| async { 41 + 1 }).unwrap();
        assert_eq!(value, 42);
    }

    #[test]
    fn default_stack_size_matches_uv_minimums() {
        assert!(uv_stack_size() >= UV_MIN_STACK_SIZE);
    }
}
