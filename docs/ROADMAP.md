# Roadmap

Major features for later, in the order they are planned.

## 1. Phrases in the waveform

Find breaks, build-ups and drops, and mark them in the small and the large waveform.

- Needs the track analysis: tempo, beats and bars (`src/beats.rs`) are there. `bar()` already looks for places where the sound changes, which is a start.
- A phrase is only as good as the beat grid below it, so corrected grids count first.
- Can be measured like the beat grids were: against the cues DJs have set in their own libraries.

## 2. Auto hot cues

Place hot cues on a track automatically, from its phrases. Common places:

- 32 or 64 beats before a drop
- On the drop
- Where a break begins

With an option to overwrite the hot cues a track already has.

- Cues are kept in a file of our own already (`src/cues.rs`).

## 3. Vocals in the waveform

Mark where somebody sings, so that two vocals don't clash in a mix.

- Harder than phrases: a voice and a lead synth look much alike to simple measuring. Probably needs a small trained model that ships with the program. Its licence, its size and the time per track decide whether it is worth it.

## 4. Recommended tracks

Suggest what goes well with the track that is playing. How is still to be decided.

## 5. More controllers

What is popular beside Pioneer DJ, for example the Numark Mixtrack Platinum FX and the Traktor Kontrol S4 MK3.

- Controllers that send plain MIDI need a profile in `src/midi.rs`. Mixxx has mappings for many of them, which are GPL like SpectreDeck and can serve as a reference.
- The Kontrol S4 MK3 probably talks HID, not MIDI, and its wheels have motors. That is more work than a profile.
- Each one needs somebody who owns it and tries it out.

## Done

- SpectreDeck's own library with folders, playlists and smart lists (0.16.0)
