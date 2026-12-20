// Copyright 2020 - developers of the `grammers` project.
//
// Licensed under the Apache License, Version 2.0 <LICENSE-APACHE or
// https://www.apache.org/licenses/LICENSE-2.0> or the MIT license
// <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your
// option. This file may not be copied, modified, or distributed
// except according to those terms.

use std::collections::HashMap;
use std::fmt;
use std::net::AddrParseError;
use std::path::Path;
use std::sync::Mutex;

use libsql::{named_params, params};
use tokio::sync::Mutex as AsyncMutex;

use crate::types::{
    ChannelKind, ChannelState, DcOption, PeerAuth, PeerId, PeerInfo, PeerKind, UpdateState,
    UpdatesState,
};
use crate::{BoxFuture, DEFAULT_DC, KNOWN_DC_OPTIONS, Session};

const VERSION: i64 = 1;
const CACHE_PEER_SQL: &str = "INSERT OR REPLACE INTO peer_info VALUES (:peer_id, :hash, :subtype)";

struct Database(libsql::Connection);

struct Cache {
    pub home_dc: i32,
    pub dc_options: HashMap<i32, DcOption>,
}

/// SQLite-based storage. This is the recommended option.
pub struct SqliteSession {
    database: AsyncMutex<Database>,
    cache: Mutex<Cache>,
}

#[derive(Debug)]
pub enum SqliteSessionError {
    Poisoned,
    AddrParse(std::net::AddrParseError),
    Sql(libsql::Error),
    InvalidAuthKeyLength(usize),
}

impl std::error::Error for SqliteSessionError {}

impl fmt::Display for SqliteSessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SqliteSessionError::Poisoned => write!(f, "session lock is poisoned"),
            SqliteSessionError::AddrParse(_) => write!(f, "invalid socket address syntax"),
            SqliteSessionError::Sql(err) => write!(f, "{err}"),
            SqliteSessionError::InvalidAuthKeyLength(actual) => {
                write!(f, "invalid auth_key length: expected 256, got {actual}")
            }
        }
    }
}

impl From<AddrParseError> for SqliteSessionError {
    fn from(x: AddrParseError) -> Self {
        Self::AddrParse(x)
    }
}

impl From<libsql::Error> for SqliteSessionError {
    fn from(x: libsql::Error) -> Self {
        Self::Sql(x)
    }
}

#[repr(u8)]
enum PeerSubtype {
    UserSelf = 1,
    UserBot = 2,
    UserSelfBot = 3,
    Megagroup = 4,
    Broadcast = 8,
    Gigagroup = 12,
    Community = 16,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct PeerRow {
    id: i64,
    hash: Option<i64>,
    subtype: Option<i64>,
}

impl From<&PeerInfo> for PeerRow {
    fn from(peer: &PeerInfo) -> Self {
        let subtype = match peer {
            PeerInfo::User { bot, is_self, .. } => {
                match (bot.unwrap_or_default(), is_self.unwrap_or_default()) {
                    (true, true) => Some(PeerSubtype::UserSelfBot),
                    (true, false) => Some(PeerSubtype::UserBot),
                    (false, true) => Some(PeerSubtype::UserSelf),
                    (false, false) => None,
                }
            }
            PeerInfo::Chat { .. } => None,
            PeerInfo::Channel { kind, .. } => kind.map(|kind| match kind {
                ChannelKind::Megagroup => PeerSubtype::Megagroup,
                ChannelKind::Broadcast => PeerSubtype::Broadcast,
                ChannelKind::Gigagroup => PeerSubtype::Gigagroup,
                ChannelKind::Community => PeerSubtype::Community,
            }),
        };
        Self {
            id: peer.id().bot_api_dialog_id_unchecked(),
            hash: peer.auth().map(|auth| auth.hash()),
            subtype: subtype.map(|subtype| subtype as i64),
        }
    }
}

impl Database {
    async fn init(&self) -> libsql::Result<()> {
        let mut user_version: i64 = self
            .fetch_one("PRAGMA user_version", params![], |row| row.get(0))
            .await?
            .unwrap_or(0);
        if user_version == VERSION {
            return Ok(());
        }

        if user_version == 0 {
            self.migrate_v0_to_v1().await?;
            user_version += 1;
        }
        if user_version == VERSION {
            // Can't bind PRAGMA parameters, but `VERSION` is not user-controlled input.
            self.0
                .execute(&format!("PRAGMA user_version = {VERSION}"), params![])
                .await?;
        }
        Ok(())
    }

    async fn migrate_v0_to_v1(&self) -> libsql::Result<()> {
        let transaction = self.begin_transaction().await?;
        transaction
            .execute(
                "CREATE TABLE dc_home (
                dc_id INTEGER NOT NULL,
                PRIMARY KEY(dc_id))",
                params![],
            )
            .await?;
        transaction
            .execute(
                "CREATE TABLE dc_option (
                dc_id INTEGER NOT NULL,
                ipv4 TEXT NOT NULL,
                ipv6 TEXT NOT NULL,
                auth_key BLOB,
                PRIMARY KEY (dc_id))",
                params![],
            )
            .await?;
        transaction
            .execute(
                "CREATE TABLE peer_info (
                peer_id INTEGER NOT NULL,
                hash INTEGER,
                subtype INTEGER,
                PRIMARY KEY (peer_id))",
                params![],
            )
            .await?;
        transaction
            .execute(
                "CREATE TABLE update_state (
                pts INTEGER NOT NULL,
                qts INTEGER NOT NULL,
                date INTEGER NOT NULL,
                seq INTEGER NOT NULL)",
                params![],
            )
            .await?;
        transaction
            .execute(
                "CREATE TABLE channel_state (
                peer_id INTEGER NOT NULL,
                pts INTEGER NOT NULL,
                PRIMARY KEY (peer_id))",
                params![],
            )
            .await?;

        transaction.commit().await?;
        Ok(())
    }

    async fn begin_transaction(&self) -> libsql::Result<libsql::Transaction> {
        self.0.transaction().await
    }

    async fn load_peer(&self, peer: PeerId) -> Result<Option<PeerInfo>, SqliteSessionError> {
        let map_row = |row: libsql::Row| {
            let subtype = row.get::<Option<i64>>(2)?.map(|s| s as u8);
            Ok(match peer.kind() {
                PeerKind::User => PeerInfo::User {
                    id: PeerId::user_unchecked(row.get::<i64>(0)?).bare_id_unchecked(),
                    auth: row.get::<Option<i64>>(1)?.map(PeerAuth::from_hash),
                    bot: subtype.map(|s| s & PeerSubtype::UserBot as u8 != 0),
                    is_self: subtype.map(|s| s & PeerSubtype::UserSelf as u8 != 0),
                },
                PeerKind::Chat => PeerInfo::Chat {
                    id: peer.bare_id_unchecked(),
                },
                PeerKind::Channel => PeerInfo::Channel {
                    id: peer.bare_id_unchecked(),
                    auth: row.get::<Option<i64>>(1)?.map(PeerAuth::from_hash),
                    kind: subtype.and_then(|s| {
                        if s & PeerSubtype::Community as u8 != 0 {
                            Some(ChannelKind::Community)
                        } else if (s & PeerSubtype::Gigagroup as u8) == PeerSubtype::Gigagroup as u8
                        {
                            Some(ChannelKind::Gigagroup)
                        } else if s & PeerSubtype::Broadcast as u8 != 0 {
                            Some(ChannelKind::Broadcast)
                        } else if s & PeerSubtype::Megagroup as u8 != 0 {
                            Some(ChannelKind::Megagroup)
                        } else {
                            None
                        }
                    }),
                },
            })
        };

        Ok(if let Some(peer_id) = peer.bot_api_dialog_id() {
            self.fetch_one(
                "SELECT * FROM peer_info WHERE peer_id = :peer_id LIMIT 1",
                named_params! {":peer_id": peer_id},
                map_row,
            )
            .await?
        } else {
            self.fetch_one(
                "SELECT * FROM peer_info WHERE subtype & :type LIMIT 1",
                named_params! {":type": PeerSubtype::UserSelf as i64},
                map_row,
            )
            .await?
        })
    }

    async fn fetch_one<
        T,
        P: libsql::params::IntoParams,
        F: FnOnce(libsql::Row) -> libsql::Result<T>,
    >(
        &self,
        statement: &str,
        params: P,
        select: F,
    ) -> libsql::Result<Option<T>> {
        let mut statement = self.0.prepare(statement).await?;
        let result = statement.query_row(params).await;
        match result {
            Ok(value) => Ok(Some(select(value)?)),
            Err(libsql::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn fetch_all<
        T,
        P: libsql::params::IntoParams,
        F: FnMut(libsql::Row) -> Result<T, SqliteSessionError>,
    >(
        &self,
        statement: &str,
        params: P,
        mut select: F,
    ) -> Result<Vec<T>, SqliteSessionError> {
        let statement = self.0.prepare(statement).await?;
        let mut rows = statement.query(params).await?;
        let mut result = Vec::new();
        while let Some(row) = rows.next().await? {
            result.push(select(row)?);
        }
        Ok(result)
    }
}

impl SqliteSession {
    /// Open a connection to the SQLite database at `path`,
    /// creating one if it doesn't exist.
    pub async fn open<P: AsRef<Path>>(path: P) -> Result<Self, SqliteSessionError> {
        let conn = libsql::Builder::new_local(path).build().await?.connect()?;
        let db = Database(conn);
        db.init().await?;

        let home_dc = db
            .fetch_one("SELECT * FROM dc_home LIMIT 1", named_params![], |row| {
                row.get::<i32>(0)
            })
            .await?
            .unwrap_or(DEFAULT_DC);

        let dc_options = db
            .fetch_all("SELECT * FROM dc_option", named_params![], |row| {
                Ok(DcOption {
                    id: row.get::<i32>(0)?,
                    ipv4: row.get::<String>(1)?.parse()?,
                    ipv6: row.get::<String>(2)?.parse()?,
                    auth_key: match row.get::<Option<Vec<u8>>>(3)? {
                        None => None,
                        Some(auth_key) => Some(auth_key.try_into().map_err(|v: Vec<u8>| {
                            SqliteSessionError::InvalidAuthKeyLength(v.len())
                        })?),
                    },
                })
            })
            .await?
            .into_iter()
            .map(|dc_option| (dc_option.id, dc_option))
            .collect();

        Ok(SqliteSession {
            database: AsyncMutex::new(db),
            cache: Mutex::new(Cache {
                home_dc,
                dc_options,
            }),
        })
    }
}

impl Session for SqliteSession {
    type Error = SqliteSessionError;

    fn home_dc_id(&self) -> Result<i32, SqliteSessionError> {
        Ok(self
            .cache
            .lock()
            .map_err(|_| SqliteSessionError::Poisoned)?
            .home_dc)
    }

    fn set_home_dc_id(&self, dc_id: i32) -> BoxFuture<'_, Result<(), SqliteSessionError>> {
        let ok = match self.cache.lock() {
            Err(_) => Err(SqliteSessionError::Poisoned),
            Ok(mut x) => {
                x.home_dc = dc_id;
                Ok(())
            }
        };
        Box::pin(async move {
            ok?;

            let transaction = self.database.lock().await.begin_transaction().await?;
            transaction
                .execute("DELETE FROM dc_home", params![])
                .await?;
            let stmt = transaction
                .prepare("INSERT INTO dc_home VALUES (:dc_id)")
                .await?;
            stmt.execute(named_params! {":dc_id": dc_id}).await?;
            transaction.commit().await?;
            Ok(())
        })
    }

    fn dc_option(&self, dc_id: i32) -> Result<Option<DcOption>, SqliteSessionError> {
        Ok(self
            .cache
            .lock()
            .map_err(|_| SqliteSessionError::Poisoned)?
            .dc_options
            .get(&dc_id)
            .cloned()
            .or_else(|| {
                KNOWN_DC_OPTIONS
                    .iter()
                    .find(|dc_option| dc_option.id == dc_id)
                    .cloned()
            }))
    }

    fn set_dc_option(&self, dc_option: &DcOption) -> BoxFuture<'_, Result<(), SqliteSessionError>> {
        let ok = match self.cache.lock() {
            Err(_) => Err(SqliteSessionError::Poisoned),
            Ok(mut x) => {
                x.dc_options.insert(dc_option.id, dc_option.clone());
                Ok(())
            }
        };

        let dc_option = dc_option.clone();
        Box::pin(async move {
            ok?;

            let db = self.database.lock().await;
            db.0.execute(
                "INSERT OR REPLACE INTO dc_option VALUES (:dc_id, :ipv4, :ipv6, :auth_key)",
                named_params! {
                    ":dc_id": dc_option.id,
                    ":ipv4": dc_option.ipv4.to_string(),
                    ":ipv6": dc_option.ipv6.to_string(),
                    ":auth_key": dc_option.auth_key.map(|k| k.to_vec()),
                },
            )
            .await?;
            Ok(())
        })
    }

    fn peer(&self, peer: PeerId) -> BoxFuture<'_, Result<Option<PeerInfo>, SqliteSessionError>> {
        Box::pin(async move {
            let db = self.database.lock().await;
            db.load_peer(peer).await
        })
    }

    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, Result<(), SqliteSessionError>> {
        Box::pin(async move {
            let db = self.database.lock().await;
            let previous = db.load_peer(peer.id()).await?;
            let merged = if let Some(mut existing) = previous.clone() {
                existing.extend_info(&peer);
                existing
            } else {
                peer
            };
            let row = PeerRow::from(&merged);
            // Missing and false user flags have the same SQLite representation.
            if previous.as_ref().map(PeerRow::from) == Some(row) {
                return Ok(());
            }
            db.0.execute(
                CACHE_PEER_SQL,
                named_params! {
                    ":peer_id": row.id, ":hash": row.hash, ":subtype": row.subtype,
                },
            )
            .await?;
            Ok(())
        })
    }

    fn cache_peers(&self, peers: Vec<PeerInfo>) -> BoxFuture<'_, Result<(), SqliteSessionError>> {
        Box::pin(async move {
            if peers.is_empty() {
                return Ok(());
            }
            // Serialize the read/merge/write operation with other cache writers.
            let db = self.database.lock().await;
            let mut result = Ok(());
            let mut extended_peers = Vec::<(PeerInfo, Option<PeerRow>)>::with_capacity(peers.len());
            let mut indices = HashMap::<PeerId, usize>::new();
            for peer in peers {
                let id = peer.id();
                if let Some(&index) = indices.get(&id) {
                    extended_peers[index].0.extend_info(&peer);
                    continue;
                }
                let previous = match db.load_peer(id).await {
                    Ok(previous) => previous,
                    Err(error) => {
                        result = Err(error);
                        None
                    }
                };
                let previous_row = previous.as_ref().map(PeerRow::from);
                let merged = if let Some(mut existing) = previous {
                    existing.extend_info(&peer);
                    existing
                } else {
                    peer
                };
                indices.insert(id, extended_peers.len());
                extended_peers.push((merged, previous_row));
            }
            let changed = extended_peers
                .into_iter()
                .filter_map(|(peer, previous)| {
                    let row = PeerRow::from(&peer);
                    (previous != Some(row)).then_some(row)
                })
                .collect::<Vec<_>>();
            if changed.is_empty() {
                return result;
            }
            let tx = db.0.transaction().await?;
            let stmt = tx.prepare(CACHE_PEER_SQL).await?;
            for row in changed {
                if let Err(error) = stmt
                    .execute(named_params! {
                        ":peer_id": row.id, ":hash": row.hash, ":subtype": row.subtype,
                    })
                    .await
                {
                    result = Err(error.into());
                }
                stmt.reset();
            }
            tx.commit().await?;
            result
        })
    }

    fn updates_state(&self) -> BoxFuture<'_, Result<UpdatesState, SqliteSessionError>> {
        Box::pin(async move {
            let db = self.database.lock().await;
            let mut state = db
                .fetch_one(
                    "SELECT * FROM update_state LIMIT 1",
                    named_params![],
                    |row| {
                        Ok(UpdatesState {
                            pts: row.get(0)?,
                            qts: row.get(1)?,
                            date: row.get(2)?,
                            seq: row.get(3)?,
                            channels: Vec::new(),
                        })
                    },
                )
                .await?
                .unwrap_or_default();
            state.channels = db
                .fetch_all("SELECT * FROM channel_state", named_params![], |row| {
                    Ok(ChannelState {
                        id: row.get(0)?,
                        pts: row.get(1)?,
                    })
                })
                .await?;
            Ok(state)
        })
    }

    fn set_channel_states(
        &self,
        channels: Vec<ChannelState>,
    ) -> BoxFuture<'_, Result<(), SqliteSessionError>> {
        Box::pin(async move {
            if channels.is_empty() {
                return Ok(());
            }
            let db = self.database.lock().await;
            let transaction = db.begin_transaction().await?;
            for channel in channels {
                transaction
                    .execute(
                        "INSERT INTO channel_state (peer_id, pts) VALUES (:peer_id, :pts)
                     ON CONFLICT(peer_id) DO UPDATE SET pts = excluded.pts
                     WHERE channel_state.pts != excluded.pts",
                        named_params! { ":peer_id": channel.id, ":pts": channel.pts },
                    )
                    .await?;
            }
            transaction.commit().await?;
            Ok(())
        })
    }

    fn set_update_state(
        &self,
        update: UpdateState,
    ) -> BoxFuture<'_, Result<(), SqliteSessionError>> {
        Box::pin(async move {
            let db = self.database.lock().await;
            let transaction = db.begin_transaction().await?;

            match update {
                UpdateState::All(updates_state) => {
                    transaction
                        .execute("DELETE FROM update_state", params![])
                        .await?;
                    transaction
                        .execute(
                            "INSERT INTO update_state VALUES (:pts, :qts, :date, :seq)",
                            named_params! {
                                ":pts": updates_state.pts,
                                ":qts": updates_state.qts,
                                ":date": updates_state.date,
                                ":seq": updates_state.seq,
                            },
                        )
                        .await?;

                    transaction
                        .execute("DELETE FROM channel_state", params![])
                        .await?;
                    for channel in updates_state.channels {
                        transaction
                            .execute(
                                "INSERT INTO channel_state VALUES (:peer_id, :pts)",
                                named_params! {
                                    ":peer_id": channel.id,
                                    ":pts": channel.pts,
                                },
                            )
                            .await?;
                    }
                }
                UpdateState::Primary { pts, date, seq } => {
                    let previous = db
                        .fetch_one(
                            "SELECT * FROM update_state LIMIT 1",
                            named_params![],
                            |_| Ok(()),
                        )
                        .await?;

                    if previous.is_some() {
                        transaction
                            .execute(
                                "UPDATE update_state SET pts = :pts, date = :date, seq = :seq",
                                named_params! {
                                    ":pts": pts,
                                    ":date": date,
                                    ":seq": seq,
                                },
                            )
                            .await?;
                    } else {
                        transaction
                            .execute(
                                "INSERT INTO update_state VALUES (:pts, 0, :date, :seq)",
                                named_params! {
                                    ":pts": pts,
                                    ":date": date,
                                    ":seq": seq,
                                },
                            )
                            .await?;
                    }
                }
                UpdateState::Secondary { qts } => {
                    let previous = db
                        .fetch_one(
                            "SELECT * FROM update_state LIMIT 1",
                            named_params![],
                            |_| Ok(()),
                        )
                        .await?;

                    if previous.is_some() {
                        transaction
                            .execute(
                                "UPDATE update_state SET qts = :qts",
                                named_params! {":qts": qts},
                            )
                            .await?;
                    } else {
                        transaction
                            .execute(
                                "INSERT INTO update_state VALUES (0, :qts, 0, 0)",
                                named_params! {":qts": qts},
                            )
                            .await?;
                    }
                }
                UpdateState::Channel { id, pts } => {
                    transaction
                        .execute(
                            "INSERT OR REPLACE INTO channel_state VALUES (:peer_id, :pts)",
                            named_params! {
                                ":peer_id": id,
                                ":pts": pts,
                            },
                        )
                        .await?;
                }
            }

            transaction.commit().await?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddrV4, SocketAddrV6};

    use {DcOption, KNOWN_DC_OPTIONS, PeerInfo, Session, UpdateState};

    use super::*;

    #[test]
    fn dialog_pages_preserve_other_channel_positions() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let session = crate::storages::erase(std::sync::Arc::new(
                    SqliteSession::open(":memory:").await.unwrap(),
                ));
                session
                    .set_channel_states(vec![
                        ChannelState { id: 1, pts: 4 },
                        ChannelState { id: 2, pts: 9 },
                    ])
                    .await
                    .unwrap();
                session
                    .set_channel_states(vec![
                        ChannelState { id: 1, pts: 7 },
                        ChannelState { id: 3, pts: 6 },
                    ])
                    .await
                    .unwrap();
                session.set_channel_states(vec![]).await.unwrap();
                let mut positions: Vec<_> = session
                    .updates_state()
                    .await
                    .unwrap()
                    .channels
                    .into_iter()
                    .map(|c| (c.id, c.pts))
                    .collect();
                positions.sort_unstable();
                assert_eq!(positions, [(1, 7), (2, 9), (3, 6)]);
            });
    }

    #[test]
    fn exercise_sqlite_session() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(do_exercise_sqlite_session());
    }

    #[test]
    fn erased_bulk_cache_returns_sqlite_transaction_and_prepare_errors() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                for missing_table in [false, true] {
                    let session =
                        std::sync::Arc::new(SqliteSession::open(":memory:").await.unwrap());
                    let transaction = if missing_table {
                        session
                            .database
                            .lock()
                            .await
                            .0
                            .execute("DROP TABLE peer_info", params![])
                            .await
                            .unwrap();
                        None
                    } else {
                        Some(session.database.lock().await.0.transaction().await.unwrap())
                    };
                    let erased = crate::storages::erase(session);
                    assert!(
                        erased
                            .cache_peers(vec![PeerInfo::User {
                                id: 7,
                                auth: Some(PeerAuth::from_hash(42)),
                                bot: Some(false),
                                is_self: Some(false),
                            }])
                            .await
                            .is_err()
                    );
                    if let Some(transaction) = transaction {
                        transaction.rollback().await.unwrap();
                    }
                }
            });
    }

    #[test]
    fn peer_cache_preserves_ordered_duplicates() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                for seeded in [false, true] {
                    let bulk = SqliteSession::open(":memory:").await.unwrap();
                    let sequential = SqliteSession::open(":memory:").await.unwrap();
                    if seeded {
                        let peers = vec![
                            PeerInfo::User {
                                id: 7,
                                auth: Some(PeerAuth::from_hash(11)),
                                bot: Some(false),
                                is_self: None,
                            },
                            PeerInfo::Channel {
                                id: 7,
                                auth: Some(PeerAuth::from_hash(12)),
                                kind: None,
                            },
                        ];
                        bulk.cache_peers(peers.clone()).await.unwrap();
                        sequential.cache_peers(peers).await.unwrap();
                    }
                    let updates = vec![
                        PeerInfo::User {
                            id: 7,
                            auth: Some(PeerAuth::from_hash(42)),
                            bot: Some(true),
                            is_self: None,
                        },
                        PeerInfo::Channel {
                            id: 7,
                            auth: Some(PeerAuth::from_hash(84)),
                            kind: Some(ChannelKind::Broadcast),
                        },
                        PeerInfo::Chat { id: 7 },
                        PeerInfo::User {
                            id: 7,
                            auth: None,
                            bot: None,
                            is_self: Some(false),
                        },
                        PeerInfo::Channel {
                            id: 7,
                            auth: None,
                            kind: Some(ChannelKind::Megagroup),
                        },
                    ];
                    for peer in &updates {
                        sequential.cache_peer(peer.clone()).await.unwrap();
                    }
                    bulk.cache_peers(updates).await.unwrap();
                    for id in [
                        PeerId::user_unchecked(7),
                        PeerId::chat_unchecked(7),
                        PeerId::channel_unchecked(7),
                    ] {
                        assert_eq!(
                            bulk.peer(id).await.unwrap(),
                            sequential.peer(id).await.unwrap()
                        );
                    }
                }
            });
    }

    #[test]
    fn peer_cache_reuses_unchanged_rows_without_a_writer() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let session = std::sync::Arc::new(SqliteSession::open(":memory:").await.unwrap());
                let peers = vec![
                    PeerInfo::User {
                        id: 7,
                        auth: Some(PeerAuth::from_hash(42)),
                        bot: Some(false),
                        is_self: Some(false),
                    },
                    PeerInfo::User {
                        id: 8,
                        auth: Some(PeerAuth::from_hash(43)),
                        bot: Some(true),
                        is_self: Some(false),
                    },
                    PeerInfo::Chat { id: 7 },
                    PeerInfo::Channel {
                        id: 7,
                        auth: Some(PeerAuth::from_hash(84)),
                        kind: Some(ChannelKind::Megagroup),
                    },
                ];
                session.cache_peers(peers.clone()).await.unwrap();
                session
                    .database
                    .lock()
                    .await
                    .0
                    .execute("PRAGMA query_only = ON", params![])
                    .await
                    .unwrap();
                let erased = crate::storages::erase(session.clone());
                erased
                    .cache_peers(peers.clone())
                    .await
                    .expect("Unchanged peers attempted a write");
                for peer in peers {
                    erased
                        .cache_peer(peer)
                        .await
                        .expect("Unchanged peer attempted a write");
                }
                erased
                    .cache_peers(vec![PeerInfo::User {
                        id: 7,
                        auth: None,
                        bot: None,
                        is_self: None,
                    }])
                    .await
                    .unwrap();
                let changed = PeerInfo::User {
                    id: 7,
                    auth: Some(PeerAuth::from_hash(44)),
                    bot: Some(false),
                    is_self: Some(false),
                };
                let changed_batch = vec![
                    PeerInfo::User {
                        id: 7,
                        auth: Some(PeerAuth::from_hash(42)),
                        bot: Some(false),
                        is_self: Some(false),
                    },
                    changed.clone(),
                    PeerInfo::User {
                        id: 7,
                        auth: None,
                        bot: None,
                        is_self: None,
                    },
                ];
                assert!(erased.cache_peers(changed_batch.clone()).await.is_err());
                assert!(erased.cache_peer(changed.clone()).await.is_err());
                assert_eq!(
                    session
                        .peer(changed.id())
                        .await
                        .unwrap()
                        .unwrap()
                        .auth()
                        .unwrap()
                        .hash(),
                    42
                );
                session
                    .database
                    .lock()
                    .await
                    .0
                    .execute("PRAGMA query_only = OFF", params![])
                    .await
                    .unwrap();
                erased.cache_peers(changed_batch).await.unwrap();
                assert_eq!(
                    session
                        .peer(changed.id())
                        .await
                        .unwrap()
                        .unwrap()
                        .auth()
                        .unwrap()
                        .hash(),
                    44
                );
            });
    }

    #[test]
    fn peer_cache_merges_concurrent_single_and_bulk_updates() {
        let runtime = || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
        };
        let session =
            std::sync::Arc::new(runtime().block_on(SqliteSession::open(":memory:")).unwrap());
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for bulk in [false, true] {
                let session = &session;
                let barrier = &barrier;
                scope.spawn(move || {
                    runtime().block_on(async {
                        for id in 1..=64 {
                            barrier.wait();
                            if bulk {
                                session
                                    .cache_peers(vec![PeerInfo::User {
                                        id,
                                        auth: None,
                                        bot: Some(true),
                                        is_self: None,
                                    }])
                                    .await
                                    .unwrap();
                            } else {
                                session
                                    .cache_peer(PeerInfo::User {
                                        id,
                                        auth: Some(PeerAuth::from_hash(100 + id)),
                                        bot: None,
                                        is_self: None,
                                    })
                                    .await
                                    .unwrap();
                            }
                        }
                    })
                });
            }
        });
        runtime().block_on(async {
            for id in 1..=64 {
                assert_eq!(
                    session.peer(PeerId::user_unchecked(id)).await.unwrap(),
                    Some(PeerInfo::User {
                        id,
                        auth: Some(PeerAuth::from_hash(100 + id)),
                        bot: Some(true),
                        is_self: Some(false),
                    })
                );
            }
        });
    }

    #[test]
    fn peer_cache_roundtrips_all_channel_kinds() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                for bulk in [false, true] {
                    let session = SqliteSession::open(":memory:").await.unwrap();
                    let peers = [
                        ChannelKind::Megagroup,
                        ChannelKind::Broadcast,
                        ChannelKind::Gigagroup,
                        ChannelKind::Community,
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(index, kind)| PeerInfo::Channel {
                        id: 10 + index as i64,
                        auth: Some(PeerAuth::from_hash(100 + index as i64)),
                        kind: Some(kind),
                    })
                    .collect::<Vec<_>>();
                    if bulk {
                        session.cache_peers(peers.clone()).await.unwrap();
                    } else {
                        for peer in &peers {
                            session.cache_peer(peer.clone()).await.unwrap();
                        }
                    }
                    for peer in peers {
                        assert_eq!(session.peer(peer.id()).await.unwrap(), Some(peer));
                    }
                }
            });
    }

    async fn do_exercise_sqlite_session() {
        let session = SqliteSession::open(":memory:").await.unwrap();

        assert_eq!(session.home_dc_id().unwrap(), DEFAULT_DC);
        session.set_home_dc_id(DEFAULT_DC + 1).await.unwrap();
        assert_eq!(session.home_dc_id().unwrap(), DEFAULT_DC + 1);

        assert_eq!(
            session.dc_option(KNOWN_DC_OPTIONS[0].id).unwrap(),
            Some(KNOWN_DC_OPTIONS[0].clone())
        );
        let new_dc_option = DcOption {
            id: KNOWN_DC_OPTIONS
                .iter()
                .map(|dc_option| dc_option.id)
                .max()
                .unwrap()
                + 1,
            ipv4: SocketAddrV4::new(Ipv4Addr::from_bits(0), 1),
            ipv6: SocketAddrV6::new(Ipv6Addr::from_bits(0), 1, 0, 0),
            auth_key: Some([1; 256]),
        };
        assert_eq!(session.dc_option(new_dc_option.id).unwrap(), None);
        session.set_dc_option(&new_dc_option).await.unwrap();
        assert_eq!(
            session.dc_option(new_dc_option.id).unwrap(),
            Some(new_dc_option)
        );

        assert_eq!(session.peer(PeerId::self_user()).await.unwrap(), None);
        assert_eq!(session.peer(PeerId::user_unchecked(1)).await.unwrap(), None);
        let peer = PeerInfo::User {
            id: 1,
            auth: None,
            bot: Some(true),
            is_self: Some(true),
        };
        session.cache_peer(peer.clone()).await.unwrap();
        assert_eq!(
            session.peer(PeerId::self_user()).await.unwrap(),
            Some(peer.clone())
        );
        assert_eq!(
            session.peer(PeerId::user_unchecked(1)).await.unwrap(),
            Some(peer)
        );

        assert_eq!(
            session.peer(PeerId::channel_unchecked(1)).await.unwrap(),
            None
        );
        let peer = PeerInfo::Channel {
            id: 1,
            auth: Some(PeerAuth::from_hash(-1)),
            kind: Some(ChannelKind::Broadcast),
        };
        session.cache_peer(peer.clone()).await.unwrap();
        assert_eq!(
            session.peer(PeerId::channel_unchecked(1)).await.unwrap(),
            Some(peer)
        );

        let peers = vec![
            PeerInfo::Channel {
                id: 2,
                auth: Some(PeerAuth::from_hash(-2)),
                kind: Some(ChannelKind::Megagroup),
            },
            PeerInfo::Channel {
                id: 3,
                auth: Some(PeerAuth::from_hash(-3)),
                kind: None,
            },
        ];
        session.cache_peers(peers.clone()).await.unwrap();
        for peer in peers.iter() {
            assert_eq!(session.peer(peer.id()).await.unwrap().as_ref(), Some(peer));
        }

        // If the inserted peer is going to be updated with some fields changed
        // from `Some` to `None`, the old `Some` is expected to be kept.
        let new_inserted_peers = vec![
            PeerInfo::Channel {
                id: 2,
                auth: None,
                kind: Some(ChannelKind::Broadcast),
            },
            PeerInfo::Channel {
                id: 3,
                auth: Some(PeerAuth::from_hash(-30)),
                kind: None,
            },
        ];
        session.cache_peers(new_inserted_peers).await.unwrap();
        assert_eq!(
            session.peer(PeerId::channel_unchecked(2)).await.unwrap(),
            Some(PeerInfo::Channel {
                id: 2,
                auth: Some(PeerAuth::from_hash(-2)),
                kind: Some(ChannelKind::Broadcast),
            })
        );
        assert_eq!(
            session.peer(PeerId::channel_unchecked(3)).await.unwrap(),
            Some(PeerInfo::Channel {
                id: 3,
                auth: Some(PeerAuth::from_hash(-30)),
                kind: None
            })
        );

        assert_eq!(
            session.updates_state().await.unwrap(),
            UpdatesState::default()
        );
        session
            .set_update_state(UpdateState::All(UpdatesState {
                pts: 1,
                qts: 2,
                date: 3,
                seq: 4,
                channels: vec![
                    ChannelState { id: 5, pts: 6 },
                    ChannelState { id: 7, pts: 8 },
                ],
            }))
            .await
            .unwrap();
        session
            .set_update_state(UpdateState::Primary {
                pts: 2,
                date: 4,
                seq: 5,
            })
            .await
            .unwrap();
        session
            .set_update_state(UpdateState::Secondary { qts: 3 })
            .await
            .unwrap();
        session
            .set_update_state(UpdateState::Channel { id: 7, pts: 9 })
            .await
            .unwrap();
        assert_eq!(
            session.updates_state().await.unwrap(),
            UpdatesState {
                pts: 2,
                qts: 3,
                date: 4,
                seq: 5,
                channels: vec![
                    ChannelState { id: 5, pts: 6 },
                    ChannelState { id: 7, pts: 9 },
                ],
            }
        );
    }
}
