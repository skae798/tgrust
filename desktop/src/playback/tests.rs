use super::*;
use bytes::Bytes;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
fn owner(account: &str, topic: Option<i32>) -> Owner {
    Owner {
        account: account.into(),
        target: tgrust::model::Conversation { chat: 14, topic },
    }
}
pub(crate) async fn http(url: &str, extra: &str, method: &str) -> (u16, String, Vec<u8>) {
    let (authority, path) = url
        .strip_prefix("http://")
        .unwrap()
        .split_once('/')
        .unwrap();
    let mut stream = tokio::net::TcpStream::connect(authority).await.unwrap();
    stream
        .write_all(
            format!("{method} /{path} HTTP/1.1\r\nHost: {authority}\r\n{extra}\r\n").as_bytes(),
        )
        .await
        .unwrap();
    let mut data = Vec::new();
    tokio::time::timeout(
        Duration::from_secs(3),
        stream.take(8 * 1024 * 1024).read_to_end(&mut data),
    )
    .await
    .unwrap()
    .unwrap();
    let split = data.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let headers = String::from_utf8(data[..split].to_vec()).unwrap();
    let status = headers.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, headers, data[split + 4..].to_vec())
}
#[tokio::test]
async fn binary_http_supports_ranges_head_cors_and_rejects_paths_and_revoked_owners() {
    let store = Playback::default();
    let _server = store.serve(&Handle::current()).unwrap();
    let (_stop, receiver) = watch::channel(false);
    let own = owner("fictional", Some(100));
    let prep = store.begin(own.clone(), "first".into(), 1, 1).unwrap();
    let source = tgrust::demo::playback_preview(
        tgrust::model::PlayableMedia::Audio,
        prep.progress.clone(),
        false,
    )
    .await
    .unwrap();
    let ready = prep.finish(source, receiver).await.unwrap();
    drop(prep);
    let bytes = include_bytes!("../../../data/demo-audio.wav");
    assert_eq!(http(&ready.url, "", "GET").await.2, bytes);
    let (status, headers, data) = http(
        &ready.url,
        "Range: bytes=5-17\r\nOrigin: tauri://localhost\r\n",
        "GET",
    )
    .await;
    assert_eq!(status, 206);
    assert!(headers.contains("content-range: bytes 5-17/"));
    assert!(headers.contains("access-control-allow-origin: tauri://localhost"));
    assert_eq!(data, &bytes[5..18]);
    assert_eq!(
        http(&ready.url, "Range: bytes=-7\r\n", "GET").await.2,
        &bytes[bytes.len() - 7..]
    );
    let head = http(&ready.url, "", "HEAD").await;
    assert_eq!(head.0, 200);
    assert!(head.2.is_empty());
    for range in [
        "bytes=999999999-",
        "bytes=0-1,3-4",
        "bytes=-0",
        "nonsense",
        "bytes=5-2",
    ] {
        assert_eq!(
            http(&ready.url, &format!("Range: {range}\r\n"), "GET")
                .await
                .0,
            416
        );
    }
    assert_eq!(
        http(&ready.url, "Origin: https://example.invalid\r\n", "GET")
            .await
            .0,
        403
    );
    assert_eq!(http(&ready.url, "", "POST").await.0, 405);
    let base = ready.url.split("/play/").next().unwrap();
    assert_eq!(http(&format!("{base}/etc/passwd"), "", "GET").await.0, 404);
    assert_eq!(
        http(&format!("{}?path=/etc/passwd", ready.url), "", "GET")
            .await
            .0,
        403
    );
    store.release(&owner("another", Some(100)), &ready.token);
    assert_eq!(http(&ready.url, "", "HEAD").await.0, 200);
    store.release(&owner("fictional", Some(200)), &ready.token);
    assert_eq!(http(&ready.url, "", "HEAD").await.0, 200);
    store.clear_connection("fictional", 2);
    assert_eq!(http(&ready.url, "", "HEAD").await.0, 200);
    store.clear_connection("fictional", 1);
    assert_eq!(http(&ready.url, "", "GET").await.0, 410);
}
#[tokio::test]
async fn whole_file_is_private_anonymous_and_connection_revocation_stops_its_capability() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let store = Playback::default();
    let _server = store.serve(&Handle::current()).unwrap();
    let own = owner("fictional", None);
    let (stop, receiver) = watch::channel(false);
    let prep = store.begin(own.clone(), "voice".into(), 3, 9).unwrap();
    let source = tgrust::demo::playback_preview(
        tgrust::model::PlayableMedia::Voice,
        prep.progress.clone(),
        true,
    )
    .await
    .unwrap();
    if let PlaybackSource::File(file) = &source {
        let metadata = file.file.metadata().unwrap();
        assert_eq!(metadata.nlink(), 0);
        assert_eq!(metadata.permissions().mode() & 0o077, 0);
    } else {
        panic!("voice must retain its native file");
    }
    let ready = prep.finish(source, receiver).await.unwrap();
    drop(prep);
    assert_eq!(
        http(&ready.url, "", "GET").await.2,
        include_bytes!("../../../data/demo-voice.ogg")
    );
    stop.send_replace(true);
    assert_eq!(http(&ready.url, "", "GET").await.0, 410);
    store.clear_account("fictional");
    assert!(store.0.state.lock().unwrap().entries.is_empty());
}
#[tokio::test]
async fn cancellations_before_registration_and_after_finish_do_not_resurrect_sources() {
    let store = Playback::default();
    let _server = store.serve(&Handle::current()).unwrap();
    let own = owner("fictional", None);
    store.cancel(&own, "early").unwrap();
    assert!(store.begin(own.clone(), "early".into(), 1, 1).is_err());
    let first = store.begin(own.clone(), "a".into(), 1, 1).unwrap();
    let second = store.begin(own.clone(), "b".into(), 1, 1).unwrap();
    first.cancelled().await;
    assert!(store.begin(owner("other", None), "c".into(), 1, 1).is_err());
    drop(first);
    assert!(store.progress(&own, "b").is_some());
    let (_stop, receiver) = watch::channel(false);
    let source = tgrust::demo::playback_preview(
        tgrust::model::PlayableMedia::Audio,
        second.progress.clone(),
        false,
    )
    .await
    .unwrap();
    let ready = second.finish(source, receiver).await.unwrap();
    drop(second);
    store.cancel(&own, "b").unwrap();
    assert_eq!(http(&ready.url, "", "GET").await.0, 410);
    let pending = store.begin(own.clone(), "last".into(), 1, 1).unwrap();
    store.clear_target(&own, Some(1));
    pending.cancelled().await;
    assert!(store.progress(&own, "last").is_none());
    for id in 0..128 {
        store.cancel(&own, &format!("cancel-{id}")).unwrap_or(());
    }
    assert!(store.cancel(&own, "over-capacity").is_err());
    store.clear_account("fictional");
    assert!(store.0.state.lock().unwrap().cancelled.is_empty());
}

use std::sync::atomic::AtomicUsize;
#[tokio::test]
async fn revocation_releases_the_source_even_when_the_client_stops_reading_the_socket() {
    let store = Playback::default();
    let _server = store.serve(&Handle::current()).unwrap();
    let owner = Owner {
        account: "fictional".into(),
        target: 1_i64.into(),
    };
    let prep = store.begin(owner, "slow-client".into(), 1, 1).unwrap();
    let held = Arc::new(());
    let released = Arc::downgrade(&held);
    let fetched = Arc::new(AtomicUsize::new(0));
    let count = fetched.clone();
    let source = tgrust::media_stream::StreamSource::new(
        256 * 1024 * 1024,
        tgrust::model::PlayableMedia::Audio,
        move |_, size| {
            let held = held.clone();
            let count = count.clone();
            Box::pin(async move {
                let _held = held;
                count.fetch_add(1, Ordering::Relaxed);
                Ok(Bytes::from(vec![0; size as usize]))
            })
        },
    )
    .unwrap();
    let (_stop, receiver) = watch::channel(false);
    let ready = prep
        .finish(
            PlaybackSource::Stream(tgrust::model::PlayableMedia::Audio, source),
            receiver,
        )
        .await
        .unwrap();
    drop(prep);
    let (authority, path) = ready
        .url
        .strip_prefix("http://")
        .unwrap()
        .split_once('/')
        .unwrap();
    let mut socket = tokio::net::TcpStream::connect(authority).await.unwrap();
    socket
        .write_all(format!("GET /{path} HTTP/1.1\r\nHost: {authority}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while fetched.load(Ordering::Relaxed) < 8 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(released.upgrade().is_some());
    store.clear_connection("fictional", 1);
    tokio::time::timeout(Duration::from_secs(3), async {
        while released.upgrade().is_some() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    drop(socket);
}
