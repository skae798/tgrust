use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gstreamer as gst;
use gstreamer::prelude::*;
use gtk::glib;

use super::{PlaybackContext, open};
use crate::model::{PlayableMedia, PlaybackFile, PlaybackSource};

fn settle(label: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(12);
    while !ready() && Instant::now() < deadline {
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(ready(), "Video probe did not settle: {label}");
}

fn picture(root: &impl IsA<gtk::Widget>) -> Option<gtk::Picture> {
    let widget = root.as_ref();
    if let Some(picture) = widget.downcast_ref::<gtk::Picture>() {
        return Some(picture.clone());
    }
    let mut child = widget.first_child();
    while let Some(widget) = child {
        if let Some(picture) = picture(&widget) {
            return Some(picture);
        }
        child = widget.next_sibling();
    }
    None
}

fn frame(picture: &gtk::Picture, paintable: &gtk::WidgetPaintable) -> Option<Vec<u8>> {
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, 128.0, 72.0);
    let node = snapshot.to_node()?;
    let renderer = picture.native()?.renderer()?;
    let texture = renderer.render_texture(
        &node,
        Some(&gtk::graphene::Rect::new(0.0, 0.0, 128.0, 72.0)),
    );
    let mut downloader = gtk::gdk::TextureDownloader::new(&texture);
    downloader.set_format(gtk::gdk::MemoryFormat::R8g8b8a8);
    let (bytes, _) = downloader.download_bytes();
    Some(bytes.as_ref().to_vec())
}

fn capture(
    picture: &gtk::Picture,
    paintable: &gtk::WidgetPaintable,
    media: &gtk::MediaFile,
) -> Vec<u8> {
    let deadline = Instant::now() + Duration::from_millis(800);
    loop {
        if let Some(frame) = frame(picture, paintable) {
            return frame;
        }
        assert!(
            Instant::now() < deadline,
            "Video has no rendered frame: timestamp={}, mapped={}, size={}x{}, error={:?}",
            media.timestamp(),
            picture.is_mapped(),
            picture.width(),
            picture.height(),
            media.error()
        );
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(5));
    }
}

struct CloseWindows(adw::Window, adw::ApplicationWindow);

impl Drop for CloseWindows {
    fn drop(&mut self) {
        self.0.close();
        self.1.close();
    }
}

fn viewer_frames(
    streaming: bool,
    rotated: bool,
    software: bool,
    fragment_delay: Duration,
    first_play: bool,
) {
    gtk::test_synced(move || {
        adw::init().unwrap();
        assert_eq!(
            gtk::gdk::Display::default().unwrap().type_().name(),
            "GdkWaylandDisplay",
            "Run video frame scenes through scripts/test-ui.sh --wayland"
        );
        gst::init().unwrap();
        struct RestoreRanks(Vec<(gst::ElementFactory, gst::Rank)>);
        impl Drop for RestoreRanks {
            fn drop(&mut self) {
                for (factory, rank) in &self.0 {
                    factory.set_rank(*rank);
                }
            }
        }
        let _ranks = if software {
            let original = crate::video_decoding::hardware_decoders();
            crate::video_decoding::software_only().unwrap();
            assert!(
                crate::video_decoding::hardware_decoders()
                    .iter()
                    .all(|(_, rank)| *rank == gst::Rank::NONE)
            );
            Some(RestoreRanks(original))
        } else {
            None
        };
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(if software {
            "moving-with-audio.webm"
        } else {
            "moving-with-audio.mov"
        });
        let rotation = if rotated {
            "taginject tags=\"image-orientation=rotate-90\" !"
        } else {
            ""
        };
        let (mux, encoder, audio) = if software {
            (
                "webmmux",
                "videoconvert ! vp8enc deadline=1 !",
                "audiotestsrc num-buffers=80 samplesperbuffer=4800 ! audio/x-raw,channels=1,rate=48000 ! audioconvert ! opusenc !",
            )
        } else {
            (
                "qtmux",
                "",
                "audiotestsrc num-buffers=80 samplesperbuffer=800 ! audio/x-raw,format=S16LE,channels=1,rate=8000 !",
            )
        };
        let (width, height, rate, buffers) = if first_play {
            (160, 90, 60, 480)
        } else {
            (320, 180, 15, 120)
        };
        let pipeline = gst::parse::launch(
            &format!("{mux} name=mux ! filesink name=output \
             videotestsrc pattern=ball num-buffers={buffers} ! video/x-raw,format=RGB,width={width},height={height},framerate={rate}/1 ! {encoder} {rotation} mux. \
             {audio} mux."),
        )
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
        pipeline
            .by_name("output")
            .unwrap()
            .set_property("location", path.to_str().unwrap());
        pipeline.set_state(gst::State::Playing).unwrap();
        let result = pipeline
            .bus()
            .unwrap()
            .timed_pop_filtered(
                gst::ClockTime::from_seconds(5),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            )
            .expect("Synthetic moving video did not finish");
        pipeline.set_state(gst::State::Null).unwrap();
        assert!(
            matches!(result.view(), gst::MessageView::Eos(_)),
            "{result:?}"
        );
        let payload = bytes::Bytes::from(std::fs::read(&path).unwrap());
        let media_kind = PlayableMedia::Video {
            width,
            height,
            duration: Some(8),
            size: payload.len() as u64,
        };
        let spike = std::env::var("TGRUST_VIDEO_FRAGMENT_SPIKE_MS")
            .ok()
            .map(|value| {
                let millis = value
                    .parse::<u64>()
                    .expect("Fragment spike must be milliseconds");
                assert!(
                    (1500..=20_000).contains(&millis),
                    "Stress probes must not reduce the default 1500 ms spike"
                );
                Duration::from_millis(millis)
            })
            .unwrap_or(Duration::from_millis(1500));
        let cached = Arc::new(tokio::sync::Mutex::new(
            crate::telegram::playback_chunk::Cached::new(payload.clone()),
        ));
        let source = if streaming {
            PlaybackSource::Stream(
                media_kind,
                crate::media_stream::StreamSource::new(
                    payload.len() as u64,
                    media_kind,
                    move |index, block_size| {
                        let cached = cached.clone();
                        Box::pin(async move {
                            crate::telegram::playback_chunk::fetch(
                                &cached,
                                |payload| async move {
                                    let start = index as usize * block_size as usize;
                                    let end = (start + block_size as usize).min(payload.len());
                                    if !fragment_delay.is_zero() {
                                        let delay = if first_play && index % 16 == 8 {
                                            spike
                                        } else {
                                            fragment_delay
                                        };
                                        tokio::time::sleep(delay).await;
                                    }
                                    Ok(Some(payload.slice(start..end).to_vec()))
                                },
                                || async { anyhow::bail!("Synthetic fragments do not expire") },
                                |a, b| a == b,
                            )
                            .await
                        })
                    },
                )
                .unwrap(),
            )
        } else {
            PlaybackSource::File(PlaybackFile {
                file: std::fs::File::open(&path).unwrap(),
                media: media_kind,
            })
        };
        let source = Rc::new(RefCell::new(Some(source)));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        if software {
            let decoded = runtime
                .block_on(crate::poll_video::load(path.clone()))
                .unwrap();
            assert_eq!(decoded.dimensions(), (width, height));
            assert!(decoded.has_audio());
            assert!(
                decoded.preview().is_some(),
                "The generated MP4 must decode independently"
            );
        }
        let app = adw::Application::builder()
            .application_id(format!(
                "io.github.skae798.tgrust.FramesS{streaming}R{rotated}W{software}E{first_play}"
            ))
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gtk::gio::Cancellable>).unwrap();
        let parent = adw::ApplicationWindow::builder().application(&app).build();
        parent.present();
        let viewer = open(
            &parent,
            PlaybackContext {
                runtime: runtime.handle().clone(),
                media: media_kind,
                muted: true,
                load: Box::new(move |_, _| {
                    let source = source.borrow_mut().take().unwrap();
                    Box::pin(async move { Ok(source) })
                }),
            },
            None,
        );
        let _close = CloseWindows(viewer.clone(), parent);
        let picture = picture(&viewer).expect("The real viewer has a video picture");
        settle("prepared video", || {
            picture
                .paintable()
                .and_downcast::<gtk::MediaFile>()
                .is_some_and(|media| media.is_prepared())
                && picture.is_mapped()
                && picture.width() > 0
        });
        let media = picture
            .paintable()
            .and_downcast::<gtk::MediaFile>()
            .unwrap();
        let paintable = gtk::WidgetPaintable::new(Some(&picture));
        let frames = Rc::new(Cell::new(0u64));
        media.connect_invalidate_contents({
            let frames = frames.clone();
            move |_| frames.set(frames.get() + 1)
        });
        assert!(media.error().is_none(), "{:?}", media.error());
        assert!(media.has_audio() && media.has_video());
        let startup = capture(&picture, &paintable, &media);
        if first_play {
            let mut previous = startup;
            let mut changed_at = media.timestamp();
            let mut changed_wall = Instant::now();
            let mut worst_wall = Duration::ZERO;
            let mut worst_gap = 0;
            let mut changes = 0;
            let deadline = Instant::now() + Duration::from_secs(8);
            let mut next_sample = Instant::now();
            while media.timestamp() < 6_500_000 && Instant::now() < deadline {
                glib::MainContext::default().iteration(false);
                if Instant::now() >= next_sample {
                    let pixels = capture(&picture, &paintable, &media);
                    let timestamp = media.timestamp();
                    worst_gap = worst_gap.max(timestamp - changed_at);
                    if timestamp > changed_at {
                        worst_wall = worst_wall.max(changed_wall.elapsed());
                    }
                    if pixels != previous {
                        changed_at = timestamp;
                        changed_wall = Instant::now();
                        previous = pixels;
                        changes += 1;
                    }
                    next_sample = Instant::now() + Duration::from_millis(40);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(
                media.timestamp() >= 6_500_000,
                "First-play clock did not advance"
            );
            assert!(media.error().is_none(), "{:?}", media.error());
            eprintln!(
                "first-play synthetic video: {changes} pixel changes, maximum unchanged-clock interval {worst_gap} us, wall interval {worst_wall:?}"
            );
            assert!(
                // GtkMediaFile forwards GstPlay position notifications (100 ms
                // by default), independently of picture presentation. Keep that
                // rounded clock diagnostic; gate the actual pixel stall in wall time.
                changes >= 30 && worst_wall <= Duration::from_millis(250),
                "First playback stuttered while its clock advanced: pixel changes={changes}, maximum interval={worst_gap} us, wall interval={worst_wall:?}"
            );
            return;
        }
        settle("initial clock progress", || media.timestamp() >= 1_200_000);
        let playing = capture(&picture, &paintable, &media);
        assert!(
            startup != playing,
            "The video never started changing frames"
        );
        settle("clock after the reported freeze point", || {
            media.timestamp() >= 4_200_000
        });
        let later = capture(&picture, &paintable, &media);
        let late_frames = frames.get();
        settle("clock continues past five seconds", || {
            media.timestamp() >= 5_200_000
        });
        let latest = capture(&picture, &paintable, &media);
        assert!(media.error().is_none(), "{:?}", media.error());
        assert!(
            frames.get() > late_frames,
            "Video stopped publishing frames while the clock advanced"
        );
        if !fragment_delay.is_zero() {
            // At 15 fps, allow scheduling jitter but reject nearly frozen video.
            assert!(
                frames.get() - late_frames >= 5,
                "Fragment latency left only {} video updates in one playback second",
                frames.get() - late_frames
            );
        }
        assert!(
            later != latest,
            "Video pixels froze while the audio/video clock continued beyond five seconds"
        );
    });
}

#[test]
#[ignore = "requires isolated Wayland video/audio runtime; scripts/test-ui.sh --wayland"]
fn viewer_stream_frames_survive_fragment_round_trip_latency() {
    viewer_frames(true, false, false, Duration::from_millis(100), false);
}

#[test]
#[ignore = "requires isolated Wayland video/audio runtime; scripts/test-ui.sh --wayland"]
fn viewer_file_frames_keep_changing_after_clock_advances() {
    viewer_frames(false, false, false, Duration::ZERO, false);
}

#[test]
#[ignore = "requires isolated Wayland video/audio runtime; scripts/test-ui.sh --wayland"]
fn viewer_rotated_stream_frames_keep_changing_after_clock_advances() {
    viewer_frames(true, true, false, Duration::ZERO, false);
}

#[test]
#[ignore = "requires isolated Wayland video/audio runtime; scripts/test-ui.sh --wayland"]
fn software_viewer_stream_frames_keep_changing_after_clock_advances() {
    viewer_frames(true, false, true, Duration::ZERO, false);
}

#[test]
#[ignore = "requires isolated Wayland video/audio runtime; scripts/test-ui.sh --wayland"]
fn software_viewer_file_frames_keep_changing_after_clock_advances() {
    viewer_frames(false, false, true, Duration::ZERO, false);
}

#[test]
#[ignore = "requires isolated Wayland video/audio runtime; scripts/test-ui.sh --wayland"]
fn viewer_stream_first_play_frames_survive_bursty_fragment_latency() {
    viewer_frames(true, false, false, Duration::from_millis(100), true);
}

#[test]
#[ignore = "requires isolated Wayland video/audio runtime; scripts/test-ui.sh --wayland"]
fn viewer_file_first_play_frames_are_smooth() {
    viewer_frames(false, false, false, Duration::ZERO, true);
}
