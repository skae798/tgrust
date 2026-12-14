//! Keep volume across gallery items and player restarts. Only explicit
//! slider changes update the preferences, never backend notifications.
use gtk::glib;
use std::cell::{Cell, OnceCell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

pub struct Levels {
    path: PathBuf,
    audio: Cell<f64>,
    video: Cell<f64>,
    pending: RefCell<Option<glib::SourceId>>,
}

pub fn levels(demo: bool) -> Rc<Levels> {
    thread_local! {
        static NORMAL: OnceCell<Rc<Levels>>=const {OnceCell::new()};
        static DEMO: OnceCell<Rc<Levels>>=const {OnceCell::new()};
    }
    let cache = if demo { &DEMO } else { &NORMAL };
    cache.with(|slot| {
        slot.get_or_init(|| {
            let name = if demo {
                "demo-playback.conf"
            } else {
                "playback.conf"
            };
            Rc::new(Levels::load(
                glib::user_config_dir().join("tgrust").join(name),
            ))
        })
        .clone()
    })
}

impl Levels {
    pub(super) fn load(path: PathBuf) -> Self {
        let file = crate::storage::read_private_settings(&path)
            .ok()
            .flatten()
            .unwrap_or_default();
        let read = |key| {
            file.double("Volume", key)
                .ok()
                .filter(|n| n.is_finite())
                .unwrap_or(1.)
                .clamp(0., 1.)
        };
        Self {
            path,
            audio: Cell::new(read("Audio")),
            video: Cell::new(read("Video")),
            pending: RefCell::new(None),
        }
    }
    pub fn audio(&self) -> f64 {
        self.audio.get()
    }
    pub fn video(&self) -> f64 {
        self.video.get()
    }
    pub fn set_audio(self: &Rc<Self>, value: f64) {
        self.change(&self.audio, value);
    }
    pub fn set_video(self: &Rc<Self>, value: f64) {
        self.change(&self.video, value);
    }
    fn change(self: &Rc<Self>, slot: &Cell<f64>, value: f64) {
        if !value.is_finite() {
            return;
        }
        let value = value.clamp(0., 1.);
        if slot.replace(value) == value {
            return;
        }
        if let Some(old) = self.pending.take() {
            old.remove();
        }
        let levels = self.clone();
        let timer =
            glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                levels.pending.take();
                levels.persist();
            });
        self.pending.replace(Some(timer));
    }
    pub fn flush(&self) {
        if let Some(timer) = self.pending.take() {
            timer.remove();
            self.persist();
        }
    }
    fn persist(&self) {
        if self.save().is_err() {
            eprintln!("Не удалось сохранить громкость плеера");
        }
    }
    fn save(&self) -> anyhow::Result<()> {
        let dir = self
            .path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("Нет каталога настроек"))?;
        crate::platform::private_directory(dir)?;
        let file = glib::KeyFile::new();
        file.set_double("Volume", "Audio", self.audio());
        file.set_double("Volume", "Video", self.video());
        crate::storage::write_private_settings(&self.path, &file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_levels_restore_mute_and_reject_invalid_values() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config/playback.conf");
        let levels = Levels::load(path.clone());
        assert_eq!((levels.audio(), levels.video()), (1., 1.));
        levels.audio.set(0.);
        levels.video.set(0.37);
        levels.save().unwrap();
        let restored = Levels::load(path.clone());
        assert_eq!((restored.audio(), restored.video()), (0., 0.37));
        restored.audio.set(f64::NAN);
        restored.video.set(-1.);
        restored.save().unwrap();
        let safe = Levels::load(path);
        assert_eq!((safe.audio(), safe.video()), (1., 0.));
    }
}
