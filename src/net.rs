//! The connection to the other DJ: encrypted, direct where the routers allow
//! it, through a relay otherwise (iroh/QUIC over UDP).
//!
//! Every deck and mixer change is sent twice. The datagram arrives fastest but
//! may be lost; the stream copy always arrives. Versions make the second one harmless.
use crate::audio::Clock;
use crate::control::Msg;
use crate::decode;
use crate::model::{Track, TrackMeta};
use anyhow::{anyhow, bail, Context, Result};
use iroh::endpoint::{presets, Connection, QuicTransportConfig, RecvStream, SendStream};
use iroh::{Endpoint, EndpointAddr};
use iroh_tickets::{endpoint::EndpointTicket, Ticket};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

/// Changes only when versions no longer understand each other (still the app's first name).
const ALPN: &[u8] = b"b2boss/10";
pub const MAX_FILE: u64 = 500 * 1024 * 1024;
const MAX_FRAME: usize = 2 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
enum Datagram { Ping(f64), Pong(f64, f64), M(Msg) }
#[derive(Serialize, Deserialize)]
enum Frame { Hello { name: String }, Ready, M(Msg), Need(u64), Gone(u64) }
#[derive(Serialize, Deserialize)]
struct FileHead { id: u64, size: u64, ext: String, meta: TrackMeta }

pub enum Cmd { Host, Join(String), Leave, Send(Msg), Need(u64) }
pub enum Event { Connected { host: bool, offset: f64 }, Msg(Msg), Track(Arc<Track>), Disconnected(String), Notice(String), Offset(f64) }

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase { #[default] Off, Opening, Waiting, Joining, Live }
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub phase: Phase, pub invite: String, pub partner: String, pub rtt_ms: f64, pub direct: bool,
    /// (track, received share)
    pub receiving: Option<(u64, f32)>, pub sending: Option<(u64, f32)>,
    /// How many of their tracks were already here and did not have to be sent.
    pub found: u32,
}

/// A track of your library, as far as it helps to recognise it.
#[derive(Clone, Debug)]
pub struct Own { title: String, artist: String, bpm: f64, path: PathBuf }
impl Own {
    pub fn new(title: &str, artist: &str, bpm: f64, path: impl Into<PathBuf>) -> Self { Self { title: plain(title), artist: plain(artist), bpm, path: path.into() } }
}
/// Letters and digits only, so small differences in spelling don't matter.
fn plain(s: &str) -> String { s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect() }
/// Your own copy of a track with this sound, if there is one. Titles only narrow
/// it down; what counts is that the sound is the same, bit by bit.
fn own_copy(own: &Mutex<Vec<Own>>, id: u64, m: &TrackMeta, stop: &std::sync::atomic::AtomicBool) -> Option<(Vec<u8>, String)> {
    let (title, artist) = (plain(&m.title), plain(&m.artist));
    let list: Vec<PathBuf> = {
        let own = own.lock();
        let same = |o: &&Own| !title.is_empty() && o.title == title;
        let near = |o: &&Own| !artist.is_empty() && o.artist == artist && m.bpm > 0.0 && (o.bpm - m.bpm).abs() < 0.06;
        own.iter().filter(same).take(12).chain(own.iter().filter(|o| !same(o) && near(o)).take(12)).map(|o| o.path.clone()).collect()
    };
    for p in list {
        if stop.load(std::sync::atomic::Ordering::Relaxed) { return None; }
        if std::fs::metadata(&p).map_or(true, |i| !i.is_file() || i.len() > MAX_FILE) { continue; }
        let Ok(b) = std::fs::read(&p) else { continue };
        if decode::track_id(&b) == id { return Some((b, p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default())); }
    }
    None
}

#[derive(Clone)]
pub struct Shared { /** May the router be asked to open a port (UPnP, NAT-PMP, PCP)? */ pub upnp: Arc<std::sync::atomic::AtomicBool>, /** Your own library, to look for tracks the other DJ loads. */ pub own: Arc<Mutex<Vec<Own>>>, pub files: Arc<Mutex<HashMap<u64, (PathBuf, TrackMeta)>>>, pub status: Arc<Mutex<Status>>, pub name: Arc<Mutex<String>>, pub clock: Arc<Clock> }

pub fn start(sh: Shared, mut rx: mpsc::UnboundedReceiver<Cmd>, tx: crossbeam_channel::Sender<Event>) {
    let _ = std::thread::Builder::new().name("net".into()).spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() else { return };
        rt.block_on(async move {
            let mut next = None;
            loop {
                let cmd = match next.take() { Some(c) => c, None => match rx.recv().await { Some(c) => c, None => return } };
                let host = match cmd { Cmd::Host => None, Cmd::Join(c) => Some(c), _ => continue };
                sh.status.lock().phase = if host.is_none() { Phase::Opening } else { Phase::Joining };
                let r = session(&sh, &mut rx, &tx, host).await;
                *sh.status.lock() = Status::default();
                match r {
                    Ok(n) => next = n,
                    Err(e) => { let _ = tx.send(Event::Disconnected(format!("{e:#}"))); }
                }
            }
        });
    });
}

async fn endpoint(upnp: bool) -> Result<Endpoint> {
    use iroh::endpoint::PortmapperConfig;
    let map = if upnp { PortmapperConfig::default() } else { PortmapperConfig::Disabled };
    // A small send window keeps file transfers from queueing in front of the controls.
    let t = QuicTransportConfig::builder().send_window(768 * 1024).datagram_send_buffer_size(64 * 1024).build();
    Endpoint::builder(presets::N0).alpns(vec![ALPN.to_vec()]).transport_config(t).portmapper_config(map).bind().await.map_err(|e| anyhow!("Could not open a network connection: {e}"))
}

/// Returns the command that ended the session, if it should run next.
async fn session(sh: &Shared, rx: &mut mpsc::UnboundedReceiver<Cmd>, tx: &crossbeam_channel::Sender<Event>, join: Option<String>) -> Result<Option<Cmd>> {
    let ticket = match &join {
        Some(c) => Some(<EndpointTicket as Ticket>::decode_string(c.trim()).map_err(|_| anyhow!("That invite code is not complete. Copy it again and paste all of it."))?),
        None => None,
    };
    let ep = endpoint(sh.upnp.load(std::sync::atomic::Ordering::Relaxed)).await?;
    let host = ticket.is_none();
    let link = async {
        match ticket {
            Some(t) => ep.connect(EndpointAddr::from(t), ALPN).await.map_err(|_| anyhow!("The other DJ could not be reached. Check that their session is still open that the code is the newest one, and that you both run the same version of SpectreDeck.")),
            None => {
                let _ = tokio::time::timeout(Duration::from_secs(8), ep.online()).await;
                { let mut s = sh.status.lock(); s.invite = EndpointTicket::new(ep.addr()).encode_string(); s.phase = Phase::Waiting; }
                loop {
                    let inc = ep.accept().await.context("The network connection was closed")?;
                    if let Ok(c) = inc.await { return Ok(c); }
                }
            }
        }
    };
    tokio::pin!(link);
    let conn = loop {
        tokio::select! {
            c = &mut link => break c,
            m = rx.recv() => match m {
                Some(Cmd::Leave) | None => { ep.close().await; return Ok(None) }
                Some(c @ (Cmd::Host | Cmd::Join(_))) => { ep.close().await; return Ok(Some(c)) }
                _ => {}
            }
        }
    };
    let r = match conn { Ok(c) => { let r = live(sh, rx, tx, &c, host).await; c.close(0u32.into(), b"bye"); r } Err(e) => Err(e) };
    let _ = tokio::time::timeout(Duration::from_secs(2), ep.close()).await;
    r
}

async fn write(s: &mut SendStream, f: &Frame) -> Result<()> {
    let b = postcard::to_stdvec(f)?;
    s.write_all(&(b.len() as u32).to_le_bytes()).await?;
    s.write_all(&b).await?;
    Ok(())
}
async fn read_block(s: &mut RecvStream, max: usize) -> Result<Vec<u8>> {
    let mut n = [0; 4];
    s.read_exact(&mut n).await?;
    let n = u32::from_le_bytes(n) as usize;
    if n > max { bail!("The other DJ's app sent something unexpected"); }
    let mut b = vec![0; n];
    s.read_exact(&mut b).await?;
    Ok(b)
}
async fn read(s: &mut RecvStream) -> Result<Frame> { Ok(postcard::from_bytes(&read_block(s, MAX_FRAME).await?)?) }

fn rtt(c: &Connection) -> (f64, bool) {
    let p = c.paths();
    let best = p.iter().find(|p| p.is_selected()).or_else(|| p.iter().next());
    best.map_or((0.0, false), |p| (p.rtt().as_secs_f64() * 1e3, p.is_ip()))
}

async fn live(sh: &Shared, rx: &mut mpsc::UnboundedReceiver<Cmd>, tx: &crossbeam_channel::Sender<Event>, conn: &Connection, host: bool) -> Result<Option<Cmd>> {
    let hello = Frame::Hello { name: sh.name.lock().chars().take(40).collect() };
    let (mut out, mut inp) = if host { conn.accept_bi().await? } else { conn.open_bi().await? };
    write(&mut out, &hello).await?;
    let Frame::Hello { name } = tokio::time::timeout(Duration::from_secs(10), read(&mut inp)).await.map_err(|_| anyhow!("The other DJ's app did not answer"))?? else { bail!("The other DJ uses a different version of SpectreDeck") };
    sh.status.lock().partner = name.chars().filter(|c| !c.is_control()).take(40).collect();

    // Clock: the host's clock is the session clock. The guest pings, and trusts
    // the fastest replies, because those were delayed the least.
    let samples: Arc<Mutex<VecDeque<(f64, f64)>>> = Default::default();
    let (fast_tx, mut fast_rx) = mpsc::unbounded_channel::<Msg>();
    let dgram = {
        let (conn, clock, samples) = (conn.clone(), sh.clock.clone(), samples.clone());
        async move {
            loop {
                let b = conn.read_datagram().await?;
                match postcard::from_bytes(&b) {
                    Ok(Datagram::Ping(t)) => { let _ = conn.send_datagram(postcard::to_stdvec(&Datagram::Pong(t, clock.session()))?.into()); }
                    Ok(Datagram::Pong(t, theirs)) => {
                        let now = clock.local();
                        if theirs.is_finite() && t <= now && now - t < 5.0 {
                            let mut s = samples.lock();
                            if s.len() >= 24 { s.pop_front(); }
                            s.push_back((now - t, theirs - (t + now) / 2.0));
                        }
                    }
                    Ok(Datagram::M(m)) => { let _ = fast_tx.send(m); }
                    Err(_) => {}
                }
            }
            #[allow(unreachable_code)] Ok::<(), anyhow::Error>(())
        }
    };
    let best = |s: &VecDeque<(f64, f64)>| s.iter().min_by(|a, b| a.0.total_cmp(&b.0)).map(|x| x.1);
    let (slow_tx, mut slow_rx) = mpsc::unbounded_channel::<Frame>();
    let reader = async move { loop { let f = read(&mut inp).await?; if slow_tx.send(f).is_err() { return Ok::<(), anyhow::Error>(()); } } };

    // Files arrive on their own low-priority streams.
    let wanted: Arc<Mutex<HashSet<u64>>> = Default::default();
    let files = {
        let (conn, wanted, status, tx, own) = (conn.clone(), wanted.clone(), sh.status.clone(), tx.clone(), sh.own.clone());
        async move {
            loop {
                let s = conn.accept_uni().await?;
                let (w, st, tx, own) = (wanted.clone(), status.clone(), tx.clone(), own.clone());
                tokio::spawn(async move {
                    let r = receive(s, &w, &st, own).await;
                    st.lock().receiving = None;
                    let _ = tx.send(match r { Ok(t) => Event::Track(Arc::new(t)), Err(e) => Event::Notice(format!("A track did not arrive: {e:#}")) });
                });
            }
            #[allow(unreachable_code)] Ok::<(), anyhow::Error>(())
        }
    };
    tokio::pin!(dgram, reader, files);
    let mut ping = tokio::time::interval(Duration::from_millis(30));
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let started = tokio::time::Instant::now();
    let mut ready = false;
    let mut sent = 0u32;
    loop {
        tokio::select! {
            biased;
            m = rx.recv() => match m {
                Some(Cmd::Send(m)) => {
                    if !ready { continue; }
                    // What someone looks at has no version, so it takes one way only.
                    if let (false, Ok(b)) = (matches!(m, Msg::Look(_)), postcard::to_stdvec(&Datagram::M(m.clone()))) {
                        if conn.max_datagram_size().map_or(false, |n| b.len() <= n) { let _ = conn.send_datagram(b.into()); }
                    }
                    write(&mut out, &Frame::M(m)).await.map_err(|_| lost())?;
                }
                Some(Cmd::Need(id)) => { wanted.lock().insert(id); write(&mut out, &Frame::Need(id)).await.map_err(|_| lost())?; }
                Some(Cmd::Leave) | None => { let _ = tx.send(Event::Disconnected("You left the session. Your decks keep playing here.".into())); return Ok(None) }
                Some(c) => { let _ = tx.send(Event::Disconnected(String::new())); return Ok(Some(c)) }
            },
            Some(m) = fast_rx.recv() => { if ready { let _ = tx.send(Event::Msg(m)); } }
            Some(f) = slow_rx.recv() => match f {
                Frame::M(m) => { if ready { let _ = tx.send(Event::Msg(m)); } }
                Frame::Ready if host && !ready => {
                    ready = true;
                    sh.status.lock().phase = Phase::Live;
                    let _ = tx.send(Event::Connected { host, offset: 0.0 });
                }
                Frame::Need(id) => {
                    let f = sh.files.lock().get(&id).cloned();
                    match f {
                        Some((p, meta)) => {
                            let (c, st, tx) = (conn.clone(), sh.status.clone(), tx.clone());
                            tokio::spawn(async move {
                                if let Err(e) = send_file(&c, id, p, meta, &st).await { let _ = tx.send(Event::Notice(format!("Sending the track failed: {e:#}"))); }
                                st.lock().sending = None;
                            });
                        }
                        None => write(&mut out, &Frame::Gone(id)).await.map_err(|_| lost())?,
                    }
                }
                Frame::Gone(_) => { let _ = tx.send(Event::Notice("The other DJ no longer has that track. Ask them to load it again.".into())); }
                _ => {}
            },
            _ = ping.tick() => {
                sent += 1;
                // Twenty quick pings to start with, then two per second.
                if sent > 20 && sent % 16 != 0 { continue; }
                let _ = conn.send_datagram(postcard::to_stdvec(&Datagram::Ping(sh.clock.local()))?.into());
                let (ms, direct) = rtt(conn);
                { let mut s = sh.status.lock(); s.rtt_ms = ms; s.direct = direct; }
                if !host {
                    let (n, off) = { let s = samples.lock(); (s.len(), best(&s)) };
                    match off {
                        Some(o) if !ready && n >= 10 => {
                            ready = true;
                            sh.status.lock().phase = Phase::Live;
                            let _ = tx.send(Event::Connected { host, offset: o });
                            write(&mut out, &Frame::Ready).await.map_err(|_| lost())?;
                        }
                        Some(o) if ready => { let _ = tx.send(Event::Offset(o)); }
                        _ => if !ready && started.elapsed() > Duration::from_secs(15) { bail!("The connection is too unstable to keep both computers in time") }
                    }
                }
            }
            r = &mut dgram => { r.map_err(|_| lost())?; }
            r = &mut reader => { r.map_err(|_| lost())?; return Err(lost()); }
            r = &mut files => { r.map_err(|_| lost())?; }
        }
    }
}
fn lost() -> anyhow::Error { anyhow!("The other DJ left or the connection was lost. Your decks keep playing here.") }

async fn send_file(conn: &Connection, id: u64, p: PathBuf, meta: TrackMeta, st: &Mutex<Status>) -> Result<()> {
    use tokio::io::AsyncReadExt;
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let data = tokio::task::spawn_blocking(move || std::fs::read(p)).await??;
    let head = postcard::to_stdvec(&FileHead { id, size: data.len() as u64, ext, meta })?;
    let mut s = conn.open_uni().await?;
    s.set_priority(-10)?;
    s.write_all(&(head.len() as u32).to_le_bytes()).await?;
    s.write_all(&head).await?;
    let base = rtt(conn).0.max(1.0);
    let mut rd = &data[..];
    let mut buf = vec![0u8; 32 * 1024];
    let mut done = 0;
    loop {
        let n = rd.read(&mut buf).await?;
        if n == 0 { break; }
        // Stopped: the other side has found the track in its own library.
        match s.write_all(&buf[..n]).await { Err(iroh::endpoint::WriteError::Stopped(_)) => return Ok(()), r => r? }
        done += n;
        st.lock().sending = Some((id, done as f32 / data.len() as f32));
        // Back off when the line starts to queue, so button presses stay fast.
        for _ in 0..20 { if rtt(conn).0 < base + 35.0 { break; } tokio::time::sleep(Duration::from_millis(5)).await; }
    }
    s.finish()?;
    let _ = s.stopped().await;
    Ok(())
}

async fn receive(mut s: RecvStream, wanted: &Mutex<HashSet<u64>>, st: &Mutex<Status>, own: Arc<Mutex<Vec<Own>>>) -> Result<Track> {
    let h: FileHead = postcard::from_bytes(&read_block(&mut s, MAX_FRAME).await?)?;
    if !wanted.lock().remove(&h.id) || h.size > MAX_FILE { bail!("it was not requested"); }
    let (id, mut ext) = (h.id, h.ext);
    let mut meta = h.meta;
    clean(&mut meta);
    // The transfer runs while your own library is searched, so nothing is lost if
    // the track isn't there. If it is, the rest need not come.
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut search = { let (m, stop) = (TrackMeta { title: meta.title.clone(), artist: meta.artist.clone(), bpm: meta.bpm, ..Default::default() }, stop.clone()); tokio::task::spawn_blocking(move || own_copy(&own, id, &m, &stop)) };
    let mut searching = true;
    let mut data = Vec::with_capacity((h.size as usize).min(64 << 20));
    let mut buf = vec![0u8; 64 * 1024];
    while (data.len() as u64) < h.size {
        let n = tokio::select! {
            f = &mut search, if searching => {
                searching = false;
                if let Ok(Some((b, e))) = f {
                    let _ = s.stop(0u32.into());
                    (data, ext) = (b, e);
                    st.lock().found += 1;
                    break;
                }
                continue;
            }
            n = s.read(&mut buf) => match n? { Some(n) => n, None => bail!("the transfer was cut off") },
        };
        data.extend_from_slice(&buf[..n]);
        st.lock().receiving = Some((h.id, (data.len() as f32 / h.size as f32).min(1.0)));
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    if decode::track_id(&data) != h.id { bail!("the file was damaged on the way"); }
    // Kept in memory only. Received music is never written to disk.
    tokio::task::spawn_blocking(move || decode::build(data.into(), &ext, meta)).await?
}

/// The other side's data is not trusted: keep numbers finite and text plain.
fn clean(m: &mut TrackMeta) {
    for s in [&mut m.title, &mut m.artist, &mut m.key].into_iter().chain(&mut m.names) { *s = s.chars().filter(|c| !c.is_control()).take(200).collect(); }
    if !m.bpm.is_finite() { m.bpm = 0.0; }
    let mut last = f64::NEG_INFINITY;
    m.grid.beats.retain(|b| { let ok = b.is_finite() && *b > last + 0.01; if ok { last = *b; } ok });
    m.grid.beats.truncate(50_000);
    m.grid = crate::model::Grid::new(std::mem::take(&mut m.grid.beats), m.grid.first.clamp(1, 4));
    m.base = m.base.take().filter(|b| b.is_sane());
    m.memory.retain(|x| x.start.is_finite() && x.end.map_or(true, |e| e.is_finite() && e > x.start));
    m.memory.truncate(crate::model::MEMS);
    for x in &mut m.memory { x.name = x.name.chars().filter(|c| !c.is_control()).take(200).collect(); }
    if m.art.len() > crate::model::ART_MAX { m.art.clear(); }
    if !m.rgb_off.is_finite() || m.rgb.len() > 400_000 { m.rgb.clear(); m.rgb_off = 0.0; }
    for h in m.hot.iter_mut() { if h.map_or(false, |h| !h.start.is_finite() || h.end.map_or(false, |e| !e.is_finite() || e <= h.start)) { *h = None; } }
}
