mod devices;
use super::*;
use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app::{AppSink, AppSrc};
use std::collections::VecDeque;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

struct Pipeline(gst::Pipeline);
impl Drop for Pipeline {
    fn drop(&mut self) {
        let _ = self.0.set_state(gst::State::Null);
    }
}
impl Pipeline {
    fn start(input: bool, device: gst::Element) -> Result<Self> {
        let caps = "audio/x-raw,format=S16LE,rate=48000,channels=1,layout=interleaved";
        let description = if input {
            format!(
                "audioconvert name=edge ! audioresample ! {caps} ! appsink name=mic sync=false max-buffers=5 drop=true"
            )
        } else {
            format!(
                r#"appsrc name=speaker is-live=true format=time do-timestamp=true caps="{caps}" max-buffers=12 leaky-type=downstream ! audioconvert ! audioresample name=edge"#
            )
        };
        let p = Self(
            gst::parse::launch(&description)?
                .downcast()
                .map_err(|_| anyhow::anyhow!("Ошибка звукового устройства"))?,
        );
        let edge = p.0.by_name("edge").context("Ошибка обработки звука")?;
        p.0.add(&device)?;
        if input {
            device.link(&edge)?
        } else {
            if device.find_property("sync").is_some() {
                device.set_property("sync", false);
            }
            edge.link(&device)?
        }
        p.0.set_state(gst::State::Playing)?;
        p.check()?;
        Ok(p)
    }
    fn check(&self) -> Result<()> {
        if let Some(bus) = self.0.bus()
            && bus
                .pop_filtered(&[gst::MessageType::Error, gst::MessageType::Eos])
                .is_some()
        {
            bail!("Проверьте микрофон и устройство воспроизведения")
        }
        Ok(())
    }
}

// Software gains affect only this call. The remote WAV channel stays independent
// of local listening volume. The microphone channel matches the transmitted PCM.
fn gain(frame: &mut [u8], percent: u8) {
    if percent == 100 {
        return;
    }
    for sample in frame.as_chunks_mut::<2>().0 {
        let value = i32::from(i16::from_le_bytes(*sample)) * i32::from(percent) / 100;
        *sample = (value.clamp(i16::MIN.into(), i16::MAX.into()) as i16).to_le_bytes();
    }
}

pub(super) struct Sound {
    devices: Vec<devices::Endpoint>,
    synthetic: bool,
    settings: CallSettings,
    fallback: [bool; 2],
    config: Option<PathBuf>,
    dirty: Option<std::time::Instant>,
    pub note: String,
    revision: u64,
    input: Pipeline,
    output: Pipeline,
    mic: AppSink,
    speaker: AppSrc,
    bytes: VecDeque<u8>,
    remote: VecDeque<Vec<u8>>,
    pub recording: Option<Recording>,
}
impl Sound {
    pub fn open(synthetic: bool) -> Result<Self> {
        let config = (!synthetic).then(|| gtk::glib::user_config_dir().join("tgrust"));
        Self::with_config(synthetic, config)
    }
    fn with_config(synthetic: bool, config: Option<PathBuf>) -> Result<Self> {
        gst::init()?;
        let settings = config
            .as_deref()
            .map(CallSettings::load)
            .unwrap_or_default();
        let devices = devices::scan(synthetic);
        let mut note = String::new();
        let mut fallback = [false; 2];
        let mut start = |input: bool, id: &str| -> Result<Pipeline> {
            if !id.is_empty() {
                if let Ok(p) = Self::route(&devices, synthetic, input, id) {
                    return Ok(p);
                }
                fallback[usize::from(input)] = true;
                note = "Выбранное устройство недоступно. Используется системное.".into();
            }
            Self::route(&devices, synthetic, input, "")
        };
        let output = start(false, &settings.output)?;
        let input = start(true, &settings.input)?;
        let mic = Self::capture(&input)?;
        let speaker = Self::playback(&output)?;
        Ok(Self {
            devices,
            synthetic,
            settings,
            fallback,
            config,
            dirty: None,
            note,
            revision: 0,
            input,
            output,
            mic,
            speaker,
            bytes: VecDeque::new(),
            remote: VecDeque::new(),
            recording: None,
        })
    }
    fn capture(p: &Pipeline) -> Result<AppSink> {
        p.0.by_name("mic")
            .and_downcast()
            .context("Ошибка микрофона")
    }
    fn playback(p: &Pipeline) -> Result<AppSrc> {
        p.0.by_name("speaker")
            .and_downcast()
            .context("Ошибка аудиовыхода")
    }
    fn route(devices: &[devices::Endpoint], test: bool, input: bool, id: &str) -> Result<Pipeline> {
        let device = if id.is_empty() {
            devices::default_element(input, test)?
        } else {
            devices
                .iter()
                .find(|d| d.info.input == input && d.info.id == id)
                .context("Устройство отключено")?
                .element()?
        };
        Pipeline::start(input, device)
    }
    pub fn snapshot(&self) -> Arc<CallAudio> {
        let mut settings = self.settings.clone();
        if self.fallback[0] {
            settings.output.clear()
        }
        if self.fallback[1] {
            settings.input.clear()
        }
        Arc::new(CallAudio {
            devices: self.devices.iter().map(|d| d.info.clone()).collect(),
            settings,
            revision: self.revision,
        })
    }
    pub fn refresh(&mut self) {
        self.devices = devices::scan(self.synthetic);
        self.revision += 1;
    }
    pub fn select(&mut self, input: bool, id: String) -> Result<()> {
        self.revision += 1;
        // Keep the existing stream and recording alive until the replacement starts.
        let new = Self::route(&self.devices, self.synthetic, input, &id)?;
        self.replace(input, new)?;
        self.fallback[usize::from(input)] = false;
        if input {
            self.settings.input = id
        } else {
            self.settings.output = id
        }
        self.dirty = Some(std::time::Instant::now());
        Ok(())
    }
    fn replace(&mut self, input: bool, new: Pipeline) -> Result<()> {
        if input {
            self.mic = Self::capture(&new)?;
            self.input = new;
            self.bytes.clear();
        } else {
            self.speaker = Self::playback(&new)?;
            self.output = new;
        }
        Ok(())
    }
    fn recover(&mut self, input: bool) -> Result<()> {
        let index = usize::from(input);
        ensure!(
            !self.fallback[index],
            "Проверьте микрофон и устройство воспроизведения"
        );
        self.replace(
            input,
            Self::route(&self.devices, self.synthetic, input, "")?,
        )?;
        self.fallback[index] = true;
        self.note = if input {
            "Микрофон недоступен. Включён системный микрофон."
        } else {
            "Вывод недоступен. Звук переключён на системное устройство."
        }
        .into();
        self.refresh();
        Ok(())
    }
    pub fn changed(&self, view: &CallAudio) -> bool {
        self.revision != view.revision
    }
    pub fn levels(&mut self, speaker: u8, microphone: u8) {
        self.settings.speaker = speaker.min(150);
        self.settings.microphone = microphone.min(150);
        self.dirty = Some(std::time::Instant::now());
    }
    pub fn flush(&mut self, force: bool) -> Result<()> {
        if self
            .dirty
            .is_some_and(|t| force || t.elapsed() >= Duration::from_millis(350))
        {
            self.dirty = None;
            if let Some(config) = &self.config {
                self.settings.save(config)?
            }
        }
        Ok(())
    }
    pub fn incoming(&mut self, mut frame: Vec<u8>) -> Result<()> {
        if self.recording.is_some() {
            if self.remote.len() >= 25 {
                self.remote.pop_front();
            }
            self.remote.push_back(frame.clone());
        }
        gain(&mut frame, self.settings.speaker);
        if self
            .speaker
            .push_buffer(gst::Buffer::from_mut_slice(frame))
            .is_err()
        {
            self.recover(false)?;
        }
        Ok(())
    }
    pub fn poll(&mut self, muted: bool, mut send: impl FnMut(&[u8]) -> Result<()>) -> Result<bool> {
        if self.input.check().is_err() {
            self.recover(true)?;
        }
        if self.output.check().is_err() {
            self.recover(false)?;
        }
        let mut failed = false;
        for _ in 0..5 {
            let Some(s) = self.mic.try_pull_sample(gst::ClockTime::ZERO) else {
                break;
            };
            let map = s.buffer().context("Ошибка аудиокадра")?.map_readable()?;
            self.bytes.extend(map.as_slice());
        }
        while self.bytes.len() >= 960 {
            let mut audio = [0u8; 960];
            for (x, b) in audio.iter_mut().zip(self.bytes.drain(..960)) {
                if !muted {
                    *x = b
                }
            }
            gain(&mut audio, self.settings.microphone);
            send(&audio)?;
            if let Some(w) = &mut self.recording {
                let remote = self.remote.pop_front();
                if w.frame(&audio, remote.as_deref().unwrap_or(&[0; 960]))
                    .is_err()
                {
                    self.recording.take();
                    failed = true;
                }
            }
        }
        Ok(failed)
    }
    pub fn finish(&mut self) -> Result<()> {
        self.remote.clear();
        if let Some(r) = self.recording.take() {
            r.finish()?
        }
        Ok(())
    }
}

pub(super) struct Recording {
    dest: PathBuf,
    data: BufWriter<tempfile::NamedTempFile>,
    len: u32,
}
impl Recording {
    pub fn new(dest: &Path) -> Result<Self> {
        ensure!(!dest.try_exists()?, "Файл уже существует");
        let mut data = BufWriter::new(
            tempfile::Builder::new()
                .prefix(".tgrust-call-")
                .tempfile_in(dest.parent().context("Выберите каталог")?)?,
        );
        data.write_all(&[0; 44])?;
        Ok(Self {
            dest: dest.into(),
            data,
            len: 0,
        })
    }
    pub fn frame(&mut self, left: &[u8], right: &[u8]) -> Result<()> {
        ensure!(
            self.len <= u32::MAX - 1956 && left.len() == 960 && right.len() == 960,
            "Достигнут предел WAV"
        );
        let mut block = [0; 1920];
        for ((out, l), r) in block
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(left.as_chunks::<2>().0)
            .zip(right.as_chunks::<2>().0)
        {
            out[..2].copy_from_slice(l);
            out[2..].copy_from_slice(r);
        }
        self.data.write_all(&block)?;
        self.len += 1920;
        Ok(())
    }
    pub fn finish(mut self) -> Result<()> {
        self.data.seek(SeekFrom::Start(0))?;
        for part in [
            b"RIFF".as_slice(),
            &(self.len + 36).to_le_bytes(),
            b"WAVEfmt ",
            &16u32.to_le_bytes(),
            &1u16.to_le_bytes(),
            &2u16.to_le_bytes(),
            &48000u32.to_le_bytes(),
            &192000u32.to_le_bytes(),
            &4u16.to_le_bytes(),
            &16u16.to_le_bytes(),
            b"data",
            &self.len.to_le_bytes(),
        ] {
            self.data.write_all(part)?;
        }
        self.data.flush()?;
        self.data.get_ref().as_file().sync_all()?;
        self.data
            .into_inner()
            .map_err(|e| e.into_error())?
            .persist_noclobber(self.dest)?;
        Ok(())
    }
}

#[test]
fn gain_is_linear_and_clips_without_wrapping() {
    for (percent, expected) in [
        (0, [0, 0]),
        (50, [12000, -12000]),
        (100, [24000, -24000]),
        (150, [32767, -32768]),
    ] {
        let mut pcm = [24000i16, -24000].map(i16::to_le_bytes);
        gain(pcm.as_flattened_mut(), percent);
        assert_eq!(pcm.map(i16::from_le_bytes), expected);
    }
}

#[cfg(windows)]
#[test]
#[ignore = "requires staged GStreamer audio plugins"]
fn synthetic_device_switch_and_restart() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let config = dir.path().join("config");
    let wav = dir.path().join("test.wav");
    let mut s = Sound::with_config(true, Some(config.clone()))?;
    s.recording = Some(Recording::new(&wav)?);
    s.levels(0, 133);
    s.select(true, "test-true".into())?;
    s.select(false, "test-false".into())?;
    assert!(s.select(false, "test-true".into()).is_err());
    assert_eq!(s.settings.output, "test-false");
    s.refresh();
    let mut frames = 0;
    for _ in 0..25 {
        std::thread::sleep(Duration::from_millis(10));
        s.incoming(vec![10; 960])?;
        s.poll(false, |_| {
            frames += 1;
            Ok(())
        })?;
    }
    assert!(frames > 0);
    s.finish()?;
    assert!(wav.metadata()?.len() > 44);
    s.flush(true)?;
    drop(s);
    let mut s = Sound::with_config(true, Some(config.clone()))?;
    assert_eq!(
        s.settings,
        CallSettings {
            input: "test-true".into(),
            output: "test-false".into(),
            speaker: 0,
            microphone: 133
        }
    );
    s.select(false, String::new())?;
    s.flush(true)?;
    let mut saved = CallSettings::load(&config);
    assert!(saved.output.is_empty());
    saved.input = "unplugged".into();
    saved.save(&config)?;
    let fallback = Sound::with_config(true, Some(config.clone()))?;
    assert!(!fallback.note.is_empty());
    assert!(fallback.snapshot().settings.input.is_empty());
    assert_eq!(CallSettings::load(&config), saved);
    Ok(())
}
