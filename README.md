# SpectreDeck

Back-to-back DJing over the internet, with your rekordbox library and your DDJ controller. Windows, free and open source (GPL-3.0-or-later).

New here? The [guide](GUIDE.md) covers setting up, opening and joining a session, firewalls and what to expect. This page is about what it can do and how it works.

## What it does

- Two DJs, four shared decks, one shared mixer. Each DJ plays on their own controller and hears the full mix at home. No audio is streamed: both computers play the same files in step.
- Reads your rekordbox 6 or 7 library, or VirtualDJ's: playlists, beat grids, hot cues, memory cues, waveforms and artwork. It never writes to them.
- Has a library of its own beside it: folders, playlists and smart lists that fill themselves by rules. Works without any other DJ program, too.
- Keeps the hot cues and memory cues you set, in a file of its own.
- Finds breaks, build-ups and drops, marks them in the waveforms and tells how many beats are left. Sets hot cues there, for one track or many at once.
- Measures tempo and beat grid itself for tracks without one, such as files dropped onto a deck or not yet analysed in VirtualDJ.
- One steady BPM per track, also where VirtualDJ or rekordbox let it wander (can be switched off).
- The whole interface can be zoomed, and the waveforms, decks and playlists resized.
- Beat grids and tempos can be corrected on the deck, also while playing, for both DJs at once.
- Sync, quantize, Master Tempo, key shift, loops, beat jump, instant doubles, 14 Beat FX and 6 Sound Color FX.
- Track preview in the headphones, separate headphone cue for each DJ.
- Records the master as FLAC.
- Encrypted end to end.

## Supported controllers

**The short version:** install rekordbox 6 or 7 on the same PC, even if you never open it. It brings Pioneer DJ's own list of codes for every controller it supports, and SpectreDeck reads the list of yours. Without rekordbox our built-in codes are used, which cover the main controls.

| Model | State |
| --- | --- |
| DDJ-FLX10 | Tested on a real unit, including jog displays, pad colours and headphones |
| DDJ-FLX6, FLX6-GT | Played on a real unit with an early version (0.9.1), which had problems with noise and headphone cue. Needs a new test |
| DDJ-FLX4, FLX2, GRV6, REV5, 200, 400, 800, 1000 | Codes from the official list. Not yet tried on a real unit |
| DDJ-SX, SX2, SR, SB, SB2, SZ, RX, RB, RR, RZ, RZX, ERGO, WeGO4 | The same. Before 0.12 their pads worked the wrong deck |
| DDJ-SX3, SR2, SB3, SZ2, REV1, 1000SRT | Made for Serato, so rekordbox has no list. Main controls built in, from public sources. Not yet tried on a real unit |
| XDJ-RX, RX2, RX3, RR, XZ, AZ, AERO, R1, OPUS-QUAD, OMNIS-DUO | Codes from the official list. They mix in hardware, so the other DJ's moves on the mixer can't be heard through yours: use the sound of the PC. Not yet tried on a real unit |
| XDJ-700 | Tested on a real unit: buttons, wheel and tempo slider. One deck without a mixer, and its screen stays empty. See the [guide](GUIDE.md#using-an-xdj-700) |
| XDJ-1000, CDJ models | Use the XDJ-700's codes, which is a guess for them |
| DDJ-REV7 and other motorised platters | The platters don't work yet: they report a position instead of steps |
| DJM mixers, DDJ-XP1, XP2 | Only the few controls in the official list. A DJM mixes in hardware, so its channel faders and EQ do nothing here |
| Any other MIDI controller | Assign the controls under Preferences, Controller, or take over your mapping from rekordbox there |

If scratching moves the track too far or not far enough, measure the wheel once: Preferences, Controller, **Wheel size**. The right number is known for the FLX10, FLX6, FLX4, 400, 200 and the SX and SB series, and assumed for the others.

The two DJs can use different models.

Have you tried one that isn't marked as tested, or do you want to help us add yours? Open an [issue](https://github.com/medlish/SpectreDeck/issues/new/choose) with the form "My controller". It takes about five minutes.

## Try it

1. Download the newest zip from [Releases](https://github.com/medlish/SpectreDeck/releases), unpack it and start `SpectreDeck.exe` on both computers. Windows may warn that the publisher is unknown, because the program is not signed.
2. One DJ clicks **Start a session** and sends the invite code to the other, who clicks **Join a session**.
3. Load tracks from your rekordbox or VirtualDJ library, or drop music files onto a deck. The other DJ receives each track automatically, or uses their own copy if they have the same one.

In a session, blue is you and lilac is the other DJ, unless you choose other colours (Preferences, General). Every control shows the colour of whoever moved it last. Whatever the other DJ does pops up in large letters on that deck's waveform and lights up on the control itself; a nudge shows as arrows running along the platter. You also see which track they have selected and which channels they listen to (Preferences, General: what you share, and an example).

Both DJs need the same version of SpectreDeck. Close rekordbox first: it blocks the controller and the sound device.

## How it stays in sync

No audio is streamed. Both computers hold the same file and play it themselves. What travels is each deck's state, written as a line on a shared clock: *at time T this deck was at position P, running at speed R*.

- Your own presses act at once. They never wait for the network.
- The other computer gets the same line a moment later and joins it at the correct position, so the beats match exactly instead of drifting by the network delay.
- Old and repeated messages are harmless, because each state has a version and the highest one wins. Every change is therefore sent twice: fast (may be lost) and reliable (may be late).
- An error in the clock estimate shifts both decks together, so it cannot pull the beats apart.

What a delay does mean: when the other DJ drops a track, you hear it start a few hundredths of a second in.

## Two DJs, two mixers

There is one shared mixer, and each DJ has their own physical controls for it. A knob cannot move by itself, so the app uses catching:

- When the other DJ changes a value, your knob lets go of it. An outline shows where your knob stands, and the solid control shows what is playing.
- Move your knob through the playing value and you have it again. Nothing jumps, even on a fast flick.
- The same goes for the tempo fader when you take over a deck. Buttons such as play, hot cues, loops and beat jump work at once.
- Headphone cue, MASTER CUE, headphone level and master level are your own and are never shared.

## Four decks

All four decks are shared: either DJ can use any of them. The left panel shows deck 1 or 3 and the right one deck 2 or 4, like the deck buttons on a controller, and each DJ chooses their own view.

## Sync and master

As in rekordbox, Sync stays on until you press it again, also when you load the next track. Synced decks take their tempo and beat from the master deck, and their own tempo fader does nothing meanwhile. The master changes when you press Master (SHIFT + SYNC on the DDJ-FLX10), or by itself when the master's channel fader closes and another deck is playing with its fader open.

## Master Tempo and key shift

MT on each deck (hold KEY SYNC on the DDJ-FLX10) keeps the key when the tempo changes. The Key Shift pads move the key by semitones, and Key Sync picks the nearest key that goes with the master's. Both use the fine engine of the Rubber Band library on threads of their own, a few hundredths of a second ahead. The track is already in memory, so this adds no delay: a press starts at once with the original sound, and the fine sound takes over a moment later. Scratching sounds as usual.

Quantize (Q), Master Tempo and Sync belong to a deck, not to the whole app.

## Effects

**Beat FX** (14, as on the DDJ-FLX10) work on one channel or the master and follow the beat grid: echoes, reverb, trans, flangers, phaser, stretch, rolls and mobius. They sit after the channel fader, so an echo rings on when you pull it down. **Color FX** (space, dub echo, crush, pitch, noise, filter) go on the COLOR knobs of all channels. They begin on the beat even if you press a little early, and long cycles turn over on the first beat of a bar. For the reverb, BEAT sets the size (how long it rings) and LEVEL how loud it is. Effects are part of the shared mixer: both DJs hear and control the same ones.

## PC master out

Under Preferences, Audio, the master can also play on a second device, such as the PC's speakers. It is a few hundredths of a second later than the main output, so mix on one of them, not on both.

## Pads

Hot Cue, Beat Jump, Beat Loop and Key Shift follow rekordbox, page by page (PAGE on the controller, or the arrows on screen): hot cues A to P, jumps from fine to 128 beats, loops from 1/64 to 512 beats, keys from -12 to +12. Under Preferences, Deck you choose whether a hot cue on a paused deck plays only while held.

## Keys

Preferences, View: keys as rekordbox stores them, as Camelot numbers (8A) or as names (Am), also on the jog displays. A key shift changes the key shown on the deck. Tracks that go with the master are marked green in the browser; you choose how many steps on the Camelot wheel they may be apart.

## Loops and memory cues

After IN, the loop grows in the waveform until you press OUT; EXIT calls it off. While a loop runs, IN and OUT halve and double it. ◀ and ▶ call up memory cues: the deck jumps there and waits, as on Pioneer players. While a deck plays they are locked, like with rekordbox's Memory Cue Call Lock (Preferences, Deck). SHIFT + CUE goes back to the start of the track. SAVE stores the cue point or the running loop, DEL removes the one you called up. Changes are kept in SpectreDeck's own file and are never written to rekordbox. Tracks whose file is missing are dimmed and marked with an orange "!". The track list shows hot cues and memory cues on every preview; drag the lines between the headings to change the column widths.

## Jog wheel displays of the DDJ-FLX10

They look as they do with rekordbox: the colour waveform with beat lines, the other side's waveform below it, artwork, tempo and tempo range, running loop with its length, time and key. Pioneer DJ does not document this connection; owners of the unit worked it out (see Credits), and [our own notes](docs/FLX10-DISPLAY.md) add what we found. The needle is hidden by the unit itself until you press SHIFT twice. Surprises load there as a track of their own for a few seconds: figures in the waveform view, a picture in the artwork view (SHIFT + PAGE). If something looks wrong, switch it off in Preferences and the displays go back to plain numbers.

## Recording

REC at the top records the master as 16 bit FLAC, by default into `Music\SpectreDeck`. It waits until a track has played for 10 seconds, and those seconds are included, so sound checks don't start it. After 30 seconds of silence it stops by itself and cuts the silence off. Preferences, Recording changes all of that. The file is written as it grows, so even after a crash almost everything is there.

## What it remembers

SpectreDeck opens the way you left it: tempo ranges, Quantize, Master Tempo, pad modes and their pages, the chosen effects with their beats, headphone and master levels, waveform zoom, and the browser's playlist, selected track, sorting and open folders, besides everything in Preferences. Faders, EQ and headphone CUE buttons start neutral and effects start switched off. Changes to decks and effects made during a session are not kept, because they may be the other DJ's. The file is `%APPDATA%\SpectreDeck\settings.json`.

## Browsing with the controller

Turn the browse knob to move, press it to open a playlist or load a track. BACK switches between the playlists and the tracks, VIEW enlarges the browser, SHIFT + turn zooms the waveforms. A playing deck never takes a new track. Loading twice in a row gives you instant doubles: the deck gets the other side's track at the same place and plays along.

On the keyboard: arrow keys, Enter to open or load, left arrow for the playlists.

## Encryption

All traffic is encrypted end to end between the two computers (QUIC with TLS 1.3), also when it passes through a relay. It costs less than a thousandth of a millisecond per message.

## Where things are

| File | Job |
| --- | --- |
| `src/model.rs` | Deck state, beat grid, shared types |
| `src/control.rs` | All DJ logic: play, cue, sync, loops, jog, pick-up. No threads, so it can be tested |
| `src/engine.rs` | Audio engine: resampling, EQ, filter, mixing. No locks or allocation |
| `src/audio.rs` | Windows sound output (WASAPI exclusive, or low-latency shared) |
| `src/asio.rs` | ASIO output, needed by the DDJ-FLX10 and similar |
| `src/fx.rs` | Beat FX and Color FX |
| `src/eggs.rs` | Read it if you don't mind spoilers |
| `src/stretch.rs` | Master Tempo and key shift, with `third_party/rubberband` |
| `docs/DEVELOPING.md` | Building, testing, and what we learned about controllers |
| `src/players.rs` | Wheel and tempo slider of single players over HID |
| `src/screens.rs` | Waveforms on the DDJ-FLX10's jog displays |
| `src/midi.rs` | Controller profiles, lights, assigning controls |
| `src/net.rs` | Encrypted peer-to-peer connection (iroh), clock, track transfer |
| `src/keys.rs` | Musical keys: how they are written and which go together |
| `src/beats.rs` | Our own tempo and beat grid detection |
| `src/phrases.rs`, `src/autocue.rs` | Breaks, build-ups and drops, and hot cues set from them |
| `src/analysis.rs` | Keeps what it found (`analysis.jsonl`) and what you corrected (`grids.jsonl`) in `%APPDATA%\SpectreDeck` |
| `src/library.rs`, `src/anlz.rs` | rekordbox database, beat grids, cues. Ported from RekordBoss, read-only |
| `src/own.rs`, `src/home.rs` | SpectreDeck's own library (`library.json`), and all libraries together as the browser shows them |
| `src/cues.rs` | Keeps hot cues and memory cues (`cues.jsonl`) |
| `src/book.rs` | The format of the `.jsonl` files |
| `src/tags.rs` | Title, artist, key and artwork from the music files themselves |
| `src/node.rs` | Threads and wiring |
| `src/thumbs.rs` | Artwork and small waveforms for the track list |
| `src/files.rs` | Checks in the background whether the tracks' files are there |
| `src/record.rs` | Recording |
| `src/log.rs` | Log files |
| `src/preview.rs` | Track preview in the headphones |
| `src/rbmidi.rs` | Reads rekordbox's controller lists and the mappings you made there |
| `src/partner.rs` | What the other DJ is doing, in words |
| `src/app.rs`, `src/app/` | The window; the browser is in `browser.rs` and `shelf.rs` |

## Build

Install Rust (rustup.rs), Visual Studio's C++ build tools and Strawberry Perl (needed to build OpenSSL), then:

    cargo build --release
    cargo test -- --nocapture

`tests/sync.rs` simulates two DJs using all controls at once over a bad connection. `tests/session.rs` connects two real copies. `tests/catch.rs` covers shared controls. To test library reading, set `SPECTREDECK_TEST_DB` to RekordBoss's `import_sample.db`.

## Library key

rekordbox encrypts its library file. This source does not contain the key, so a program built from it asks for it once, below the playlists, and remembers it in its settings. Without a key everything else works, and you can drop music files onto the decks. For your own builds you can also put it in the environment variable `SPECTREDECK_LIBRARY_KEY` (each byte XOR 0x5A, then Base64).

## Not there yet

- Zoom on the jog displays; their other pages (SHIFT + PAGE) have not been checked.
- Pad FX, Sampler and Keyboard pads.
- Gear that mixes in hardware needs its own solution, because the other DJ cannot move your physical EQ.
- No voice chat.
- Beat FX on the microphone and sampler, tapping the effect tempo, and effects on single parts of a track.

## Credits

Master Tempo uses the [Rubber Band Library](https://breakfastquay.com/rubberband/) by Particular Programs Ltd (GPL, source in `third_party/rubberband`).

The jog display messages were worked out by [Veezuhz](https://github.com/Veezuhz/Mixxx_FLX10_Controller_Mapping), [Loui1979](https://github.com/Loui1979/MIXXX-FLX10) and [cccgi](https://github.com/cccgi/RPi-DJ).

The XDJ-700's HID messages are those of the first CDJ-2000, worked out by Ilkka Tuohela and Sean M. Pappalardo for Mixxx.

Controller codes were cross-checked with the [Mixxx](https://mixxx.org) project (DDJ-SB3, wheel sizes) and with the profiles of Recordbox by Adam Sardo (DDJ-REV1, SX3, SR2, SZ2, 1000SRT). The [CDJ HID protocol notes](https://github.com/Swiftb0y/CDJHidProtocol) by Swiftb0y describe the same display report on an older player. Typeface: Barlow Semi Condensed (SIL Open Font License, `assets/OFL.txt`).

SpectreDeck is an independent project and not connected with AlphaTheta or Pioneer DJ. rekordbox, Pioneer DJ and the model names belong to their owners. ASIO is a trademark of Steinberg Media Technologies GmbH.
