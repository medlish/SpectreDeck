//! Two complete copies of the app (minus the window) over a real network connection.
use spectredeck::{audio::AudioCfg, control::*, library::Job, model::*, net, node::{Cmd, Node, UiEvent}};
use std::time::{Duration, Instant};

fn wav(name: &str, bpm: f64, secs: usize) -> std::path::PathBuf {
    let sr = 44100usize;
    let mut d = vec![];
    for i in 0..sr * secs {
        let t = i as f64 / sr as f64;
        let p = t % (60.0 / bpm);
        let s = ((-p * 25.0).exp() * (p * 350.0).sin() * 20000.0) as i16 + ((i * 7919) % 97) as i16;
        d.extend(s.to_le_bytes()); d.extend(s.to_le_bytes());
    }
    let mut w = b"RIFF".to_vec();
    w.extend((36 + d.len() as u32).to_le_bytes()); w.extend(b"WAVEfmt "); w.extend(16u32.to_le_bytes()); w.extend(1u16.to_le_bytes()); w.extend(2u16.to_le_bytes());
    w.extend((sr as u32).to_le_bytes()); w.extend((sr as u32 * 4).to_le_bytes()); w.extend(4u16.to_le_bytes()); w.extend(16u16.to_le_bytes()); w.extend(b"data"); w.extend((d.len() as u32).to_le_bytes()); w.extend(d);
    let p = std::env::temp_dir().join(format!("spectredeck-test-{}-{name}.wav", std::process::id()));
    std::fs::write(&p, w).unwrap();
    p
}
fn wait(what: &str, secs: u64, f: impl Fn() -> bool) { let t = Instant::now(); while !f() { assert!(t.elapsed() < Duration::from_secs(secs), "timed out: {what}"); std::thread::sleep(Duration::from_millis(5)); } }

#[test]
fn two_djs() {
    let a = Node::start(AudioCfg::default(), vec![], Default::default(), false, false);
    let b = Node::start(AudioCfg::default(), vec![], Default::default(), false, false);
    *a.name.lock() = "Ada".into(); *b.name.lock() = "Ben".into();
    // Ada already plays when Ben joins.
    let f = wav("one", 128.0, 60);
    a.cmd.send(Cmd::Load(0, Job::for_file(&f))).unwrap();
    wait("load", 20, || a.view.lock().tracks[0].is_some());
    a.input.send(Input::Act(Action::Play(0), 1.0)).unwrap();
    a.net.send(net::Cmd::Host).unwrap();
    wait("invite", 20, || !a.status.lock().invite.is_empty());
    let code = a.status.lock().invite.clone();
    println!("invite code: {} characters", code.len());
    let t = Instant::now();
    b.net.send(net::Cmd::Join(code)).unwrap();
    wait("connect", 20, || a.view.lock().connected && b.view.lock().connected);
    println!("connected after {:?}", t.elapsed());
    assert_eq!(b.status.lock().partner, "Ada");
    wait("track to arrive", 20, || b.view.lock().tracks[0].is_some());
    println!("10 MB track arrived and decoded after {:?}", t.elapsed());
    // Ben loads his own track on deck 2; Ada receives it.
    let g = wav("two", 126.0, 40);
    b.cmd.send(Cmd::Load(1, Job::for_file(&g))).unwrap();
    wait("second track", 20, || a.view.lock().tracks[1].is_some());
    assert_eq!(a.status.lock().found, 0);
    // A third one that Ada has too, with other tags and among others of the same
    // name: she takes her own copy.
    let h = wav("three", 124.0, 60);
    let mut tagged = std::fs::read(&h).unwrap();
    tagged.extend(b"LIST"); tagged.extend(400u32.to_le_bytes()); tagged.extend([7u8; 400]);
    let mine = std::env::temp_dir().join(format!("spectredeck-test-{}-mine.wav", std::process::id()));
    std::fs::write(&mine, tagged).unwrap();
    let title = h.file_stem().unwrap().to_string_lossy().to_uppercase();
    *a.own.lock() = vec![net::Own::new(&title, "", 0.0, &f), net::Own::new(&title, "", 0.0, "/nowhere.wav"), net::Own::new(&title, "", 0.0, &mine)];
    let t = Instant::now();
    b.cmd.send(Cmd::Load(2, Job::for_file(&h))).unwrap();
    wait("third track", 20, || a.view.lock().tracks[2].is_some());
    println!("10 MB track recognised after {:?}", t.elapsed());
    assert_eq!(a.status.lock().found, 1);
    assert_eq!(a.view.lock().tracks[2].as_ref().unwrap().id, b.view.lock().tracks[2].as_ref().unwrap().id);
    // How long until the partner's machine has reacted to a press?
    let mut worst: f64 = 0.0;
    for i in 0..20 {
        let was = a.view.lock().decks[1].ver;
        let t = Instant::now();
        b.input.send(Input::Act(Action::Play(1), 1.0)).unwrap();
        wait("play", 5, || a.view.lock().decks[1].ver > was);
        if i > 0 { worst = worst.max(t.elapsed().as_secs_f64() * 1e3); }
        std::thread::sleep(Duration::from_millis(30));
    }
    println!("slowest press to partner's screen: {worst:.1} ms (screen refresh 8 ms included)");
    b.input.send(Input::Act(Action::Mix(XFADER), 0.25)).unwrap();
    b.input.send(Input::Act(Action::ClearHotCue(0, 2), 1.0)).unwrap();
    b.input.send(Input::Act(Action::HotCue(0, 3), 1.0)).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let (x, y) = (a.view.lock().clone(), b.view.lock().clone());
    assert_eq!(x.decks, y.decks);
    assert_eq!(x.mix, y.mix);
    assert_eq!(x.hot, y.hot);
    assert!(x.hot[0][3].is_some());
    let err = (a.clock.session() - b.clock.session()).abs() * 1e3;
    let st = b.status.lock().clone();
    println!("shared clock error {err:.3} ms, rtt {:.2} ms, direct {}", st.rtt_ms, st.direct);
    assert!(err < 2.0);
    // Leaving: Ada's music goes on.
    b.net.send(net::Cmd::Leave).unwrap();
    wait("goodbye", 10, || !a.view.lock().connected);
    assert!(a.view.lock().decks[0].playing);
    while let Ok(e) = a.ui.try_recv() { if let UiEvent::Notice(s) = e { println!("Ada sees: {s}"); } }
    let _ = (std::fs::remove_file(f), std::fs::remove_file(g), std::fs::remove_file(h), std::fs::remove_file(mine));
}

/// LOAD pressed twice: the first press must not put its track on the doubled deck later.
#[test]
fn a_second_press_beats_the_first() {
    let n = Node::start(AudioCfg::default(), vec![], Default::default(), false, false);
    n.cmd.send(Cmd::Load(0, Job::for_file(&wav("d1", 128.0, 30)))).unwrap();
    wait("load", 20, || n.view.lock().tracks[0].is_some());
    n.input.send(Input::Act(Action::Play(0), 1.0)).unwrap();
    wait("play", 5, || n.view.lock().decks[0].playing);
    let g = wav("d2", 100.0, 60);
    n.cmd.send(Cmd::Load(1, Job::for_file(&g))).unwrap();
    n.cmd.send(Cmd::Double(1, 0)).unwrap();
    let doubled = || { let v = n.view.lock(); v.decks[1].playing && v.decks[1].track == v.decks[0].track && v.tracks[1].is_some() };
    wait("double", 5, doubled);
    wait("first press to end", 20, || !n.view.lock().loading[1]);
    std::thread::sleep(Duration::from_millis(200));
    assert!(doubled(), "still the doubled track");
    let v = n.view.lock().clone();
    let t = v.decks[1].t.max(v.decks[0].t) + 1.0;
    assert!((v.decks[0].pos_at(t) - v.decks[1].pos_at(t)).abs() < 1e-9);
}

/// The controller is switched on after the program, and later loses its cable.
#[cfg(not(windows))]
#[test]
fn sound_starts_when_the_device_appears() {
    let p = std::env::temp_dir().join(format!("spectredeck-device-{}", std::process::id()));
    let _ = std::fs::remove_file(&p);
    let n = Node::start(AudioCfg { device: format!("file:{}", p.display()), ..Default::default() }, vec![], Default::default(), false, false);
    wait("error", 5, || n.audio.lock().error.is_some());
    n.cmd.send(Cmd::Load(0, Job::for_file(&wav("late", 128.0, 30)))).unwrap();
    wait("load", 20, || n.view.lock().tracks[0].is_some());
    n.input.send(Input::Act(Action::Play(0), 1.0)).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(n.audio.lock().error.is_some());
    std::fs::write(&p, "").unwrap();
    wait("sound", 8, || { let a = n.audio.lock(); a.error.is_none() && a.text == "Silent test output" });
    // The track that was loaded before is heard.
    wait("music", 5, || f32::from_bits(n.meters.level[0].load(std::sync::atomic::Ordering::Relaxed)) > 0.01);
    let _ = std::fs::remove_file(&p);
}
