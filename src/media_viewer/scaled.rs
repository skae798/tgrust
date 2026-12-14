//! Downscale large frames before GTK uploads them. GstAppSink keeps only the
//! newest due frame, so a missed redraw never queues seconds of old pictures.
use super::*;
use anyhow::Context;
use gstreamer::{self as gst, prelude::*};
use gtk::subclass::prelude::*;
use std::sync::mpsc;
use std::time::Duration;

enum Command {
    Play(bool),
    Seek(i64),
    Volume(f64),
}
enum Event {
    Prepared(bool, bool, i64),
    Position(i64),
    Seek(bool),
    End,
    Failed(String),
}

mod imp {
    use super::*;
    #[derive(Default)]
    pub struct Video {
        pub(super) commands: RefCell<Option<mpsc::Sender<Command>>>,
        pub(super) texture: RefCell<Option<gtk::gdk::MemoryTexture>>,
        pub(super) limit: Cell<i32>,
        pub(super) quiet: Cell<bool>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for Video {
        const NAME: &'static str = "TgrustScaledVideo";
        type Type = super::Video;
        type ParentType = gtk::MediaFile;
        type Interfaces = (gtk::gdk::Paintable,);
    }
    impl ObjectImpl for Video {}
    impl Video {
        fn send(&self, c: Command) -> bool {
            self.commands
                .borrow()
                .as_ref()
                .is_some_and(|tx| tx.send(c).is_ok())
        }
    }
    impl PaintableImpl for Video {
        fn intrinsic_width(&self) -> i32 {
            self.texture.borrow().as_ref().map_or(0, |t| t.width())
        }
        fn intrinsic_height(&self) -> i32 {
            self.texture.borrow().as_ref().map_or(0, |t| t.height())
        }
        fn intrinsic_aspect_ratio(&self) -> f64 {
            f64::from(self.intrinsic_width()) / f64::from(self.intrinsic_height().max(1))
        }
        fn flags(&self) -> gtk::gdk::PaintableFlags {
            gtk::gdk::PaintableFlags::empty()
        }
        fn snapshot(&self, s: &gtk::gdk::Snapshot, w: f64, h: f64) {
            if let Some(texture) = self.texture.borrow().as_ref() {
                texture.snapshot(s, w, h);
            }
        }
    }
    impl MediaStreamImpl for Video {
        fn play(&self) -> bool {
            let stream = self.obj();
            self.update_audio(stream.is_muted(), stream.volume());
            self.send(Command::Play(true))
        }
        fn pause(&self) {
            self.send(Command::Play(false));
        }
        fn seek(&self, t: i64) {
            if !self.send(Command::Seek(t)) {
                self.obj().seek_failed();
            }
        }
        fn update_audio(&self, muted: bool, volume: f64) {
            self.send(Command::Volume(if muted { 0. } else { volume }));
        }
        fn realize(&self, _: gtk::gdk::Surface) {}
        fn unrealize(&self, _: gtk::gdk::Surface) {}
    }
    impl MediaFileImpl for Video {
        fn open(&self) {
            if let Err(e) = start(&self.obj()) {
                fail(&self.obj(), &e.to_string());
            }
        }
        fn close(&self) {
            self.commands.take();
            self.texture.take();
            if self.obj().is_prepared() {
                self.obj().stream_unprepared();
            }
        }
    }
}
glib::wrapper! {
    pub struct Video(ObjectSubclass<imp::Video>) @extends gtk::MediaFile,gtk::MediaStream,@implements gtk::gdk::Paintable;
}

pub(super) fn create(
    media: PlayableMedia,
    screen: (i32, i32),
    scale: i32,
    quiet: bool,
) -> gtk::MediaFile {
    let (w, h) = media.dimensions();
    if i64::from(w) * i64::from(h) <= 1_000_000 {
        return gtk::MediaFile::new();
    }
    let video: Video = glib::Object::new();
    // Bound the converted frame to the physical viewport, including HiDPI.
    let (width, height) = fit_viewport((w, h), screen, (1, 0), (0, 0), false);
    let limit = width.max(height).saturating_mul(scale).clamp(960, 1920);
    video.imp().limit.set((limit + 15) & !15);
    video.imp().quiet.set(quiet);
    video.upcast()
}

fn fail(video: &Video, message: &str) {
    video.set_error(glib::Error::new(gtk::gio::IOErrorEnum::Failed, message));
}

fn start(video: &Video) -> Result<()> {
    let input = video.input_stream().context("Нет потока видео")?;
    let source = gst::ElementFactory::make("giostreamsrc").build()?;
    source.set_property("stream", input);
    let (tx, rx) = mpsc::channel();
    let (events, mut updates) = tokio::sync::mpsc::unbounded_channel();
    let (frames, mut ready) = watch::channel(None::<gst::Sample>);
    let limit = video.imp().limit.get();
    let quiet = video.imp().quiet.get();
    std::thread::Builder::new()
        .name("scaled-video".into())
        .spawn(move || {
            if let Err(e) = run(source, limit, quiet, rx, &events, frames) {
                let _ = events.send(Event::Failed(e.to_string()));
            }
        })?;
    video.imp().commands.replace(Some(tx));
    let weak = video.downgrade();
    glib::MainContext::default().spawn_local(async move {
        while let Some(event) = updates.recv().await {
            let Some(v) = weak.upgrade() else { break };
            if v.imp().commands.borrow().is_none() {
                break;
            }
            match event {
                Event::Prepared(audio, seek, duration) => {
                    v.stream_prepared(audio, true, seek, duration)
                }
                Event::Position(t) => v.update(t),
                Event::Seek(ok) => {
                    if v.is_seeking() {
                        if ok {
                            v.seek_success();
                        } else {
                            v.seek_failed();
                        }
                    }
                }
                Event::End => v.stream_ended(),
                Event::Failed(e) => fail(&v, &e),
            }
        }
    });
    let weak = video.downgrade();
    glib::MainContext::default().spawn_local(async move {
        while ready.changed().await.is_ok() {
            let Some(v) = weak.upgrade() else { break };
            if v.imp().commands.borrow().is_none() {
                break;
            }
            let sample = ready.borrow_and_update().clone();
            if let Some(sample) = sample
                && let Err(e) = present(&v, &sample)
            {
                fail(&v, &e.to_string());
                break;
            }
        }
    });
    Ok(())
}

fn present(video: &Video, sample: &gst::Sample) -> Result<()> {
    let info =
        gstreamer_video::VideoInfo::from_caps(sample.caps().context("Нет параметров видео")?)?;
    let (w, h) = (info.width() as i32, info.height() as i32);
    let buffer = sample.buffer_owned().context("Нет кадра видео")?;
    let (stride, offset) = buffer
        .meta::<gstreamer_video::VideoMeta>()
        .map_or((info.stride()[0], 0), |meta| {
            (meta.stride()[0], meta.offset()[0])
        });
    let stride = usize::try_from(stride)?;
    anyhow::ensure!(stride >= w as usize * 4, "Некорректный размер строки видео");
    let bytes = buffer
        .into_mapped_buffer_readable()
        .map_err(|_| anyhow::anyhow!("Не удалось прочитать кадр"))?;
    let bytes = glib::Bytes::from_owned(bytes);
    let size = stride * h as usize;
    anyhow::ensure!(bytes.len().saturating_sub(offset) >= size, "Неполный кадр");
    let pixels = glib::Bytes::from_bytes(&bytes, offset..offset + size);
    let texture = gtk::gdk::MemoryTexture::new(
        w,
        h,
        gtk::gdk::MemoryFormat::B8g8r8a8Premultiplied,
        &pixels,
        stride,
    );
    let old = video.imp().texture.replace(Some(texture));
    if old.is_none_or(|t| t.width() != w || t.height() != h) {
        video.invalidate_size();
    }
    video.invalidate_contents();
    Ok(())
}

struct Pipeline(gst::Pipeline);
impl Drop for Pipeline {
    fn drop(&mut self) {
        let _ = self.0.set_state(gst::State::Null);
    }
}

fn run(
    source: gst::Element,
    limit: i32,
    quiet: bool,
    commands: mpsc::Receiver<Command>,
    events: &tokio::sync::mpsc::UnboundedSender<Event>,
    frames: watch::Sender<Option<gst::Sample>>,
) -> Result<()> {
    use gst::{ClockTime, State};
    let pipeline = Pipeline(gst::Pipeline::new());
    let pipe = &pipeline.0;
    let decoder = gst::ElementFactory::make("decodebin").build()?;
    // Scaling YUV before conversion avoids creating a full-size RGB buffer.
    let video = gst::parse::bin_from_description(
        &format!(
            "queue max-size-buffers=3 max-size-bytes=0 ! videoflip video-direction=auto ! videoscale n-threads=2 ! video/x-raw,width=[1,{limit}],height=[1,{limit}],pixel-aspect-ratio=1/1 ! videoconvert n-threads=2 ! video/x-raw,format=BGRA ! appsink name=frames sync=true max-buffers=1 drop=true wait-on-eos=false"
        ),
        true,
    )?;
    let sink = video
        .by_name("frames")
        .and_downcast::<gstreamer_app::AppSink>()
        .context("Нет видеовыхода")?;
    let preroll = frames.clone();
    sink.set_callbacks(
        gstreamer_app::AppSinkCallbacks::builder()
            .new_preroll(move |s| {
                let frame = s.pull_preroll().map_err(|_| gst::FlowError::Eos)?;
                preroll.send_replace(Some(frame));
                Ok(gst::FlowSuccess::Ok)
            })
            .new_sample(move |s| {
                let frame = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                frames.send_replace(Some(frame));
                Ok(gst::FlowSuccess::Ok)
            })
            .build(),
    );
    pipe.add_many([&source, &decoder, video.upcast_ref()])?;
    source.link(&decoder)?;
    let audio_sink = if quiet {
        "fakesink sync=true"
    } else {
        "autoaudiosink"
    };
    let audio = gst::parse::bin_from_description(
        &format!("queue ! audioconvert ! audioresample ! volume name=gain volume=0 ! {audio_sink}"),
        true,
    )?;
    let gain = audio.by_name("gain").context("Нет регулятора громкости")?;
    let parent = pipe.downgrade();
    let video_pad = video.static_pad("sink").context("Нет входа видео")?;
    let audio_pad = audio.static_pad("sink").context("Нет входа аудио")?;
    let has_audio = audio_pad.clone();
    decoder.connect_pad_added(move |_, pad| {
        let Some(pipe) = parent.upgrade() else { return };
        let Some(caps) = pad.current_caps() else {
            return;
        };
        let Some(s) = caps.structure(0) else { return };
        match s.name().as_str() {
            "video/x-raw" if !video_pad.is_linked() => {
                let _ = pad.link(&video_pad);
            }
            "audio/x-raw" if !audio_pad.is_linked() && pipe.add(&audio).is_ok() => {
                let _ = pad.link(&audio_pad);
                let _ = audio.sync_state_with_parent();
            }
            _ => (),
        }
    });
    let bus = pipe.bus().context("Нет шины GStreamer")?;
    let mut prepared = false;
    let mut seeking = false;
    let mut ended = false;
    let start = std::time::Instant::now();
    let mut last = start;
    pipe.set_state(State::Paused)?;
    loop {
        for msg in bus.iter() {
            match msg.view() {
                gst::MessageView::Error(e) => return Err(e.error().into()),
                gst::MessageView::Eos(..) => {
                    ended = true;
                    events.send(Event::End)?;
                }
                gst::MessageView::AsyncDone(..) => {
                    if !prepared {
                        let mut q = gst::query::Seeking::new(gst::Format::Time);
                        let seekable = pipe.query(&mut q) && q.result().0;
                        let duration = pipe
                            .query_duration::<ClockTime>()
                            .map_or(0, |d| d.useconds() as i64);
                        events.send(Event::Prepared(has_audio.is_linked(), seekable, duration))?;
                        prepared = true;
                    }
                    if seeking {
                        events.send(Event::Seek(true))?;
                        seeking = false;
                    }
                }
                _ => (),
            }
        }
        anyhow::ensure!(
            prepared || start.elapsed() < Duration::from_secs(45),
            "Нет кадров видео"
        );
        if prepared && !ended && last.elapsed() >= Duration::from_millis(75) {
            if let Some(t) = pipe.query_position::<ClockTime>() {
                events.send(Event::Position(t.useconds() as i64))?;
            }
            last = std::time::Instant::now();
        }
        match commands.recv_timeout(Duration::from_millis(15)) {
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Ok(Command::Volume(v)) => gain.set_property("volume", v),
            Ok(Command::Play(play)) => {
                pipe.set_state(if play { State::Playing } else { State::Paused })?;
            }
            Ok(Command::Seek(t)) => {
                if pipe
                    .seek_simple(
                        gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE,
                        ClockTime::from_useconds(t.max(0) as u64),
                    )
                    .is_ok()
                {
                    seeking = true;
                    ended = false;
                } else {
                    events.send(Event::Seek(false))?;
                }
            }
        }
    }
    Ok(())
}
