use std::future::Future;

use anyhow::{Result, bail, ensure};
use bytes::Bytes;
use tokio::sync::Mutex;

use super::{InvocationError, expired_file_reference};

pub(crate) struct Cached<T> {
    media: T,
    revision: u64,
}

impl<T> Cached<T> {
    pub fn new(media: T) -> Self {
        Self { media, revision: 0 }
    }
}

pub(crate) async fn fetch<T, D, DF, R, RF, S>(
    cached: &Mutex<Cached<T>>,
    download: D,
    refresh: R,
    same_media: S,
) -> Result<Bytes>
where
    T: Clone,
    D: Fn(T) -> DF,
    DF: Future<Output = Result<Option<Vec<u8>>, InvocationError>>,
    R: Fn() -> RF,
    RF: Future<Output = Result<T>>,
    S: Fn(&T, &T) -> bool,
{
    let (mut media, revision) = {
        let cached = cached.lock().await;
        (cached.media.clone(), cached.revision)
    };
    for attempt in 0..2 {
        match download(media.clone()).await {
            Ok(Some(bytes)) => return Ok(bytes.into()),
            Ok(None) => bail!("Фрагмент вложения недоступен"),
            Err(error) if attempt == 0 && expired_file_reference(&error) => {
                let current = {
                    let cached = cached.lock().await;
                    (cached.revision != revision).then(|| cached.media.clone())
                };
                if let Some(current) = current {
                    media = current;
                    continue;
                }
                let refreshed = refresh().await?;
                ensure!(
                    same_media(&refreshed, &media),
                    "Медиа в сообщении изменилось"
                );
                let mut cached = cached.lock().await;
                // Another worker may have refreshed while this RPC waited.
                // Its newer reference must survive this stale completion.
                if cached.revision == revision {
                    cached.media = refreshed;
                    cached.revision = cached.revision.wrapping_add(1);
                }
                media = cached.media.clone();
            }
            Err(error) => return Err(error.into()),
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn another_fragment_can_download_while_the_first_network_response_is_held() {
        let cached = Arc::new(Mutex::new(Cached::new(10)));
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, gate) = tokio::sync::oneshot::channel();
        let wait = std::sync::Mutex::new(Some((entered, gate)));
        let first = {
            let cached = cached.clone();
            tokio::spawn(async move {
                fetch(
                    &cached,
                    |_| {
                        let (entered, gate) = wait.lock().unwrap().take().unwrap();
                        async move {
                            let _ = entered.send(());
                            let _ = gate.await;
                            Ok(Some(vec![1]))
                        }
                    },
                    || async { bail!("Unexpected refresh") },
                    |a, b| a == b,
                )
                .await
            })
        };
        started.await.unwrap();
        let second = tokio::time::timeout(
            Duration::from_millis(100),
            fetch(
                &cached,
                |_| async { Ok(Some(vec![2])) },
                || async { bail!("Unexpected refresh") },
                |a, b| a == b,
            ),
        )
        .await;
        release.send(()).unwrap();
        first.await.unwrap().unwrap();
        assert!(
            second.is_ok(),
            "The media-reference mutex serialized network downloads"
        );
        assert_eq!(second.unwrap().unwrap(), vec![2]);
    }
    fn expired() -> InvocationError {
        InvocationError::Rpc(grammers_client::sender::RpcError {
            code: 400,
            name: "FILE_REFERENCE_EXPIRED".into(),
            value: None,
            caused_by: None,
        })
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_late_reference_refresh_cannot_overwrite_the_newer_worker() {
        let cached = Arc::new(Mutex::new(Cached::new((1u32, 0u8))));
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, gate) = tokio::sync::oneshot::channel();
        let wait = std::sync::Mutex::new(Some((entered, gate)));
        let first = {
            let cached = cached.clone();
            tokio::spawn(async move {
                fetch(
                    &cached,
                    |(_, reference)| async move {
                        if reference == 0 {
                            Err(expired())
                        } else {
                            Ok(Some(vec![reference]))
                        }
                    },
                    || {
                        let (entered, gate) = wait.lock().unwrap().take().unwrap();
                        async move {
                            let _ = entered.send(());
                            let _ = gate.await;
                            Ok((1, 1))
                        }
                    },
                    |a, b| a.0 == b.0,
                )
                .await
            })
        };
        started.await.unwrap();
        let second = tokio::time::timeout(
            Duration::from_millis(100),
            fetch(
                &cached,
                |(_, reference)| async move {
                    if reference == 0 {
                        Err(expired())
                    } else {
                        Ok(Some(vec![reference]))
                    }
                },
                || async { Ok((1, 2)) },
                |a, b| a.0 == b.0,
            ),
        )
        .await;
        release.send(()).unwrap();
        assert_eq!(first.await.unwrap().unwrap(), vec![2]);
        assert_eq!(second.unwrap().unwrap(), vec![2]);
        let current = cached.lock().await;
        assert_eq!((current.media, current.revision), ((1, 2), 1));
    }

    #[tokio::test]
    async fn changed_media_and_repeated_expiration_stop_without_unbounded_retries() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for replacement in [(1, 1), (2, 1)] {
            let cached = Mutex::new(Cached::new((1, 0)));
            let downloads = AtomicUsize::new(0);
            let refreshes = AtomicUsize::new(0);
            let result = fetch(
                &cached,
                |_| {
                    downloads.fetch_add(1, Ordering::SeqCst);
                    async { Err(expired()) }
                },
                || {
                    refreshes.fetch_add(1, Ordering::SeqCst);
                    async { Ok(replacement) }
                },
                |a, b| a.0 == b.0,
            )
            .await;
            assert!(result.is_err());
            assert_eq!(refreshes.load(Ordering::SeqCst), 1);
            assert_eq!(
                downloads.load(Ordering::SeqCst),
                if replacement.0 == 1 { 2 } else { 1 }
            );
            assert_eq!(cached.lock().await.media.0, 1);
        }
    }

    #[tokio::test]
    async fn an_already_refreshed_cache_avoids_another_reference_rpc() {
        let cached = Mutex::new(Cached::new((1u32, 0u8)));
        let result = fetch(
            &cached,
            |(_, reference)| {
                let cached = &cached;
                async move {
                    if reference == 0 {
                        let mut current = cached.lock().await;
                        current.media = (1, 2);
                        current.revision += 1;
                        Err(expired())
                    } else {
                        Ok(Some(vec![reference]))
                    }
                }
            },
            || async { bail!("A newer reference is already available") },
            |a, b| a.0 == b.0,
        )
        .await
        .unwrap();
        assert_eq!(result, vec![2]);
    }
    #[tokio::test]
    async fn missing_chunks_and_other_rpc_errors_do_not_refresh() {
        for missing in [true, false] {
            let cached = Mutex::new(Cached::new(10));
            let result = fetch(
                &cached,
                |_| async {
                    if missing {
                        Ok(None)
                    } else {
                        Err(InvocationError::Rpc(grammers_client::sender::RpcError {
                            code: 500,
                            name: "INTERNAL".into(),
                            value: None,
                            caused_by: None,
                        }))
                    }
                },
                || async { panic!("Only expired file references can refresh") },
                |a, b| a == b,
            )
            .await;
            assert!(result.is_err());
            let current = cached.lock().await;
            assert_eq!((current.media, current.revision), (10, 0));
        }
    }
}
