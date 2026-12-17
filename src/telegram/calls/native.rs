//! C ABI of NTgCalls 3.0.7 (schema/ntgcalls.ntl). The library stays loaded
//! for the process lifetime. Native handles never leave the call thread.
use super::*;
use libloading::Library;
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::{LazyLock, OnceLock};

type Handle = *mut c_void;
type Text = *const c_char;
#[repr(C)]
#[derive(Default)]
struct Protocol {
    min: i32,
    max: i32,
    p2p: bool,
    relay: bool,
    versions: *const Text,
    len: usize,
}
#[repr(C)]
struct Config {
    g: i32,
    p: *const u8,
    n: usize,
    random: *const u8,
    len: usize,
}
#[repr(C)]
#[derive(Default)]
struct Auth {
    fingerprint: i64,
    ga: *mut u8,
    len: usize,
}
#[repr(C)]
struct Audio {
    source: i32,
    rate: u32,
    channels: u8,
    input: Text,
    keep: bool,
}
#[repr(C)]
struct MediaDesc {
    mic: *const Audio,
    speaker: *const Audio,
    camera: Handle,
    screen: Handle,
}
#[repr(C)]
struct Server {
    id: u64,
    ip: Text,
    ipv6: Text,
    port: u16,
    user: Text,
    password: Text,
    turn: bool,
    stun: bool,
    tcp: bool,
    tag: *const u8,
    len: usize,
}
#[repr(C)]
struct Info {
    state: i32,
    kind: i32,
}
#[repr(C)]
#[derive(Default)]
struct Timing {
    timestamp: i64,
    rotation: i32,
    width: u16,
    height: u16,
}
#[repr(C)]
struct Frame {
    ssrc: i64,
    data: *const u8,
    len: usize,
    timing: Timing,
}
type StateCb = extern "C" fn(Handle, i64, Info, Handle);
type SignalCb = extern "C" fn(Handle, i64, *const u8, usize, Handle);
type AudioCb = extern "C" fn(Handle, i64, i32, i32, *const Frame, usize, Handle);

macro_rules! api {
    ($($name:ident($($arg:ty),*) -> $out:ty;)+) => {
        struct Api { _lib:Library,$($name:unsafe extern "C" fn($($arg),*)->$out,)+ }
        impl Api {
            fn load()->Result<Self>{
                let path=std::env::current_exe()?.with_file_name(if cfg!(windows){"ntgcalls.dll"}else{"libntgcalls.so"});
                // Load only from the application package, never the current directory.
                // Signatures and repr(C) layouts match the pinned C header.
                unsafe {
                    let lib=Library::new(path)?;
                    Ok(Self{$($name:*lib.get(concat!("ntg_",stringify!($name)).as_bytes())?,)+_lib:lib})
                }
            }
        }
    }
}
api! {
    instance_create()->Handle;
    instance_destroy(Handle)->();
    get_protocol(*mut Protocol)->i32;
    protocol_free(*mut Protocol)->();
    create_p2p_call(Handle,i64)->i32;
    init_exchange(Handle,i64,Config,*const u8,usize,*mut *mut u8,*mut usize)->i32;
    bytes_free(Handle)->();
    exchange_keys(Handle,i64,*const u8,usize,i64,*mut Auth)->i32;
    auth_params_free(*mut Auth)->();
    connect_p2p(Handle,i64,*const Server,usize,*const Text,usize,bool,Text)->i32;
    on_signaling_data_callback(Handle,SignalCb,Handle)->i32;
    on_connection_change_callback(Handle,StateCb,Handle)->i32;
    on_frames_callback(Handle,AudioCb,Handle)->i32;
    set_stream_sources(Handle,i64,i32,MediaDesc)->i32;
    send_external_frame(Handle,i64,i32,*const u8,usize,Timing)->i32;
    send_signaling_data(Handle,i64,*const u8,usize)->i32;
    get_emojis_fingerprint(Handle,i64,*mut *mut c_char)->i32;
    string_free(*mut c_char)->();
    stop(Handle,i64)->i32;
}

pub(super) enum Event {
    State(i32),
    Signal(Vec<u8>),
    Audio(Vec<u8>),
}
static ROUTES: LazyLock<StdMutex<HashMap<usize, mpsc::Sender<Event>>>> =
    LazyLock::new(Default::default);
fn dispatch(key: Handle, event: Event) {
    if let Ok(map) = ROUTES.lock()
        && let Some(tx) = map.get(&(key as usize))
    {
        let _ = tx.try_send(event);
    }
}
extern "C" fn state(_: Handle, _: i64, info: Info, key: Handle) {
    if info.kind == 0 {
        dispatch(key, Event::State(info.state))
    }
}
extern "C" fn signal(_: Handle, _: i64, data: *const u8, len: usize, key: Handle) {
    if !data.is_null() && (1..=65536).contains(&len) {
        // Callback memory belongs to NTgCalls and expires on return.
        dispatch(
            key,
            Event::Signal(unsafe { std::slice::from_raw_parts(data, len) }.to_vec()),
        );
    }
}
extern "C" fn frames(
    _: Handle,
    _: i64,
    mode: i32,
    device: i32,
    data: *const Frame,
    len: usize,
    key: Handle,
) {
    if mode == 1 && device == 0 && !data.is_null() && (1..=32).contains(&len) {
        for frame in unsafe { std::slice::from_raw_parts(data, len) } {
            if !frame.data.is_null() && frame.len == 960 {
                dispatch(
                    key,
                    Event::Audio(unsafe { std::slice::from_raw_parts(frame.data, 960) }.to_vec()),
                );
            }
        }
    }
}
fn check(code: i32) -> Result<()> {
    ensure!(code == 0, "Ошибка NTgCalls ({code})");
    Ok(())
}
fn api() -> Result<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| Api::load().ok())
        .as_ref()
        .context("Не найден модуль звонков NTgCalls 3.0.7")
}
pub(super) struct Engine {
    api: &'static Api,
    h: Handle,
    id: i64,
    key: usize,
}
impl Drop for Engine {
    fn drop(&mut self) {
        if let Ok(mut map) = ROUTES.lock() {
            map.remove(&self.key);
        }
        unsafe {
            (self.api.stop)(self.h, self.id);
            (self.api.instance_destroy)(self.h);
        }
    }
}
impl Engine {
    pub fn protocol() -> Result<enums::PhoneCallProtocol> {
        let a = api()?;
        let mut p = Protocol::default();
        unsafe {
            check((a.get_protocol)(&mut p))?;
            let mut versions = Vec::new();
            if !p.versions.is_null() && p.len < 100 {
                for v in std::slice::from_raw_parts(p.versions, p.len) {
                    versions.push(CStr::from_ptr(*v).to_string_lossy().into_owned());
                }
            }
            let result = types::PhoneCallProtocol {
                udp_p2p: false,
                udp_reflector: p.relay,
                min_layer: p.min,
                max_layer: p.max,
                library_versions: versions,
            };
            (a.protocol_free)(&mut p);
            ensure!(
                !result.library_versions.is_empty(),
                "Нет совместимого протокола звонков"
            );
            Ok(result.into())
        }
    }
    pub fn new(id: i64, tx: mpsc::Sender<Event>) -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let a = api()?;
        let key = NEXT.fetch_add(1, Ordering::Relaxed) as usize;
        unsafe {
            let h = (a.instance_create)();
            ensure!(!h.is_null(), "Не удалось запустить звонки");
            let engine = Self { api: a, h, id, key };
            ROUTES.lock().unwrap().insert(key, tx);
            check((a.on_connection_change_callback)(h, state, key as Handle))?;
            check((a.on_signaling_data_callback)(h, signal, key as Handle))?;
            check((a.on_frames_callback)(h, frames, key as Handle))?;
            check((a.create_p2p_call)(h, id))?;
            Ok(engine)
        }
    }
    pub fn init(&self, dh: &types::messages::DhConfig, hash: Option<&[u8]>) -> Result<Vec<u8>> {
        let c = Config {
            g: dh.g,
            p: dh.p.as_ptr(),
            n: dh.p.len(),
            random: dh.random.as_ptr(),
            len: dh.random.len(),
        };
        let mut out = null_mut();
        let mut len = 0;
        unsafe {
            check((self.api.init_exchange)(
                self.h,
                self.id,
                c,
                hash.map_or_else(null, |x| x.as_ptr()),
                hash.map_or(0, <[u8]>::len),
                &mut out,
                &mut len,
            ))?;
            ensure!(
                !out.is_null() && (1..=256).contains(&len),
                "Ошибка обмена ключами"
            );
            let bytes = std::slice::from_raw_parts(out, len).to_vec();
            (self.api.bytes_free)(out.cast());
            Ok(bytes)
        }
    }
    pub fn exchange(&self, remote: &[u8], fingerprint: i64) -> Result<(Vec<u8>, i64)> {
        let mut out = Auth::default();
        unsafe {
            check((self.api.exchange_keys)(
                self.h,
                self.id,
                remote.as_ptr(),
                remote.len(),
                fingerprint,
                &mut out,
            ))?;
            ensure!(
                !out.ga.is_null() && (1..=256).contains(&out.len),
                "Ошибка ключа звонка"
            );
            let result = (
                std::slice::from_raw_parts(out.ga, out.len).to_vec(),
                out.fingerprint,
            );
            (self.api.auth_params_free)(&mut out);
            Ok(result)
        }
    }
    pub fn emojis(&self) -> Result<String> {
        let mut value = null_mut();
        unsafe {
            check((self.api.get_emojis_fingerprint)(
                self.h, self.id, &mut value,
            ))?;
            ensure!(!value.is_null(), "Ошибка отпечатка звонка");
            let s = CStr::from_ptr(value).to_string_lossy().into_owned();
            (self.api.string_free)(value);
            Ok(s)
        }
    }
    fn external(&self) -> Result<()> {
        let mic = Audio {
            source: 6,
            rate: 48000,
            channels: 1,
            input: c"".as_ptr(),
            keep: false,
        };
        for mode in [0, 1] {
            let desc = MediaDesc {
                mic: &mic,
                speaker: null(),
                camera: null_mut(),
                screen: null_mut(),
            };
            check(unsafe { (self.api.set_stream_sources)(self.h, self.id, mode, desc) })?;
        }
        Ok(())
    }
    pub fn connect(&self, call: &types::PhoneCall) -> Result<()> {
        self.external()?;
        let enums::PhoneCallProtocol::Protocol(p) = &call.protocol;
        let versions = p
            .library_versions
            .iter()
            .map(|s| CString::new(s.as_str()))
            .collect::<Result<Vec<_>, _>>()?;
        let pointers = versions.iter().map(|v| v.as_ptr()).collect::<Vec<_>>();
        let mut strings = Vec::new();
        let mut text = |s: &str| -> Result<Text> {
            let value = CString::new(s)?;
            let ptr = value.as_ptr();
            strings.push(value);
            Ok(ptr)
        };
        let mut servers = Vec::new();
        for item in &call.connections {
            let mut server = Server {
                id: item.id() as u64,
                ip: text(&item.ip())?,
                ipv6: text(&item.ipv6())?,
                port: item.port().try_into()?,
                user: null(),
                password: null(),
                turn: false,
                stun: false,
                tcp: false,
                tag: null(),
                len: 0,
            };
            match item {
                enums::PhoneConnection::Connection(c) => {
                    ensure!(c.peer_tag.len() == 16, "Некорректный ретранслятор");
                    server.tcp = c.tcp;
                    server.tag = c.peer_tag.as_ptr();
                    server.len = c.peer_tag.len();
                }
                enums::PhoneConnection::Webrtc(c) => {
                    server.user = text(&c.username)?;
                    server.password = text(&c.password)?;
                    server.turn = c.turn;
                    server.stun = c.stun;
                }
            }
            servers.push(server);
        }
        let params = match &call.custom_parameters {
            Some(enums::DataJson::Json(j)) => text(&j.data)?,
            None => null(),
        };
        ensure!(
            !servers.is_empty() && !pointers.is_empty(),
            "Нет доступного ретранслятора"
        );
        check(unsafe {
            (self.api.connect_p2p)(
                self.h,
                self.id,
                servers.as_ptr(),
                servers.len(),
                pointers.as_ptr(),
                pointers.len(),
                false,
                params,
            )
        })
    }
    pub fn receive(&self, data: &[u8]) -> Result<()> {
        check(unsafe { (self.api.send_signaling_data)(self.h, self.id, data.as_ptr(), data.len()) })
    }
    pub fn audio(&self, data: &[u8]) -> Result<()> {
        ensure!(data.len() == 960, "Неверный размер аудиокадра");
        check(unsafe {
            (self.api.send_external_frame)(
                self.h,
                self.id,
                0,
                data.as_ptr(),
                data.len(),
                Timing::default(),
            )
        })
    }
}
