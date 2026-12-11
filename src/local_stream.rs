//! Seekable GIO access to anonymous Windows media; no temporary pathname is published.
use glib::subclass::prelude::*;
use gtk::{gio, glib};
use std::fs::File;
use std::io;

pub fn open(file: &File) -> io::Result<gio::InputStream> {
    use glib::prelude::*;
    let stream: FileInput = glib::Object::new();
    stream
        .imp()
        .file
        .set(crate::platform::reopen(file)?)
        .expect("new file input");
    Ok(stream.upcast())
}

mod imp {
    use super::*;
    use gio::prelude::*;
    use gio::subclass::prelude::*;
    use std::sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    };

    #[derive(Default)]
    pub struct FileInput {
        pub file: OnceLock<File>,
        position: AtomicU64,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FileInput {
        const NAME: &'static str = "TgrustLocalFileInput";
        type Type = super::FileInput;
        type ParentType = gio::InputStream;
        type Interfaces = (gio::Seekable,);
    }
    impl ObjectImpl for FileInput {}

    fn error(error: io::Error) -> glib::Error {
        glib::Error::new(gio::IOErrorEnum::Failed, &error.to_string())
    }

    impl InputStreamImpl for FileInput {
        fn read(
            &self,
            buffer: &mut [u8],
            cancellable: Option<&gio::Cancellable>,
        ) -> Result<usize, glib::Error> {
            use std::os::windows::fs::FileExt;
            if let Some(cancel) = cancellable {
                cancel.set_error_if_cancelled()?;
            }
            let offset = self.position.load(Ordering::Relaxed);
            let read = self
                .file
                .get()
                .expect("initialized file input")
                .seek_read(buffer, offset)
                .map_err(error)?;
            self.position.store(offset + read as u64, Ordering::Relaxed);
            Ok(read)
        }
    }
    impl SeekableImpl for FileInput {
        fn tell(&self) -> i64 {
            self.position.load(Ordering::Relaxed) as i64
        }
        fn can_seek(&self) -> bool {
            true
        }
        fn seek(
            &self,
            offset: i64,
            type_: glib::SeekType,
            cancellable: Option<&gio::Cancellable>,
        ) -> Result<(), glib::Error> {
            if let Some(cancel) = cancellable {
                cancel.set_error_if_cancelled()?;
            }
            let size = self
                .file
                .get()
                .expect("initialized file input")
                .metadata()
                .map_err(error)?
                .len() as i64;
            let origin = match type_ {
                glib::SeekType::Set => 0,
                glib::SeekType::Cur => self.tell(),
                glib::SeekType::End => size,
                _ => -1,
            };
            let position = origin
                .checked_add(offset)
                .filter(|p| origin >= 0 && (0..=size).contains(p))
                .ok_or_else(|| {
                    glib::Error::new(gio::IOErrorEnum::InvalidArgument, "Неверная позиция медиа")
                })?;
            self.position.store(position as u64, Ordering::Relaxed);
            Ok(())
        }
        fn can_truncate(&self) -> bool {
            false
        }
        fn truncate(&self, _: i64, _: Option<&gio::Cancellable>) -> Result<(), glib::Error> {
            Err(glib::Error::new(
                gio::IOErrorEnum::NotSupported,
                "Поток только для чтения",
            ))
        }
    }
}
glib::wrapper! {
    pub struct FileInput(ObjectSubclass<imp::FileInput>) @extends gio::InputStream, @implements gio::Seekable;
}
