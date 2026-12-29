//! Wires everything together and runs the control thread.
use std::sync::atomic::Ordering::Relaxed;
use crate::audio::{self, AudioCfg, AudioInfo, Clock, Meters, Output};
use crate::control::{Action, Core, Input, Out};
use crate::engine::EngineMsg;
use crate::library::Job;
use crate::model::*;
use crate::preview::Preview;
use crate::{midi, net};
use crossbeam_channel::{select, unbounded, Receiver, Sender};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub enum Cmd { /** Instant doubles: onto this deck, from that one. */ Double(usize, usize), Ring(f64), /** Hot cues on a paused deck play only while held. */ Gate(bool), /** Memory cues can't be called while playing. */ MemLock(bool), /** Beats of the 4 BEAT button. */ AutoLoop(f32), Audio(AudioCfg), Load(usize, Job), /** The booth as you left it. */ Defaults(Box<Booth>) }

/// Settings of the decks and the mixer that outlast the program. Nothing that
/// could surprise the crowd: no faders, no EQ, and effects start switched off.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Booth { pub quant: [bool; DECKS], pub keylock: [bool; DECKS], pub range: [f64; DECKS], pub color: f32, /** Effect, channel, level, beats of each effect. */ pub fx: (f32, f32, f32, Vec<f32>), pub cue_mix: f32, pub phones: f32, pub master: f32 }
impl Default for Booth { fn default() -> Self { Self::of(&Core::new(1)) } }
impl Booth {
    fn of(c: &Core) -> Self { Self::read(&c.decks, &c.mix, &c.local) }
    pub fn read(d: &[DeckState; DECKS], m: &[Reg; MIX_COUNT], l: &Local) -> Self {
        Self { quant: d.map(|d| d.quantize), keylock: d.map(|d| d.keylock), range: d.map(|d| d.range), color: m[CFX].v, fx: (m[FX_TYPE].v, m[FX_CH].v, m[FX_LEVEL].v, m[FX_BEAT..].iter().map(|r| r.v).collect()), cue_mix: l.cue_mix, phones: l.phones, master: l.master }
    }
    /// Whatever the file says, only values the controls can have.
    pub fn sane(mut self) -> Self {
        for r in &mut self.range { if ![0.06, 0.10, 0.16, 1.0].iter().any(|x| (x - *r).abs() < 1e-9) { *r = 0.06; } }
        for v in [&mut self.color, &mut self.fx.0, &mut self.fx.1, &mut self.fx.2, &mut self.cue_mix, &mut self.phones, &mut self.master].into_iter().chain(&mut self.fx.3) { *v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.5 }; }
        let n = MIX_COUNT - FX_BEAT;
        if self.fx.3.len() != n { self.fx.3 = Self::default().fx.3; }
        self
    }
    fn apply(&self, c: &mut Core) {
        for d in 0..DECKS { (c.decks[d].quantize, c.decks[d].keylock, c.decks[d].range) = (self.quant[d], self.keylock[d], self.range[d]); }
        for (i, v) in [(CFX, self.color), (FX_TYPE, self.fx.0), (FX_CH, self.fx.1), (FX_LEVEL, self.fx.2)].into_iter().chain(self.fx.3.iter().enumerate().map(|(i, v)| (FX_BEAT + i, *v))) { if i < MIX_COUNT { c.mix[i].v = v; } }
        (c.local.cue_mix, c.local.phones, c.local.master) = (self.cue_mix, self.phones, self.master);
    }
}

/// What the screen shows. A copy, so drawing never holds up the sound.
#[derive(Clone)]
pub struct View {
    pub decks: [DeckState; DECKS], pub tracks: [Option<TrackRef>; DECKS], pub hot: [[Option<HotCue>; HOTS]; DECKS], pub memory: [Arc<Vec<Mem>>; DECKS],
    pub mix: [Reg; MIX_COUNT], pub local: Local, pub bpm: [Option<f64>; DECKS], pub me: u8, pub connected: bool,
    /// Positions of physical controls that have not caught their value yet.
    pub ghost: [Option<f32>; MIX_COUNT + DECKS], pub loading: [bool; DECKS],
    /// What the other DJ did lately.
    pub seen: crate::partner::Seen,
    pub miss: Option<crate::control::Miss>,
    /// The deck in front on the left and on the right.
    pub front: [usize; 2],
    /// Start of a loop whose end is still to come (IN pressed).
    pub loop_from: [Option<f64>; DECKS],
}

pub struct Node {
    pub input: Sender<Input>, pub cmd: Sender<Cmd>, pub net: tokio::sync::mpsc::UnboundedSender<net::Cmd>,
    pub view: Arc<Mutex<View>>, pub clock: Arc<Clock>, pub meters: Arc<Meters>, pub audio: Arc<Mutex<AudioInfo>>,
    /// May the router be asked to open a port? Counts from the next session on.
    pub upnp: Arc<std::sync::atomic::AtomicBool>,
    /// Your library, to recognise tracks the other DJ loads.
    pub own: Arc<Mutex<Vec<net::Own>>>,
    pub status: Arc<Mutex<net::Status>>, pub name: Arc<Mutex<String>>, pub midi: midi::MidiShared, pub screens: Arc<crate::screens::Link>, pub players: Arc<crate::players::Players>, pub second: audio::SecondInfo,
    /// Browse and load presses from the controller, and messages for the user.
    pub ui: Receiver<UiEvent>,
    pub preview: Preview,
    pub recorder: crate::record::Recorder,
}
pub enum UiEvent { Browse(i32), Zoom(i32), Enter, Back, View, Preview(bool), Load(usize), Layer(usize), Notice(String), /** A recording has ended: message and file. */ Recorded(String, std::path::PathBuf), /** A little surprise on a deck. */ Egg(usize, crate::eggs::Egg) }

/// An empty booth.
pub fn blank_view() -> View { view(&Core::new(1), 0.0, [false; DECKS]) }
fn view(c: &Core, now: f64, loading: [bool; DECKS]) -> View {
    View {
        decks: c.decks, tracks: c.tracks.clone(), hot: std::array::from_fn(|d| c.hot_of(d)), memory: std::array::from_fn(|d| c.mem_of(d)), mix: c.mix, local: c.local, bpm: std::array::from_fn(|d| c.bpm(d, now)),
        me: c.peer, connected: c.connected, loading, seen: c.seen.clone(), miss: c.miss, front: c.front, loop_from: std::array::from_fn(|d| c.loop_from(d)),
        ghost: std::array::from_fn(|i| c.ghost(if i < MIX_COUNT { Action::Mix(i) } else { Action::Tempo(i - MIX_COUNT) }).map(|v| v as f32)),
    }
}

impl Node {
    /// Gives the jog displays back to the unit.
    pub fn close(&self) {
        self.recorder.close();
        self.screens.want.store(false, std::sync::atomic::Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(150));
    }
    /// `rekordbox`: also use the assignments you changed there.
    pub fn start(cfg: AudioCfg, custom: Vec<midi::Bind>, turns: std::collections::HashMap<String, f64>, rekordbox: bool, use_midi: bool) -> Self {
        let clock = Arc::new(Clock::new());
        let (input, input_rx) = unbounded();
        let (cmd, cmd_rx) = unbounded();
        let (ui_tx, ui) = unbounded();
        let (ev_tx, ev_rx) = unbounded();
        let (net_tx, net_rx) = tokio::sync::mpsc::unbounded_channel();
        let (light_tx, light_rx) = unbounded();
        let sh = net::Shared { upnp: Arc::new(true.into()), own: Default::default(), files: Default::default(), status: Default::default(), name: Arc::new(Mutex::new("DJ".into())), clock: clock.clone() };
        let core = Core::new(1);
        let meters: Arc<Meters> = Default::default();
        let (say, say2) = (ui_tx.clone(), ui_tx.clone());
        let node = Node {
            recorder: crate::record::Recorder::start(meters.clone(), move |s, p| { let _ = say2.send(match p { Some(p) => UiEvent::Recorded(s, p), None => UiEvent::Notice(s) }); }),
            preview: Preview::start(meters.clone(), move |s| { let _ = say.send(UiEvent::Notice(s)); }),
            input: input.clone(), cmd, net: net_tx.clone(), view: Arc::new(Mutex::new(view(&core, 0.0, [false; DECKS]))), clock: clock.clone(), meters,
            audio: Default::default(), own: sh.own.clone(), upnp: sh.upnp.clone(), status: sh.status.clone(), name: sh.name.clone(), midi: Default::default(), screens: Default::default(), players: Default::default(), second: Default::default(), ui,
        };
        { let mut m = node.midi.lock(); m.custom = custom; m.rb_on = rekordbox; m.turns = turns; }
        net::start(sh.clone(), net_rx, ev_tx);
        if use_midi { crate::players::start(node.players.clone(), node.midi.clone(), input.clone()); midi::start(node.midi.clone(), input.clone(), light_rx, node.screens.clone()); crate::screens::start(node.screens.clone(), node.view.clone(), clock.clone()); }
        let mut b = Brain {
            preview: node.preview.clone(), recorder: node.recorder.clone(),
            core, clock: clock.clone(), files: sh.files, net: net_tx, ui: ui_tx, view: node.view.clone(), meters: node.meters.clone(), info: node.audio.clone(), input,
            cfg: cfg.clone(), engine: None, trash: None, output: None, target: None, second: node.second.clone(), lights: light_tx, loading: [0; DECKS], loads: Default::default(), stretch: crate::stretch::Stretch::start(clock.clone(), node.meters.clone()),
        };
        b.open_audio(cfg);
        let _ = std::thread::Builder::new().name("control".into()).spawn(move || b.run(input_rx, cmd_rx, ev_rx));
        node
    }
}

struct Brain {
    preview: Preview, recorder: crate::record::Recorder,
    cfg: AudioCfg,
    core: Core, clock: Arc<Clock>, files: Arc<Mutex<HashMap<u64, (std::path::PathBuf, TrackMeta)>>>, net: tokio::sync::mpsc::UnboundedSender<net::Cmd>,
    ui: Sender<UiEvent>, view: Arc<Mutex<View>>, meters: Arc<Meters>, info: Arc<Mutex<AudioInfo>>, input: Sender<Input>,
    engine: Option<rtrb::Producer<EngineMsg>>, trash: Option<rtrb::Consumer<TrackRef>>, output: Option<Output>,
    /// Where the session clock should be; approached gently while music plays.
    target: Option<f64>,
    second: audio::SecondInfo, lights: Sender<midi::Panel>, loading: [u32; DECKS], /** Counts what was put on each deck, so that a slow load does not replace something newer. */ loads: Arc<[std::sync::atomic::AtomicU32; DECKS]>, stretch: crate::stretch::Stretch,
}

impl Brain {
    fn open_audio(&mut self, cfg: AudioCfg) {
        self.cfg = cfg.clone();
        self.output = None; // closes the old device first
        let (tx, rx) = rtrb::RingBuffer::new(4096);
        let (ttx, trx) = rtrb::RingBuffer::new(64);
        self.engine = Some(tx);
        self.trash = Some(trx);
        self.output = Some(audio::start(cfg, rx, ttx, self.clock.clone(), self.meters.clone(), self.info.clone(), self.second.clone()));
        for m in self.stretch.connect() { self.to_engine(m); }
        if let Some(m) = self.preview.connect() { self.to_engine(m); }
        if let Some(m) = self.recorder.connect() { self.to_engine(m); }
        for d in 0..DECKS {
            self.to_engine(EngineMsg::Track(d, self.core.tracks[d].clone()));
            self.to_engine(EngineMsg::Deck(d, self.core.decks[d]));
        }
        for i in 0..MIX_COUNT { self.to_engine(EngineMsg::Mix(i, self.core.mix[i].v)); }
        self.to_engine(EngineMsg::Local(self.core.local));
    }
    fn to_engine(&mut self, m: EngineMsg) { self.stretch.tell(&m); if let Some(e) = &mut self.engine { let _ = e.push(m); } }

    fn flush(&mut self) {
        let outs: Vec<Out> = self.core.drain().collect();
        for o in outs {
            match o {
                Out::Engine(m) => self.to_engine(m),
                Out::Net(m) => { let _ = self.net.send(net::Cmd::Send(m)); }
                Out::NeedTrack(id) => { let _ = self.net.send(net::Cmd::Need(id)); }
                Out::Browse(n) => { let _ = self.ui.send(UiEvent::Browse(n)); }
                Out::Zoom(n) => { let _ = self.ui.send(UiEvent::Zoom(n)); }
                Out::Enter => { let _ = self.ui.send(UiEvent::Enter); }
                Out::Back => { let _ = self.ui.send(UiEvent::Back); }
                Out::Preview(skip) => { let _ = self.ui.send(UiEvent::Preview(skip)); }
                Out::View => { let _ = self.ui.send(UiEvent::View); }
                Out::LoadSelected(d) => { let _ = self.ui.send(UiEvent::Load(d)); }
                Out::Layer(d) => { let _ = self.ui.send(UiEvent::Layer(d)); }
                Out::Egg(d, e) => { let _ = self.ui.send(UiEvent::Egg(d, e)); }
                Out::Cues(t, hot, memory) => {
                    let path = self.files.lock().get(&t.id).map(|(p, _)| p.to_string_lossy().into_owned());
                    crate::cues::keep(&t, &path.unwrap_or_default(), &hot, &memory);
                }
                Out::Fixed(t) => {
                    // So that the other DJ gets it this way, should they still need the file.
                    let mut files = self.files.lock();
                    let path = files.get_mut(&t.id).map(|(p, m)| { (m.grid, m.base) = (t.meta.grid.clone(), t.meta.base.clone()); p.to_string_lossy().into_owned() });
                    crate::analysis::fix(t.id, &path.unwrap_or_default(), &t.meta.title, t.meta.base.as_ref().map(|_| crate::model::Slim::of(&t.meta.grid)));
                }
                Out::Notice(s) => { let _ = self.ui.send(UiEvent::Notice(s)); }
            }
        }
    }
    fn input(&mut self, i: Input) {
        if let Input::Loaded(d, _) | Input::LoadFailed(d) = &i { self.loading[*d] = self.loading[*d].saturating_sub(1); }
        self.core.input(i, self.clock.session());
        self.flush();
    }

    fn run(mut self, input: Receiver<Input>, cmd: Receiver<Cmd>, events: Receiver<net::Event>) {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Threading::*;
            windows_sys::Win32::Media::timeBeginPeriod(1);
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        }
        let mut last_tick = Instant::now();
        let mut last_view = Instant::now();
        let mut ended = [false; DECKS];
        loop {
            // A press wakes this thread at once; the timeout only paces the jog wheels.
            select! {
                recv(input) -> i => match i { Ok(i) => self.input(i), Err(_) => return },
                recv(events) -> e => if let Ok(e) = e { self.event(e) },
                recv(cmd) -> c => match c { Ok(c) => self.command(c), Err(_) => return },
                default(Duration::from_millis(2)) => {}
            }
            let since = last_tick.elapsed();
            if since >= Duration::from_micros(1900) {
                last_tick = Instant::now();
                if std::mem::take(&mut self.info.lock().reopen) { self.open_audio(self.cfg.clone()); }
                self.core.lead = self.info.lock().block_s.clamp(0.0005, 0.02) + 0.0003;
                if let Some(t) = self.target {
                    // At most 0.2 ms per second: far below what anyone can hear.
                    let o = self.clock.offset();
                    let max = since.as_secs_f64().min(0.1) * 0.0002;
                    self.clock.set_offset(o + (t - o).clamp(-max, max));
                }
                let now = self.clock.session();
                self.core.tick(now);
                for d in 0..DECKS {
                    // Stop at the end of the track. Only its author does this, so it happens once.
                    let s = self.core.decks[d];
                    let over = s.playing && s.peer == self.core.peer && self.core.tracks[d].as_ref().map_or(false, |t| s.pos_at(now) > t.len_s() + 0.5);
                    if over && !ended[d] { self.core.input(Input::Act(Action::Play(d), 1.0), now); }
                    ended[d] = over;
                }
                self.flush();
                if let Some(t) = &mut self.trash { while t.pop().is_ok() {} }
            }
            if last_view.elapsed() >= Duration::from_millis(8) {
                last_view = Instant::now();
                let now = self.clock.session();
                *self.view.lock() = view(&self.core, now, std::array::from_fn(|d| self.loading[d] > 0));
                let mut l = midi::Panel::default();
                let blink = (now * 2.0).rem_euclid(1.0) < 0.5;
                let (color, kind) = (pick(self.core.mix[CFX].v, 8.0), pick(self.core.mix[FX_TYPE].v, 16.0).min(crate::fx::NAMES.len() - 1));
                for i in 0..6 { l.lamps.push((Action::ColorFx(i), (color == i as usize).into())); }
                l.lamps.push((Action::MasterCue, self.core.local.master_cue.into()));
                l.lamps.push((Action::FxOn, (self.core.mix[FX_ON].v > 0.5 && blink).into()));
                let ch = pick(self.core.mix[FX_CH].v, 8.0);
                let bpm = self.core.bpm(if ch < DECKS { ch } else { self.core.leader() }, now).unwrap_or(0.0);
                l.fx = (crate::fx::NAMES[kind].into(), crate::fx::beat_text(kind, pick(self.core.mix[FX_BEAT + kind].v, 32.0)), (bpm * 10.0).round() / 10.0);
                for d in 0..DECKS {
                    let s = &self.core.decks[d];
                    let (on, looping, leads) = (self.core.tracks[d].is_some(), s.looping.is_some(), self.core.leader() == d);
                    // As on the hardware: Play blinks when paused, Cue when a press would set a new cue point.
                    let at_cue = (s.pos_at(now) - s.cue).abs() < 0.002;
                    for (a, g) in [(Action::Play(d), on && (s.playing || blink)), (Action::Cue(d), on && (s.playing || at_cue || blink)), (Action::Sync(d), s.synced), (Action::Quantize(d), s.quantize), (Action::KeyLock(d), s.keylock), (Action::Leader(d), leads && on),
                        (Action::Pfl(d), self.core.local.pfl[d]), (Action::LoopIn(d), on), (Action::LoopOut(d), on), (Action::LoopToggle(d), looping)] { l.lamps.push((a, g.into())); }
                    let grid = self.core.tracks[d].as_ref().map(|t| &t.meta.grid).filter(|g| !g.is_empty());
                    l.pads[d] = midi::PadState { on, hot: self.core.hot_of(d).map(|h| h.map(|h| h.rgb)), looping: s.looping.zip(grid).map(|((a, b), g)| (g.beat_at(b) - g.beat_at(a)) as f32), key: s.key };
                    if let Some(t) = &self.core.tracks[d] {
                        let p = s.pos_at(now);
                        let deg = |x: f64| ((x / 1.8).rem_euclid(1.0) * 360.0) as u16 % 360;
                        let level = f32::from_bits(self.meters.level[d].load(std::sync::atomic::Ordering::Relaxed));
                        l.screens[d] = midi::Screen {
                            loaded: true, needle: deg(p), cue: deg(s.cue), bpm: (self.core.bpm(d, now).unwrap_or(0.0) * 10.0).round().clamp(0.0, 9999.0) as u16,
                            left: ((t.len_s() - p) / s.tempo.max(0.05)).clamp(0.0, 5999.0) as u16, speed: ((s.tempo * 1000.0).round().clamp(0.0, 2000.0)) as u16,
                            key: midi::key_number(&t.meta.key), sync: s.synced, master: leads, level: (level.min(1.0).sqrt() * 127.0) as u8,
                        };
                    }
                }
                if self.lights.len() < 4 { let _ = self.lights.send(l); }
            }
        }
    }

    fn event(&mut self, e: net::Event) {
        match e {
            net::Event::Connected { host, offset } => {
                crate::log::note(if host { "Session: connected as host" } else { "Session: connected" });
                if !host { self.clock.set_offset(offset); self.target = Some(offset); } else { self.target = None; }
                self.input(Input::Connected { host });
            }
            net::Event::Offset(o) => {
                if (o - self.clock.offset()).abs() > 0.25 { self.clock.set_offset(o); }
                self.target = Some(o);
            }
            net::Event::Msg(m) => self.input(Input::Remote(m)),
            net::Event::Track(t) => self.input(Input::Arrived(t)),
            net::Event::Disconnected(s) => {
                crate::log::note(format!("Session ended: {s}"));
                self.target = None;
                self.input(Input::Disconnected);
                if !s.is_empty() { let _ = self.ui.send(UiEvent::Notice(s)); }
            }
            net::Event::Notice(s) => { let _ = self.ui.send(UiEvent::Notice(s)); }
        }
    }

    fn command(&mut self, c: Cmd) {
        match c {
            Cmd::Audio(cfg) => self.open_audio(cfg),
            Cmd::Gate(g) => self.core.gate = g,
            Cmd::AutoLoop(b) => self.core.auto_loop = if b.is_finite() { b.clamp(0.03, 512.0) } else { 4.0 },
            Cmd::MemLock(l) => self.core.mem_lock = l,
            Cmd::Ring(k) => self.core.ring = k.clamp(0.1, 5.0),
            Cmd::Defaults(b) => {
                b.apply(&mut self.core);
                for i in 0..MIX_COUNT { self.to_engine(EngineMsg::Mix(i, self.core.mix[i].v)); }
                self.to_engine(EngineMsg::Local(self.core.local));
            }
            Cmd::Double(d, from) => {
                self.loads[d].fetch_add(1, Relaxed);
                self.input(Input::Double(d, from));
            }
            Cmd::Load(d, job) => {
                self.loading[d] += 1;
                let (all, n) = (self.loads.clone(), self.loads[d].fetch_add(1, Relaxed) + 1);
                let (tx, ui, files) = (self.input.clone(), self.ui.clone(), self.files.clone());
                std::thread::spawn(move || {
                    let path = std::path::PathBuf::from(&job.row.path);
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.run())).unwrap_or_else(|_| Err(anyhow::anyhow!("This file could not be read")));
                    // Something else has been put on this deck meanwhile.
                    if all[d].load(Relaxed) != n { let _ = tx.send(Input::LoadFailed(d)); return; }
                    match r {
                        Ok(t) => {
                            files.lock().insert(t.id, (path, t.meta.clone()));
                            let _ = tx.send(Input::Loaded(d, Arc::new(t)));
                        }
                        Err(e) => { let _ = ui.send(UiEvent::Notice(format!("{e:#}"))); let _ = tx.send(Input::LoadFailed(d)); }
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_booth_comes_back_as_you_left_it() {
        let mut c = Core::new(1);
        c.input(Input::Act(Action::TempoRange(1), 1.0), 1.0);
        c.input(Input::Act(Action::ColorFx(2), 1.0), 1.0);
        c.input(Input::Act(Action::FxNext(3), 1.0), 1.0);
        c.input(Input::Act(Action::FxBeat(1), 1.0), 1.0);
        c.input(Input::Act(Action::Master, 0.33), 1.0);
        c.input(Input::Act(Action::FxOn, 1.0), 2.0);
        c.input(Input::Act(Action::Mix(mix_id(0, Param::Fader)), 1.0), 2.0);
        let b = Booth::of(&c);
        assert!(b.range[1] != b.range[0]);
        let back: Booth = serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap();
        let back = back.sane();
        assert_eq!(back, b);
        let mut n = Core::new(1);
        back.apply(&mut n);
        assert_eq!(Booth::of(&n), b);
        assert!(n.mix[FX_ON].v == 0.0 && n.mix[mix_id(0, Param::Fader)].v == 0.0, "nothing starts by itself");
        // A damaged or older file never leaves controls in impossible places.
        let odd: Booth = serde_json::from_str(r#"{"range":[0.0,7.0,0.1,1.0],"master":9.0,"fx":[0.1,0.2,0.3,[1.0]]}"#).unwrap();
        let odd = odd.sane();
        assert_eq!((odd.range, odd.master, odd.fx.3.len()), ([0.06, 0.06, 0.1, 1.0], 1.0, MIX_COUNT - FX_BEAT));
    }
}
