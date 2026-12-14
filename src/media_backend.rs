//! The first GtkMediaFile can synchronously scan the whole Win32 plugin
//! directory. Keep that work off GTK and share it across player windows.
use std::sync::OnceLock;
use tokio::sync::watch;

type State = Option<Result<(), String>>;

fn backend() -> &'static watch::Receiver<State> {
    static READY: OnceLock<watch::Receiver<State>> = OnceLock::new();
    READY.get_or_init(|| {
        let (tx, rx) = watch::channel(None);
        // Do not tie a slow external plugin scanner to a window's Tokio
        // runtime. Closing the last window must not join this worker.
        let worker = std::thread::Builder::new()
            .name("media-init".into())
            .spawn(move || {
                let result = gstreamer::init().map_err(|error| error.to_string());
                if result.is_ok() {
                    // GTK uses playbin and GIO for both file and stream inputs.
                    for plugin in ["playback", "gio", "coreelements", "typefindfunctions"] {
                        let _ = gstreamer::Plugin::load_by_name(plugin);
                    }
                }
                tx.send_replace(Some(result));
            });
        if let Err(error) = worker {
            return watch::channel(Some(Err(error.to_string()))).1;
        }
        rx
    })
}

pub fn start() {
    let _ = backend();
}

pub async fn ready() -> anyhow::Result<()> {
    // A broken system plugin must not leave a play request pending forever.
    // The shared scanner may still finish in time for a later retry.
    tokio::time::timeout(std::time::Duration::from_secs(120), wait(backend().clone()))
        .await
        .map_err(|_| {
            anyhow::anyhow!("Подготовка медиаплеера затянулась. Повторите попытку позже.")
        })?
}

async fn wait(mut state: watch::Receiver<State>) -> anyhow::Result<()> {
    loop {
        if let Some(result) = state.borrow_and_update().clone() {
            return result.map_err(anyhow::Error::msg);
        }
        state
            .changed()
            .await
            .map_err(|_| anyhow::anyhow!("Не удалось запустить медиаплеер"))?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires isolated Win32 desktop and the packaged GStreamer plugins"]
    fn first_and_second_media_file_construction_after_warmup() {
        use std::time::{Duration, Instant};
        gtk::test_synced(|| {
            adw::init().unwrap();
            let began = Instant::now();
            start();
            let mut longest = began.elapsed();
            let mut state = backend().clone();
            loop {
                if let Some(result) = state.borrow_and_update().clone() {
                    result.unwrap();
                    break;
                }
                let tick = Instant::now();
                gtk::glib::MainContext::default().iteration(false);
                longest = longest.max(tick.elapsed());
                assert!(began.elapsed() < Duration::from_secs(120));
                std::thread::sleep(Duration::from_millis(4));
            }
            eprintln!(
                "Backend ready in {:?}, longest GTK dispatch {longest:?}",
                began.elapsed()
            );
            for attempt in 1..=2 {
                let tick = Instant::now();
                let player = gtk::MediaFile::new();
                let elapsed = tick.elapsed();
                eprintln!("MediaFile::new #{attempt} took {elapsed:?}");
                drop(player);
                assert!(elapsed < Duration::from_secs(1));
            }
        });
    }

    #[tokio::test]
    async fn failed_or_stopped_worker_releases_waiters() {
        let (tx, rx) = watch::channel(None);
        drop(tx);
        assert!(wait(rx).await.is_err());
        let (_, rx) = watch::channel(Some(Err("decoder".to_owned())));
        assert_eq!(wait(rx).await.unwrap_err().to_string(), "decoder");
    }

    #[tokio::test]
    async fn cancelling_a_player_does_not_cancel_shared_startup() {
        let (tx, rx) = watch::channel(None);
        let first = tokio::spawn(wait(rx.clone()));
        tokio::task::yield_now().await;
        assert!(!first.is_finished());
        first.abort();
        let second = tokio::spawn(wait(rx.clone()));
        tx.send_replace(Some(Ok(())));
        drop(tx);
        second.await.unwrap().unwrap();
        wait(rx).await.unwrap();
    }
}
