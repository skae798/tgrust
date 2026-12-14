//! All blocking pipeline operations run on the audio worker, including shutdown.
use super::*;
use gstreamer::{self as gst, prelude::*};
use std::sync::{Arc, mpsc};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mix {
    pub volume: f64,
    pub bands: [f64; 3],
}
impl Default for Mix {
    fn default() -> Self {
        Self {
            volume: 1.,
            bands: [0.; 3],
        }
    }
}
#[derive(Default, Clone, Copy, PartialEq)]
pub struct Status {
    pub playing: bool,
    pub ended: bool,
    pub position: i64,
    pub duration: i64,
    pub seekable: bool,
    pub equalizer: bool,
}
pub enum Command {
    Toggle,
    Seek(f64),
    Mix(Mix),
}
pub type Updates = watch::Sender<Result<Option<Status>, String>>;

struct Pipeline(gst::Pipeline);
impl Drop for Pipeline {
    fn drop(&mut self) {
        let _ = self.0.set_state(gst::State::Null);
    }
}

pub fn run(
    source: Arc<PlaybackSource>,
    runtime: tokio::runtime::Handle,
    muted: bool,
    initial: Mix,
    commands: mpsc::Receiver<Command>,
    updates: &Updates,
) -> anyhow::Result<()> {
    use gst::{ClockTime, State};
    gst::init()?;
    let equalizer = gst::ElementFactory::find("equalizer-3bands").is_some();
    let effect = if equalizer {
        "equalizer-3bands name=eq ! audioconvert !"
    } else {
        ""
    };
    let sink = if muted {
        "fakesink sync=true"
    } else {
        "autoaudiosink"
    };
    // Only fixed element strings are parsed. Media bytes come from our own GIO stream.
    let description = format!(
        "giostreamsrc name=input ! decodebin ! audioconvert ! audioresample ! {effect} volume name=gain ! {sink}"
    );
    let pipeline = Pipeline(
        gst::parse::launch(&description)?
            .downcast::<gst::Pipeline>()
            .map_err(|_| anyhow::anyhow!("Нет аудиоконвейера"))?,
    );
    let pipe = &pipeline.0;
    let input = pipe.by_name("input").unwrap();
    match crate::media_viewer::media_input(&source, &runtime)? {
        crate::media_viewer::MediaInput::Stream(stream) => input.set_property("stream", stream),
        #[cfg(unix)]
        crate::media_viewer::MediaInput::File(file) => {
            input.set_property("stream", file.read(gtk::gio::Cancellable::NONE)?)
        }
    }
    let gain = pipe.by_name("gain").unwrap();
    let eq = pipe.by_name("eq");
    let apply = |mix: Mix| {
        gain.set_property("volume", mix.volume);
        if let Some(eq) = &eq {
            for (i, value) in mix.bands.iter().enumerate() {
                eq.set_property(&format!("band{i}"), *value);
            }
        }
    };
    apply(initial);
    let bus = pipe.bus().unwrap();
    let mut status = Status {
        playing: true,
        equalizer,
        ..Default::default()
    };
    let mut prepared = false;
    // A stop may arrive while a slow plugin is loading.
    if updates.is_closed() {
        return Ok(());
    }
    pipe.set_state(State::Playing)?;
    while !updates.is_closed() {
        for msg in bus.iter() {
            match msg.view() {
                gst::MessageView::Error(e) => return Err(e.error().into()),
                gst::MessageView::Eos(..) => {
                    status.ended = true;
                    status.playing = false;
                }
                gst::MessageView::AsyncDone(..) | gst::MessageView::DurationChanged(..) => {
                    let mut query = gst::query::Seeking::new(gst::Format::Time);
                    status.seekable = pipe.query(&mut query) && query.result().0;
                }
                _ => (),
            }
        }
        if !prepared {
            prepared = matches!(pipe.current_state(), State::Playing | State::Paused);
        }
        if prepared {
            if let Some(d) = pipe.query_duration::<ClockTime>() {
                status.duration = d.useconds() as i64;
            }
            if let Some(p) = pipe.query_position::<ClockTime>() {
                status.position = p.useconds() as i64;
            }
            if updates.borrow().as_ref().ok() != Some(&Some(status)) {
                let _ = updates.send_replace(Ok(Some(status)));
            }
        }
        match commands.recv_timeout(std::time::Duration::from_millis(75)) {
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Ok(Command::Mix(mix)) => apply(mix),
            Ok(Command::Toggle) => {
                if status.ended {
                    pipe.seek_simple(gst::SeekFlags::FLUSH, ClockTime::ZERO)?;
                    status.ended = false;
                }
                status.playing = !status.playing;
                pipe.set_state(if status.playing {
                    State::Playing
                } else {
                    State::Paused
                })?;
            }
            Ok(Command::Seek(f)) if status.seekable && status.duration > 0 => {
                pipe.seek_simple(
                    gst::SeekFlags::FLUSH,
                    ClockTime::from_useconds((f * status.duration as f64) as u64),
                )?;
                if status.ended {
                    pipe.set_state(State::Paused)?;
                    status.ended = false;
                }
            }
            _ => (),
        }
    }
    Ok(())
}
