# Roadmap

Major features for later, in the order they are planned.

## 1. Vocals in the waveform

Mark where somebody sings, so that two vocals don't clash in a mix.

- Harder than phrases: a voice and a lead synth look much alike to simple measuring. Probably needs a small trained model that ships with the program. Its licence, its size and the time per track decide whether it is worth it.

## 2. Recommended tracks

Suggest what goes well with the track that is playing. How is still to be decided.

## 3. More controllers

What is popular beside Pioneer DJ, for example the Numark Mixtrack Platinum FX and the Traktor Kontrol S4 MK3.

- Controllers that send plain MIDI need a profile in `src/midi.rs`. Mixxx has mappings for many of them, which are GPL like SpectreDeck and can serve as a reference.
- The Kontrol S4 MK3 probably talks HID, not MIDI, and its wheels have motors. That is more work than a profile.
- Each one needs somebody who owns it and tries it out.

## Done

- Phrases in the waveform, and auto hot cues (0.17.0)
- SpectreDeck's own library with folders, playlists and smart lists (0.16.0)
