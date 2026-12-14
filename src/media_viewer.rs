use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;

use adw::prelude::*;
use anyhow::Result;
use gtk::glib;
use tokio::runtime::Handle;
use tokio::sync::watch;

use crate::model::{PlayableMedia, PlaybackProgress, PlaybackSource};

#[cfg(test)]
mod playback_tests;
#[cfg(windows)]
mod scaled;

type PlaybackFuture = Pin<Box<dyn Future<Output = Result<PlaybackSource>> + Send>>;

pub struct PlaybackContext {
    pub runtime: Handle,
    pub media: PlayableMedia,
    pub muted: bool,
    pub load: Box<dyn Fn(watch::Sender<PlaybackProgress>, bool) -> PlaybackFuture>,
}

impl PlaybackContext {
    pub(crate) fn request(
        &self,
        progress: watch::Sender<PlaybackProgress>,
        whole: bool,
    ) -> PlaybackFuture {
        #[cfg(not(windows))]
        {
            (self.load)(progress, whole)
        }
        #[cfg(windows)]
        {
            crate::media_backend::start();
            let request = (self.load)(progress.clone(), whole);
            Box::pin(async move {
                let source = request.await?;
                progress.send_replace(PlaybackProgress::default());
                crate::media_backend::ready().await?;
                Ok(source)
            })
        }
    }
}

struct Viewer {
    context: PlaybackContext,
    window: glib::WeakRef<adw::Window>,
    header: adw::HeaderBar,
    stack: gtk::Stack,
    visual: gtk::Stack,
    status: gtk::Label,
    progress: gtk::ProgressBar,
    error: gtk::Label,
    retry: gtk::Button,
    media: RefCell<Option<gtk::MediaFile>>,
    picture: gtk::Picture,
    video_frame: gtk::AspectFrame,
    geometry: Cell<Option<crate::poll_video::quicktime::PlaybackGeometry>>,
    controls: Rc<crate::playback_controls::PlaybackControls>,
    source: RefCell<Option<PlaybackSource>>,
    task: RefCell<Option<tokio::task::AbortHandle>>,
    screen: (i32, i32),
    closed: Cell<bool>,
}

pub type SaveAttachment = Box<dyn Fn(&adw::Window)>;

pub(crate) fn viewer_window(parent: &adw::ApplicationWindow, title: &str) -> adw::Window {
    let window = adw::Window::builder()
        .title(title)
        .modal(false)
        .resizable(false)
        .build();
    #[cfg(windows)]
    {
        window.add_css_class("tgrust-window");
        crate::windows_session::frame(&window);
    }
    window.add_css_class("media-viewer");
    window.set_display(&gtk::prelude::WidgetExt::display(parent));
    window.set_application(parent.application().as_ref());
    // Keep this a normal toplevel so the compositor can center it in the work area.
    let show_chat = gtk::gio::SimpleAction::new("show-chat", None);
    show_chat.connect_activate(glib::clone!(
        #[weak]
        parent,
        move |_, _| parent.present()
    ));
    let actions = gtk::gio::SimpleActionGroup::new();
    actions.add_action(&show_chat);
    window.insert_action_group("viewer", Some(&actions));
    window
}

pub fn open(
    parent: &adw::ApplicationWindow,
    context: PlaybackContext,
    save: Option<SaveAttachment>,
) -> adw::Window {
    open_with_header(parent, context, save, None, |_, _| {})
}
pub fn open_with_header(
    parent: &adw::ApplicationWindow,
    context: PlaybackContext,
    save: Option<SaveAttachment>,
    reuse: Option<adw::Window>,
    decorate: impl FnOnce(&adw::Window, &adw::HeaderBar),
) -> adw::Window {
    let screen = monitor_size(parent);
    let window = reuse.unwrap_or_else(|| viewer_window(parent, context.media.title()));
    window.set_title(Some(context.media.title()));
    let toolbar = adw::ToolbarView::new();
    let header = adw::HeaderBar::builder()
        .show_title(false)
        .decoration_layout(":close")
        .build();
    if let Some(save) = save {
        let button = action_button("document-save-symbolic", "Сохранить вложение");
        button.connect_clicked(glib::clone!(
            #[weak]
            window,
            move |_| save(&window)
        ));
        header.pack_start(&button);
    }
    toolbar.add_top_bar(&header);
    let content = gtk::Overlay::new();
    content.add_css_class("media-stage");
    let stack = gtk::Stack::new();
    stack.set_hhomogeneous(false);
    stack.set_vhomogeneous(false);
    content.add_overlay(&stack);
    content.set_clip_overlay(&stack, true);
    toolbar.set_content(Some(&content));
    let busy = gtk::Box::new(gtk::Orientation::Vertical, 12);
    busy.set_margin_start(18);
    busy.set_margin_end(18);
    busy.set_margin_top(18);
    busy.set_margin_bottom(18);
    let spinner = gtk::Spinner::new();
    spinner.set_size_request(28, 28);
    spinner.start();
    busy.append(&spinner);
    let status = gtk::Label::new(Some("Загрузка медиа…"));
    status.set_wrap(true);
    busy.append(&status);
    let progress = gtk::ProgressBar::new();
    busy.append(&progress);
    stack.add_named(&busy, Some("loading"));
    let failure = gtk::Box::new(gtk::Orientation::Vertical, 12);
    failure.set_margin_start(16);
    failure.set_margin_end(16);
    failure.set_margin_top(12);
    failure.set_margin_bottom(12);
    let error = gtk::Label::new(None);
    error.set_wrap(true);
    error.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    error.set_max_width_chars(36);
    failure.append(&error);
    let retry = gtk::Button::with_label("Повторить");
    retry.set_halign(gtk::Align::Center);
    failure.append(&retry);
    let failure_scroll = gtk::ScrolledWindow::builder()
        .child(&failure)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    stack.add_named(&failure_scroll, Some("error"));
    let picture = gtk::Picture::builder()
        .can_shrink(true)
        .content_fit(gtk::ContentFit::Contain)
        .build();
    picture.update_property(&[gtk::accessible::Property::Label("Воспроизведение видео")]);
    let visual = gtk::Stack::new();
    visual.set_hhomogeneous(false);
    visual.set_vhomogeneous(false);
    let video_frame = gtk::AspectFrame::builder()
        .child(&picture)
        .obey_child(true)
        .build();
    visual.add_named(&video_frame, Some("video"));
    let audio = gtk::Image::from_icon_name("audio-x-generic-symbolic");
    audio.set_pixel_size(56);
    audio.update_property(&[gtk::accessible::Property::Label("Воспроизведение аудио")]);
    visual.add_named(&audio, Some("audio"));
    stack.add_named(&visual, Some("player"));
    let controls = crate::playback_controls::PlaybackControls::new(context.muted);
    controls.set_margin_start(8);
    controls.set_margin_end(8);
    controls.set_visible(false);
    toolbar.add_bottom_bar(&controls.widget);
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&toolbar));
    window.set_content(Some(&toasts));
    decorate(&window, &header);
    let state = Rc::new(Viewer {
        context,
        window: window.downgrade(),
        header,
        stack,
        visual,
        status,
        progress,
        error,
        retry,
        media: RefCell::new(None),
        picture,
        video_frame,
        geometry: Cell::new(None),
        controls,
        source: RefCell::new(None),
        task: RefCell::new(None),
        screen,
        closed: Cell::new(false),
    });
    state.retry.connect_clicked(glib::clone!(
        #[weak]
        state,
        move |_| {
            let streaming = matches!(
                state.source.borrow().as_ref(),
                Some(PlaybackSource::Stream(..))
            );
            if streaming {
                state.source.take();
                state.load(true);
            } else if state.source.borrow().is_some() {
                state.start_playback();
            } else {
                state.load(false);
            }
        }
    ));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        state,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                if let Some(window) = state.window.upgrade() {
                    window.close();
                }
                return glib::Propagation::Stop;
            }
            let media = state.media.borrow().clone();
            if let Some(media) = media
                && media.is_prepared()
                && media.error().is_none()
            {
                if key == gtk::gdk::Key::space
                    && !state
                        .window
                        .upgrade()
                        .and_then(|window| gtk::prelude::RootExt::focus(&window))
                        .is_some_and(|widget| widget.is::<gtk::Button>())
                {
                    if media.is_playing() {
                        media.pause();
                    } else {
                        if media.is_ended() && media.is_seekable() {
                            media.seek(0);
                        }
                        media.play();
                    }
                    return glib::Propagation::Stop;
                }
                if (key == gtk::gdk::Key::Left || key == gtk::gdk::Key::Right)
                    && media.is_seekable()
                    && media.duration() > 0
                {
                    let step = if key == gtk::gdk::Key::Left {
                        -5_000_000
                    } else {
                        5_000_000
                    };
                    media.seek((media.timestamp().saturating_add(step)).clamp(0, media.duration()));
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        }
    ));
    toasts.add_controller(keys);
    if !window.is_realized() {
        constrain_to_workspace(&window, screen);
    }
    state.load(false);
    // The content owns this player. Replacing it in the same gallery window
    // must cancel the previous stream and remove its keyboard handlers.
    toasts.connect_unrealize(move |_| state.stop());
    window.present();
    window
}

impl Viewer {
    fn current(&self, media: &gtk::MediaFile) -> bool {
        !self.closed.get() && self.media.borrow().as_ref() == Some(media)
    }

    fn connect_media(self: &Rc<Self>, media: &gtk::MediaFile) {
        let state = self.clone();
        media.connect_prepared_notify(glib::clone!(
            #[weak]
            state,
            move |media| {
                if !state.current(media) || !media.is_prepared() || media.error().is_some() {
                    return;
                }
                state.visual.set_visible_child_name(if media.has_video() {
                    "video"
                } else {
                    "audio"
                });
                state.stack.set_visible_child_name("player");
                state.controls.set_media_stream(Some(media));
                state.controls.set_visible(true);
                state.resize();
                state.focus_controls();
            }
        ));
        media.connect_error_notify(glib::clone!(
            #[weak]
            state,
            move |media| {
                if state.current(media)
                    && let Some(error) = media.error()
                {
                    state.show_error(&format!("Не удалось воспроизвести медиа. {error}"));
                }
            }
        ));
        media.connect_invalidate_size(glib::clone!(
            #[weak]
            state,
            move |media| {
                if state.current(media) && media.is_prepared() && media.error().is_none() {
                    state.resize();
                }
            }
        ));
    }

    fn load(self: &Rc<Self>, whole: bool) {
        if self.closed.get() || self.task.borrow().is_some() {
            return;
        }
        self.controls.set_media_stream(None);
        if let Some(media) = self.media.take() {
            media.clear();
        }
        self.stack.set_visible_child_name("loading");
        self.controls.set_visible(false);
        self.status.set_text("Загрузка медиа…");
        self.progress.set_fraction(0.0);
        self.resize();
        let (progress, mut updates) = watch::channel(PlaybackProgress::default());
        self.geometry.set(None);
        let request = self.context.request(progress, whole);
        let task = self.context.runtime.spawn(async move {
            let source = request.await?;
            let geometry = if let PlaybackSource::File(file) = &source
                && matches!(file.media, PlayableMedia::Video { .. })
            {
                crate::poll_video::quicktime::inspect_playback(&file.file).await
            } else {
                None
            };
            Ok::<_, anyhow::Error>((source, geometry))
        });
        self.task.replace(Some(task.abort_handle()));
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            while updates.changed().await.is_ok() {
                let Some(state) = weak.upgrade() else {
                    break;
                };
                if state.closed.get() || state.task.borrow().is_none() {
                    break;
                }
                let progress = *updates.borrow_and_update();
                if progress.total > 0 {
                    state.progress.set_fraction(
                        (progress.received as f64 / progress.total as f64).clamp(0.0, 1.0),
                    );
                    state.status.set_text(&format!(
                        "Загрузка: {} / {}",
                        glib::format_size(progress.received),
                        glib::format_size(progress.total)
                    ));
                } else {
                    #[cfg(windows)]
                    state.status.set_text("Подготовка медиаплеера…");
                    state.progress.pulse();
                }
            }
        });
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = task
                .await
                .map_err(anyhow::Error::from)
                .and_then(|result| result);
            if let Some(state) = weak.upgrade()
                && !state.closed.get()
            {
                state.task.take();
                match result {
                    Ok((file, geometry)) => {
                        state.geometry.set(geometry);
                        state.source.replace(Some(file));
                        state.start_playback();
                    }
                    Err(error) => state.show_error(&format!("Не удалось загрузить медиа. {error}")),
                }
            }
        });
    }

    fn start_playback(self: &Rc<Self>) {
        if self.closed.get() {
            return;
        }
        let Some((file, kind, streaming)) = self.source.borrow().as_ref().map(|source| {
            (
                media_input(source, &self.context.runtime),
                source.media(),
                matches!(source, PlaybackSource::Stream(..)),
            )
        }) else {
            return;
        };
        let file = match file {
            Ok(file) => file,
            Err(error) => {
                self.show_error(&format!("Не удалось открыть медиа: {error}"));
                return;
            }
        };
        self.controls.set_media_stream(None);
        #[cfg(windows)]
        let media = scaled::create(
            kind,
            self.screen,
            self.picture.scale_factor(),
            self.context.muted,
        );
        #[cfg(not(windows))]
        let media = gtk::MediaFile::new();
        if let Some(previous) = self.media.replace(Some(media.clone())) {
            previous.pause();
            previous.clear();
        }
        self.picture.set_paintable(Some(&media));
        self.connect_media(&media);
        self.controls.set_visible(false);
        self.stack.set_visible_child_name("loading");
        self.status.set_text(if streaming {
            "Подключение к потоку…"
        } else {
            "Подготовка медиа…"
        });
        self.progress
            .set_fraction(if streaming { 0.0 } else { 1.0 });
        self.resize();
        if let Some(window) = self.window.upgrade() {
            window.set_title(Some(kind.title()));
        }
        file.bind(&media);
        self.controls.restore_volume(&media);
        media.play();
    }

    fn show_error(&self, error: &str) {
        self.controls.set_media_stream(None);
        if let Some(media) = self.media.borrow().as_ref() {
            media.pause();
        }
        self.error.set_text(error);
        self.retry.set_label(
            if matches!(
                self.source.borrow().as_ref(),
                Some(PlaybackSource::Stream(..))
            ) {
                "Загрузить целиком"
            } else {
                "Повторить"
            },
        );
        self.stack.set_visible_child_name("error");
        self.controls.set_visible(false);
        self.resize();
        self.retry.grab_focus();
    }

    fn resize(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let playing = self
            .stack
            .visible_child_name()
            .is_some_and(|name| name == "player");
        let media = self.media.borrow().clone();
        let video = media.filter(|media| playing && media.has_video());
        let waiting_for_video = cfg!(windows)
            && !playing
            && self.stack.visible_child_name().as_deref() == Some("loading")
            && matches!(self.context.media, PlayableMedia::Video { .. });
        let allow_upscale = cfg!(windows) && (video.is_some() || waiting_for_video);
        let dimensions = if let Some(media) = video {
            let width = media.intrinsic_width();
            let height = media.intrinsic_height();
            if width > 0 && height > 0 {
                let correction = self
                    .geometry
                    .get()
                    .and_then(|geometry| geometry.correction((width, height)));
                self.picture.set_content_fit(if correction.is_some() {
                    gtk::ContentFit::Fill
                } else {
                    gtk::ContentFit::Contain
                });
                self.video_frame.set_obey_child(correction.is_none());
                if let Some((width, height)) = correction {
                    self.video_frame.set_ratio(width as f32 / height as f32);
                    (width, height)
                } else {
                    (width, height)
                }
            } else {
                self.source
                    .borrow()
                    .as_ref()
                    .map_or(self.context.media, PlaybackSource::media)
                    .dimensions()
            }
        } else if playing {
            PlayableMedia::Audio.dimensions()
        } else if waiting_for_video {
            self.context.media.dimensions()
        } else {
            (360, 144)
        };
        let (header_width, _, _, _) = self.header.measure(gtk::Orientation::Horizontal, -1);
        let (header_height, _, _, _) = self.header.measure(gtk::Orientation::Vertical, -1);
        let (control_width, _, _, _) = self.controls.measure(gtk::Orientation::Horizontal, -1);
        let (control_height, _, _, _) = self.controls.measure(gtk::Orientation::Vertical, -1);
        let chrome = (
            header_width.max(control_width),
            header_height + control_height + 2,
        );
        let (width, height) = fit_viewport(
            dimensions,
            self.screen,
            chrome,
            frame_spacing(&window),
            allow_upscale,
        );
        let size = (width.max(chrome.0), height + chrome.1);
        if window.default_size() == size {
            return;
        }
        // Wayland positions a changed toplevel on map. Win32 applies the
        // requested size to the existing surface without raising the window.
        #[cfg(unix)]
        let remap = window.is_visible() && window.is_active();
        #[cfg(unix)]
        if remap {
            window.set_visible(false);
        }
        window.set_default_size(size.0, size.1);
        #[cfg(windows)]
        {
            window.set_size_request(size.0, size.1);
            if let Some(surface) = window.surface() {
                surface.request_layout();
            }
        }
        #[cfg(unix)]
        if remap {
            window.present();
            self.focus_controls();
        }
    }

    fn focus_controls(&self) {
        if !self.controls.is_visible() {
            return;
        }
        let focused = self
            .window
            .upgrade()
            .and_then(|window| gtk::prelude::RootExt::focus(&window));
        if !focused.is_some_and(|widget| widget.is_ancestor(&self.controls.widget)) {
            self.controls.child_focus(gtk::DirectionType::TabForward);
        }
    }

    fn stop(&self) {
        if self.closed.replace(true) {
            return;
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
        self.controls.set_media_stream(None);
        if let Some(PlaybackSource::Stream(_, stream)) = self.source.borrow().as_ref() {
            stream.cancel();
        }
        if let Some(media) = self.media.take() {
            media.pause();
            media.clear();
        }
        self.picture.set_paintable(None::<&gtk::gdk::Paintable>);
        self.source.take();
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        self.stop();
    }
}

pub enum MediaInput {
    #[cfg(unix)]
    File(gtk::gio::File),
    Stream(gtk::gio::InputStream),
}

impl MediaInput {
    pub fn bind(self, media: &gtk::MediaFile) {
        match self {
            #[cfg(unix)]
            Self::File(file) => media.set_file(Some(&file)),
            Self::Stream(stream) => media.set_input_stream(Some(&stream)),
        }
    }
}

pub fn media_input(source: &PlaybackSource, runtime: &Handle) -> std::io::Result<MediaInput> {
    Ok(match source {
        PlaybackSource::Stream(_, stream) => MediaInput::Stream(stream.input(runtime.clone())),
        #[cfg(unix)]
        PlaybackSource::File(file) => MediaInput::File(gtk::gio::File::for_path(file.path())),
        #[cfg(windows)]
        PlaybackSource::File(file) => MediaInput::Stream(crate::local_stream::open(&file.file)?),
    })
}

pub fn action_button(icon: &str, title: &str) -> gtk::Button {
    let button = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(title)
        .build();
    button.update_property(&[gtk::accessible::Property::Label(title)]);
    button
}

pub fn monitor_size(window: &impl IsA<gtk::Window>) -> (i32, i32) {
    let window = window.upcast_ref::<gtk::Window>();
    let display = gtk::prelude::WidgetExt::display(window);
    window
        .surface()
        .and_then(|surface| display.monitor_at_surface(&surface))
        .or_else(|| {
            display
                .monitors()
                .item(0)
                .and_downcast::<gtk::gdk::Monitor>()
        })
        .map_or((640, 480), |monitor| {
            let geometry = monitor.geometry();
            (geometry.width(), geometry.height())
        })
}

pub fn constrain_to_workspace(window: &adw::Window, screen: (i32, i32)) {
    use glib::translate::ToGlibPtr;
    use gtk::gdk::ffi;

    window.connect_realize(move |window| {
        let Some(surface) = window.surface().and_downcast::<gtk::gdk::Toplevel>() else {
            return;
        };
        surface.connect_local(
            "compute-size",
            true,
            glib::clone!(
                #[weak]
                window,
                #[upgrade_or]
                None,
                move |values| {
                    // gdk4 0.10's typed trampoline casts the inline struct to a Rust
                    // pointer wrapper. Keep the original pointer for this handler only.
                    // GDK passes a non-owning GdkToplevelSize valid until the handler returns.
                    let size = unsafe {
                        glib::gobject_ffi::g_value_get_pointer(values[1].to_glib_none().0)
                    }
                    .cast::<ffi::GdkToplevelSize>();
                    if size.is_null() {
                        return None;
                    }
                    let (mut work_width, mut work_height) = (0, 0);
                    unsafe {
                        ffi::gdk_toplevel_size_get_bounds(size, &mut work_width, &mut work_height)
                    };
                    let extent = |available: i32, monitor| {
                        if available > 0 {
                            available.min(monitor)
                        } else {
                            monitor
                        }
                    };
                    let bounds = (extent(work_width, screen.0), extent(work_height, screen.1));
                    let width = window.default_width();
                    let height = window.default_height();
                    if cfg!(windows) || width > bounds.0 || height > bounds.1 {
                        let (width, height) = if width > bounds.0 || height > bounds.1 {
                            fit_viewport((width, height), bounds, (1, 0), (0, 0), false)
                        } else {
                            (width.max(1), height.max(1))
                        };
                        unsafe {
                            ffi::gdk_toplevel_size_set_min_size(size, width, height);
                            ffi::gdk_toplevel_size_set_size(size, width, height);
                        }
                    }
                    None
                }
            ),
        );
    });
}

#[cfg(windows)]
pub fn frame_spacing(_: &adw::Window) -> (i32, i32) {
    // Win32 applies the requested size to the entire surface, including CSD.
    (0, 0)
}

#[cfg(unix)]
pub fn frame_spacing(window: &adw::Window) -> (i32, i32) {
    let Some(content) = window.content() else {
        return (0, 0);
    };
    let spacing = |orientation| {
        (window.measure(orientation, -1).0 - content.measure(orientation, -1).0).max(0)
    };
    (
        spacing(gtk::Orientation::Horizontal),
        spacing(gtk::Orientation::Vertical),
    )
}

pub(crate) const VIEWPORT_PERCENT: i32 = if cfg!(windows) { 30 } else { 25 };

pub fn fit_viewport(
    (width, height): (i32, i32),
    (screen_width, screen_height): (i32, i32),
    (chrome_width, chrome_height): (i32, i32),
    (frame_width, frame_height): (i32, i32),
    allow_upscale: bool,
) -> (i32, i32) {
    let (width, height) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let (screen_width, screen_height) = (
        f64::from(screen_width.max(1)),
        f64::from(screen_height.max(1)),
    );
    let (frame_width, frame_height) = (
        f64::from(frame_width.max(0)),
        f64::from(frame_height.max(0)),
    );
    let chrome_width = f64::from(chrome_width.max(1)) + frame_width;
    let chrome_height = f64::from(chrome_height.max(0)) + frame_height;
    let area = screen_width * screen_height * f64::from(VIEWPORT_PERCENT) / 100.0;
    // Solve (width * scale + frame_width) * (height * scale + chrome_height) <= area.
    let remaining = (area - frame_width * chrome_height).max(0.0);
    let linear = width * chrome_height + height * frame_width;
    let mut scale = (2.0 * remaining
        / (linear.hypot((4.0 * width * height * remaining).sqrt()) + linear))
        .min((area / chrome_width - chrome_height) / height)
        .min((screen_width - frame_width) / width)
        .min((screen_height - chrome_height) / height)
        .max(0.0);
    if !allow_upscale {
        scale = scale.min(1.0);
    }
    (
        (width * scale).floor().max(1.0) as i32,
        (height * scale).floor().max(1.0) as i32,
    )
}

#[cfg(test)]
mod tests {
    use super::{VIEWPORT_PERCENT, fit_viewport, viewer_window};
    use adw::prelude::*;

    #[test]
    #[ignore = "requires a graphical display"]
    fn attachment_viewer_is_a_normal_window_with_a_chat_action() {
        gtk::test_synced(|| {
            adw::init().unwrap();
            let parent = adw::ApplicationWindow::builder().build();
            let viewer = viewer_window(&parent, "Фото");
            assert_ne!(
                viewer.upcast_ref::<gtk::Window>(),
                parent.upcast_ref::<gtk::Window>()
            );
            assert!(viewer.has_css_class("background"));
            #[cfg(windows)]
            assert!(viewer.has_css_class("tgrust-window"));
            assert!(!viewer.is_modal());
            assert!(viewer.transient_for().is_none());
            assert!(
                gtk::prelude::WidgetExt::activate_action(&viewer, "viewer.show-chat", None).is_ok()
            );
            assert!(parent.is_visible());
            viewer.close();
            parent.close();
            crate::test_windows::close_plain_window(&viewer);
            crate::test_windows::close_application_window(&parent);
        });
    }

    #[test]
    fn frame_and_controls_fit_inside_the_screen_area_limit_for_video_audio_and_portraits() {
        for screen in [(1280, 800), (800, 1280), (640, 480)] {
            for dimensions in [(1920, 1080), (1080, 1920), (360, 96), (15, 1600), (1600, 9)] {
                for chrome in [(52, 46), (188, 82), (260, 110)] {
                    for frame in [(0, 0), (10, 10), (24, 24)] {
                        let fitted = fit_viewport(dimensions, screen, chrome, frame, true);
                        let outer = (
                            (fitted.0.max(chrome.0) + frame.0),
                            (fitted.1 + chrome.1 + frame.1),
                        );
                        assert!(
                            100 * outer.0 * outer.1 <= VIEWPORT_PERCENT * screen.0 * screen.1,
                            "{dimensions:?} {chrome:?} {frame:?} -> {outer:?}"
                        );
                        assert!(outer.0 <= screen.0 && outer.1 <= screen.1);
                        assert!(
                            (fitted.0 * dimensions.1 - fitted.1 * dimensions.0).abs()
                                <= dimensions.0.max(dimensions.1)
                        );
                    }
                }
            }
        }
        assert_eq!(
            fit_viewport((0, -1), (1280, 800), (188, 82), (10, 10), false),
            (1, 1)
        );
    }
    #[cfg(windows)]
    #[test]
    fn small_visual_media_uses_close_to_thirty_percent_of_the_screen() {
        let screen = (1920, 1080);
        let chrome = (250, 88);
        let frame = (16, 16);
        let (width, height) = fit_viewport((320, 180), screen, chrome, frame, true);
        let area = (width + frame.0) * (height + chrome.1 + frame.1);
        assert!(area * 100 >= 29 * screen.0 * screen.1);
        assert!(area * 100 <= 30 * screen.0 * screen.1);
        assert_eq!(
            fit_viewport((320, 180), screen, chrome, frame, false),
            (320, 180)
        );
    }
}
