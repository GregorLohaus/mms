# Arranging

## Playing

**Space** plays from the remembered play position, a flag on the arranger's ruler: where the ruler, or the time tool in the arranger or an editor, was last clicked, or the start of the clip last clicked with the select tool. Other clicks with the select tool leave both it and the playhead be. **Shift+Space** plays on from wherever the playhead is, as it was left. Either pauses while playing.

Sources: [transport](../src/session.rs).

## Project files and history

Opened without a file, mms shows First Light, a song made with its own tools to play, take apart and build on: its instruments, note effects, returns, automation, animation and launcher are all in it. Save As keeps a changed one.

A project is an `.mmsp` file: the project with what was selected, its undo history, the states of its plugins and the media it uses. Each open project has a tab of its own.

The history can be checked: an agent's `project` `check_history` takes every step again from an empty project and compares what that makes with the project as it is, but for the states of plugins. It can't be done in a project that was shared, as one's own steps don't make it alone.

Sources: [document lifecycle](../src/app.rs), [archive format and saving](../src/file/mod.rs), [history](../src/history.rs).

## Tracks, selection and editing the arrangement

Edits of the arrangement work on the time selection where there is one, which goes over the clips picked:

- **Split** cuts the clips on its tracks at both ends of it and picks those inside. Without one it cuts the clips picked at the playhead, or with none picked those of the selected track there.
- **Delete** takes away what is in it, cutting the clips that reach out of it. It leaves a gap.
- **Duplicate** puts copies right after it on the same tracks, moving nothing aside, and the selection goes on to them.
- **Join** (Cmd+J in the arranger and the clip editor) makes the clips in it one of exactly that range on each of its tracks. Where none of the tracks has a clip there, each gets an empty MIDI clip; groups hold none, and a muted clip there is not covered up.

In the note editor the pen shows, faintly, the note a click would draw where the pointer is over no note (on its row, from the grid step it is in, as long as the last note drawn or picked), and its right button erases as the eraser does: a right-click the note under it, a right-drag each note it crosses. The brush draws a note as long as a step of the grid in every step it is dragged over (sixteenths with the grid off), and erases with its right button too.

Q (Quantize), A (Arpeggiate), L (Legato), S (Slide), T (Strum), H (Humanize) and C (Slice, which cuts notes into steps of a length) work on the picked notes, those in the selected time or all there are. The key opens how it is to be done, with what comes of it shown over the notes; the same key again, Enter or a click elsewhere writes it, Escape doesn't. It opens as it was last set. **Make It a Layer** there has a note layer do it instead, which changes what plays and leaves the notes as they are written; each kind of layer also has a shortcut of its own, to which no keys are assigned until you give it some.

A clip clicked in the arranger while the editor shows it gives the editor its shortcuts, and the arranger those the editor has nothing to do with: Cmd+A picks every note, Delete deletes the picked notes or, with none picked, the clip. Notes copied or cut in one clip are pasted into another at the selected time, else at the playhead, else where the clip begins.

Under the notes are the bars of their velocity or pan. A bar grabbed stays in hand until it is let go, wherever the pointer goes, and that of a picked note moves those of all picked notes by as much; a drag that starts beside the bars draws the values across them. With Shift held a drag goes over the notes of each chord: velocities ramp from the lowest note to the highest, and pans go apart, the low notes to one side and the high ones to the other. Where no notes picked start together it goes over them from the first to the last.

Cmd+Shift-dragging a note of a chord sideways strums it, off the grid: the note follows the pointer, the one at the far end of the chord stays, and those between are spread out evenly. Several picked chords are strummed alike, and one that was strummed can be again. The notes end where they did. Both drags' keys can be changed in the shortcut list.

Keys given to a shortcut are taken from the one that had them, where both would hear them. One without keys is told by its colour in the list.

A in the arranger opens the automation lanes of every track that has some, the master's too, or closes them when all are open; a track's own **A** button does it for that track. Each is a step of the history.

| Grid | Beats |
| --- | --- |
| `Off` | Disabled |
| `Auto` | Follows each view's zoom (below) |
| `1/1` | 4 |
| `1/2` | 2 |
| `1/4` | 1 |
| `1/8` | 0.5 |
| `1/16` | 0.25 |
| `1/32` | 0.125 |

A `D` after a value makes it dotted, a `T` a triplet (`1/8T`). The **Auto** grid (also in the transport's Grid menu), the one mms starts with, changes with the zoom: each view (the arranger, the clip and automation editors) snaps to the finest note value, from a whole note to a 32nd, whose lines stand at least 24 points apart there. Finer and coarser (Cmd+1 and Cmd+2) make an automatic grid's lines denser or sparser, two steps either way, each halving or doubling that spacing. Recording's input quantize, the paint view's frame keys and what agents quantize snap to it as the arranger shows it.

Sources: [operations](../src/ops.rs), [project edits](../src/model/mod.rs), [selection and snap](../src/session.rs).

### The mixer

A strip for each track, group and return, and the master's at the end: its input and monitoring, sends, pan, fader, meter and switches (phase, mute, solo, record arm). A click on a strip selects its track. In a panel wider than tall the strips stand side by side; in one taller than wide, as down a side of the window, they lie one under another, fader and meter across them, with the master and its goniometer at the bottom.

Sources: [mixer](../src/ui/mixer.rs), [input and monitoring](../src/ui/track_input.rs), [sends](../src/ui/sends.rs).

### Bouncing

What is selected, clips or a time range on tracks, is rendered to a file, which plays from then on, in one step of the history.

| | Bounce in Place (Pre-FX) | Bounce Post-FX |
|---|---|---|
| Shortcut | Cmd+B | Cmd+Shift+B |
| Takes | MIDI clips | MIDI and audio clips that aren't muted |
| Renders | what the note effects and the instrument make of it | what comes out of all of the track's devices, effects and their automation included, before its fader |
| Goes | where the clip was, through the effects | on a new track right below, called as the track with (Bounce) after it, with the same volume, pan, sends, group, colour and their automation, and no devices |
| What it was made of | is gone from there | stays, muted |
| Ends | with the clip | when its echoes and reverb are no longer heard; one that goes on for 30 seconds fades there |

- What the track's effects are keyed by, on other tracks, plays as in the song, 4 seconds ahead of the bounce, so a ducked bass is bounced ducked. What the track takes in from an input or another track isn't in it, and goes on where it was.
- Clips that follow each other become one, as do those whose tail goes on into the next; the others stay apart.
- What listened to all the track plays (a sidechain, a modulator, another track's input) listens to the new one, if nothing is left to be heard on the old. The status line says which tracks still listen to the old, and what else isn't as it was.
- Nothing is lost of what is louder than full scale, and a clip that plays its file from its beginning has all of its attack.

Sources: [bouncing](../src/bounce.rs), [waiting for plugins that still load](../src/audio/ready.rs).

### Return tracks and sends

A return is a track that plays what others send to it, through audio effects of its own, so that many tracks share one reverb. It takes no clips, notes or input and stands in no group. **+ Return** at the top left of the arranger, or **+** beside the returns in the mixer, adds one; there can be any number. Returns are always the last tracks: at the bottom of the arranger, over the master, and at the right end of the mixer.

Every track, group and return has a send for each return: how much of it goes there, from off to +6 dB, and whether it is taken after its fader, as one starts out, so turned down with the track, or before it (**P** beside its knob). They are on each strip of the mixer and, for the selected track, in the first card of the device panel. A send's amount is automated and modulated as the volume is: right-click its knob. A return can send to the other returns, as long as nothing comes back round to where it was: where it would, there is no send.

- A muted track sends nothing, before its fader either. A soloed track is heard with the returns it sends to. A soloed return is heard alone, with what is sent to it from everywhere, though the tracks themselves aren't heard.
- A late device (a look-ahead, a plugin with latency) in a return, a group or a track holds back whatever is mixed with it by as much, so all that is summed is in step to the sample.
- A track's copy sends as it does. Removing a return takes what is sent to it away as well, with its automation and modulation, in one step of the history.
- What a return still plays after its tracks have ended is in a rendered file as every device's tail is.

Sources: [returns](../src/model/returns.rs), [what goes where, in which order and how late](../src/model/graph.rs), [mixing](../src/audio/render.rs), [on several threads](../src/audio/crew.rs), [resting devices](../src/audio/rest.rs) and [plugins](../src/plugin/resting.rs).

Tracks play on as many threads as the computer runs at once, or as many as Settings → Audio → Threads says, and sound the same on any number. That is the most: playing uses no more of them than make it faster, trying now and then with fewer or more; one that finds nothing to play for longer than a moment sleeps, so that what else the computer does, as a plugin still loading its sounds, finds a core and doesn't hold up the song; and what is worked out on the side (what a Visualizer shows where the song stands) takes a quarter of them that give way to all else. A built-in device that nothing goes into and nothing comes out of rests, whether the song plays or not, once what is left in it (echoes, a tail, a release) can no longer be heard; a moon in its header says so. A Beat Repeat makes up for what it missed when it wakes. What follows the song by itself goes on while it plays: an Acid Synth's sequencer, a Freeze that is on, a Saturator's hiss.

A plugin rests as well, an instrument after 5 seconds with nothing given to it and nothing heard of it, an effect after 10, one that says it needs no running (CLAP) after 1, and none before the tail it tells of is over. While it rests it is still run for a moment 12 times a second, so that automation, the song's place and what is done in its window reach it, and it is awake for the first note or sample that comes. It doesn't rest while a note is held, while its window is open, if its tail has no end, nor ever again once it was heard after it was let rest: it plays by itself.

### Taking sound from another track

A track's input can be the sound of another track, a group and a return among them, or what comes out of any one device on it, however deep: a device in its chain, a pad of a Drum Machine, a band, a layer, a device in the chain on one of those. It is listened in on, so it goes on where it went before as well. The track that takes it treats it as any other input: it is heard as its Monitoring says (Auto, while it is armed; In, always), goes through the track's devices, sends and meter, and is [recorded](recording.md#audio-recording). A device's sidechain is picked from the same sources: those on the other tracks, and on its own [what comes before it](#keyed-from-its-own-track); what a [modulator follows](devices.md#modulators-that-follow-a-sound) and a [Visualizer](effects.md#visualizer) draws from all of them.

The input's menu lists the tracks under **From a Track**. One picks a track with a click, or goes on into what is in it: Before Devices, After Fader, then its devices in their order, a device's outputs, the devices in the chain on each. The track then says where its sound comes from on its input, in its header and its strip, with the whole way there on hover.

| Source | What it is |
| --- | --- |
| A track | What comes out of its devices, before its volume, pan and mute: a group's is all that is in it through the group's effects, a return's what is sent to it through its own. |
| After Fader | The same after them. |
| Before Devices | What goes into its devices: its clips and the input it lets through, or what plays into a group or a return. |
| An audio effect | What it makes of everything that comes to it. One that is off, or a plugin that isn't installed here and has nothing standing in for it, gives what comes to it. |
| An instrument | Its own sound, without the clips and instruments it plays beside. One that is off is silent. |
| An output (pad, band, layer) | What comes out of the chain on it, after its level and pan, muted or not. |

- Muting a track silences After Fader and leaves the rest as it is, so a track can be heard only through what takes its sound. A solo elsewhere changes nothing about what is taken; the track that takes it, soloed, is heard with it, while the track it is from isn't heard itself.
- What is late (behind a look-ahead or a plugin with latency) is in step to the sample with all the track that takes it plays beside it, and with the rest of the mix. An input that isn't heard makes nothing late.
- A source is the same one wherever it is moved, whatever it is called. A track copied together with the one it takes from takes from that one's copy. When its device or track is removed, or a Drum Machine's or layer device's chain with it, the input goes back to None in the same step of the history, and undoing that brings both back.
- A track can't take what its own sound gets to: itself, its group, a return it sends to, a track that takes from it. Those aren't offered. A track put in a group it takes from lets go of it, and a return whose sound a track takes isn't there to send to from it.
- Rendered files have it as it is heard. Notes, pictures and the master are no sources.

A sidechain keys the Compressor, the De-esser, the Ducker, the Gate, the Dynamic EQ, the Auto Filter, the Frequency Shifter (in Ring), the Vocoder, the Audio Script and audio plugins.

#### Keyed from its own track

On its own track a device can be keyed by whatever has come out before it plays: Before Devices, the devices ahead of it in the chain and their outputs, and, in a parallel chain, what is before it there and the other outputs of the same device with all that is on them. So in an Audio Layer with the kick as it is on one layer and a Delay and a Reverb on the other, a Ducker after those makes room for the kick, keyed by the dry layer; and a pad of a Drum Machine ducks another. What would go round in a loop isn't offered: what comes after the device, its own output, what is itself keyed by one of those. Chains play in the order their keys need, and the sound waits for a key from beside it that comes later (behind a look-ahead, say), so the two meet to the sample. That makes the track later only where the chain that waits is the slowest then. A device moved ahead of what keys it lets go of it, in the same step of the history.

An agent finds the sources with `get_library` `audio_sources`, each track with what is in it, or with `device` only what can key that one. It names one by its key, which stays the same wherever the source is moved: `before:1`, `track:1`, `fader:1`, `device:4`, or `output:4:1` for the first output of device 4.

Sources: [what there is to take](../src/model/source.rs), [what keys a device from its own track](../src/model/keys.rs), [listening in](../src/audio/tap.rs), [the menu](../src/ui/sources.rs).

## Hearing notes in the piano roll

A key clicked at the piano roll's left plays for as long as it is held, and dragging over the keys plays each. A note is heard as well while it is drawn, clicked or dragged, at its own velocity, each pitch it is dragged over in turn; of several dragged together, the one grabbed. They play live on the clip's track, through its devices, as a key of a MIDI keyboard does, also where another track's device editor is open. While recording, keys are recorded, and drawn and dragged notes are not heard.

## Folding the piano roll

The editor's **Fold** switch (F) shows only the rows that matter, in clip and timeline view: the notes an instrument on the track names (a Drum Machine's pads and patterns, labelled with their names), else the scale's notes at the playhead, and always the notes there are, so none is hidden. Notes dragged up or down move a row at a time. A note's pitch curve goes through the rows shown: over a row where it has that row's pitch, and in between where rows are left out.

The editor's timeline view shows every clip of the tracks selected in the arranger (a group's members' too), whatever clips or time range are selected. In timeline view the editor follows the arranger's time: zoomed and scrolled with it, either way, each beat where the arranger has it across the screen, so docked under it they line up. In a window, or docked beside the arranger, it starts at the beat the arranger starts at instead, wherever it is on the screen. The arranger's grid shows the song's swing on its own lines: those the swing moves are drawn where they are heard, tinted. It adds none, so a grid coarser than the swing's steps shows straight. Audio and video clips draw their waves as they sound, through their slices' fades and crossfades and their own fades. Cmd+D on an audio, video or drawn clip open on its own duplicates it after itself; with a time range in it, the range plays again right after the range, as MIDI's does. A range duplicated or pasted past a looped clip's loop grows the loop to take it in. In timeline view a looped MIDI clip's pass under the pointer is the one edited, every pass showing the change. The master has a row of its own in the arranger, under every track, with its **A** button and its automation lanes under it (Show Volume or Pan Automation in its menu); it holds no clips, and a clip or file dropped on it goes on a new track. An automation lane in the arranger moves its points where they are; new points are drawn there with the pen, and a click with the select tool opens the lane in the automation editor. Tracks have an **Ø** button (in the arranger's header and the mixer) that inverts the track's output after its fader. What the instruments play at random (the Kick Synth's noise click, the Drum Synth's noise and snares, the Polysynth's unison phases, noise and grains) is drawn from each note, from where it falls in the song and its pitch, and the Polysynth's chorus and the Kick Synth's crush keep time with the song's audio, so a copy of a track plays exactly what it does: inverted, it cancels it, and a render plays as it did live. In timeline view looped clips mark where each pass begins, a faint dashed line from a notch at the top. Clicking a clip, an automation lane or a track in the arranger (or a strip in the mixer) opens its editor in another panel that has it as a tab, never in place of the view clicked in: with no other panel to show it, it is ready there when its tab is opened. Shift-clicking a track only adds it to the selection, or takes it out, and leaves the other panel showing what it did.

## How a clip builds what it plays

A clip plays its own timeline, its **content**, from its offset, and may loop a region of it. Every kind of clip is made of the same things:

- **Slices** cut the content into pieces. Each plays a stretch of the clip's **material**, forwards or backwards, with fades or crossfades. Where no slice is, the clip is silent. An unsliced clip is one slice playing all of its material as it is.
- **Fades** of the clip itself are at its edges. Looped, they go over all of its passes, and its loop has others, at which every pass fades in and out, wherever the clip is cut or made longer.
- A **loop** turned on (by the clip's edge in the arranger, the Loop switch, an agent, or the launcher, which plays a clip round and round) goes round in whole musical steps, so that each pass comes in time whatever the length of a sample: a kick of 1.0054 beats every beat. A length that is a note value, dotted and triplets too, stays as it is. Else it is the bars that fit where less than a quarter of one is left over, as a tail is, the nearest beat, or under a beat the nearest half, quarter, eighth and so on. A loop longer than the file has silence at its end, a shorter one cuts its tail. With Option held, or the grid off, it is just as long as what the clip plays, and the loop's own edges and lengths can be anything.
- **Material** is what slices play: a MIDI clip's notes, a drawing's frames, a stretch of an audio or video file. A clip keeps its material on one timeline, and each slice points at a stretch of it.
- Placing a slice over others cuts them back or splits them, as clips do on a track. **Duplicate** makes a slice sharing the original's material: editing a note heard through either changes both. **Copy and paste** sliced into the clip they came from makes linked slices too, playing the same material; pasted into another clip, which can't share it, they get a copy of their own. For a file the copy is the same stretch of the file, so a file's slices paste only into a clip of that file. **Unlink** gives a slice (or every one picked) a copy of its own; **Link** makes the picked slices play what the right-clicked one plays, sharing its material from then on. A note drawn where no slice is, or a frame painted there, gets a new slice filling the gap, with material of its own. **Join** (Cmd+J) makes the picked slices one slice: slices that play on from each other (each the next stretch of the same material, the same way) as they are; a MIDI clip's others as what they play, set down as material of its own; a drawing's only when they play on from each other. A sound's that don't are written to a file when all of the clip's are picked, or when the time they are in is selected (see Join Range).

**How loud** an audio or video clip is of its own, from off to +48 dB: Cmd+Shift-drag its middle up or down, in the arranger or the audio editor, by tenths of a dB, which show beside the pointer while the wave follows. In a sliced clip it is the slice under the pointer that changes, on top of the clip's gain; of several clips or slices picked all change by as much. The clip's settings have a row for each.

**Which part** a clip plays: Shift-drag its middle, in the arranger or the audio editor, and what it plays moves under it while the clip stays where it is and as long as it is, as far as there is more of its file, notes or drawings, on the grid or with Option freely. A sliced clip's slices go along as one; a looped clip starts elsewhere in its loop, which stays. Several clips picked go together, each as far as it can. Over the sound of a sliced clip in the editor, and in the strip, it is the slice there that slips. Open on its own a clip's content stays in sight, and what the clip shows of it is what moves.

**Fades** at a clip's ends are dragged in the arranger, by the dots under its title, which show in a clip selected or pointed at that has room for them: on the grid or with Option freely, as far as the other fade, and all clips picked by as much. They go over everything the clip plays, however often it loops. A looped clip has others for its loop, heard in every pass, which are the ones set in the audio editor's lane; the clip's settings have rows for both (**Clip fade** and **Loop fade**). Without a loop they are the same fades, wherever they are set. A clip that starts to loop keeps its fades at its ends; one that stops keeps its loop's where it has none there. Splitting or trimming leaves no fade at the cut.

At a clip's own start and end there is one fade, the clip's, also where a slice starts or ends there: it is set in the lane, and the slice's in the strip are those at its other edges.

In the strip of slices, a slice dragged moves (within the clip's content); Shift-dragged it plays another part of its material where it is (by whole steps of the grid; with Option as well, freely); the dots along its top drag fades and the diamonds along its bottom, where two meet, crossfades, their ends landing on the grid unless Option is held. A crossfade goes as far to either side of the cut, but where a slice has no more of its material to play there: then it is on the other side, and with none on either there is none, which the status line says. Dragging the edge where two slices meet moves it, on over the next slices when dragged past the other's end, one getting longer as the other gets shorter. A slice's free edge can be dragged over the slices beside it, which give way as they would under a moved slice, and come back if it is dragged back before letting go. Dragged past where the material starts or ends, a slice plays what lies there: more of the file where the clip leaves it out, or silence.

In the note editor the slice tool cuts notes: a click cuts the note under it, and a line dragged across notes cuts each where it crosses it. Shift-click cuts the clip into slices instead.

A MIDI clip builds what it plays in this order: **takes → comp → slices → layers → loop**.

- **Takes** are the raw material. The drawn notes are take 0, and each loop-recording pass adds a take.
- The **comp** picks which take plays over each range of the content. Where it picks none, the drawn notes play. Nothing is copied: picking a range only chooses, and a note held across a range another take has sounds again after it. A note lengthened in the editor past where its take plays takes its take along: the comp picks that take as far as the note now reaches, so it is heard as drawn.
- **Slices** arrange the comped notes. A note drawn or edited in the editor goes into the take the comp plays where it starts, through the slice it is heard in, so every slice playing that part has it; lengthened past the end of that slice, it is heard to the slice's end. Dragging the end of a picked note makes all the picked ones longer by as much; with Shift it stretches them together, as a clip of sound is stretched: from where the first starts, the notes and the gaps between them grow or shrink by the same factor, and the dragged end stays on the grid. Its MPE curves are the note's too: drawn over a note a slice plays only part of (neither its start nor its end, say) or plays backwards, they go into just that stretch of the note, the rest of its curve staying as it was; linked slices share them as they share the notes. A note drawn where no slice is gets a new slice filling the gap, with material of its own.
- **Layers** (quantize, arpeggiate, legato, slide, strum, humanize) belong to the clip, each over a range of its content, and rework in order what the slices play. They are edited in the clip editor only. Applying a layer writes its result into an unsliced clip's notes, in the takes they come from. For a sliced clip it writes the result as a slice of its own over the layer's range.
- The **loop** repeats a region of the content as all of that plays it. The arrangement draws what a clip plays, after its layers.

A time range selected inside clips (the time tool in the editor) works on what plays there, over as many slices, and gaps between them, as it runs over. A gap in it is copied as silence. A crossfade between two slices in it goes with it; one at its edge doesn't:

| Keys | What it does |
| --- | --- |
| Cmd+C | Copies the range: as it plays (notes or frames, written) and as slices with what they play, with the layers over it. |
| Cmd+X | Cuts the range: copies it as Cmd+C does and deletes it as Delete does, one step in the history. |
| Cmd+Shift+X | Cuts the range sliced: copies it as Cmd+C does and leaves a gap there between the slices either side. What they play stays as it is, so slices elsewhere playing the same part keep it. Whichever way it was cut, Cmd+V pastes it as written and Cmd+Shift+V sliced. |
| Cmd+V | Pastes as written at the start of the time selection, else the playhead: notes or frames over the ones starting there, through any slices there (a gap gets a slice of its own, a note over where slices meet goes into each its part, and slices there playing the same material get their own). A slice starting there plays a note held into it from earlier in what it plays as starting with it: only the part of that note the slice plays there gives way, and the rest of it plays as before wherever else it is heard. Notes pasted into the unsliced clip they were copied from go into the takes they played from, and the comp picks those takes over the pasted range, so what plays there is what was pasted (the takes that played there before keep their notes); into another clip they go into the take its comp plays there. A file can't be written, so audio and video paste sliced. |
| Cmd+Shift+V | Pastes sliced, over what is there: into the clip it was copied from, linked slices playing the same material (Unlink gives them their own); into another clip, slices with a copy of their own. |
| Delete | Makes the range silent, the clip staying one clip as long as it was. Notes there are deleted, the ones that cross its edges cut: in a sliced clip from what each slice plays there, which the slices playing the same part lose with it. A drawing shows nothing there. An audio or video file can't be written, so its clip is sliced around the range, with no slice in it. In a looped clip every pass is silent there. A range over all an audio or video clip plays is taken out of the clip instead; one over a whole pass of its loop, which leaves nothing in any pass, takes the clip away. |
| Cmd+D | Duplicates the range as written, right after it, over what was there, as copying and pasting it there would: notes go into the takes they played from, which the comp then picks over the copy. |
| Cmd+Shift+D | Duplicates the range sliced: cuts it into slices and places linked copies right after it, playing the same material. |

The timeline view has a shortcut bar of its own, of what works on whatever clips are there; where there are notes, the note editor's shortcuts follow in it.

In the timeline view a range can run over the passes of a loop and over several clips and tracks:

- What is done in one pass of a loop is done to the loop, so every pass has it.
- Copy, Cut and Duplicate take everything heard in the range, on every track it is on, with silence where nothing plays.
- Join Range (Cmd+J) makes what is heard in the range one new clip of exactly that time on each track, in place, also within one clip; what lies before and after stays clips of their own. Clips that play different files, or time one differently, can't be one, and a range where a file's clip is silent isn't joined. Within one clip it is its slices that become one: a sound's that don't play on from each other (cut out, moved, played backwards) are written as they are heard to a new file, which the clip then plays, with its gain, fades and stretching still its own. That goes on in the background, and is one step to take back. A video's stay slices.
- Reverse (Shift+R) within one pass of one clip turns that part of the clip around. Over several passes or clips it joins them first and plays the new clip backwards as a whole; clips that can't be one turn around each, the last first.
- Pasting and duplicating put each part into the clip that is there. One reaching past the end of a loop makes the loop longer, and the range is then selected where it is heard. A clip that ends before the copy does gets longer over the free time after it, up to the next clip, which has the rest.
- Where no clip is, and where what is pasted plays another file than the clip there, it becomes clips of its own.

A clip open on its own takes only what can play in it. Join Range makes a new clip of the range there too, which is then open.

Copying and pasting clips, time and slices use mms's own clipboard and leave the system's as it was: Cmd+V pastes whatever the system clipboard holds.

While notes are picked, Delete (or Backspace) and Cmd+D are theirs: they delete or duplicate only the picked notes, and the range stays as it was.

Notes' expression curves (MPE: pitch slide, pressure, timbre) are drawn over them in the editor. They are edited only in **MPE** mode: the MPE button in the editor's header, or E in the editor (Escape leaves it). There, clicks on a note add, move and shape the shown curve's points while the notes hold still. Outside it the curves only show, and clicks select, move and resize the notes.

## The notes sung in an audio clip

The editor's **Pitch** view (beside Timeline and Clip in its header, for audio clips and the sound of video ones) shows what is sung or played in a clip as notes to edit: one voice at a time, a singer, a bass, a lead. Each note is a bar as thick as it is loud, on the piano roll's rows with the song's scale on them, with the pitch it goes through drawn over it and the clip's sound under it. Notes are found in the background the first time a file is looked at. Breath, consonants, chords and drums have none.

- **Dragged** up or down, a note goes to the notes of the song's scale, or to semitones, as the panel's Scale / Semitones says; with Option it goes freely. Several picked (Shift-click, or a box drawn round them) go together, each to its own nearest note. A dragged note is heard as the song or the clip plays, moments later.
- The panel beside sets what is **picked**: how far it is moved; how much is left of its **Drift** (how it wanders off its pitch) and of its **Vibrato**, from none to twice as much; its **Formants**, which stay where they are when a note moves and are moved only here; and its **Gain**.
- **Correct** pulls the picked notes, or all if none is, the given Amount of the way to the nearest note, and takes as much Drift out of them.
- The **slice tool** cuts a note in two where it was found as one, and **Join** makes one of several. **Reset** puts notes back as they were sung and found.

| Keys | What they do |
| --- | --- |
| Up, Down | Moves the picked notes to the next semitone |
| Shift+Up, Shift+Down | Moves them an octave |
| Option+Up, Option+Down | Moves them a tenth of a semitone |
| Q | Corrects the picked notes, or all |
| Cmd+J | Joins the picked notes |
| Delete | Puts the picked notes back as they were |
| Cmd+A, Escape | Picks all, none |

The file stays as it is. What was changed is the clip's, in seconds of its file, so it is where it was in the sound however the clip is stretched, sliced, reversed, looped or launched, and at any tempo; copies of the clip have it, and each take has its own. Slices pasted into another clip of the same file are sung as that clip has them. Two clips that have the same notes at different pitches can't be joined.

An edited clip plays from a copy of its file's sound, just as long, in which the changed notes are made anew by moving the voice's own periods (PSOLA, as in the Pitch Correct, which has the same detector and the same grains; here all of the file is known ahead). The clip's ordinary playback reads it in place of the file, so an edited clip costs no more to play, comes no later, and is exported as it is heard. What wasn't changed is the file's to the bit, consonants and breath between the notes too. An export waits for what is still being made; playback goes on with what was made last.

Sources: [detection](../src/audio/melody.rs), [the edited sound](../src/audio/retune.rs), [periods and grains](../src/audio/psola.rs), [a clip's notes](../src/model/melody.rs), [view](../src/ui/pitch_view.rs).

## Clip bank

The Clip Bank panel keeps the latest version of every clip that has been on the timeline, of every kind (MIDI, audio, video and animation), also once it is deleted from there. It isn't in the built-in layouts: add it with Panels, as any other panel. Clips with the same in them (duplicates, pasted copies, linked clips) are one entry, however long each is and wherever it is trimmed, so a loop duplicated sixteen times shows once, and copies of it cut to four, six and eight bars show once too, as the copy changed last is; an entry is made anew as its clip is edited, trimmed, renamed or recoloured, while a copy that is edited becomes an entry of its own and the one it was copied from stays. The entries are listed under the track their clip was last on, in the order of the tracks, each with what kind of clip it is, its name, its length and a small picture of its notes, wave, frames or drawings; those of tracks that are gone come last, under Deleted Tracks, by the name the track had. A track's entries fold away with the arrow before its name. The field under the panel's title searches the bank: it keeps the entries with what is typed in their clip's name, their kind (MIDI, Audio, Video, Animation) or their track's name, whatever the case, and shows them in folded tracks too.

Drag an entry onto the arranger to put its clip there as a new clip, on the track under the pointer at the beat the grid snaps to, or on a new track below the last; double-click one (or Place at Playhead in its menu) to put it at the playhead on the track it is listed under, whichever is selected, or on a new one where that track is gone; the status says where it went. Remove from Bank in its menu, or Remove in the panel's title with one chosen, takes it out of the bank; it stays out until its clip is edited again.

The bank is part of the project: it is saved in the `.mmsp`, with the media of the audio and video clips in it whether they are on the timeline or not, and it is shared in a session as the rest of the project is. It is brought up to date as part of each step of the history, with the clips that step made or changed, so Undo takes back what a step put into it too: taking back the step that made a clip takes its entry out again, while taking back a deletion leaves the bank as it is. Taking an entry out and putting one on the timeline are steps of their own.

Sources: [the bank](../src/model/bank.rs), [the panel](../src/ui/bank.rs).

## Clip launcher

The Clip Launcher panel plays clips of the bank as a performance: a grid with a column for each track across the top, in the order of the tracks with their names and colours, and rows of slots going down, eight at first and one empty row always below the last one filled; + under the last row adds one, and − takes the last away while it and the row left below the clips are empty. It is laid out as a table: its cells share their lines, and the heads across the top and the rows' numbers down its start stay in view as it scrolls. It isn't in the built-in layouts: add it with Panels.

A slot holds a clip of its own, a copy of a bank entry's, so it plays what that entry was, of any kind: MIDI, audio, video or animation. Drag an entry of the Clip Bank onto a slot, empty or full, to put its clip there; or click an empty slot (right-click a full one) for a list of the bank's entries under their tracks, with a field to search them as the Clip Bank's does, and pick one; a full slot's list also has Open in Editor and Clear Slot. Drag a slot onto another to move its clip there, or hold the copy modifier (Cmd/Ctrl) to copy it. A group's column holds no clips and is a slim one: a band in the group's colour, with its name, reaches from it over the columns of its tracks, and a click on the band selects the group. Its head has a fold arrow: folded, its tracks' columns are left out of the launcher. Groups are unfolded there at first, and folding them there and in the arranger are apart from each other, so a group folded in the arranger still shows its tracks' columns. Which clip is in which slot is part of the project: it is saved in the `.mmsp` with the media of its audio and video clips, shared in a session, and each change is a step of the history. Deleting a track takes its slots with it, and Undo brings them back.

Click a full slot to launch it: it plays from the next bar (or what Quantize in the panel's title says: none, a beat, one, two or four bars) over and over, round its loop, or the whole clip where it has none, until it is stopped. Click it again while it plays and it stops where its column's stop would stop it; while it waits for its bar, a click takes the launch back; and while it is about to stop (or give way to another slot of its track), a click keeps it playing. One slot plays on a track at a time; launching another there takes over at the next bar, and the square under a column's name stops it there. A row's button at its start launches the row: its slots play and the tracks with nothing in it stop. A group's slot and stop button launch and stop its tracks'. Stop All stops everything. Launching with the song stopped starts it with the slot, at once: from the last beat a launch could have landed on (the start of the bar the playhead is in), so what is launched next is in time with it. The song then runs for the launcher alone: nothing of the timeline is heard, and it stops when the last slot does. (Recording, it goes on until that ends.) The launcher plays on its own: from the beat its first slot starts until its last one stops (or the song stops), nothing of the timeline plays. Its clips are silent on every track, not only those with a slot playing, and their pictures are gone from the Preview, and none of its automation moves anything: the volume and pan of tracks, groups and the master, and the parameters of devices, plugins and video effects, stay at their own values, where they are with no automation. Launched while the song plays, the timeline and its automation go on once the last slot stops; a slot waiting for its bar leaves the timeline playing until then. A slot playing shows how far round its clip is along its foot and is outlined; one waiting for its bar blinks. Playing the launcher is each person's own, as the transport is: it isn't shared in a session and isn't in the history.

Shift-click a full slot (Open in Editor under Clip Launcher in the shortcuts, to change there or in the bar along the panel) to edit its clip: the Editor comes up in the panel or the window the layout has it in, or is added where it has none. The clip is the slot's own, so nothing on the timeline changes with it, and each edit is a step of the history. While the slot plays, edits are heard as they are made and the editor's playhead goes round with it; while it doesn't, the clip has a playhead of its own, which the Time tool puts somewhere, to paste or paint at. Loop Selection there sets the clip's loop.

What plays goes through the track as its own clips do: MIDI through its note effects and instrument, audio through its effects, video and animation into its picture in the Preview. The launcher lays out what plays and waits to as clips of the arranger (laid out ahead, and further as the song gets there), in a copy of the project with the timeline's clips taken out and its automation held where they play, that the audio engine, the plugins and the Preview are given in place of the project itself. In the song's loop a slot plays on as the loop comes round; launching past the loop's end lands at its start once it comes round.

Record while slots play (with no track selected to record notes into, Record records the launcher alone) and each slot is written into the timeline on its track for as long as it played, once the recording ends: a clip of its own kind from where it started (or where the recording began), looped as it played, over what was there. Switching or stopping a slot, or the song's loop coming round, ends a piece. It is one step of the history with what else was recorded. Notes played into an armed track while the launcher plays are recorded into the timeline as ever, heard as they are played.

With Keys on in the panel's title (Cmd/Ctrl+Shift+L), the computer keyboard launches the slots in view: the row of digits 1 to 0, Q to P, A to ; and Z to / launch the first four rows in view, ten columns each from the first in view (a group's column has no keys and isn't counted), as the key shown on each slot says; a slot's key pressed again stops it or takes it back, as a click on it does. Meanwhile those keys play no notes and do no other shortcut; Space still plays and stops. Turning it on turns Keyboard MIDI off and the other way round. The keys are under Clip Launcher Keys in the shortcuts, to bind elsewhere.

Sources: [the slots](../src/model/launcher.rs), [playing them](../src/launch.rs), [the panel](../src/ui/launcher.rs).

## Browser, import, and preview

A file goes onto a track or a new one, which is then called as the file is; it gets no instrument by itself. An audio or video clip can be given another file of its kind, and is as long as that afterwards.

Supported filename extensions (case-insensitive):

| Kind | Extensions |
| --- | --- |
| MIDI | `mid`, `midi` |
| Audio | `wav`, `flac`, `mp3`, `ogg`, `opus`, `aif`, `aiff`, `m4a` |
| Video | `mp4`, `mov`, `mkv`, `webm`, `avi`, `m4v`, `mpg`, `mpeg` |

MIDI import reads notes into a single MIDI clip, merges notes from file tracks/channels, and rounds clip duration up to a project bar (minimum one bar). It does not set project tempo from the MIDI file, create instruments from program changes, or import CC/bend automation. The reader rejects SMPTE time division.

Audio/video imports initially use four bars, then attempt to fit duration at the current tempo. Audio imports also queue automatic warp when Stretch on import is on in the settings, so their length and markers can change after import.

A clip is there before its file has been decoded: where that fails, or nothing says how long the file is, the clip keeps the length it had.

### The Nebula

The Nebula panel shows every sample and video under the browser's folders as a point, those that sound alike close together, so one goes through them by ear instead of by name. Panels places it, as any other. It has the browser's folders, set in one place for both.

- **Where**: samples go from dark on the left to bright on the right and from short below to long above (loops, by how much is struck in them); from there each is drawn to the eight most like it. Videos have a field of their own at the right: dark to bright, still to lively. A file's place comes from what it is like, not from what else there is, so a library looks the same every time and a few more files leave it as it is.
- **Colour** is the kind of sound: Kicks, Snares (claps too), Hats (and other bright noise), Percussion, Bass, Notes, Textures, Loops. Kinds are told by how files sound, never by their names. The louder a sound is, or the lighter a video, the larger and brighter its point. The row of kinds hides and shows them; Alt-click shows one alone.
- **Hearing**: a click plays a point as the browser does, by the same settings, and in the Preview panel. With **Sweep** on, or Shift held, what the pointer comes over plays. A click beside the points stops it. The point picked is joined to the six files most like it, by all that is known of them, which is more than their places can show.
- **Using**: a double-click puts a file on the selected track, and it can be dragged wherever a file from the browser can. Clips dropped on a point are exported to its file's folder.
- **Moving about**: pinch or Cmd+scroll zooms, scrolling or dragging beside the points moves, Fit or a double-click beside them shows all. Close up, points have their names.

Files are listened to once, in the background, the first time the panel is shown or an agent asks (`get_library` `sounds` and `similar_files`): the first 12 seconds of a sound, the first 20 of a video. What was found is kept in `nebula.bin` in mms's cache folder by each file's path, length and date, and can be deleted at any time. The folders are looked through again when the panel comes into sight, mms comes to the front, or ⟳ is clicked in either panel. How many files can't be read is said when the title is pointed at.

Sources: [browser](../src/ui/browser.rs), [files](../src/library.rs), [Nebula panel](../src/ui/nebula.rs), [what a sound is like](../src/nebula/sound.rs), [a video](../src/nebula/picture.rs), [where they lie](../src/nebula/layout.rs), [import and fitting](../src/ui/media.rs), [MIDI reader](../src/midi_file.rs), [extensions](../src/model/clip.rs).

## Audio/video timing and analysis

- **Stretch modes** (below) need a stretch marker at either end of a clip, which switching one on sets. Off leaves the markers there, for when it is on again. A marker is a moment of the file held on a beat of the clip; it moves between its neighbours, and the last two can't be removed. Animation clips have them too, holding a beat of the drawing.
- **To the beat**: the beats found in a file go on the song's, its first downbeat on one, the clip as long as that makes it. The song's tempo stays.
- **Quantize** moves the hits found in a clip to the grid, or as far there as its strength says; with the grid off, to every quarter of a beat.
- **Syllables**, for a voice, are quantized the same way, each by where its vowel starts: that is what is heard on the beat, and the consonants before it stay before it. They are found by how the vowels' part of the spectrum (250 Hz to 2.8 kHz) rises, in bands wide enough not to follow the notes or their vibrato, where what follows has a pitch, so an s or a breath is none and a vowel held over several notes is one. Whispers aren't found, and a long note with a strong vibrato may get some it doesn't have: a lower sensitivity leaves those out.

The stretch modes play a warped or stretched clip's file this way: **Repitch** reads it faster or slower between its samples (a windowed sinc, lowpassed when faster), so pitch moves with speed; **Beats** cuts it at its transients and plays each slice at its own speed from where it falls; **Stretch** overlaps 21 ms grains of it, each placed where it best continues the last (WSOLA); **Tonal** is a phase vocoder of 85 ms frames, its phases locked around each spectral peak. Stretch and Tonal read the file at its own pace around each of its transients (as far as a grain or frame reaches either side, less when transients are close or the stretch is strong) and make up for it in the steady parts between, so a hit comes out whole, once, on the beat it is warped to; Tonal gives a hit's frames the file's own phases only in the bins the hit brings, so what was sounding goes on through it. A 5 ms hit stretched to half speed spread over 9 ms (Stretch) or 30 ms (Tonal) before, with half of it arriving early; now it is 1.5 ms long, as it was, at any speed.

Hits, beats and the frames for slow motion are worked out in the background, by FFmpeg and mms itself. An agent that asks before they are there is told that mms is still analysing, and asks again.

Sources: [warp model](../src/model/clip.rs), [media cache and analysis](../src/media_cache.rs).

## Meters

The Meters panel shows live meters of the master's sound, after its fader: a strip of sections that lies along a wide panel (docked at the top or bottom) and stacks down a tall one (at a side), each taking the room it needs and the spectrum, spectrogram and waveform sharing what is over. It isn't in the built-in layouts: add it with Panels, anywhere. It measures only while it shows.

- **Levels**: a bar for each side, its RMS level over 300 ms solid and its peak lighter past it, the highest peak held for a moment and a light at the end that stays lit once a side went over full scale (click the meter to put it out); the peak and RMS in figures. The mixer's meters are the same meter, peaks only.
- **Loudness** (ITU-R BS.1770-4, EBU R 128): the short-term loudness (3 s) large, the momentary (400 ms) and integrated loudness, the loudness range (EBU Tech 3342) and the highest true peak (four times oversampled, red over -1 dBTP), with a graph of the momentary and short-term loudness under them. Click it to start the integrated loudness, its range and the peaks afresh.
- **Waveform**: the latest seconds of the sound, the left side up and the right side down, each moment coloured by how its bass (under 250 Hz), mids and highs (over 4 kHz) mix, in the theme's waveform colours.
- **Spectrum**: the spectrum on a log scale, a smooth line over an even fill in the theme's accent, its peaks held faintly behind it; drawn on the GPU as the EQ's analyser is.
- **Spectrogram**: the spectrum over the last seconds, time across and frequency up on a log scale, the level in colours from the theme. Right-click it for how long it spans (2 to 32 s, 8 by default) and the levels its colours go between (-90 to 0 dB by default), the same for every spectrogram and kept in `config.toml` (`spectrogram_seconds`, `spectrogram_floor`, `spectrogram_ceiling`). It is a shared widget (`widgets::spectrogram`) any panel can feed sound to.
- **Stereo**: the goniometer (the mid up, the sides across) and how alike the two sides are, from -1 (opposite) through 0 (unrelated) to +1 (the same).

The ⚙ in its corner picks what it meters (the master or a track, after the track's fader) and which sections show; those left out are kept in `config.toml` (`hidden_meter_sections`), what it meters for as long as the app runs.

Sources: [what it measures](../src/audio/meter.rs), [the panel](../src/ui/meters.rs), [its meters](../src/ui/widgets.rs), [the spectrogram](../src/ui/spectrogram.rs).

## Scope

The Scope panel draws what the project's `Scope` devices hear over a window of the song (a 1/16 to 4 bars) that repeats with it, so a part that repeats stands still: each device's sound in its track's colour (**Layers**), all of them added up (**Sum**), or **Both**. It is for seeing whether sounds move together or take each other away: a kick against the bass, or against its own echo. Its trace is that of every waveform in mms: one smooth line along the highest and the lowest from the whole song to single samples, over a fill that is the more solid the denser the wave is.

- **Closer**: pinch or Cmd/Ctrl-scroll goes closer where the pointer is, down to 5 ms across; scrolling or a middle drag goes along, and a double-click shows the whole window again. Every sound and the sum are looked at together, so they stay lined up. Stopping the song leaves what was played there to be looked at, until something new sounds. The grid gets finer the closer it is, and the times along the foot are since the window's start: the distance from one top of a slow wave to the next is how long its cycle is.
- **Band**: Full, or the **Low** (under 150 Hz), **Mid** (up to 2 kHz) or **High** part alone, cut at 24 dB an octave; the three add up to the whole. The filter runs over the window forwards and backwards, so nothing in a band is moved in time: where two lows cross zero in the picture is where they do in the sound. Every sound goes through the same one, and the sum's band is that of its layers added up. Only the picture changes.
- **Level**: how many times larger the level is drawn, for each band on its own.

Sources: [what it keeps, and the bands](../src/audio/scope.rs), [the panel](../src/ui/scope.rs), [how waves are drawn](../src/ui/waveform.rs), [how close a view is](../src/ui/axis.rs).

## Export

Render… (Cmd+R) exports the song or its loop as it sounds and looks, with every device, to video or audio. A clip can be exported on its own as well, into a folder:

| Clip kind | Output and actual scope |
| --- | --- |
| MIDI | `.mid` containing active notes whose starts fall inside the visible content window, shifted to zero and trimmed at the window end; project tempo/time signature are written. Notes starting before the window are omitted, even if sustained into it. No instrument audio, effects, separate takes, or CC automation is rendered. |
| Audio | FFmpeg source trim using clip offset/length converted to seconds at project tempo. WAV (16-bit PCM) or FLAC, whichever the settings say. |
| Video | FFmpeg source trim to MP4, H.264 (`libx264`, `veryfast`, at the configured CRF; on macOS VideoToolbox at the quality that matches it), `yuv420p`, and AAC at 192 kb/s. |

Exporting an audio or video clip trims its file. It does **not** render track/master devices, volume/pan automation, clip gain, warp markers/stretch processing, video effects, or the full arrangement.

Output names use a sanitized clip name and add ` 2`, ` 3`, etc. if the candidate path already exists. This is not an atomic reservation across simultaneous exports.

Source: [export implementation](../src/export.rs), [export scheduling/status](../src/app.rs).

## Settings

The metronome, comping, the count-in, input quantize and what is exported (its format, size, frame rate and how long it goes on after the end) belong to the project and are saved with it. The rest is for every project and is kept in `config.toml`. `settings` sets them for agents.

**Oversampling** (Off, 2x or 4x, which it starts with) is the most times faster than the output that built-in devices may run what they shape while playing: the Polysynth's voices, the Distortion's and the Saturator's shaping, the Amp's tubes, the Auto Filter's drive and filter, the Acid Synth's oscillator, ladder and drive, and the copy the Limiter finds peaks between samples on. There is one of its own for renders, bounces and exports.

**Preview volume** is how loud files play in the browser, heard at once, also while one plays. **Video quality** is the CRF of exported video, on macOS turned into VideoToolbox's quality.

Sources: [settings model/defaults](../src/model/settings.rs), [preview audio](../src/app/preview.rs).

## Panels and layouts

Panels go in the docks at the window's sides, in its middle, or in windows of their own; a layout is where all of them are. A click in a panel hides the windows that aren't pinned (📌), which come back when something in them is asked for: a clip opened brings up the Editor's, an animation clip the Paint panel's too. The arrow at a window's left collapses it to a small title bar, which stays where it is. The top dock is as the bottom one is, above the main area: as tall as it is dragged, its panels side by side.
