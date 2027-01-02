# SpectreDeck guide

SpectreDeck lets two DJs play back to back over the internet, each on their own controller, with shared decks and a shared mixer. You each hear the full mix at home.

## What you need

- Two Windows PCs, each with a DJ controller. The DDJ-FLX10 is tested best. The README lists all supported models and how far each has been tried.
- The controller's driver from Pioneer DJ or AlphaTheta, if it has one. The DDJ-FLX10 needs it.
- The **same version of SpectreDeck on both PCs**.
- An ordinary internet connection. A network cable is better than Wi-Fi.
- Music: your rekordbox 6 or 7 library on the same PC, your VirtualDJ library, or simply folders with music files.

## Set up once

Do this a day before you play, not five minutes before.

1. Unpack the whole zip into a folder of your own and start `SpectreDeck.exe`. There is nothing to install.
2. Windows may say that it protected your PC, because the program is not signed. If you got the file from someone you trust, click **More info**, then **Run anyway**. To avoid the message, right-click the zip **before** unpacking it, choose **Properties**, tick **Unblock** and click OK.
3. **Close rekordbox.** It blocks the controller and the sound device.
4. Open **Preferences, Audio** and choose your sound device. Take the entry marked "ASIO driver" if your controller has one. Below it, "Headphone output found" should appear.
5. Keep the buffer at 3 ms. If you hear crackling, go to 5 or 10 ms.
6. Load a track and press Play. Check the master, then the headphones with a channel's CUE button.
7. Enter your DJ name under **Preferences, General**.

Your rekordbox library is only read, never changed. Hot cues and memory cues you set in SpectreDeck are saved, but in SpectreDeck's own file and not in rekordbox.

**VirtualDJ instead of rekordbox.** Point SpectreDeck at your VirtualDJ `database.xml` (under `Documents\VirtualDJ` or `AppData\Local\VirtualDJ`) in place of rekordbox's `master.db`, and it reads your VirtualDJ tracks, hot cues, loops and playlists the same way. It is only read, never changed, and needs no key. The track waveforms are drawn from the audio, so they look a little different from rekordbox's colouring but sit on the beat the same.

**Tracks without a beat grid.** Files you drop onto a deck, and tracks your library has not analysed, are measured by SpectreDeck itself: tempo, beats and the first beat of the bar. The first load takes about half a second longer. In the track list, missing tempos fill in as you scroll. Results are kept in SpectreDeck's own file, `%APPDATA%\SpectreDeck\analysis.jsonl`, never in your rekordbox or VirtualDJ library; delete that file to have everything measured again. A grid from your library comes first, and one you corrected yourself comes before both. Compared with rekordbox on 95 songs, the tempo agreed on 94 and the beats on about 9 in 10. When it is wrong, the grid mostly sits on the off-beat, so give a new track a quick look before you use Sync. It expects one steady tempo, so live-played music that drifts will not fit.

**Steady or dynamic tempo.** Some libraries let the BPM of a track change from beat to beat, and on ordinary club music that is often a wrong analysis. SpectreDeck therefore gives every track one BPM, which it measures itself where the library's grid is uneven. For music played by hand, choose Dynamic under Preferences, Analysis: then uneven grids are used as they are. This counts for tracks you load from then on. In a session, the setting of the DJ who loads the track counts for both.

**Recorded sets.** Tracks longer than 30 minutes are not analysed, as a set has no one tempo. They play as usual, without a small waveform in the track list. The limit is under Preferences, Analysis.

**Correcting a grid.** Press GRID, below the small waveform of a deck. In place of the pads you get:

| Button | What it does |
| --- | --- |
| ◀◀ ◀ ▶ ▶▶ | Moves the grid by 10 ms or 1 ms |
| BEAT | Puts the nearest beat at the playhead. Pause exactly on a kick first |
| ONE | Makes the beat nearest to the playhead the first of its bar (the red line) |
| +1/2 | Moves the grid by half a beat, for a grid that sits on the off-beat |
| The number | The track's own BPM. Click to type it, or drag |
| 1/2X, 2X | Halves or doubles the BPM |
| TAP | Tap along to the beat at least 8 times, then wait a moment. SpectreDeck finds the exact tempo and the beats near what you tapped |
| FIT | For beats that drift away over the track: put one in place with BEAT near the start, pause on a kick much later, press FIT |
| RESET | Back to the grid the track came with |

Everything also works while the track plays, and what the crowd hears does not jump. If a deck with SYNC on has its fader up, it goes along with the new grid only when you switch SYNC off and on or jump in the track. With the fader down it goes along at once.

In a session both of you have the same grid, whoever corrects it, and it is saved for both. Corrections are kept in `%APPDATA%\SpectreDeck\grids.jsonl`, never in rekordbox or VirtualDJ, and are found again when a file was moved or renamed.

**Original key and tempo.** Next to the title, the large numbers are the key and the BPM as you hear them. The small ones below are the track's own.

**Finding a place in the track.** Click or drag on the small waveform. A paused deck moves along, so you can look through the track in the big waveform. A playing deck plays on while you drag, and jumps once when you let go. To call it off, move the mouse well above or below the waveform before letting go.

**Your own library.** SPECTREDECK, above the playlists of your other DJ program, is yours to fill. Nothing in it touches rekordbox or VirtualDJ.

| To do this | Do that |
| --- | --- |
| New playlist, smart list or folder | The + beside SPECTREDECK, or right-click there |
| Add tracks | Drag them from the list onto a playlist, or right-click them and choose **Add to playlist**. Dropped onto the word SPECTREDECK, they become a new playlist |
| Select several tracks | Ctrl or SHIFT with a click, Ctrl A for all |
| Copy a playlist or a whole folder from rekordbox or VirtualDJ | Right-click it and choose **Copy to SpectreDeck**, or drag it there. The copy is independent from then on |
| Change the order | Sort by #, then drag the tracks. Playlists and folders can be dragged as well |
| Rename | F2, right-click, or a double-click. For a smart list the double-click opens its rules and its name |
| Take tracks out of a playlist | Delete. The files stay where they are |
| Undo | Ctrl Z, up to 30 steps |
| Add music files that no DJ program knows | Drop files or folders from Windows onto the browser, or use the + menu. Title, artist, key and tempo are read from the files, and SpectreDeck measures the tempo where there is none |

**Smart lists** fill themselves. Give them one or more rules, for example *genre contains drum* and *BPM from 170 to 176* and *key goes with 8A*. There are rules for title, artist, genre, folder, tempo, year, length, rating, key, when a track was added, and whether it has hot cues. They look through your whole collection, whichever program it came from, and are always up to date. While you edit the rules you see how many tracks fit. A smart list is named after its rules (*Drum, 170–176 BPM*) unless you type a name yourself.

The library is one file, `%APPDATA%\SpectreDeck\library.json`, with the version before it as `library.backup.json`.

**Your cues.** Hot cues and memory cues that you set or delete are kept in `%APPDATA%\SpectreDeck\cues.jsonl`. From then on, that track uses these in place of the ones in rekordbox or VirtualDJ. In a session they are saved on the computer of the DJ who changes them.

**The sign EDITED.** A track whose cues or beat grid you changed here has this sign in the list and on the deck, because rekordbox or VirtualDJ still shows its own. To go back to those, right-click the track and choose **Back to the cues and grid of rekordbox**. That works for several tracks at once, also while they are loaded, and can be undone. Tracks that are only in your SpectreDeck library have no sign, as there is no other version of them.

**Phrases.** SpectreDeck finds the parts of a track and marks them along the bottom of the waveforms: blue is a break, orange a build-up, red a drop, grey the intro and the outro. Dark red means that the track is loud from its very start. The big waveform also counts the beats to the next part, for example *DROP in 32*. This needs a correct beat grid, and follows when you correct it. It goes by the bass: a drop is where the bass comes back. In music without that, take the marks as a hint. You can switch them off under Preferences, View.

**Auto hot cues.** Press **AUTO** below the small waveform of a deck, or select tracks in the list, right-click and choose **Auto hot cues**. There you choose the places: on the drop, 64 or 32 beats before a drop, where a break begins, on the first beat.

- **Fill free pads** leaves your own hot cues alone and skips places that have one.
- **Replace all hot cues** starts afresh.

At most 8 are set. If there are more places, the drops after the longest breaks come first. **Undo** in the message at the bottom (or Ctrl Z) takes it back, also for many tracks at once. Compared with the hot cues a DJ had set by hand, the standard places hit about half of them to the beat, so look them over before you rely on them. Nothing is written to rekordbox or VirtualDJ.

**Reading the waveform.** Bass is red, the middle green and the hi-hats blue, as in rekordbox's RGB view. A kick is pure red, and everything at once is pink to white.

**Sizes.** Preferences, View sets the size of the whole interface, as do Ctrl with + and −; Ctrl 0 resets it. It gets as large as the window has room for. Drag the lower edge of the big waveforms to make them lower or higher, which gives the browser more or less room. The lower edge of the decks works the same way, and the mixer goes along. Push it up far enough and only the titles stay, as with **Large browser**. The line beside the playlists can be dragged as well. A double-click resets any of them.

## Play together

**One of you opens the session**

1. Click **Start a session**. After a few seconds an invite code appears.
2. Click **Copy code** and send it to the other DJ, for example by chat.
3. Leave SpectreDeck open and wait.

**The other one joins**

1. Click **Join a session**.
2. Paste the whole code and click **Join session**.

Both names then appear at the top, with the distance in milliseconds and "direct" or "through a relay".

Good to know:

- The code is for one session and one guest. After you leave or lose the connection, start a new session and send the new code.
- The code contains your internet address. Send it only to the DJ you play with, and don't post it in public.
- The guest takes over the host's booth. Whatever the guest had loaded before is replaced, so join first and load afterwards.
- It does not matter much who opens the session. If one of you ends up on a relay, try it the other way round.
- There is no voice chat in SpectreDeck. Use a call on your phone or another app.

## Port forwarding and firewall

**You don't need to forward a port.** SpectreDeck connects through a relay first and then looks for a direct path between the two of you. This works on most home connections. To help with that, it asks your router to open a port for the time of the session (UPnP, NAT-PMP or PCP). If you don't want that, switch it off under **Preferences, General**. Forwarding a port by hand would not help, because SpectreDeck uses a different port each time.

- If Windows asks whether SpectreDeck may use the network, allow it for private **and** public networks.
- If you clicked it away: Windows Security, Firewall & network protection, **Allow an app through firewall**, then add `SpectreDeck.exe`.

**"Direct" or "through a relay"?** Direct is what you want. It is normal to see "through a relay" for the first few seconds. If it stays that way, everything still works, but your moves reach the other DJ later and tracks take longer to arrive. The relays are public servers of the iroh project. They pass on encrypted data and cannot read it.

If it stays on the relay, try these in order:

1. Switch off any VPN on both PCs.
1. Allow UPnP in your router's settings, if it is switched off there. On a FRITZ!Box this is a setting for each device: allow this PC to open ports by itself.
2. Check the Windows firewall as above, and any other security program.
3. Use a home network instead of an office, hotel or university network. Those often block direct connections, and so do some mobile networks.
4. For the network admin: SpectreDeck needs outgoing UDP to any port, and HTTPS (port 443) to `*.iroh.link` for the relay.

## What to expect

**Your own decks react at once.** Nothing you do waits for the internet. The other DJ sees and hears your move a moment later: that is the number of milliseconds at the top.

**The beats stay together.** SpectreDeck does not stream sound. Both PCs play the same file themselves and only exchange what you do. When your partner starts a track, you hear it come in a few hundredths of a second into the music, already on the beat.

**Tracks are sent automatically, in both directions.** Load a track and your partner receives it. If your partner has the same track in their rekordbox library, SpectreDeck recognises it by its sound and uses their copy, so nothing needs to be sent. Different tags don't matter, but it must be the same file format and quality. A large WAV or a slow upload can take a while, and the deck shows the progress. Load the next track early. A received track is kept in memory only and is gone when SpectreDeck closes. Files up to 500 MB work, but tracks from streaming services do not.

**Instant doubles.** Press LOAD (or the selector that loads) twice in a row: the deck gets the other side's track at the same place and plays along. The deck has to be stopped.

**Loops.** After **IN**, the loop grows in the waveform until you press **OUT**. **EXIT** calls it off.

**Recording.** Press **REC** at the top. The recording begins once a track has played for 10 seconds, and it includes those seconds, so a quick sound check won't start it. Click again to stop, or let it stop by itself after 30 seconds of silence; the silence at the end is cut off. You'll find the FLAC file in the folder **SpectreDeck** in your **Music** folder; **Preferences, Recording** has the settings.

**Mouse.** Drag a track from the list onto a waveform or a deck to load it there. Hold the large waveform and drag it to move the track, like a platter. To unload a track, stop the deck, point at its artwork and click the eject sign.

**Keyboard.** You find this list under **Preferences, Keyboard** as well.

| Key | What it does |
| --- | --- |
| 1, 2, 3, 4 | Play or pause this deck |
| SHIFT + 1, 2, 3, 4 | Load the selected track on this deck |
| SHIFT + left or right arrow | Load it on the left or the right deck |
| Enter | Load it on a deck that is free, or open the playlist |
| Space | Large browser on or off |
| Ctrl F | Search. Enter or the down arrow leads into the list |
| Ctrl A | Select all tracks |
| F2 | Rename your playlist |
| Delete | Take tracks out of your playlist |
| Ctrl Z | Undo in your library, and automatic hot cues |
| Ctrl with +, − or 0 | Size of everything |

The number keys only work while you are not typing, for example in the search.

**Window.** SpectreDeck opens where you closed it, in the same size, and maximized if it was.

**Preview.** Click into a track's small waveform in the browser to listen from that point. It plays only in your own headphones; your partner and the master hear nothing. The button at its left plays from the start or stops. You can also put it on your controller: **Preferences, Controller, Assign a control**.

**Controller codes from rekordbox.** rekordbox comes with the maker's list of codes for each controller it supports. If rekordbox 6 or 7 is installed, SpectreDeck reads the list of your model by itself, so more of your buttons and lights work. Nothing needs to be set, and rekordbox stays closed.

**The wheel moves the track too far, or not far enough?** Under **Preferences, Controller, Wheel size** click **Measure**, turn one wheel 5 full turns by its edge, and click **Done, 5 turns**.

**Your MIDI changes from rekordbox.** If you assigned buttons differently in rekordbox, SpectreDeck uses the same assignments for that controller. It only reads them. You can switch this off under **Preferences, Controller**.

**One mixer, two sets of knobs.** When your partner moves a knob or fader, yours no longer matches it, because it cannot move by itself. When you move it, a sign in the middle of the screen shows which way to go. Turn it through the current value and it takes hold again. The sound never jumps.

**Colours.** Blue is you and lilac is your partner. You can each choose your own colour under **Preferences, General**, and the other one sees it too. Whatever your partner does pops up in large letters on that deck's waveform and lights up on the control itself. A nudge shows as arrows running along the platter. The browser shows which track they have selected. A bar in their colour beside a channel's CUE button means they have it in their headphones. You can switch off what you share about browsing and headphones under **Preferences, General**. The button there shows an example without a session.

**These are yours alone:** headphone CUE, MASTER CUE, headphone mix and level, and the master level.

**If the connection drops,** your decks keep playing on your side. Start a new session. The guest then gets the host's decks as they are at that moment.

**It remembers your setup.** Tempo range, pad pages, effects, levels and the open playlist come back next time. Hot cues and memory cues are kept as well.

## Good habits

- Agree on who does what: for example one brings in, the other one takes out.
- Keep Sync on for both decks. Beatmatching by ear works, but your partner hears your corrections slightly later.
- Only one of you should broadcast or record.

## If something is wrong

| What you see or hear | What to do |
| --- | --- |
| "No controller" at the top | Close rekordbox and other DJ software, then plug the controller in again |
| No sound, or the sound device does not open | Close rekordbox, choose the ASIO entry under Preferences, Audio |
| CUE lights up but the headphones stay silent | With ASIO, choose the headphone output under Preferences, Audio. Turn the headphone mix towards CUE. If it stays silent, press "Copy report" there and send us the text |
| Crackling, dull or broken sound | Look at "Interruptions" under Preferences, Audio. If the number grows, raise the buffer to 5 or 10 ms. Plug the controller straight into the PC, not into a hub, and use the laptop's charger |
| Sound but no CUE with an ASIO driver | Choose the Headphones output under Preferences, Audio. The DDJ-FLX6 and FLX4 work best without ASIO: take the normal entry with their name and Exclusive mode |
| Nothing in the headphones | Under Preferences, Audio choose the controller itself as sound device (the DDJ-FLX6 and FLX4 have no ASIO entry: take the normal one with their name) and switch on **Exclusive mode**. "Headphone output found" must appear below. Then press CUE on a channel, turn HEADPHONES MIX to CUE and raise HEADPHONES LEVEL |
| Library not opening | Point SpectreDeck to your rekordbox `master.db` (found automatically) or your VirtualDJ `database.xml` (one per drive, e.g. `E:\VirtualDJ\database.xml`) |
| A track has an orange "!" | Its file is missing. Connect the USB stick or drive it is on. If you moved the file, relocate it in rekordbox and open the playlist again |
| "That invite code is not complete" | Copy the code again with the button and paste all of it |
| "The other DJ could not be reached" | Is their session still open? Is it the newest code? Do you both have the same version? |
| "The connection is too unstable" | Use a cable instead of Wi-Fi, and stop downloads and uploads |
| It stays on "through a relay" | See "Port forwarding and firewall" |
| A knob does nothing | Turn it through the value on screen (orange mark) |
| The tempo slider does nothing after choosing a smaller range | Move it to its end, on the side of the current tempo. It catches there |
| The jog displays of the DDJ-FLX10 don't show the tempo range or loop length | Switch on **Like in rekordbox** under Preferences, Controller |
| The jog displays of the DDJ-FLX10 look wrong | Load the track again, or switch the displays off and on under Preferences, Controller |

## Using an XDJ-700

The XDJ-700 can play one deck. The mix still comes from another controller or from the mixer on the screen.

1. Connect the player to the computer with the USB cable, and install Pioneer DJ's driver for it if Windows doesn't find it.
2. On the player, touch **BROWSE (SEARCH)**, then **LINK**, and choose **CONTROL MODE**, then **USB MIDI**.
3. Under **Preferences, Controller, XDJ or CDJ player** choose the deck it plays. Beside another controller it starts on deck 3. (Over MIDI the player doesn't pass on the deck you pick on its own screen.)
4. In SpectreDeck, keep your other controller as the sound device. For deck 3 or 4, switch on **4 decks**.

Turn the selector to browse, press it to load. Touch **PERFORM** at the top right of the player's screen for hot cues, beat loops and memory cues. The player's screen shows nothing from SpectreDeck, and its buttons stay unlit, because SpectreDeck sends nothing to the player.

**Finer wheel and tempo slider (HID)**, under Preferences, Controller, is worth switching on. Over MIDI alone the player reports only the wheel's speed in small steps, and 128 steps of tempo. With this it also reports the exact wheel position and 2000 tempo steps. Leave the player in USB MIDI: the buttons still use that. If scratching moves too far or not far enough, use **Wheel size, Measure**.

## Reporting a problem

**Preferences, General, Copy report** puts everything we need on the clipboard: your sound device, the controller's messages, errors, and how the decks line up. Paste it into an [issue](https://github.com/medlish/SpectreDeck/issues). If the program closed by itself, open the log folder there and attach the newest file instead. SpectreDeck keeps the logs of the last ten starts in `%APPDATA%\SpectreDeck\logs`. They contain no track names, session codes or library key, and nothing is ever sent by itself.

**Your controller isn't fully supported?** Start SpectreDeck, use each button, knob and fader once in the order that the issue form "My controller" lists, and send the report. It shows which code each control has, and that is what we need to add it.
