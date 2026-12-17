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
    fn start(description: &str) -> Result<Self> {
        let p = Self(
            gst::parse::launch(description)?
                .downcast()
                .map_err(|_| anyhow::anyhow!("Ошибка звукового устройства"))?,
        );
        p.0.set_state(gst::State::Playing)?;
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
    pub speaker_level: u8,
    pub mic_level: u8,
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
        gst::init()?;
        let (source, sink) = if synthetic {
            ("audiotestsrc is-live=true wave=silence", "fakesink")
        } else if cfg!(windows) {
            (
                "wasapi2src low-latency=true",
                "wasapi2sink low-latency=true",
            )
        } else {
            ("autoaudiosrc", "autoaudiosink")
        };
        let caps = "audio/x-raw,format=S16LE,rate=48000,channels=1,layout=interleaved";
        let input = Pipeline::start(&format!(
            "{source} ! audioconvert ! audioresample ! {caps} ! appsink name=mic sync=false max-buffers=5 drop=true"
        ))?;
        let output = Pipeline::start(&format!(
            "appsrc name=speaker is-live=true format=time do-timestamp=true caps=\"{caps}\" max-buffers=12 leaky-type=downstream ! audioconvert ! audioresample ! {sink} sync=false"
        ))?;
        let mic = input
            .0
            .by_name("mic")
            .and_downcast::<AppSink>()
            .context("Ошибка микрофона")?;
        let speaker = output
            .0
            .by_name("speaker")
            .and_downcast::<AppSrc>()
            .context("Ошибка аудиовыхода")?;
        Ok(Self {
            speaker_level: 100,
            mic_level: 100,
            input,
            output,
            mic,
            speaker,
            bytes: VecDeque::new(),
            remote: VecDeque::new(),
            recording: None,
        })
    }
    pub fn incoming(&mut self, mut frame: Vec<u8>) -> Result<()> {
        if self.recording.is_some() {
            if self.remote.len() >= 25 {
                self.remote.pop_front();
            }
            self.remote.push_back(frame.clone());
        }
        gain(&mut frame, self.speaker_level);
        self.speaker
            .push_buffer(gst::Buffer::from_mut_slice(frame))?;
        Ok(())
    }
    pub fn poll(&mut self, muted: bool, mut send: impl FnMut(&[u8]) -> Result<()>) -> Result<bool> {
        self.input.check()?;
        self.output.check()?;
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
            gain(&mut audio, self.mic_level);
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
