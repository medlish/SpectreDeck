# DDJ-FLX10 jog displays: getting rekordbox's layout, and what the state bytes mean

Notes from one real DDJ-FLX10 on Windows, December 2026. Values were sent to the
unit one at a time and the display was watched through a camera. Where something
is only likely, it says so.

It builds on work by others, without which none of this would exist:

- [Veezuhz, Mixxx_FLX10_Controller_Mapping](https://github.com/Veezuhz/Mixxx_FLX10_Controller_Mapping): captures of rekordbox, Serato and VirtualDJ, framing of the reports
- [Loui1979, MIXXX-FLX10](https://github.com/Loui1979/MIXXX-FLX10): working displays in Serato's dialect
- [cccgi, RPi-DJ](https://github.com/cccgi/RPi-DJ): names of rekordbox's reports, field positions, the `50 00` keep-alive
- [Swiftb0y, CDJHidProtocol](https://github.com/Swiftb0y/CDJHidProtocol): the same `21` report on the CDJ-2000NXS2, documented years earlier, with the loop length table, tempo range, tempo and time fields. We found it only after our own tests. For those fields these notes merely confirm that the FLX10 uses the same layout; what we add is the start sequence, the second waveform's deck and what the FLX10 draws

`S(…)` stands for the message `F0 00 40 05 00 00 04 01 00 … F7`. Byte numbers
count from the deck byte: `p[0]` = `10` for deck 1, `p[1]` = `21`.

## 1. Making the unit draw rekordbox's layout

A freshly switched on unit accepted `21` reports but showed only zeros until the
sign-on had this order:

1. `S(50 00)` every 200 ms, from now on without a break. Wait about a second.
2. `9F 70 00` (a plain MIDI message)
3. `S(03 01)`
4. `S(00 0B 31 00 00 00 00 00)`
5. `S(00 0C 00 00 02 0E 0E 00 00 00)`
6. `S(03 01)` again
7. `S(11 0F 0F 0F 0F 0F 0F)`, and the same with `12`, `13`, `14`
8. Steps 2 to 7 once more a little later

Then, per deck: `21` state (about 200 times a second while playing), `30`
lengths, `39` pad names, `33` artwork, `2C` overview, `2E` waveform.

We did not test which of these steps can be left out. We send no USB vendor
control transfers ourselves; the Windows driver may do that, so on Linux they
may be needed as well.

## 2. State report `21`

| Byte | Bits | Meaning | Seen on the display |
|---|---|---|---|
| 4 | 6-4 | Tempo range: 1 = ±6, 2 = ±10, 3 = ±16, 4 = Wide, 0 = blank | yes |
| 4 | 2 | MT (master tempo) | yes |
| 4 | 3 | A coloured ring, probably separated parts | ring yes, meaning no |
| 5 | 7 | MASTER | yes |
| 5 | 5 | SYNC | yes |
| 7 | 2-0 | The deck whose waveform is drawn as the second one, 1 to 4. With 2 for every deck, deck 2 showed itself twice | yes, for decks 1 and 2 |
| 9 | 3 | A loop is running: loop drawn in orange, its length shown. Without it no length appears | yes |
| 10 | all | Loop length, table below | yes |
| 21, 22 | 21 and low half of 22 | Whole BPM, twelve bits, low eight first | yes |
| 22 | high half | Tenths of a BPM | yes |
| 49 | high half | Hundredths of a BPM | yes |
| 25-27, 28-30 | | Loop start and end, milliseconds, low byte first | a loop appears; position not measured |

Loop length in byte 10:

| 04 | 05 | 06 | 07 | 08 | 0A | 0C | 0D | 0E | 0F | 10 | 11 | 12 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 1/64 | 1/32 | 1/16 | 1/8 | 1/4 | 1/2 | 1 | 2 | 4 | 8 | 16 | 32 | 64 |

Read off the display: 04, 05, 07, 08, 0A, 0C, 0F, 10, 12. The others follow from
their neighbours. 09 and 0B are lengths in between that we did not read.

## 3. Still open

- Beat grid, report `2F`: sent as a count (two bytes, low first) and then
  `[beat in bar][24 bit milliseconds]`, high byte first, no lines appear. We draw
  them into the `2E` waveform instead. The picture shows only about every fifth or
  sixth column (150 a second), so lines need to be at least that wide. Possibly the unit wants something else first,
  such as the beat offset in the state report.
- The other views (SHIFT + PAGE) were not tried.
