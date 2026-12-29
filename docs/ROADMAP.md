# Roadmap

Major features for later. Nothing here is started.

## 1. SpectreDeck's own library

Create and manage a library in SpectreDeck itself:

- Folders and playlists
- Filtered or smart lists that fill themselves by rules
- And more of what belongs to managing a library

To keep in mind:

- The libraries of rekordbox and VirtualDJ stay read-only. Ours is kept in files of our own, like `analysis.jsonl` and `grids.jsonl` today.
- `Source` in `src/library.rs` is the place where a library plugs in. It can only read so far.

## 2. Auto hot cues

Place hot cues on a track automatically. Common places:

- 32 or 64 beats before a drop
- On the drop
- Where a break begins

With an option to overwrite the hot cues a track already has.

To keep in mind:

- Needs the track analysis: tempo, beats and bars (`src/beats.rs`) are there. Finding drops and breaks is not. `bar()` already looks for places where the sound changes, which is a start.
- A cue is only as good as the beat grid below it, so corrected grids count first.
- Hot cues are not saved yet: they come from the library, and changes last for the session. Keeping them needs a file of our own.
- Can be measured like the beat grids were: against the cues DJs have set in their own libraries.
