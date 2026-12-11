use super::*;

#[test]
fn windows_session_lease_does_not_block_sqlite_and_restores_saved_state() -> Result<()> {
    use crate::model::AccountProfile;
    use grammers_session::{Session, storages::SqliteSession, types::UpdateState};
    let root = tempfile::tempdir()?;
    let directory = root.path().join("private");
    let profile = AccountProfile::named(12345, "fictional")?;
    let (path, lock) = open_profile_in(&directory, &profile, true)?;
    assert!(crate::platform::private_path(&directory, true)?);
    assert!(crate::platform::private_path(&path, false)?);
    assert!(open_profile_in(&directory, &profile, false).is_err());
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async {
        let session = SqliteSession::open(&path).await?;
        session
            .set_update_state(UpdateState::Primary {
                pts: 42,
                date: 7,
                seq: 3,
            })
            .await?;
        Ok::<(), anyhow::Error>(())
    })?;
    drop(lock);
    let (_, lock) = open_profile_in(&directory, &profile, false)?;
    runtime.block_on(async {
        let session = SqliteSession::open(&path).await?;
        assert_eq!(session.updates_state().await?.pts, 42);
        Ok::<(), anyhow::Error>(())
    })?;
    assert_eq!(find_saved_accounts(&directory)?, [profile]);
    SessionRemoval::new(path.clone(), lock).remove()?;
    assert!(!path.exists());
    Ok(())
}

#[test]
fn windows_private_settings_roundtrip_rejects_hardlinked_source() -> Result<()> {
    let root = tempfile::tempdir()?;
    let directory = root.path().join("private");
    crate::platform::private_directory(&directory)?;
    let path = directory.join("fictional.conf");
    let key = gtk::glib::KeyFile::new();
    key.set_string("Test", "Name", "Fictional");
    write_private_settings(&path, &key)?;
    assert_eq!(
        read_private_settings(&path)?
            .unwrap()
            .string("Test", "Name")?
            .as_str(),
        "Fictional"
    );
    fs::hard_link(&path, directory.join("linked.conf"))?;
    assert!(read_private_settings(&path).is_err());
    Ok(())
}

#[test]
fn windows_anonymous_media_can_be_reopened_and_seeked_without_source_path() -> Result<()> {
    use gtk::gio::prelude::*;
    use std::io::Read;
    let root = tempfile::tempdir()?;
    tokio::runtime::Runtime::new()?.block_on(async {
        let mut output = PlaybackDownload::new_in(6, &root.path().join("preview"))?;
        output.write(b"before").await?;
        output.restart().await?;
        output.write(b"abcdef").await?;
        let media = output.finish(crate::model::PlayableMedia::Audio).await?;
        let mut first = crate::platform::reopen(&media.file)?;
        let mut second = crate::platform::reopen(&media.file)?;
        let mut bytes = [0; 2];
        first.read_exact(&mut bytes)?;
        assert_eq!(&bytes, b"ab");
        second.read_exact(&mut bytes)?;
        assert_eq!(&bytes, b"ab");
        first.read_exact(&mut bytes)?;
        assert_eq!(&bytes, b"cd");
        let stream = crate::local_stream::open(&media.file)?;
        assert_eq!(
            stream.read_bytes(3, gtk::gio::Cancellable::NONE)?.as_ref(),
            b"abc"
        );
        let seek = stream.dynamic_cast::<gtk::gio::Seekable>().unwrap();
        seek.seek(1, gtk::glib::SeekType::Set, gtk::gio::Cancellable::NONE)?;
        let stream = seek.dynamic_cast::<gtk::gio::InputStream>().unwrap();
        assert_eq!(
            stream.read_bytes(2, gtk::gio::Cancellable::NONE)?.as_ref(),
            b"bc"
        );
        Ok::<(), anyhow::Error>(())
    })
}

#[test]
fn windows_saving_never_overwrites_a_racing_destination() -> Result<()> {
    let root = tempfile::tempdir()?;
    let destination = root.path().join("chosen.txt");
    tokio::runtime::Runtime::new()?.block_on(async {
        let mut save = PendingSave::new(destination.clone())?;
        save.write(b"attachment").await?;
        fs::write(&destination, b"existing")?;
        assert!(save.finish(Some(10)).await.is_err());
        assert_eq!(fs::read(&destination)?, b"existing");
        assert_eq!(root.path().read_dir()?.count(), 1);
        Ok::<(), anyhow::Error>(())
    })
}
