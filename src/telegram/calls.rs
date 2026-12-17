mod native;
mod sound;
use super::*;
use crate::model::{CallAction, CallAudio, CallDevice, CallPhase, CallSettings, CallView};
use enums::{PhoneCall as Call, PhoneCallDiscardReason as Reason};
use grammers_client::tl::functions::{messages, phone};
use native::{Engine, Event};
use tokio::time::{Instant as Time, timeout};

#[derive(Default)]
pub(super) struct Hub {
    inner: StdMutex<Slot>,
}
#[derive(Default)]
struct Slot {
    view: CallView,
    tx: Option<mpsc::Sender<Input>>,
    cancel: Option<watch::Sender<bool>>,
}
enum Input {
    Action(CallAction),
    Update(Box<Call>),
    Signal(i64, Vec<u8>),
    Failed,
}
fn reference(id: i64, access_hash: i64) -> enums::InputPhoneCall {
    types::InputPhoneCall { id, access_hash }.into()
}
fn fresh(date: i32) -> bool {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    (-30..60).contains(&(now - i64::from(date)))
}

impl Telegram {
    pub fn call_view(&self) -> CallView {
        self.calls.inner.lock().unwrap().view.clone()
    }
    pub fn call_action(&self, serial: u64, action: CallAction) {
        let mut slot = self.calls.inner.lock().unwrap();
        if slot.view.serial != serial {
            return;
        }
        if matches!(action, CallAction::End)
            && let Some(cancel) = &slot.cancel
        {
            cancel.send_replace(true);
        } else if let Some(tx) = &slot.tx {
            let _ = tx.try_send(Input::Action(action));
        } else if matches!(action, CallAction::End) {
            slot.view.phase = CallPhase::Idle
        }
    }
    pub fn dial(self: &Arc<Self>, user: i64, rt: &tokio::runtime::Handle) -> Result<()> {
        ensure!(user > 0, "Для звонка нужен личный чат");
        self.begin_call(user, None, rt)
    }
    pub(super) fn call_update(self: &Arc<Self>, update: &enums::Update, own: Option<PeerId>) {
        let event = match update {
            enums::Update::PhoneCall(u) => {
                if let Call::Requested(c) = &u.phone_call {
                    if !c.video
                        && fresh(c.date)
                        && c.g_a_hash.len() == 32
                        && own.and_then(|id| id.bare_id()) == Some(c.participant_id)
                        && c.admin_id != c.participant_id
                    {
                        let _ = self.begin_call(
                            c.admin_id,
                            Some(c.clone()),
                            &tokio::runtime::Handle::current(),
                        );
                    }
                    return;
                }
                Input::Update(Box::new(u.phone_call.clone()))
            }
            enums::Update::PhoneCallSignalingData(s)
                if !s.data.is_empty() && s.data.len() <= 65536 =>
            {
                Input::Signal(s.phone_call_id, s.data.clone())
            }
            _ => return,
        };
        if let Some(sender) = &self.calls.inner.lock().unwrap().tx {
            let _ = sender.try_send(event);
        }
    }
    fn begin_call(
        self: &Arc<Self>,
        user: i64,
        incoming: Option<types::PhoneCallRequested>,
        rt: &tokio::runtime::Handle,
    ) -> Result<()> {
        let mut slot = self.calls.inner.lock().unwrap();
        ensure!(slot.tx.is_none(), "Уже идёт звонок");
        let serial = slot.view.serial.wrapping_add(1);
        let view = CallView {
            serial,
            user,
            phase: if incoming.is_some() {
                CallPhase::Incoming
            } else {
                CallPhase::Dialing
            },
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel(128);
        let (cancel, stop) = watch::channel(false);
        let tg = self.clone();
        let runtime = rt.clone();
        let state = view.clone();
        let events = tx.clone();
        std::thread::Builder::new()
            .name("tgrust-call".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    runtime.block_on(async {
                        let mut session = Session::new(&tg, state, events, rx);
                        let result = session.run(incoming, stop).await;
                        let saved = session.close(result.is_err()).await;
                        saved?;
                        result
                    })
                }));
                let note = match result {
                    Ok(Ok(text)) => text,
                    Ok(Err(e)) => format!("{e}"),
                    Err(_) => "Ошибка голосового вызова".into(),
                };
                let mut slot = tg.calls.inner.lock().unwrap();
                slot.tx = None;
                slot.cancel = None;
                slot.view = CallView {
                    serial,
                    user,
                    phase: CallPhase::Ended,
                    note,
                    ..Default::default()
                };
            })?;
        slot.view = view;
        slot.tx = Some(tx);
        slot.cancel = Some(cancel);
        Ok(())
    }
}

struct Session<'a> {
    tg: &'a Telegram,
    view: CallView,
    tx: mpsc::Sender<Input>,
    rx: mpsc::Receiver<Input>,
    peer: Option<(i64, i64)>,
    engine: Option<Engine>,
    sound: Option<sound::Sound>,
    started: Option<Time>,
    prime: num_bigint::BigUint,
    sending: Option<mpsc::Sender<Vec<u8>>>,
    deadline: Time,
}
impl<'a> Session<'a> {
    fn new(
        tg: &'a Telegram,
        view: CallView,
        tx: mpsc::Sender<Input>,
        rx: mpsc::Receiver<Input>,
    ) -> Self {
        Self {
            tg,
            view,
            tx,
            rx,
            peer: None,
            engine: None,
            sound: None,
            started: None,
            prime: Default::default(),
            sending: None,
            deadline: Time::now() + Duration::from_secs(55),
        }
    }
    fn publish(&self) {
        self.tg.calls.inner.lock().unwrap().view = self.view.clone()
    }
    fn phase(&mut self, phase: CallPhase) {
        self.view.phase = phase;
        self.publish();
    }
    fn reference(&self) -> Result<enums::InputPhoneCall> {
        let (id, hash) = self.peer.context("Нет активного вызова")?;
        Ok(reference(id, hash))
    }
    async fn prepare(&mut self, hash: Option<&[u8]>, tx: mpsc::Sender<Event>) -> Result<Vec<u8>> {
        let enums::messages::DhConfig::Config(dh) = timeout(
            Duration::from_secs(15),
            self.tg.client.invoke(&messages::GetDhConfig {
                version: 0,
                random_length: 256,
            }),
        )
        .await
        .context("Нет ответа от Telegram")??
        else {
            bail!("Не получены параметры звонка")
        };
        ensure!(
            dh.random.len() == 256 && dh.p.len() == 256,
            "Неверные параметры звонка"
        );
        self.prime = num_bigint::BigUint::from_bytes_be(&dh.p);
        ensure!(
            grammers_crypto::check_dh_prime(&self.prime, dh.g).unwrap_or(false),
            "Проверка параметров звонка не пройдена"
        );
        let engine = Engine::new(self.view.user, tx)?;
        let data = engine.init(&dh, hash)?;
        self.engine = Some(engine);
        Ok(data)
    }
    fn exchange(&self, key: &[u8], fingerprint: i64) -> Result<(Vec<u8>, i64)> {
        ensure!(
            valid_public(key, &self.prime),
            "Недопустимый ключ собеседника"
        );
        self.engine
            .as_ref()
            .context("Звонок не принят")?
            .exchange(key, fingerprint)
    }
    fn connected(
        &mut self,
        c: &types::PhoneCall,
        own: i64,
        incoming: bool,
        fingerprint: Option<i64>,
    ) -> Result<()> {
        let pair = if incoming {
            (self.view.user, own)
        } else {
            (own, self.view.user)
        };
        ensure!(
            !c.video
                && self.peer == Some((c.id, c.access_hash))
                && (c.admin_id, c.participant_id) == pair,
            "Не совпадает адресат звонка"
        );
        if incoming {
            self.exchange(&c.g_a_or_b, c.key_fingerprint)?;
        } else {
            ensure!(
                fingerprint == Some(c.key_fingerprint),
                "Не совпадает отпечаток ключа"
            )
        }
        let engine = self.engine.as_ref().context("Звонок не принят")?;
        engine.connect(c)?;
        self.view.emojis = engine.emojis().unwrap_or_default();
        self.phase(CallPhase::Connecting);
        self.deadline = Time::now() + Duration::from_secs(30);
        let peer = self.reference()?;
        let client = self.tg.client.clone();
        let tx = self.tx.clone();
        let (send, mut receive) = mpsc::channel(64);
        self.sending = Some(send);
        tokio::spawn(async move {
            while let Some(data) = receive.recv().await {
                if !matches!(
                    client
                        .invoke(&phone::SendSignalingData {
                            peer: peer.clone(),
                            data
                        })
                        .await,
                    Ok(true)
                ) {
                    let _ = tx.send(Input::Failed).await;
                    break;
                }
            }
        });
        Ok(())
    }
    async fn run(
        &mut self,
        incoming: Option<types::PhoneCallRequested>,
        mut stop: watch::Receiver<bool>,
    ) -> Result<String> {
        let own = self
            .tg
            .self_id()
            .await?
            .and_then(|id| id.bare_id())
            .context("Аккаунт недоступен")?;
        ensure!(own != self.view.user, "Нельзя позвонить себе");
        let protocol = Engine::protocol()?;
        let (events, mut native) = mpsc::channel(192);
        if let Some(c) = incoming.as_ref() {
            self.peer = Some((c.id, c.access_hash));
            timeout(
                Duration::from_secs(15),
                self.tg.client.invoke(&phone::ReceivedCall {
                    peer: self.reference()?,
                }),
            )
            .await
            .context("Нет ответа от Telegram")??;
        } else {
            let user = self.tg.peer(self.view.user).await?;
            ensure!(
                user.id.kind() == PeerKind::User && user.id.bare_id() == Some(self.view.user),
                "Неверный собеседник"
            );
            let hash = self.prepare(None, events.clone()).await?;
            ensure!(hash.len() == 32, "Ошибка ключа вызова");
            if *stop.borrow() || Time::now() >= self.deadline {
                return Ok("Вызов отменён".into());
            }
            let enums::phone::PhoneCall::Call(result) = timeout(
                Duration::from_secs(15),
                self.tg.client.invoke(&phone::RequestCall {
                    video: false,
                    user_id: user.into(),
                    random_id: getrandom::u32()
                        .map_err(|_| anyhow::anyhow!("Не получен номер запроса"))?
                        as i32,
                    g_a_hash: hash,
                    protocol: protocol.clone(),
                }),
            )
            .await
            .context("Нет ответа от Telegram")??;
            let Call::Waiting(c) = result.phone_call else {
                bail!("Вызов недоступен")
            };
            ensure!(
                c.admin_id == own && c.participant_id == self.view.user,
                "Неверный собеседник"
            );
            self.peer = Some((c.id, c.access_hash));
        }
        enum Wake {
            Telegram(Input),
            Native(Event),
            Microphone,
        }
        let mut tick = tokio::time::interval(Duration::from_millis(10));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut pending = Vec::new();
        let mut fingerprint = None;
        loop {
            if *stop.borrow() {
                return Ok("Звонок завершён".into());
            }
            let id = self.peer.unwrap().0;
            let wake = tokio::select! {
                _=stop.changed()=>return Ok("Звонок завершён".into()),
                _=tokio::time::sleep_until(self.deadline),if self.started.is_none()=>return Ok("Нет ответа".into()),
                Some(event) = self.rx.recv() => Wake::Telegram(event),
                Some(event) = native.recv() => Wake::Native(event),
                _ = tick.tick(), if self.started.is_some() => Wake::Microphone,
            };
            match wake {
                Wake::Telegram(event) => match event {
                    Input::Action(CallAction::Answer) if self.view.phase == CallPhase::Incoming => {
                        self.phase(CallPhase::Connecting);
                        let c = incoming.as_ref().context("Нет входящего вызова")?;
                        let gb = self.prepare(Some(&c.g_a_hash), events.clone()).await?;
                        if *stop.borrow() {
                            return Ok("Вызов отменён".into());
                        }
                        let enums::phone::PhoneCall::Call(r) = timeout(
                            Duration::from_secs(15),
                            self.tg.client.invoke(&phone::AcceptCall {
                                peer: self.reference()?,
                                g_b: gb,
                                protocol: protocol.clone(),
                            }),
                        )
                        .await
                        .context("Нет ответа от Telegram")??;
                        self.deadline = Time::now() + Duration::from_secs(30);
                        match r.phone_call {
                            Call::Waiting(w) if w.id == id => {}
                            Call::Call(c) => self.connected(&c, own, true, None)?,
                            _ => bail!("Вызов завершён другим устройством"),
                        }
                    }
                    Input::Action(action) => self.control(action),
                    Input::Signal(call, data) if call == id => {
                        if self.sending.is_some() {
                            self.engine.as_ref().unwrap().receive(&data)?;
                        } else if pending.len() < 64 {
                            pending.push(data);
                        }
                    }
                    Input::Signal(..) => {}
                    Input::Failed => bail!("Ошибка передачи данных звонка"),
                    Input::Update(call) => match *call {
                        Call::Discarded(c) if c.id == id => {
                            self.peer = None;
                            return Ok(match c.reason {
                                Some(Reason::Busy) => "Занято",
                                Some(Reason::Missed) => "Нет ответа",
                                _ => "Звонок завершён",
                            }
                            .into());
                        }
                        Call::Waiting(c)
                            if c.id == id
                                && c.receive_date.is_some()
                                && self.view.phase == CallPhase::Dialing =>
                        {
                            self.phase(CallPhase::Ringing)
                        }
                        Call::Accepted(c)
                            if incoming.is_none()
                                && self.peer == Some((c.id, c.access_hash))
                                && fingerprint.is_none() =>
                        {
                            ensure!(
                                c.participant_id == self.view.user && c.admin_id == own && !c.video,
                                "Неверный собеседник"
                            );
                            let (ga, fp) = self.exchange(&c.g_b, 0)?;
                            fingerprint = Some(fp);
                            let enums::phone::PhoneCall::Call(r) = timeout(
                                Duration::from_secs(15),
                                self.tg.client.invoke(&phone::ConfirmCall {
                                    peer: self.reference()?,
                                    g_a: ga,
                                    key_fingerprint: fp,
                                    protocol: protocol.clone(),
                                }),
                            )
                            .await
                            .context("Нет ответа от Telegram")??;
                            let Call::Call(c) = r.phone_call else {
                                bail!("Звонок не подтверждён")
                            };
                            self.connected(&c, own, false, fingerprint)?;
                        }
                        Call::Call(c) if c.id == id && self.view.phase == CallPhase::Incoming => {
                            self.peer = None;
                            return Ok("Звонок принят на другом устройстве".into());
                        }
                        Call::Call(c)
                            if c.id == id
                                && self.sending.is_none()
                                && self.view.phase == CallPhase::Connecting =>
                        {
                            self.connected(&c, own, incoming.is_some(), fingerprint)?
                        }
                        _ => {}
                    },
                },
                Wake::Native(event) => match event {
                    Event::Signal(data) => self
                        .sending
                        .as_ref()
                        .context("Нет канала связи")?
                        .try_send(data)
                        .map_err(|_| anyhow::anyhow!("Канал звонка недоступен"))?,
                    Event::State(1) if self.started.is_none() => {
                        ensure!(self.sending.is_some(), "Звонок не подтверждён");
                        if *stop.borrow() {
                            return Ok("Звонок завершён".into());
                        }
                        let sound = sound::Sound::open(false)?;
                        self.view.audio = Some(sound.snapshot());
                        self.view.note.clone_from(&sound.note);
                        self.sound = Some(sound);
                        self.started = Some(Time::now());
                        self.phase(CallPhase::Active);
                    }
                    Event::State(2..=4) => bail!("Связь прервана"),
                    Event::Audio(frame) => {
                        if let Some(s) = &mut self.sound {
                            s.incoming(frame)?
                        }
                    }
                    _ => {}
                },
                Wake::Microphone => {
                    if let Some(sound) = &self.sound
                        && self.view.audio.as_ref().is_some_and(|a| sound.changed(a))
                    {
                        self.view.audio = Some(sound.snapshot());
                        self.view.note.clone_from(&sound.note);
                        self.publish();
                    }
                    if self.sound.as_mut().unwrap().flush(false).is_err() {
                        self.view.note = "Настройки звука не сохранены".into();
                        self.publish();
                    }
                    let engine = self.engine.as_ref().unwrap();
                    if self
                        .sound
                        .as_mut()
                        .unwrap()
                        .poll(self.view.muted, |frame| engine.audio(frame))?
                    {
                        self.view.recording = false;
                        self.view.note = "Ошибка записи на диск".into();
                        self.publish();
                    }
                }
            }
            if self.sending.is_some() {
                for data in pending.drain(..) {
                    self.engine.as_ref().unwrap().receive(&data)?
                }
            }
        }
    }
    fn control(&mut self, action: CallAction) {
        let Some(sound) = &mut self.sound else { return };
        match action {
            CallAction::Levels {
                speaker,
                microphone,
            } => {
                sound.levels(speaker, microphone);
                return;
            }
            CallAction::SelectDevice { input, id } => {
                self.view.note = if sound.select(input, id).is_err() {
                    "Не удалось переключить устройство".into()
                } else {
                    String::new()
                };
                self.view.audio = Some(sound.snapshot());
            }
            CallAction::RefreshDevices => {
                sound.refresh();
                self.view.audio = Some(sound.snapshot());
            }
            CallAction::Mute(on) => self.view.muted = on,
            CallAction::Record(path) if sound.recording.is_none() => {
                match sound::Recording::new(&path) {
                    Ok(writer) => {
                        sound.recording = Some(writer);
                        self.view.recording = true;
                        self.view.note.clear();
                    }
                    Err(e) => self.view.note = e.to_string(),
                }
            }
            CallAction::StopRecording => {
                self.view.recording = false;
                self.view.note = if sound.finish().is_ok() {
                    "Запись сохранена"
                } else {
                    "Ошибка сохранения записи"
                }
                .into();
            }
            _ => return,
        }
        self.publish();
    }
    async fn close(&mut self, failed: bool) -> Result<()> {
        let prefs = self.sound.as_mut().map(|s| s.flush(true)).transpose();
        let result = self.sound.take().map(|mut s| s.finish()).transpose();
        self.engine.take();
        self.sending.take();
        if self.peer.is_some() {
            let reason = if failed {
                Reason::Disconnect
            } else if self.view.phase == CallPhase::Incoming {
                Reason::Busy
            } else if self.started.is_none() {
                Reason::Missed
            } else {
                Reason::Hangup
            };
            let _ = timeout(
                Duration::from_secs(4),
                self.tg.client.invoke(&phone::DiscardCall {
                    video: false,
                    peer: self.reference()?,
                    duration: self.started.map_or(0, |t| t.elapsed().as_secs() as i32),
                    reason,
                    connection_id: 0,
                }),
            )
            .await;
        }
        result.context("Запись звонка не сохранена")?;
        prefs.context("Настройки звука не сохранены")?;
        Ok(())
    }
}

fn valid_public(bytes: &[u8], prime: &num_bigint::BigUint) -> bool {
    if bytes.len() > 256 || prime.bits() != 2048 {
        return false;
    }
    let n = num_bigint::BigUint::from_bytes_be(bytes);
    let min = num_bigint::BigUint::from(1u8) << 1984usize;
    n > min && n < prime - &min
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recording_stereo_and_no_clobber() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Тест.wav");
        let mut w = sound::Recording::new(&path).unwrap();
        let other = sound::Recording::new(&path).unwrap();
        w.frame(&[1; 960], &[2; 960]).unwrap();
        assert!(!path.exists());
        w.finish().unwrap();
        assert!(other.finish().is_err());
        assert!(sound::Recording::new(&path).is_err());
        let data = std::fs::read(path).unwrap();
        assert_eq!(&data[..4], b"RIFF");
        assert_eq!(&data[44..48], &[1, 1, 2, 2]);
        assert_eq!(data.len(), 1964);
    }
    #[cfg(windows)]
    #[test]
    #[ignore = "requires staged NTgCalls DLL and GStreamer"]
    fn native_voice_exchange() -> Result<()> {
        Engine::protocol()?;
        let p=num_bigint::BigUint::parse_bytes(b"FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74020BBEA63B139B22514A08798E3404DDEF9519B3CD3A431B302B0A6DF25F14374FE1356D6D51C245E485B576625E7EC6F44C42E9A637ED6B0BFF5CB6F406B7EDEE386BFB5A899FA5AE9F24117C4B1FE649286651ECE45B3DC2007CB8A163BF0598DA48361C55D39A69163FA8FD24CF5F83655D23DCA3AD961C62F356208552BB9ED529077096966D670C354E4ABC9804F1746C08CA18217C32905E462E36CE3BE39E772C180E86039B2783A2EC07A28FB5C55DF06F4C52C9DE2BCBF6955817183995497CEA956AE515D2261898FA051015728E5A8AACAA68FFFFFFFFFFFFFFFF",16).unwrap();
        assert!(!valid_public(&[1], &p));
        assert!(!valid_public(&p.to_bytes_be(), &p));
        let mut dh = types::messages::DhConfig {
            g: 2,
            version: 1,
            p: p.to_bytes_be(),
            random: vec![7; 256],
        };
        let (x, _rx) = mpsc::channel(32);
        let (y, _ry) = mpsc::channel(32);
        let a = Engine::new(2, x)?;
        let b = Engine::new(1, y)?;
        let hash = a.init(&dh, None)?;
        assert_eq!(hash.len(), 32);
        dh.random.fill(19);
        let gb = b.init(&dh, Some(&hash))?;
        assert!(valid_public(&gb, &p));
        let (ga, fp) = a.exchange(&gb, 0)?;
        assert!(valid_public(&ga, &p));
        let (_, fp2) = b.exchange(&ga, fp)?;
        assert_eq!(fp, fp2);
        assert!(!a.emojis()?.is_empty());
        assert_eq!(a.emojis()?, b.emojis()?);
        // Exercise WebRTC initialization and the real C ABI with a loopback-only relay.
        let socket = std::net::UdpSocket::bind("127.0.0.1:0")?;
        let relay = types::PhoneConnectionWebrtc {
            turn: true,
            stun: false,
            id: 1,
            ip: "127.0.0.1".into(),
            ipv6: String::new(),
            port: i32::from(socket.local_addr()?.port()),
            username: "test".into(),
            password: "test".into(),
        };
        a.connect(&types::PhoneCall {
            p2p_allowed: false,
            video: false,
            conference_supported: false,
            id: 7,
            access_hash: 8,
            date: 0,
            admin_id: 1,
            participant_id: 2,
            g_a_or_b: gb,
            key_fingerprint: fp,
            protocol: Engine::protocol()?,
            connections: vec![relay.into()],
            start_date: 0,
            custom_parameters: None,
        })?;
        let mut s = sound::Sound::open(true)?;
        let mut count = 0;
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(10));
            s.incoming(vec![0; 960])?;
            s.poll(true, |frame| {
                assert_eq!(frame, &[0; 960]);
                a.audio(frame)?;
                count += 1;
                Ok(())
            })?;
        }
        assert!(count > 10);
        Ok(())
    }
}
