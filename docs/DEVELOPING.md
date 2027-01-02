# Working on SpectreDeck

What is planned for later is in [ROADMAP.md](ROADMAP.md).

## Build and test

- Tests: `cargo test` (library, `catch` = taking over controls, `sync`, `session`, `together` = two copies playing together). No network, sound or controller needed.
- Windows release from Linux: `tools/release.sh`, which says what it needs. The zip lands in `dist/`.
- Try the window on Linux: `cargo run -- --window --db <copy of master.db> --rows 1,10 --play`. More switches are in `src/main.rs`. Set `XDG_CONFIG_HOME` to an empty folder to keep your own settings out of it.
- Beat detection (`src/beats.rs`) was tuned against rekordbox's grids of 95 club tracks: tempo 94 of 95, beats within 15 ms on 81, and the right beat of the bar on 76 of those 81. On at least three of the others our grid follows the kick better. Trying more cues for beat or off-beat (hats, bass, where the file starts) gained one track at most. Raise `VERSION` in `src/analysis.rs` after changing it, so old results are measured again.
- A corrected beat grid makes a new `Track` that shares the old one's audio (`Track::regrid`). The sound engine and Master Tempo tell by that shared audio that nothing audible changed. The jog displays get the track again once the grid has rested for 0.7 s, as the beat lines are part of the waveform there.
- The waveform's colours (`decode::waveform`) were fitted to rekordbox's own, column by column on 40 tracks: on average 0.6 of the 7 steps apart per colour.
- Phrases (`src/phrases.rs`) were tuned against the hot and memory cues of a DJ. On the 81 tracks with at least three cues, the ones used for tuning among them: of 172 drops, 123 were on a cue to the beat, 17 near one and 32 where there was none; of 102 breaks 68, 14 and 20. With our own grids in place of rekordbox's it is about the same. rekordbox's own phrases (PSSI in its `.EXT` files) were there for only half of the tracks, so they are not used.
- Files of our own: things about a sound or a file are `Book`s (`src/book.rs`): one line of JSON per entry, the last line for an id counts, and bad lines are skipped. The library is one JSON file, because its parts belong together.
- `Home` (`src/home.rs`) is what the browser asks. It puts our library (`src/own.rs`) and the `Source` of another program side by side. Tracks that both have, by path, are one row, with the other program's data.
- Trying the Windows program on Linux: Wine needs a clean environment, or it ends with "free(): invalid pointer". `env -i PATH=$PATH HOME=… WINEPREFIX=… xvfb-run wine64 explorer /desktop=x,1600x1000 SpectreDeck.exe --again` shows it on a desktop of its own, where moving, maximizing and restoring the window work.
- The library key is never in the source. It comes from `SPECTREDECK_LIBRARY_KEY` at build time or from the user.
- rekordbox's library, settings and MIDI lists are only ever read.

## Controllers

`midi::profile(port)` gives the controls of a unit:

1. `built_in()`: our own profile. Older DDJs and those for Serato (SX, SB, SR, SZ, RX, RZ, RB, RR, 1000SRT) number their pads deck by deck on channels 97 to 9A, newer ones in pairs from 97.
2. Over it the official list from the installed rekordbox (`rbmidi::factory`, `overlay`). Not for the FLX10 and single players, which were worked out on real units.
3. Over that the user's own changes from rekordbox, then those made in the program.

`SPECTREDECK_LISTS=<folder of *.midi.csv>` stands in for rekordbox outside Windows. With `RB_LISTS` set to the same folder, `cargo test --lib coverage_report -- --ignored --nocapture` prints what each list covers. Pioneer's lists must not go into this repository.

What units do that no list tells:

- **DDJ-FLX10, Color FX buttons** (`96 00` to `96 05`): the unit keeps their state. A press flips it and sends the new state; there is no message on release. Writing the light changes the state too, and the unit sends that back. So the light must not blink, and the message is taken as the state, not as a press.
- **DDJ-FLX10, reports**: some seconds after connecting it tells the state of everything, several times within milliseconds. That is no pressing of buttons.
- **DDJ-FLX10, displays**: see [FLX10-DISPLAY.md](FLX10-DISPLAY.md).
- **XDJ-700** in USB MIDI mode sends MIDI and, unasked and without any sign-in, HID reports of 20 bytes in the layout of the first CDJ-2000 (`src/players.rs`). MIDI always came on channel 1, whichever player number was set. Hot cues and loops are under PERFORM on its screen. We write nothing to it, for two reasons found by testing on the real unit: it has **no MIDI input** at all, and over HID it **accepts control packets but ignores them** — every test pattern was taken by the USB stack yet lit nothing. Lighting its buttons or drawing time, BPM or the small overview on its screen needs Pioneer's vendor handshake, the [sign-in that unlocks the deck as licensed software](https://swiftb0y.github.io/CDJHidProtocol/hid-analysis/handshake.html), which this project does not do. The large waveform is [not shown at all while a computer controls the player](https://cdn.rekordbox.com/files/20200124130852/CDJ_XDJ_Control_Mapping_en.pdf). The wheel measured **7315 steps per turn** (five turns, by hand), now the default for this model.
- **XDJ-XZ** has two MIDI ports, decks and mixer: "XDJ-XZ" and "MIDIIN2 (XDJ-XZ)".

SpectreDeck does not answer the sign-in with which licensed programs unlock newer players.

## Conventions

- Taking over a control never makes the sound jump: a knob catches at the current value, a tempo slider also at its end if the tempo lies beyond its range.
- Feel and wording follow rekordbox. Nothing unexpected.
- `ALPN` in `src/net.rs` changes only when two versions can no longer talk to each other. New `Action`s go at the end of the enum.
