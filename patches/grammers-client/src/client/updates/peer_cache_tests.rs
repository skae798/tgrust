use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use grammers_mtsender::SenderPool;
use grammers_session::storages::{MemorySession, MemorySessionError};
use grammers_session::types::{DcOption, PeerId, PeerInfo, UpdateState, UpdatesState};
use grammers_session::updates::UpdatesLike;
use grammers_session::{BoxFuture, Session};
use tokio::sync::Semaphore;

use super::*;

// Model a session writer held by an unrelated operation. Even an empty bulk
// cache call takes the storage lock in SqliteSession 0.12.
struct BusySession {
    inner: MemorySession,
    writes: AtomicUsize,
    single_writes: AtomicUsize,
    gate: Semaphore,
}

impl BusySession {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: MemorySession::default(),
            writes: AtomicUsize::new(0),
            single_writes: AtomicUsize::new(0),
            gate: Semaphore::new(0),
        })
    }
}

impl Session for BusySession {
    type Error = MemorySessionError;

    fn home_dc_id(&self) -> Result<i32, Self::Error> {
        self.inner.home_dc_id()
    }
    fn set_home_dc_id(&self, id: i32) -> BoxFuture<'_, Result<(), Self::Error>> {
        self.inner.set_home_dc_id(id)
    }
    fn dc_option(&self, id: i32) -> Result<Option<DcOption>, Self::Error> {
        self.inner.dc_option(id)
    }
    fn set_dc_option(&self, option: &DcOption) -> BoxFuture<'_, Result<(), Self::Error>> {
        self.inner.set_dc_option(option)
    }
    fn peer(&self, id: PeerId) -> BoxFuture<'_, Result<Option<PeerInfo>, Self::Error>> {
        self.inner.peer(id)
    }
    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, Result<(), Self::Error>> {
        self.single_writes.fetch_add(1, Ordering::SeqCst);
        self.inner.cache_peer(peer)
    }
    fn cache_peers(&self, peers: Vec<PeerInfo>) -> BoxFuture<'_, Result<(), Self::Error>> {
        Box::pin(async move {
            self.writes.fetch_add(1, Ordering::SeqCst);
            let _permit = self.gate.acquire().await.unwrap();
            self.inner.cache_peers(peers).await
        })
    }
    fn updates_state(&self) -> BoxFuture<'_, Result<UpdatesState, Self::Error>> {
        self.inner.updates_state()
    }
    fn set_update_state(&self, update: UpdateState) -> BoxFuture<'_, Result<(), Self::Error>> {
        self.inner.set_update_state(update)
    }
}

#[tokio::test(flavor = "current_thread")]
async fn short_received_message_does_not_wait_for_an_empty_session_write() {
    let session = BusySession::new();
    let pool = SenderPool::new(session.clone(), 12345);
    // The runner is never started: this exercises actual update processing
    // and peer-map construction without sockets or account credentials.
    let client = Client::new(pool.handle);
    let (send, receive) = mpsc::channel(1);
    let mut updates = client
        .stream_updates(receive, UpdatesConfiguration { catch_up: false })
        .await
        .unwrap();
    send.send(UpdatesLike::Updates(
        tl::types::UpdateShortMessage {
            out: false,
            mentioned: false,
            media_unread: false,
            silent: false,
            id: 77,
            user_id: 7,
            message: "Fictitious bot answer".into(),
            pts: 1,
            pts_count: 1,
            date: 1,
            fwd_from: None,
            via_bot_id: None,
            reply_to: None,
            entities: None,
            ttl_period: None,
        }
        .into(),
    ))
    .await
    .unwrap();

    let (update, _, peers) = tokio::time::timeout(Duration::from_millis(100), updates.next_raw())
        .await
        .expect("Received short message waited for storage despite having no peers to cache")
        .unwrap();
    let tl::enums::Update::NewMessage(message) = update else {
        panic!("Expected new message")
    };
    let tl::enums::Message::Message(message) = message.message else {
        panic!("Expected ordinary message")
    };
    assert_eq!(message.id, 77);
    assert_eq!(message.message, "Fictitious bot answer");
    assert!(peers.get(PeerId::user_unchecked(7)).is_none());
    assert_eq!(session.writes.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn peers_without_reusable_auth_remain_visible_without_an_empty_write() {
    let session = BusySession::new();
    let pool = SenderPool::new(session.clone(), 12345);
    let client = Client::new(pool.handle);
    let peers = tokio::time::timeout(
        Duration::from_millis(100),
        client.build_peer_map(vec![tl::types::UserEmpty { id: 7 }.into()], Vec::new()),
    )
    .await
    .expect("Uncacheable peer waited for storage");
    assert!(peers.get(PeerId::user_unchecked(7)).is_some());
    assert_eq!(session.writes.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "current_thread")]
async fn reusable_auth_is_still_persisted_before_the_peer_map_is_returned() {
    use tl::{Deserializable, Serializable};
    // Minimal layer-233 user body: flags.0 access_hash, flags2, id, hash.
    let mut bytes = Vec::new();
    let mut append = |part: &[u8]| bytes.extend_from_slice(part);
    1u32.serialize(&mut append);
    0u32.serialize(&mut append);
    7i64.serialize(&mut append);
    42i64.serialize(&mut append);
    let user = tl::types::User::from_bytes(&bytes).unwrap();
    let session = BusySession::new();
    let pool = SenderPool::new(session.clone(), 12345);
    let client = Client::new(pool.handle);
    let mut second = user.clone();
    second.id = 8;
    second.access_hash = Some(43);
    let mut pending =
        Box::pin(client.build_peer_map(vec![user.clone().into(), second.into()], Vec::new()));
    let blocked = tokio::time::timeout(Duration::from_millis(20), &mut pending).await;
    assert_eq!(
        session.writes.load(Ordering::SeqCst),
        1,
        "Bulk storage override was bypassed; per-peer writes: {}",
        session.single_writes.load(Ordering::SeqCst)
    );
    assert!(blocked.is_err());
    assert_eq!(session.single_writes.load(Ordering::SeqCst), 0);
    assert!(
        session
            .inner
            .peer(PeerId::user_unchecked(7))
            .await
            .unwrap()
            .is_none()
    );
    session.gate.add_permits(1);
    let peers = pending.await;
    assert_eq!(
        session
            .inner
            .peer(PeerId::user_unchecked(8))
            .await
            .unwrap()
            .unwrap()
            .auth()
            .unwrap()
            .hash(),
        43
    );
    let reference = peers
        .get_ref(PeerId::user_unchecked(7))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reference.auth.hash(), 42);
    assert_eq!(
        session
            .inner
            .peer(PeerId::user_unchecked(7))
            .await
            .unwrap()
            .unwrap()
            .auth()
            .unwrap()
            .hash(),
        42
    );

    let client = Client::with_configuration(
        SenderPool::new(session.clone(), 12345).handle,
        super::super::ClientConfiguration {
            auto_cache_peers: false,
        },
    );
    let peers = client.build_peer_map(vec![user.into()], Vec::new()).await;
    assert!(peers.get(PeerId::user_unchecked(7)).is_some());
    assert_eq!(session.writes.load(Ordering::SeqCst), 1);
}
