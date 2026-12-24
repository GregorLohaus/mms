# mms

mms is a digital audio workstation with video. Coding agents can work it with the user, through the [tools](#agents) it has for them.

While the desktop app is running it also exposes a local Unix-domain control socket. It accepts text commands for transport, tracks, devices, MIDI input and recording, clip import and editing, media analysis, export, project files, and UI interaction.

This reference was checked against the implementation and the running app's `help` output on 2026-10-18. It documents the current command handlers, including their defaults and limitations; it is not a proposed API. Runtime checks for this documentation were limited to inspection commands. Behavior of editing commands below was checked in source, not exhaustively exercised against the open project.

## Install

On a Mac with Apple Silicon:

```sh
brew install --cask gregorlohaus/tap/mms
```

This also puts the `mms` command in the PATH, to send commands (`mms --send state`) or to open a project (`mms song.mmsp`). mms reads and writes audio and video files with `ffmpeg`, which the app brings along. It looks for `ffmpeg` beside its own executable first, then in the PATH, then where Homebrew has it, so a build of your own (`cargo run`) uses the one you have installed.

## Release

Pushing a tag releases the version it names:

```sh
git tag v0.2.0 && git push origin v0.2.0
```

The tag goes on to GitHub with the push mirror. There the tests run, `mms.app` is built and put on a release, and the cask in [the tap](https://github.com/GregorLohaus/homebrew-tap) is pointed at it. The version in `Cargo.toml` is only that of builds made by hand. Releases are signed ad hoc, not notarized, so the cask takes the quarantine flag off the app; a zip downloaded by hand has to be approved in System Settings.

`cargo xtask bundle` builds the same `mms.app` here, in `target/bundle`. It draws the icon from [assets/mms.svg](assets/mms.svg) with `resvg` (`brew install resvg`).

`cargo xtask pkg` makes a trial of what the App Store would take: `target/pkg/mms-sandbox-<version>.pkg`, which installs `mms Sandbox.app` beside the real one, with settings of its own, running in macOS's App Sandbox. [entitlements.csv](packaging/macos/entitlements.csv) lists what it asks macOS for and why. In the sandbox mms can open what one picks in a dialog or drops on it, the Music, Movies and Downloads folders, and what the plugins need; it remembers the picked files and folders. `cargo xtask test-sandboxed` runs the tests in there. The package isn't signed for others to install.

Sources: [the pipeline](.github/workflows/release.yml), [the bundle](xtask/src/bundle.rs), [its ffmpeg](xtask/src/ffmpeg.rs), [the package](xtask/src/pkg.rs), [the cask](xtask/src/cask.rs).

## Agents

While mms is open, coding agents on the same computer can use it: it is a server of the [Model Context Protocol](https://modelcontextprotocol.io) (MCP), with [tools](#get_state) to look at the project, change it and work the window. What an agent does shows at once, and Undo takes an edit back.

No tool yet writes single notes, renames anything, or sets a track's volume, pan, mute or solo: an agent can import a MIDI file, automate volume and pan, or click and type as the user would, with `input`.

Settings → Agents has the switch for it, the address, which agents came and when, and for the agent picked there the command that adds mms to it, to copy and run in a terminal once:

| Agent | Command | |
| --- | --- | --- |
| Agy (Google's Antigravity CLI) | `agy mcp add mms <address>` | |
| Codex | `codex mcp add mms --url <address>` | |
| Claude Code | `claude mcp add --transport http --scope user mms <address>` | |
| Pi | `pi mcp add mms --url <address>` | Pi 0.99 or later, which speaks MCP by itself |
| OpenCode | `opencode mcp add mms --global --url <address>` | OpenCode 1 takes it without `--global` |

Any other agent that takes the address of an MCP server over "Streamable HTTP" works as well.

The address is `http://127.0.0.1:<port>/mcp/<key>`. The port is one that is free when mms first starts, from 20000 to 32000, and is kept in `config.toml` with the key, so that an agent has to be told only once. If another program has it when mms starts, mms takes another from then on, and says in the settings that the address has changed and has to be added again. A second mms that is open at the same time has an address of its own for as long as the first is open.

The server listens on this computer only. The key is what lets an agent in: any program could reach the port, but the key is only in the address and in `config.toml`, which mms has only the user read. Requests that a web page makes are refused, as are those sent to another name than this computer's. To give out a new key, take `key` out of `[settings.agents]` in `config.toml` while mms is closed.

It speaks the protocol's version 2026-07-28 and those before it that start with a handshake. There are no sessions, so an agent goes on when mms has been started again. A tool answers with an object, and with the same as text; what goes wrong is told in an answer marked as an error. An answer that takes longer than 30 seconds, as while a system dialog is open, is given up on.

A tool has several actions that are about one thing, picked by `action`. Everything is called by its id, time is in beats, and in what is told, what is off, empty or none is left out. In the list, what is in brackets may be left out.

<!-- The tools: written by a test, see src/app/tools/mod.rs -->
### `get_state`

Tells how mms is now: the project and its tracks with their devices, the transport, what is selected and open, the audio engine, exports that run and what mms last said.

### `get_clips`

Tells of the clips in the arrangement: all of them, or all there is in one.

| Action | What it does |
| --- | --- |
| `list [track]` | every clip, with where it is and what it holds |
| `notes clip` | a MIDI clip's notes as they are drawn |
| `played clip` | what a MIDI clip plays, in song beats: its notes as its takes, slices, layers and loop have them |
| `layers clip` | a MIDI clip's layers of note effects |
| `slices clip` | the slices a clip is made of |
| `takes clip` | the takes recorded in a clip, and which plays when |
| `markers clip` | how a clip is stretched, and its stretch markers |
| `transients clip` | where the hits in its file are, in seconds |
| `beat_grid clip` | the tempo and beats found in its file, in seconds |
| `flow clip` | how far a video clip's frames made for slow motion are |
| `frames clip` | the drawn frames of an animation clip |

- `track`: Only the clips of the track with this id
- `clip`: A clip's id

### `get_device`

Tells of one device of a track, by its id.

| Action | What it does |
| --- | --- |
| `params device [find]` | its parameters: each one's index, value from 0 to 1, and what that means |
| `modulators device` | its modulators, their curves and what they move |
| `presets device` | the presets there are for it, and the one it is on |
| `outputs device` | what a device with several outputs has on each |
| `pattern device` | the steps of an Acid Synth or an Arpeggiator |
| `kit device` | the Drum Machine's pads and patterns |
| `zones device` | the Sampler's zones and the slices of its loop |
| `cycle device` | the Time device's cycle |
| `inputs device` | the pictures an OFX effect takes, and its settings that aren't numbers |

- `device`: A device's id
- `find`: Only those with this in their name

### `get_song`

Tells of what goes through the whole song, and of what is heard of it.

| Action | What it does |
| --- | --- |
| `sections` | the song's sections: each one's time signature, swing and scale |
| `automation track` | a track's automation lanes with their points |
| `value track target [target_return] [target_device] [param] [beat]` | what a parameter is at a beat, with its automation and modulators |
| `history [entry]` | the undo history: the steps there are, and the one the project is at |
| `bank` | the clip bank: every clip there was, to place again |
| `launcher` | the Clip Launcher's columns and slots, and what plays in it |
| `meters` | what the Meters panel reads, while it is shown: levels in dBFS, loudness in LUFS |
| `scope` | how the Scope panel is set, and how far each sound's trace in it swings |

- `track`: A track's id, or the master track's
- `target`: What of the track: its volume, its pan, how much of it goes to `target_return`, or `param` of `target_device`
- `target_return`: With target send: the return's id
- `target_device`: With target param: the id of the device it is of
- `param`: A parameter's index in its device, as get_device tells it
- `beat`: Where in the song; else at the playhead (in beats)
- `entry`: Only this one of one's own steps, with all that it did

### `get_library`

Tells what there is on this computer to make music with, and how mms is set up.

| Action | What it does |
| --- | --- |
| `devices` | mms's own devices by kind |
| `plugins [find]` | the plugins found here |
| `missing_plugins` | the plugins the project has that aren't here, and what plays in their place |
| `files [path]` | the folders and media files in a folder |
| `projects` | the projects that are open, a tab each |
| `audio_inputs` | the device mms records from and what a track's input can be |
| `audio_sources [track]` | what in the project sound can be taken from, for a track's input or a device that listens to another: the tracks, and within each what comes out after its fader, its devices, their outputs and the devices in the chains on those |
| `midi_inputs` | the MIDI devices, and whether mms listens to them |
| `settings` | mms's settings, and those of the project |
| `themes` | the colour themes |
| `shortcuts` | every action with a keyboard shortcut |
| `layouts` | the layouts of the window and the panels in each |

- `find`: Only those with this in their name
- `path`: A folder's whole path; without it, the browser's folders
- `track`: Only what the track with this id can have for its input

### `screenshot`

Gives a picture of mms's window as it is now.

- `region`: Only this part of the window, in points from its top left corner
- `all_pixels`: Every pixel the screen has, for small things. Without it a point of the window is a pixel of the picture, so that what is at x, y there is at x, y for the input tool
- `path`: Writes the PNG there too, for others to see: a file's whole path

### `transport`

Plays, stops and records the song.

| Action | What it does |
| --- | --- |
| `play` | plays on from the playhead |
| `pause` | pauses, the playhead staying where it is |
| `stop` | stops, and goes back to where it was played from; when it was stopped already, to the start |
| `seek beat` | moves the playhead |
| `loop on [start] [end]` | turns the loop on or off |
| `record on` | starts or stops recording: MIDI into the selected track, and each armed track with an input into an audio clip |

- `beat`: Where in the song (in beats)
- `on`: On (true) or off (false)
- `start`: Where the loop starts; as it is without it and end (in beats)
- `end`: Where the loop ends (in beats)

### `song`

Sets what goes for the whole song or a section of it: tempo, time signature, swing and scale.

| Action | What it does |
| --- | --- |
| `tempo bpm` | sets the tempo |
| `time_signature beats_per_bar [beat]` | sets a section's time signature |
| `swing percent [of] [beat]` | sets how a section swings |
| `scale [root] [scale] [beat]` | sets a section's scale, or none |
| `add_section beat` | starts a section there; gives where, on the start of a bar |
| `remove_section start` | joins the section that starts there to the one before |
| `move_section start to` | has the section that starts there start elsewhere |

- `bpm`: The tempo (in beats per minute)
- `beats_per_bar`: The time signature: so many quarter notes to a bar
- `beat`: For time_signature, swing, scale: Where in the song: the section there; without it, at the playhead (in beats). For add_section: Where in the song (in beats)
- `percent`: How late every second note comes (in percent)
- `of`: Which notes swing
- `root`: The note the scale starts from; without it there is no scale
- `scale`: Which scale, with root
- `start`: Where it starts (in beats)
- `to`: Where it goes (in beats)

### `tracks`

Makes, groups and sets up tracks, and what they send to returns: tracks that play that through audio effects of their own, so that many share one reverb. get_state tells how they are.

| Action | What it does |
| --- | --- |
| `add [name]` | adds an empty track after the others, and selects it; gives its id |
| `add_return [name]` | adds a return, and selects it; gives its id |
| `remove track` | removes a track, a group (what is in it stays) or a return with all that is sent to it |
| `send track return [amount] [taken]` | sets how much of a track goes to a return, and from where; gives what it is then |
| `duplicate tracks` | copies tracks with all that is on them; gives the copies' ids |
| `select track` | selects a track: the device panel shows its devices, and MIDI goes to it |
| `group tracks` | puts tracks in a new group; gives its id |
| `ungroup track` | takes a group away, its tracks staying |
| `move_to_group track [group]` | moves a track into a group or out of it |
| `collapse track on` | hides a group's tracks in the arrangement, or shows them |
| `arm track on` | arms a track, for its input to be recorded |
| `input track input` | sets what a track records and, as its monitor says, lets through |
| `monitor track monitor` | sets when a track's input is heard |
| `invert track on` | turns the phase of what comes out of a track |
| `own_process track own` | runs a track's plugins in a process of their own, so that one that crashes takes nothing with it |

- `name`: What the track is called
- `track`: A track's id
- `return`: A return's id
- `amount`: How much of it goes there: -60 is off (in dB)
- `taken`: Before the track's fader (pre) or after it (post)
- `tracks`: The ids of tracks
- `group`: The group it goes into, by its id; without it, out of its group
- `on`: On (true) or off (false)
- `input`: What it records: none, a channel of the input device from 1, two side by side as 1+2, system for what the computer plays (get_library audio_inputs), or what another track or a device on it plays, by its key (get_library audio_sources)
- `monitor`: When its input is heard: auto is while it is armed, unless the song plays without recording
- `own`: In a process of its own

### `clips`

Makes, opens, links and fills clips of the arrangement. get_clips tells of them.

| Action | What it does |
| --- | --- |
| `add track kind start length` | adds an empty clip to a track; gives its id |
| `import path beat [track]` | adds a media or MIDI file as a clip; gives its id |
| `place entry beat [track]` | adds a clip from the clip bank; gives its id |
| `remove_from_bank entries` | takes clips out of the clip bank; gives how many |
| `open clip` | shows a clip in the editor |
| `select clips` | selects clips and no others |
| `link clips` | makes clips of the same content one another's: what is changed in one changes in all; gives how many |
| `unlink clips` | gives clips a content of their own again |
| `link_identical track` | links all clips of a track that are the same |
| `set_file clip path` | has an audio or video clip play another file; gives its new length |
| `loop clip [range]` | sets what of its content a clip repeats |
| `choose_take clip take start end` | has a part of a clip play one of its takes |

- `track`: For add, link_identical: A track's id. For import, place: A track's id; without it, a new track
- `kind`: What it holds
- `start`: For add: Where it starts (in beats). For choose_take: From where (in beats of the content)
- `length`: How long it is (in beats)
- `path`: A file's whole path
- `beat`: Where in the song (in beats)
- `entry`: A clip in the clip bank, by its id there (get_song bank)
- `entries`: Clips in the clip bank, by their ids there
- `clip`: A clip's id
- `clips`: The ids of clips
- `range`: What of its content plays round and round, in beats of it; without it, no loop
- `take`: Which take (get_clips takes): 0 is what is drawn, or the clip's own file
- `end`: To where (in beats of the content)

### `clip_range`

Copies, cuts, pastes and duplicates a range of time inside one clip.

| Action | What it does |
| --- | --- |
| `copy clip start end` | copies the range; gives how long it is |
| `cut clip start end [sliced]` | copies the range and leaves a gap |
| `paste clip at [sliced]` | puts what was copied over what is there |
| `duplicate clip start end [sliced]` | repeats the range right after itself |

- `clip`: A clip's id
- `start`: From where (in beats of the content)
- `end`: To where (in beats of the content)
- `sliced`: By cutting the clip into slices, which leaves what it is made of as it is. Without it, its notes or frames themselves change
- `at`: Where in the clip (in beats of the content)

### `clip_slices`

Cuts a clip's content into slices and arranges them. Times are in beats of the content.

| Action | What it does |
| --- | --- |
| `cut clip at` | cuts there |
| `remove clip slice` | takes a slice away |
| `move clip slice at` | moves a slice to start there |
| `duplicate clip slice at` | copies a slice to start there |
| `trim clip slice edge at` | moves one end of a slice there |
| `meet clip slice right at` | moves the line between two slices that touch |
| `slip clip slice source` | has a slice play from elsewhere in the original, staying where it is |
| `reverse clip slice` | plays a slice backwards, or forwards again |
| `reverse_range clip start end` | plays a range of the clip backwards |
| `crossfade clip slice right length` | fades a slice into the one after it |
| `fade clip slice fade length` | sets how long a slice fades in or out |
| `join clip slices` | makes slices one; gives its id |
| `link clip slice slices` | has slices play the same part of the original as `slice` |
| `unlink clip slices` | gives slices a part of their own |
| `copy clip slices` | copies slices, to paste in this clip or another; gives how many |
| `paste clip at` | puts the copied slices there |
| `clear clip` | makes the clip whole again |

- `clip`: A clip's id
- `at`: Where in the clip (in beats of the content)
- `slice`: A slice's id (get_clips slices)
- `edge`: Which end of it
- `right`: The id of the slice after it
- `source`: Where in the original it starts: in seconds of a file, in beats of notes and drawings
- `start`: From where (in beats of the content)
- `end`: To where (in beats of the content)
- `length`: How long it is (in beats)
- `fade`: Which of its fades
- `slices`: The ids of slices

### `clip_timing`

Stretches audio, video and animation clips and puts their beats where they belong.

| Action | What it does |
| --- | --- |
| `mode clip mode` | sets how a clip's sound is stretched |
| `tempo clip [bpm] [found]` | stretches the whole file to the song from the tempo it is in; without either, not at all |
| `length clip length` | stretches a clip from its start to that length |
| `picture clip picture` | sets what a slowed video clip shows between two frames |
| `quantize clip [strength]` | moves the hits of an audio clip to the grid that is set |
| `warp_to_grid clip` | puts the beats found in its file on the song's |
| `add_marker clip at` | puts a stretch marker there; gives its id |
| `move_marker clip marker at` | moves what a stretch marker holds there |
| `remove_marker clip marker` | takes a stretch marker away |

- `clip`: A clip's id
- `mode`: How its sound is stretched: beats keeps hits, tonal keeps chords, repitch is as tape does it
- `bpm`: The tempo its file is in (in beats per minute)
- `found`: Instead of bpm: the tempo found in the file
- `length`: How long it is (in beats)
- `picture`: What a slowed video shows between two frames: the last, a blend, or what moved
- `strength`: How far the hits go to the grid; all the way without it
- `at`: Where in the clip (in beats of the content)
- `marker`: A stretch marker's id (get_clips markers)

### `edit`

Selects time in the arrangement and works on it, as the Edit menu does, and goes back and forth in the undo history.

| Action | What it does |
| --- | --- |
| `undo` | takes the last step back |
| `redo` | takes a step again that was taken back |
| `go_to_step step` | has the project as it was after that step |
| `select_time start end tracks` | selects a time on tracks |
| `select_lane_time start end lanes` | selects a time on automation lanes |
| `copy` | copies the selected time, clips or automation; tells what |
| `cut` | copies and deletes it |
| `paste [beat]` | puts what was copied in the arrangement |
| `delete_time` | deletes what is in the selected time |
| `duplicate_time` | repeats the selected time after itself |
| `join` | makes the clips in the selected time one on each track; gives their ids |
| `split` | splits clips at the ends of the selected time, else the selected clips at the playhead |
| `slice clip beat` | splits one clip there |
| `bounce` | renders the selected time or clips to a file, in their place; get_state tells when it is done |
| `tool tool` | picks the mouse's tool |
| `grid grid` | sets the grid that edits snap to |

- `step`: A step of the history (get_song history); 0 is before the first
- `start`: Where it starts (in beats)
- `end`: Where it ends (in beats)
- `tracks`: The tracks it takes the clips of, by their ids
- `lanes`: The automation lanes it takes the curves of
- `beat`: For paste: Where; without it at the time selection, else the playhead (in beats). For slice: Where in the song (in beats)
- `clip`: A clip's id
- `tool`: What the mouse does in the arrangement and the editors
- `grid`: Off, Auto, a note value from 1/1 to 1/32, with D for dotted or T for triplets (1/8T), finer or coarser

### `automation`

Draws how a track's volume, pan and device parameters change over the song. get_song automation tells the lanes and points.

| Action | What it does |
| --- | --- |
| `add_lane track target [target_return] [target_device] [param]` | gives a parameter a lane, or the one it has; gives its index |
| `add_point track lane beat value` | adds a point; gives its index |
| `set_point track lane point [beat] [value] [shape] [tension] [handles]` | changes what is given of a point |
| `remove_point track lane point` | takes a point away |
| `show on` | shows the automation in the arrangement, or hides it |
| `open_lanes on` | opens or closes the lanes of every track |

- `track`: A track's id, or the master track's
- `target`: What of the track: its volume, its pan, how much of it goes to `target_return`, or `param` of `target_device`
- `target_return`: With target send: the return's id
- `target_device`: With target param: the id of the device it is of
- `param`: A parameter's index in its device, as get_device tells it
- `lane`: A lane's index in its track (get_song automation)
- `beat`: For add_point: Where in the song (in beats). For set_point: Where the point goes (in beats)
- `value`: The value there, from the lowest to the highest
- `point`: A point's index in the lane
- `shape`: How it goes from this point to the next
- `tension`: How far that bends
- `handles`: A bezier shape's two handles: x from 0 to 1 of the way to the next point, y a value
- `on`: On (true) or off (false)

### `notes`

Changes the notes of a MIDI clip, and how the piano roll shows them. get_clips notes tells them.

| Action | What it does |
| --- | --- |
| `quantize clip [grid]` | moves the selected notes, or else all, to the grid |
| `arpeggiate clip [grid]` | plays the notes of chords one after another |
| `legato clip` | makes each note reach the next |
| `cut clip note at` | cuts a note in two; gives the second one's id |
| `express clip note expression [curve]` | draws how a note's pitch, pressure or timbre changes while it sounds |
| `pan clip note pan` | puts a note left or right |
| `show_lane lane` | picks what the bars under the notes are |
| `show_expression on` | shows the expression curves over the notes, or hides them |
| `edit_expression on [expression]` | has the mouse draw one of the expression curves |
| `fold on` | shows only the rows of the piano roll that are of use: named notes, the scale's, and those there are notes on |

- `clip`: A clip's id
- `grid`: How far apart its steps are: 0.25 is a sixteenth (in beats)
- `note`: A note's id in its clip (get_clips notes)
- `at`: Where in the clip (in beats of the content)
- `expression`: Slide is the pitch, in semitones from the note's own; pressure and timbre go from 0 to 1
- `curve`: The points it goes through; without it, none
- `pan`: From left (-1) to right (1)
- `lane`: What the bars under the notes are
- `on`: On (true) or off (false)

### `note_layers`

Puts effects over a stretch of a MIDI clip's notes that change what plays and leave the notes as they are drawn. get_clips layers tells them.

| Action | What it does |
| --- | --- |
| `add clip kind start end [grid]` | adds a layer on top of the others |
| `move clip layer start end` | has a layer cover another stretch |
| `set clip layer [grid] [strength] [ends] [pattern] [accent] [direction] [octaves] [gate] [gap] [glide] [spread] [ramp] [velocity] [pan] [pressure] [timbre] [seed]` | changes what is given of a layer's settings; each says which kinds have it |
| `toggle clip layer` | turns a layer off, or on again |
| `order clip layer place` | moves a layer up or down among the others |
| `remove clip layer` | takes a layer away |
| `apply clip layer [start] [end]` | writes what a layer does into the notes, all of it or a stretch |
| `show on` | shows the layers in the piano roll, or hides them |

- `clip`: A clip's id
- `kind`: What it does to the notes under it
- `start`: Where it starts (in beats of the content)
- `end`: Where it ends (in beats of the content)
- `grid`: How far apart its steps are: 0.25 is a sixteenth (in beats)
- `layer`: A layer's index in the clip (get_clips layers)
- `strength`: quantize: how far notes go to the grid
- `ends`: quantize: the ends of notes too
- `pattern`: quantize: where the grid's steps are
- `accent`: quantize: how far velocities follow the pattern's accents
- `direction`: arpeggiate and strum: the order of the notes
- `octaves`: arpeggiate: over how many octaves
- `gate`: arpeggiate: how much of a step a note lasts
- `gap`: legato: between a note and the next (in beats)
- `glide`: slide: how much of a note the slide takes
- `spread`: strum: from one note to the next (in beats)
- `ramp`: strum: how much louder the last note is than the first
- `velocity`: humanize: how far velocities stray
- `pan`: humanize: how far notes stray to the sides
- `pressure`: humanize: how far pressure strays
- `timbre`: humanize: how far timbre strays
- `seed`: humanize: another number strays otherwise
- `place`: The index it goes to
- `on`: On (true) or off (false)

### `devices`

Adds, moves and sets the devices of tracks: instruments, effects and plugins. get_state lists them, get_device tells of one.

| Action | What it does |
| --- | --- |
| `add track name [output_of] [output]` | adds one of mms's own devices; gives its id |
| `add_plugin track plugin [format]` | adds a plugin; gives its id |
| `set_param device param value` | sets a parameter; gives what it is then |
| `enable device on` | turns a device on or off |
| `remove device` | takes a device away |
| `move device [output_of] [output] [position]` | moves a device to another place in its track's chain, or into the parallel chain on an output |
| `key_input device [source]` | has a device that listens to another sound (a sidechain) listen to that one; without it, to none |
| `picture_input device input [from_track]` | gives an OFX effect the picture of another track as an input; without it, none |
| `select devices` | picks devices in the device panel and no others |
| `copy devices` | copies devices with all that is in them; gives their names |
| `cut devices` | copies devices and takes them away |
| `paste track [after]` | adds the copied devices to a track; gives the new ones' ids |
| `open_editor device` | opens a device's editor, a plugin's in a window of its own |
| `close_editor device` | closes it |
| `show_output device output on` | shows the parallel chain on an output in the device panel, or folds it |
| `fold device what on` | folds a device in the device panel to its name, or its modulators to a strip |
| `reload_plugin device` | starts a plugin that has crashed again |
| `restart_ofx device` | starts an OFX effect's own process again |
| `own_process device on` | runs every instance of that plugin in a process of its own, or not |

- `track`: A track's id
- `name`: Which of mms's own devices
- `output_of`: Puts it in the parallel chain on an output of this device, by its id, rather than in the track's chain
- `output`: For add, move: With output_of: which output, from 1. For show_output: Which output, from 1
- `plugin`: What the plugin is called (get_library plugins)
- `format`: Which of several of that name
- `device`: A device's id
- `param`: A parameter's index in its device, as get_device tells it
- `value`: The value, from the parameter's lowest (0) to its highest (1); get_device says what each means
- `on`: On (true) or off (false)
- `position`: Its place in the chain, from 1; without it, the last it fits
- `source`: What it listens to, by its key (get_library audio_sources), on another track than its own but for a Visualizer
- `input`: What the input is called (get_device inputs)
- `from_track`: The track whose picture it is, by its id
- `devices`: The ids of devices of one track
- `after`: The device they go after, by its id; without it, the last places they fit
- `what`: The device, or only its modulators

### `presets`

Loads and keeps presets of mms's own devices. get_device presets lists them.

| Action | What it does |
| --- | --- |
| `load device name` | sets a device to a preset; tells what of it couldn't be had here |
| `next device` | goes to the next preset; gives its name |
| `previous device` | goes to the one before |
| `save device name` | keeps how a device is set as a preset of the user's, over one of that name; gives its file |
| `delete device name` | deletes one of the user's presets |

- `device`: A device's id
- `name`: The preset's name

### `modulators`

Gives a device modulators: curves that go round, or sounds followed, and move parameters of its track while it plays. get_device modulators tells them.

| Action | What it does |
| --- | --- |
| `add device [length]` | adds one, a bar long without length; gives its index |
| `remove device modulator` | takes one away |
| `length device modulator length` | sets how long its curve is |
| `source device modulator source` | sets what drives it |
| `sound device modulator [from]` | has one whose source is audio follow that sound; without it, its own track's, or on a Visualizer what it draws |
| `band device modulator band` | has it follow only a part of the sound |
| `set device modulator setting to` | sets how it follows the sound |
| `map device modulator target [target_return] [target_device] [param] [amount]` | has it move a parameter |
| `unmap device modulator target [target_return] [target_device] [param]` | has it leave a parameter alone again |
| `mapping device modulator on` | has what the user turns next be mapped to it, or stops that |
| `add_point device modulator beat value` | adds a point to its curve; gives its index |
| `set_point device modulator point [beat] [value] [shape] [tension] [handles]` | changes what is given of a point |
| `remove_point device modulator point` | takes a point away |

- `device`: A device's id
- `length`: How long its curve is: a note value (1/16, 1/4T), bars (2 bars) or a number of beats
- `modulator`: A modulator's index in the device (get_device modulators)
- `source`: What drives it: its curve, how loud a sound is, or each note's pressure, timbre or pitch
- `from`: The sound it follows, by its key (get_library audio_sources), on its own track or another
- `band`: Which part of the sound: all of it, under 150 Hz, 250 to 2500 Hz or over 5 kHz
- `setting`: What of how it follows the sound
- `to`: What that is then: in Hz, dB or ms as it is; for Follow, 0 the level and 1 each hit
- `target`: What of the track: its volume, its pan, how much of it goes to `target_return`, or `param` of `target_device`
- `target_return`: With target send: the return's id
- `target_device`: With target param: the id of the device it is of
- `param`: A parameter's index in its device, as get_device tells it
- `amount`: How far it moves the parameter, of its whole range; 0.25 without it
- `on`: On (true) or off (false)
- `beat`: Where the point goes (in beats)
- `value`: The value there, from the lowest to the highest
- `point`: A point's index in the curve
- `shape`: How it goes from this point to the next
- `tension`: How far that bends
- `handles`: A bezier shape's two handles: x from 0 to 1 of the way to the next point, y a value

### `step_pattern`

Writes the steps an Acid Synth plays, or those an Arpeggiator plays its keys by. get_device pattern tells them.

| Action | What it does |
| --- | --- |
| `step device step play [accent] [slide]` | sets what a step plays |
| `accent device step on` | accents an Acid Synth's step or not |
| `slide device step on` | has an Acid Synth's step glide into the next or not |
| `velocity device step velocity` | sets how hard an Arpeggiator's step is struck |
| `ratchet device step times` | has an Arpeggiator's step struck several times |
| `semitones device step semitones` | has an Arpeggiator's step play higher or lower than its key |
| `length device length` | sets how many steps play |
| `double device` | makes it twice as long, repeating it |
| `shift device by` | moves the steps along, round the end |
| `transpose device by` | moves an Acid Synth's notes up or down |
| `random device [seed]` | makes a pattern up |
| `clear device` | empties it, or has every step of an Arpeggiator play the same again |

- `device`: A device's id
- `step`: A step, from 0
- `play`: A note (C1 or 36; an Arpeggiator's is note, as its keys say which), rest, or tie to hold the note before
- `accent`: Louder and brighter
- `slide`: Glides into the next note
- `on`: On (true) or off (false)
- `velocity`: How hard, in percent of the key's
- `times`: How often it is struck within the step
- `semitones`: How far from the key
- `length`: How many steps play
- `by`: How far: steps to the right, or semitones up; less than 0 the other way
- `seed`: The same number gives the same pattern

### `drum_kit`

Sets up the pads of a Drum Machine and writes its patterns. get_device kit tells them.

| Action | What it does |
| --- | --- |
| `pad_name device pad name` | names a pad |
| `pad_note device pad note` | sets the note that plays a pad |
| `pad_source device pad source` | sets what a pad plays: a synth or a sample |
| `pad_choke device pad choke` | has a pad cut off the others of a group |
| `pad_param device pad param value` | sets a parameter of a pad's synth |
| `pad_preset device pad preset` | has a pad's synth sound as a preset; tells what couldn't be found |
| `pad_sample device pad path` | has a pad play a sound file |
| `open_pad device pad` | opens the editor of a pad's synth |
| `close_pad device pad` | closes it |
| `add_pattern device` | adds an empty pattern; tells its number and note |
| `pattern_line device pattern pad steps` | writes all the steps of a pad in a pattern |
| `pattern_step device pattern pad step level` | sets one step |
| `pattern_length device pattern length` | sets how many steps a pattern has |
| `pattern_note device pattern note` | sets the note that plays a pattern |
| `double_pattern device pattern` | makes a pattern twice as long, repeating it |
| `duplicate_pattern device pattern` | copies a pattern; tells the copy's number and note |
| `clear_pattern device pattern` | empties a pattern |
| `remove_pattern device pattern` | takes a pattern away |
| `play_pattern device pattern` | plays a pattern until stop_pattern, in the open editor |
| `stop_pattern device pattern` | stops it |

- `device`: A device's id
- `pad`: A pad, from 1
- `name`: What the pad is called
- `note`: A note: C1 or 36
- `source`: What the pad plays
- `choke`: The group whose pads cut each other off; 0 is none
- `param`: What the parameter of the pad's synth is called
- `value`: What it is set to (in the parameter's own unit)
- `preset`: A preset of the pad's synth
- `path`: A file's whole path
- `pattern`: A pattern, from 1
- `steps`: A character for each step: . is off, o soft, x normal, X an accent
- `step`: A step, from 1
- `level`: Off, soft, normal or an accent
- `length`: How many steps it has

### `sampler`

Lays samples out over the keys and velocities of a Sampler, or cuts one loop into slices, a key each. get_device zones tells them.

| Action | What it does |
| --- | --- |
| `add device paths [key]` | adds samples as zones: each at the note in its name, or a key each; they are gone through in the background, and get_device zones says while they are |
| `import device path` | takes an SFZ instrument in the place of the zones |
| `plays device plays` | sets which of the two it plays; the other is kept |
| `set_zone device zone settings` | sets what is given of a zone |
| `duplicate_zones device zones` | copies zones; gives the copies' numbers |
| `remove_zones device zones` | takes zones out |
| `clear_zones device` | takes all of them out |
| `slice device path` | has it play this loop in slices |
| `cut device cuts [at]` | sets where the loop is cut |
| `sensitivity device sensitivity` | sets how faint a hit still cuts it |
| `parts device parts` | sets how many equal parts there are |
| `first_key device key` | sets the key of the first slice, the others going up from it |
| `whole_slices device on` | has a slice play to its end however short its note is, or not |

- `device`: A device's id
- `paths`: The whole paths of sound files, or of folders of them
- `key`: For add: The key for the first of those with no note in their names (C1 or 36), the others going up from there. For first_key: The key of the first slice: C1 or 36
- `path`: A file's whole path
- `plays`: Its zones, or the slices of its loop
- `zone`: A zone's number
- `settings`: Each as name=value, or name= for what a new zone has: root=C3, keys=C2,E3, keyFade=0,2, velocities=1,80, velocityFade=0,20, tune (cents), track (percent), gain (dB), pan (-100 to 100), start, end, loop=off|forward|ping-pong|until-release, loopStart, loopEnd, loopFade (seconds of the file), robin and choke (groups, from 1), play=held|whole|release, or alone sample=<whole path>
- `zones`: The numbers of zones
- `cuts`: At its hits, into equal parts, or by hand
- `at`: With cuts hand: where, in the file (in seconds)
- `sensitivity`: The more, the fainter a hit it is cut at
- `parts`: How many equal parts
- `on`: On (true) or off (false)

### `device_content`

Loads samples, wavetables and impulse responses into mms's own devices, and draws the Time device's cycle.

| Action | What it does |
| --- | --- |
| `wavetable device oscillator table` | has an oscillator of a Polysynth play a wavetable |
| `oscillator_sample device oscillator path` | has an oscillator of a Polysynth play a sound file |
| `click_sample device path` | gives a Kick Synth a sound file as its click |
| `impulse device path` | gives a Reverb, or an Amp as its cabinet, a sound file as its impulse response |
| `cycle_length device length` | sets how long the Time device's cycle is |
| `add_cycle_point device beat value` | adds a point to the cycle: 0.5 is its start, 1 its end and 0 the start of the one before; gives its index |
| `remove_cycle_point device point` | takes a point of the cycle away |
| `pick_key_color device on` | has the user's next click on the picture in the Preview pick a Chroma Key's colour |

- `device`: A device's id
- `oscillator`: An oscillator, from 0
- `table`: Which wavetable
- `path`: A file's whole path
- `length`: How long its curve is: a note value (1/16, 1/4T), bars (2 bars) or a number of beats
- `beat`: Where the point goes (in beats)
- `value`: The value there, from the lowest to the highest
- `point`: A point's index in the curve
- `on`: On (true) or off (false)

### `launcher`

Fills the Clip Launcher's slots from the clip bank, and plays them. A column is a track. get_song launcher tells what is in it.

| Action | What it does |
| --- | --- |
| `launch track row [toggle]` | plays a slot's clip from the next beat it waits for, and gives that beat; a group's plays its tracks' |
| `launch_row row` | plays every clip in a row, and gives how many |
| `stop track` | stops the clip of a track |
| `stop_all` | stops every clip |
| `fill track row entry` | puts a clip of the bank in a slot; gives the clip's id |
| `clear track row` | empties a slot |
| `move track row to_track to_row [copy]` | moves or copies a slot's clip to another slot |
| `add_row` | adds a row at the end; gives how many there are |
| `remove_row` | takes the last row away, if it is empty |
| `fold track on` | folds a group's column over those of its tracks, or opens it |
| `keys on` | whether the computer's keys launch |
| `quantize quantize` | sets what launched clips wait for |

- `track`: For launch, stop, fill, clear, move: A track's id. For fold: A group's id
- `row`: A row of slots, from 0
- `toggle`: Stops it if it plays
- `entry`: A clip in the clip bank, by its id there (get_song bank)
- `to_track`: The track it goes to, by its id
- `to_row`: The row it goes to
- `copy`: Leaves it where it is too
- `on`: On (true) or off (false)
- `quantize`: What launched clips wait for

### `midi`

Plays the selected track as a keyboard would, and says which MIDI devices mms listens to.

| Action | What it does |
| --- | --- |
| `note_on pitch [velocity]` | strikes a note, which sounds until note_off |
| `note_off pitch` | lets a note go |
| `control controller value` | moves a controller |
| `bend bend` | moves the pitch wheel |
| `raw bytes` | sends a whole message |
| `listen name on` | listens to a MIDI device or not; gives its name |
| `mpe on` | takes each note's own expression from its channel (MPE) |
| `computer_keyboard on` | plays notes with the computer's keyboard |

- `pitch`: A MIDI note: 60 is C4
- `velocity`: How hard it is struck; 100 without it
- `controller`: Which controller
- `value`: What it goes to
- `bend`: How far: 8192 is not at all
- `bytes`: The message's bytes in hexadecimal, as 90
- `name`: What the device is called, or part of it
- `on`: On (true) or off (false)

### `preview_file`

Plays a sound or video file from the browser, as clicking it there does, without adding it to the project.

| Action | What it does |
| --- | --- |
| `start path` | shows the file and plays it, unless that is off in the settings |
| `stop [close]` | stops it |
| `status` | how it goes, and the tempo found in it |

- `path`: A file's whole path
- `close`: Closes the preview too

### `project`

Makes, opens, saves and closes projects. Each open one is a tab, and the tools work on the one in front.

| Action | What it does |
| --- | --- |
| `new` | makes a project with two empty tracks, in a tab of its own |
| `open path` | opens an .mmsp file in a tab of its own |
| `save [path]` | saves the project with its history, over what is in that file; gives the path |
| `show tab` | brings a tab in front |
| `close [discard]` | closes the project in front |
| `check_history` | checks that the undo history leads to the project as it is |
| `quit` | quits mms, without asking about changes that aren't saved |

- `path`: For open: A file's whole path. For save: Where to, as an .mmsp file's whole path; without it, where it was saved last
- `tab`: A tab's number, from 1 (get_library projects)
- `discard`: Closes it also when it has changes that aren't saved, which are lost

### `render`

Exports the song or a clip to a file. It goes on after the answer: get_state tells how far it is, and then what came of it.

| Action | What it does |
| --- | --- |
| `start path [part]` | exports the song, over the file if it is there; gives its path. The settings tool sets its size and quality |
| `cancel` | stops that |
| `export_clip clip path` | writes a clip into a folder, as a file of its own |

- `path`: For start: The file's whole path. Its ending says what it is: mp4 or mov with video, wav, mp3 or flac. For export_clip: A folder's whole path
- `part`: The whole song or the loop; without it, what was exported last
- `clip`: A clip's id

### `plugins`

Finds plugins, and puts others in the place of those that aren't here. get_library plugins and missing_plugins list them.

| Action | What it does |
| --- | --- |
| `scan` | looks for plugins again; get_state tells while it does |
| `add_folder path` | looks in this folder too |
| `remove_folder path` | doesn't look there any more |
| `replace device [name]` | has something else play in the place of a plugin that isn't here, on this computer only |
| `keep_replacement device` | puts what plays in a plugin's place there for good, for everyone in a session |
| `ofx_hosts` | how the processes that OFX effects run in are |

- `path`: A folder's whole path
- `device`: A device's id
- `name`: One of mms's own devices or a plugin that is here, of the same kind; without it, nothing

### `multiplayer`

Edits the project together with others over the internet. Only for when the user asks for it: it lets others into the project.

| Action | What it does |
| --- | --- |
| `status` | how it goes, who is in the session and where they are |
| `host password` | shares the project in front; gives the code that others join with, along with the password |
| `join code password` | joins a session: its project comes in a tab of its own |
| `leave` | leaves the session, which ends it when it is one's own |
| `find person` | shows what someone is looking at |
| `remove person` | sends someone out of one's own session |

- `password`: The session's password
- `code`: The code the host was given
- `person`: Someone in the session, by name or number

### `paint`

Draws in animation clips, frame by frame. get_clips frames tells what frames there are.

| Action | What it does |
| --- | --- |
| `stroke clip beat color size points [taper] [erase]` | paints a stroke on the frame there, or on a new one |
| `delete_frame clip beat` | deletes the frame there |
| `tween clip beat on` | has the frame there turn into the next one bit by bit, or stay until then |
| `brush [tool] [color] [size] [smoothing] [taper] [backdrop] [song_opacity]` | sets what is given of the Paint panel's brush, for the user |

- `clip`: A clip's id
- `beat`: Where in the clip, in its content (in beats)
- `color`: A colour with how solid it is, as #rrggbbaa
- `size`: How thick (in pixels of a picture 1080 high)
- `points`: What the stroke goes through, from 0 to 1 of the picture's width and height
- `taper`: How far a stroke thins out at its ends
- `erase`: Takes away what is there
- `on`: On (true) or off (false)
- `tool`: What the mouse paints with
- `smoothing`: How far strokes are smoothed
- `backdrop`: What is behind the drawing while it is painted
- `song_opacity`: How far the song's picture shows through

### `view`

Shows parts of mms to the user. get_library layouts tells what layouts and panels there are.

| Action | What it does |
| --- | --- |
| `show view` | brings a view in front |
| `layout layout` | goes to a layout of the window |
| `editor_as as` | has the editor show a clip on its own or on the song's timeline |
| `open_dialog dialog` | opens a dialog |
| `close_dialog dialog` | closes it |
| `report_problem [message]` | opens the box with which the user tells those who make mms what went wrong |
| `window_size width height` | sets how large the window is |
| `probe` | plays a few seconds without a sound for the devices' pictures to show something, for screenshots where there is no audio device |

- `view`: Which view
- `layout`: A layout's name (get_library layouts)
- `as`: The clip on its own, or where it is in the song
- `dialog`: Which
- `message`: What to write in it, for the user to send or not
- `width`: How wide (in points)
- `height`: How high (in points)

### `panels`

Arranges the panels of the window. What changes is the layout that is on.

| Action | What it does |
| --- | --- |
| `place panel place [x] [y]` | puts a panel somewhere |
| `hide panel` | takes a panel away |
| `side_size side size` | sets how wide or high a side is |
| `share panel share` | sets how much of its side a panel has |
| `add_layout [name]` | copies the layout as a new one, and goes to it |
| `rename_layout name` | renames the layout |
| `remove_layout layout` | deletes a layout |
| `add_tabbed name views` | makes a panel that shows several views in tabs; gives its name. place puts it somewhere |
| `set_tabs name views` | sets the views in a tabbed panel |
| `rename_tabbed name new_name` | renames a tabbed panel; gives its name |
| `remove_tabbed name` | deletes a tabbed panel |

- `panel`: A view (arranger, mixer, inspector, editor, devices, automation, paint, scope, meters, preview, browser, history, bank, launcher) or a tabbed panel's name
- `place`: The side of the window, its middle, or a window of its own
- `x`: With place window: how far from the left (in points)
- `y`: With place window: how far from the top (in points)
- `side`: Which side
- `size`: How wide or high it is (in points)
- `share`: How much of its side a panel has, against the 1 of others
- `name`: For add_layout, rename_layout: What it is called. For add_tabbed, set_tabs, rename_tabbed, remove_tabbed: A tabbed panel's name
- `layout`: A layout's name (get_library layouts)
- `views`: The views in its tabs, in order
- `new_name`: What it is called from now on

### `meters`

Sets up the Meters and Scope panels. Place them first (panels place); get_song meters and scope tell what they read.

| Action | What it does |
| --- | --- |
| `measure track` | sets what the meters measure |
| `section section on` | shows a part of the Meters panel or hides it |
| `reset` | starts measuring loudness and peaks anew |
| `scope [length] [show] [zoom]` | sets what is given of the Scope panel |

- `track`: What they measure: a track's id, or the master track's
- `section`: A part of the Meters panel
- `on`: On (true) or off (false)
- `length`: How long a stretch it shows
- `show`: The sounds together, each on its own, or both
- `zoom`: How many times larger

### `settings`

Changes mms's settings, which go for every project, and the few of the project. get_library settings tells how they are.

| Action | What it does |
| --- | --- |
| `set [preview_autoplay] [preview_volume] [auto_stretch] [audio_export] [video_quality] [device_params] [clip_opacity] [oversampling] [render_oversampling] [name] [relay] [audio_input] [metronome] [comping] [count_in] [input_quantize] [render_format] [render_height] [render_fps] [render_tail]` | sets what is given |
| `theme theme` | changes the colours; gives the theme's name |
| `waveform_colors colors` | sets what waveforms are coloured by |
| `top_bar item on` | shows something in the top bar or hides it |
| `add_folder path` | adds a folder to the browser |
| `remove_folder path` | takes a folder out of the browser; the folder itself stays |
| `shortcut_hints on` | shows the bars that tell the shortcuts, or hides them |
| `set_shortcut shortcut keys` | gives something other keys; gives them as they are shown |
| `ask_shortcut shortcut` | has the next keys the user presses be a shortcut's |
| `reset_shortcut [shortcut]` | gives a shortcut, or all without one, the keys they come with |

- `preview_autoplay`: Files picked in the browser play at once
- `preview_volume`: How loud they do (in dB)
- `auto_stretch`: Loops are stretched to the song's tempo when they are added
- `audio_export`: What audio clips are exported as
- `video_quality`: The CRF of exported video: lower is better and larger
- `device_params`: How the device panel shows the parameters of mms's own devices
- `clip_opacity`: How solid clips are in the arrangement (in percent)
- `oversampling`: How much faster than the output distortion and synths run while playing
- `render_oversampling`: The same for exports
- `name`: What others in a session see the user as
- `relay`: The address of a relay of the user's own for sessions; empty for public ones
- `audio_input`: The device to record from by its name, or auto
- `metronome`: In this project: clicks while it plays
- `comping`: In this project: recording over a clip adds takes
- `count_in`: In this project: how many bars are counted in before recording
- `input_quantize`: In this project: recorded notes go to the grid
- `render_format`: In this project: what is exported
- `render_height`: In this project: how many pixels high exported video is
- `render_fps`: In this project: how many frames a second it has
- `render_tail`: In this project: how long exports go on after the end, for what rings on (in seconds)
- `theme`: A theme's name (get_library themes)
- `colors`: What waveforms are coloured by
- `item`: Something in the top bar
- `on`: On (true) or off (false)
- `path`: A folder's whole path
- `shortcut`: What the shortcut does, by its name there (get_library shortcuts)
- `keys`: The keys, as get_library shortcuts writes them: Cmd+Shift+K

### `input`

Works the window with the mouse and keys, for what no other tool does. Take a screenshot first: what is at x, y in it is at x, y here. Don't open what shows a system dialog (a file chooser): it stops mms until the user closes it.

| Action | What it does |
| --- | --- |
| `move x y` | moves the pointer |
| `click x y [right] [double] [held]` | clicks |
| `drag x y to_x to_y [steps] [right] [middle] [held]` | drags from there |
| `scroll x y dx dy [held]` | scrolls there |
| `key key [held]` | presses a key, which does what its shortcut does |
| `type text` | types text where the caret is |

- `x`: From the left of the window (in points)
- `y`: From its top (in points)
- `right`: With the right button
- `double`: Twice
- `held`: Keys held down meanwhile
- `to_x`: Where it is dragged to (in points)
- `to_y`: Where it is dragged to (in points)
- `steps`: Over how many frames; 12 without it
- `middle`: With the middle button
- `dx`: How far to the right (in points)
- `dy`: How far down the content moves (in points)
- `key`: A key: A, 1, Space, Enter, Escape, Delete, ArrowLeft, F1
- `text`: What is typed
<!-- The end of the tools -->

Sources: [what a tool is](src/mcp/tool.rs), [the tools](src/app/tools/mod.rs), [the server](src/mcp/server.rs), [the agents](src/mcp/agents.rs).

## Connect

Use the same mms executable as the running app:

```sh
target/debug/mms --send ping
target/debug/mms --send help
target/debug/mms --send state
```

`--send` must be the first argument. It connects to an existing app; it does not launch the GUI.

Both server and client choose the socket path using their own environment:

| Environment | Socket path |
| --- | --- |
| `XDG_RUNTIME_DIR` is set | `$XDG_RUNTIME_DIR/mms.sock` |
| `XDG_RUNTIME_DIR` is unset | `/tmp/mms-<uid>.sock`, using the process's numeric user ID |
| `XDG_RUNTIME_DIR` is unset, in macOS's App Sandbox | `mms.sock` in the temporary folder of the app's container. `--send` with the app's own executable finds it |

If the app and command shell have different environments, set the client's runtime directory to the app's actual directory. For example, the app used to verify these docs listens at `/run/user/1000/mms.sock`:

```sh
XDG_RUNTIME_DIR=/run/user/1000 target/debug/mms --send state
```

The server starts automatically. If another instance already owns the selected socket, the new instance continues without socket control and reports `control socket disabled: ...` on stderr. A stale socket is removed before binding. The server removes its socket when dropped.

Sources: [entry point](src/main.rs), [socket server and client](src/control.rs), [app startup](src/app.rs).

## Report a problem

File → Report a Problem… (Cmd+Shift+R, or `report [message]` over the socket) opens a box to tell those who make mms what went wrong. What is written there goes to the report server, https://reports.gregorlohaus.com, when you press Send (Cmd+Enter), and nothing goes there before or by itself. The box says what goes along. Escape closes it and keeps the message.

Opening the box takes a picture of the window as it is, without the box, and notes what was on it: the windows and panels and where they stood, what had the keyboard and what the pointer was on.

Screenshot, in the box, shows a part of the window: the window stands still for you to drag over what you mean, or to click what is outlined under the pointer, and the picture goes into the message at once, where the caret is, as `[Screenshot 1]`, with a small one below. Cmd+Shift+A does the same, whether the box is open or not. Take as many as you like; deleting the mark, or × on the small picture, takes one out again, and Escape goes back without one. Each goes along with what was in that area, in words: the controls by their names and values, and what of the project showed there (the tracks and bars, the clips, the notes, the device a card or window is of), with the ids the socket knows them by. A plugin's own window isn't mms's to take a picture of: the report says that it is open.

With the message go, as they are when you send it: what was done last (keys, shortcuts, clicks and drags with what they were on, in the window and in the project, widgets worked, edits, what agents did, socket commands, messages shown), where typing and the editing shortcuts go, what is open, on view and selected, the app's state with more of the selected clips and track, and the project with its undo history (its media by their names, not copied). Text typed into fields is noted only as typing. The code and password of a session are in no report: where the window shows them, they are painted over in the pictures.

To the server goes a gzipped JSON with `report.md` (the message), `state.md` (the rest of the above, with `~` for the home folder), `prompt.md` (what to ask an agent that looks into it), the pictures and the project. It takes 10 MB: of a larger report the largest files stay behind, and `state.md` says so. `MMS_REPORT_SERVER` names another server, to try things with. What it takes is in the README of the server, a program of its own (ReportServer).

Sources: [the log and what is sent](src/report.rs), [what is on the screen](src/report/screen.rs) and [of the project](src/report/place.rs), [the report server](src/report/server.rs), [the box](src/app/report.rs), [picking an area](src/ui/pick_area.rs).

### To Claude (dev builds)

For developing mms: with `cargo run --features report` the box is called Report to Claude, and tells a [Claude Code](https://claude.com/claude-code) session on your computer instead of the server. Cmd+Enter writes the report to `target/reports/<time>/` and starts `claude --bg` in this repository with the message and where that folder is, as a new session or going on with one picked under To (one that is open somewhere is copied).

The box only sends: the session is told that nobody answers it, so that it decides for itself and finishes rather than wait, and that work on the code, in a worktree or not, is only finished once it is merged into the local `main` and its worktree deleted, with nothing pushed. When it has finished, failed or been stopped, or waits for something only you can give it (a permission), a notice at the bottom right of the window says so until you close it, with the command that opens the session. mms asks `claude agents` every five seconds while a session it sent to is working, and forgets about them when it quits. `claude agents` lists the sessions, `claude attach <id>` opens one; they run with your own Claude Code permissions.

A guest in a session you host can send theirs to you, whatever build they run, unless you turn Reports to Claude off when you start it: that is where their box sends to first, and under To is also where it goes from them otherwise. What they send comes over the session to your mms, which writes it to the same folder and starts a new `claude --bg` in this repository. Its `report.md` says who it is from, what they run mms on, how they are connected and who else was there, then what they did and how their mms was; beside it are their pictures and their project, and `host.md` and `host-project.mmsp`: your own mms at that moment. The session is told that a guest wrote it, that it says what went wrong for them and doesn't speak for you, and that their mms can't be reached from here. Three are looked into at a time; the guest is told whether theirs was taken, and when Claude has finished with it.

Sources: [Claude's sessions](src/report/claude.rs).

## Wire protocol and replies

- Transport is `AF_UNIX` / `SOCK_STREAM`, not TCP, HTTP, WebSocket, JSON, or OSC.
- Send one UTF-8 command per line, terminated by `\n`. Blank lines are ignored.
- Tokens are separated by whitespace outside double quotes. Double quotes group a token and are removed. Single quotes and backslashes have no special meaning to the socket parser. There is no escaping for literal double quotes, and unmatched double quotes are not rejected.
- Commands and option spellings are case-sensitive unless an exception is described below. There is no shell expansion of `~`, `$VARIABLE`, wildcards, or command substitutions on the server.
- Relative file paths are interpreted by the running app, relative to its working directory. Prefer absolute paths.
- Success is `ok\n` or `ok\n<payload>\n`. Failure normally starts with `error <message>\n`. Payloads may contain multiple lines; they are unescaped human-readable text.
- There is no response length, request ID, subscription, or explicit end-of-response marker. For a simple reliable client, send one command, half-close the write side, and read until EOF. This is what `--send` does.
- A connection may carry multiple command lines. The server handles each line and writes its reply in sequence, but multiline replies are not separately framed. Do not assume one line of reply per command.
- Requests are executed on the GUI thread. The server waits up to 30 seconds for each reply, then sends `error timed out`. A timeout does **not** cancel the queued request. Do not blindly retry a timed-out mutation.
- Most handlers acknowledge immediately. Audio/UI synchronization and history commits occur later in the update; `ok` is not a general completion barrier. Export, scanning, recording, decoding, and analysis have additional asynchronous behavior described below.
- Commands are not transactions. A failure can follow partial changes: for example, `select-clips` clears the previous selection before validating every ID, and importing into `new` can leave a new track if file reading fails.
- Many handlers ignore extra arguments or accept permissive defaults. Use the documented syntax instead of relying on every malformed request being rejected.

CLI exit codes: `0` when the collected reply does not start with `error`; `1` when it does; `2` on connect/write failure. The current client ignores read/shutdown errors, so exit `0` alone is not proof of a complete response. Check the reply as well. For example, `flow` reports a failed render inside an `ok` payload.

Shell quoting and socket quoting are separate: `--send` automatically wraps arguments containing whitespace in double quotes. This works for `--send add-device 0 "Drum Synth"`, but it does not escape embedded double quotes or preserve an empty shell argument as a quoted empty token. Raw socket requests can represent an empty argument as `""`.

### Python client

This example uses only the standard library. It preserves empty arguments and rejects characters it cannot safely encode in this line protocol.

```python
import os
import socket


def command(*args):
    runtime = os.environ.get("XDG_RUNTIME_DIR")
    path = (os.path.join(runtime, "mms.sock") if runtime is not None
            else f"/tmp/mms-{os.getuid()}.sock")
    tokens = [str(arg) for arg in args]
    if any('"' in token or '\n' in token or '\r' in token for token in tokens):
        raise ValueError("Double quotes and line breaks cannot be encoded")
    request = " ".join('"' + token + '"' for token in tokens) + "\n"
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
        sock.settimeout(35)
        sock.connect(path)
        sock.sendall(request.encode("utf-8"))
        sock.shutdown(socket.SHUT_WR)
        chunks = []
        while chunk := sock.recv(65536):
            chunks.append(chunk)
    reply = b"".join(chunks).decode("utf-8")
    if reply == "ok\n":
        return ""
    if reply.startswith("ok\n"):
        return reply[3:].removesuffix("\n")
    raise RuntimeError(reply.rstrip() or "No reply")


print(command("state"))
# track_index = int(command("add-track", "Drums"))
# device_id = int(command("add-device", track_index, "Drum Synth"))
```

## IDs, indexes, units, and selection

| Argument | Meaning |
| --- | --- |
| `<track>` | Zero-based track **index** in `state`, not the track's `id=` value. Indexes can change when tracks are removed or reordered. |
| `<clip>` | Project clip **ID**, from `clips` or the reply to `import-file`. |
| `<device>` | Device **ID**, from `state`, `add-device`, or `add-plugin`. Device commands search regular tracks, not the master track. |
| `<plugin index>` | Zero-based index in the current `plugins` listing. |
| `<param index>` | Zero-based position printed by `params`, not the parameter's `id=` value. |
| `<take>` / `<marker>` | ID printed by `takes` / `markers`, local to that clip's data. |
| `<beat>` | Floating-point musical beats, starting at zero. At 4/4, beats `0`, `4`, `8` are bar starts. |
| MIDI note `start` / comp range | Beats in the MIDI clip's content coordinates, including any clip offset; not absolute arrangement positions. |
| Warp marker `beat` / `source` | Content beat position / source-media time in seconds; for an animation clip, the beat of its drawing. |
| `<x>`, `<y>` | egui logical coordinates in the app viewport, not global desktop coordinates. Screenshot pixels may differ when display scaling is not 1. |

`select`, `select-clips`, `select-time`, and `open-clip` affect different selection fields. Selecting clips does not open their editor or clear a time selection. A remaining time selection takes priority for `split`. Inspect the UI when switching between selection-based operations; there is no dedicated `clear-time-selection` command.

The command tables use `<required>`, `[optional]`, and `a|b` for choices. Do not send those brackets or separators literally.

## Inspection

| Command | Behavior / payload |
| --- | --- |
| `ping` | Returns `pong`. |
| `help` | Returns the built-in command summary. |
| `state` | Transport playing/recording/count-in state, playhead, the remembered play position (`cue`, `-` when none), tempo, loop range; view, detail tab/clip, selected track name and file; audio host, sample rate, load and xruns (or audio error); each track's index, ID, name, mute/solo, clip count and meter level, `group` or `return` where it is one, and what it sends (`sends=[<return> <dB> pre\|post, …]`); device IDs, kind, format, parameter count, disabled/editor/error flags; plugin count and scan flag. It does not list master-track devices. |
| `clips` | Every clip: ID, track index, kind, name, arrangement start, length, content offset, and MIDI note count or media path. |
| `notes <clip>` | MIDI notes: note ID, pitch, content start, length and normalized velocity. `*` marks selected notes. Errors for non-MIDI clips. |
| `status` | Current transient UI status text, or an empty payload. Useful for export and recording feedback, but not a durable job log. |

## Transport

| Command | Behavior |
| --- | --- |
| `play` | Starts playback from the current playhead if not already playing. This command calls playback with no count-in. |
| `pause` | Pauses if playing, leaving the playhead at its current position. |
| `stop` | If playing, pauses and seeks to the playback origin. If already paused/stopped, seeks to beat zero. It does not always mean “go to zero.” |
| `seek <beat>` | Sets playhead and playback origin, leaving the remembered play position; clamps negative beats to zero. |

**Space** plays from the remembered play position, a flag on the arranger's ruler: where the ruler, or the time tool in the arranger or an editor, was last clicked, or the start of the clip last clicked with the select tool. Other clicks with the select tool leave both it and the playhead be. **Shift+Space** plays on from wherever the playhead is, as it was left. Either pauses while playing.
| `tempo <bpm>` | Sets tempo, clamped to 20–400 BPM. |
| `loop on\|off [start end]` | Enables looping only when the first argument is exactly `on`. If both bounds parse and `end > start`, updates the range, clamping start to at least zero. Missing/invalid bounds leave the previous range in place; they do not produce an error. |

Sources: [handlers](src/app/commands.rs), [transport](src/session.rs).

## Project files and history

| Command | Behavior / payload |
| --- | --- |
| `new` | Opens a tab after the one in front with a new project containing **two empty tracks**, `Track 1` and `Track 2`. Selects the first, resets the file path/history, pauses playback and seeks to zero. It does not create a zero-track project. |
| `open <path>` | Loads an `.mmsp` archive, including available history/plugin state; replaces the project on success, pauses and seeks to zero. Reports load errors. |
| `save [path]` | Saves the project, selection, history and available plugin state. Uses the existing path when omitted; errors if there is none. Replaces the supplied extension with `.mmsp` unless it is already exactly `mmsp`. Returns the resulting path. |
| `undo` | Undoes one history entry if available and prunes invalid selections. At the beginning, succeeds without changing anything. |
| `redo` | Redoes one entry if available and prunes invalid selections. At the end, succeeds without changing anything. |
| `history [entry]` | Without an argument: entry count, cursor, numbered labels and operation counts; `>` marks the cursor entry. In a shared project the first line ends with `others=<n>`, and the steps others took come among one's own in the order they were taken, unnumbered, as `- <label> (<n> ops) by <name>`. With an argument: details of that **one-based** entry of one's own. `history 0` is invalid. |
| `history-jump <n>` | Moves to the history cursor after `n` entries. `0` is the empty history baseline; values beyond the last entry are clamped to the end. Rebuilds project and selection. |
| `history-verify` | Replays history to the current cursor and compares project and selection. Plugin-state blobs are excluded from the project comparison. Returns `replayed <n> entries from an empty document`, or an error describing the mismatch. Does not edit the current project. Refuses in a project that was shared, as one's own steps don't make it alone. |
| `quit` | Requests app closure and allows it immediately. |

**The socket handlers for `new`, `open`, and `quit` bypass the GUI's unsaved-changes confirmation. Save first if you need the current work.** File saving does not create missing parent directories. Media paths are stored as references; the save code does not bundle source audio/video files into the archive.

History commits are made by the app update, not explicitly once per socket command. Do not assume a one-to-one mapping between commands and undo entries, particularly with concurrent clients or ongoing UI interaction/recording.

Sources: [document lifecycle](src/app.rs), [archive format and saving](src/file/mod.rs), [history](src/history.rs).

## Multiplayer

File → Multiplayer… shares the project in front, or joins someone else's. The host sets a password and gets a code of ten letters and digits; whoever types both joins, up to seven people with the host, from any network. Nothing is set up on a router: the two computers connect straight to one another with the help of public servers ([iroh](https://www.iroh.computer)), or through a relay where their networks don't allow that. Everything is encrypted from one mms to the other; the servers see addresses and how much is sent, not what. The password itself is never sent. A relay of your own goes under Settings → Multiplayer. Everyone needs the same version of mms.

The host's mms keeps the project; a guest gets it in a tab of its own, and keeps it as an unsaved copy once the session is over. Each edit goes to the others as it is made, and everyone's undo takes back only their own. A frame, clip or track one made stays when one takes that back if others have put something in it meanwhile: only what one put in it oneself goes, and Redo brings that back. Samples, videos and other media are sent along, as are the states of plugins. What each person sees and hears for themselves stays theirs: the selection, playback, the loop, solo, record arming, track heights, folded devices, zoom and layout. What others do waits while you drag something or record. A guest whose connection is lost comes back by itself for five minutes.

The History panel shows everyone's steps in the order they were taken. Those of others are dim, with the name of whoever took them in their colour and a ring in it on the graph; a knob they turn is one step, as one's own is. They can't be gone to: Undo, Redo and clicking a step go only over one's own, and a step of one's own that is taken back stays taken back for everyone, while what others did after it stays. Others' steps say what they did, Undo and Redo included ("Undo Move Clip"). Saving keeps them with one's own, so a guest's copy shows them after the session too; there, as for the host, Undo still goes back no further than where the project was shared.

The top bar names the others, each in a colour of their own, and their cursors move in the views with their names on them. A cursor is on what it points at (a beat on a track, a note, a knob, a point of the picture), so it is at the same place in the song for everyone, however each has scrolled, zoomed and laid out theirs. Where that isn't on one's screen, it stands, paler, on the track's row in the arranger, its group's or its name, and where none of these is in sight, at the edge of the view towards it. Pointing under the last track is pointing there for everyone, however much room each has under theirs. The arranger's ruler shows everyone's playhead, with a line down the tracks while they play, and the overview where each one points. Clicking a name, or Go To in the window, goes to where they are.

A plugin that isn't on one's computer isn't loaded there; it stays in the project with its settings. A window lists such plugins when a project is joined or opened, each with a menu of what to put in its place, which is also on the plugin's card in the device panel. That plays only where the plugin is missing, so it changes nothing for those who have it, until it is told to be used for everyone.

| Command | Behavior / payload |
| --- | --- |
| `session` | How the session of the project in front goes: `open`, what is wrong, or `not shared`, with the code for its host; then a line for each person (seat, name, system, how they are connected and where they are in the project) and for each file on its way. |
| `session host <password>` | Shares the project in front and returns the code at once. Others can join when `session` says `open`. |
| `session join <code> <password>` | Starts joining; `session` tells how far it is, and why it failed. The project opens in a tab when it is there. |
| `session leave` | Leaves the session, or ends it for everyone as its host, or stops joining. |
| `session find <person>` | Goes to where someone is, by name or seat: what their mouse points at, else their playhead. |
| `session kick <person>` | Removes someone, by name or seat. For the host. |
| `missing-plugins` | The plugins of the project in front that aren't installed: format and id, name, devices, tracks and what plays in their place. |
| `replace-plugin <device> <name>\|none` | Has a built-in device or an installed plugin of the same kind play in place of the plugin `device` where that isn't installed. |
| `keep-replacement <device>` | What plays in place of the plugin `device` takes its place for everyone. |
| `show-multiplayer [off]` | Opens or closes the window. |

Sources: [the room and the connection](src/multiplayer/mod.rs), [the app's side](src/app/multiplayer.rs), [the windows](src/ui/multiplayer.rs), [the others' cursors](src/ui/people.rs).

## Tracks, selection, and arrangement editing

| Command | Behavior / payload |
| --- | --- |
| `add-track [name]` | Adds a track after the others (before the returns) and selects it. Default name is `Track <new track count>`, returns not counted. Returns the new **track index**. No instrument is added automatically. |
| `add-return [name]` | Adds a [return track](#return-tracks-and-sends) after everything else and selects it. Default name is `Return 1`, `Return 2` and on. Returns its track index. |
| `remove-track <track>` | Removes a track, a group (what is in it stays) or a return, with all that is sent to it. |
| `send <track> <return> [<dB>\|off] [pre\|post]` | How much of a track, a group or a return goes to a return (both by index), from -60 dB, which is off, to +6, and whether before or after its fader. Returns what it is now, `-12.0 dB post`; with neither, only says so. An error where what is sent would come back round to the track. |
| `select <track>` | Selects a track by index. Also determines the live MIDI target when the app synchronizes MIDI routing. |
| `select-clips [clip ...]` | Replaces the selected clip-ID set. With no IDs, clears that set. Validates IDs in order; an error can leave a partial selection. |
| `open-clip <clip>` | Selects only that clip, selects its owning track, opens the Clip detail tab and shows the detail panel. |
| `tool pointer\|time\|pen\|erase\|slice` | Selects an editing tool. In the note editor the pen shows, faintly, the note a click would draw where the pointer is over no note (on its row, from the grid step it is in, as long as the last note drawn or picked), and its right button erases as the eraser does: a right-click the note under it, a right-drag each note it crosses. |
| `snap <label>` | Sets the snap grid using an exact label from the table below. |
| `select-time <start> <end> [track ...]` | Stores an arrangement time selection, ordering the bounds from smaller to larger, and replaces the time-selection track set with the supplied track indexes. With no tracks the set is empty, **not all tracks**. |
| `delete-time` | Removes clip material within the current time selection on its selected tracks, splitting boundary-crossing clips as needed. Leaves a gap; does not ripple later clips left. |
| `duplicate-time` | Copies the portions of clips inside the time selection onto the same tracks, shifted by the selection's length. Does not push existing material aside. Selects the copies and advances the time selection to the following interval. |
| `join` | Joins the clips in the time selection into one clip of exactly that range on each of its tracks, and selects them (Cmd+J in the arranger and the clip editor). Where none of the tracks has a clip in the range, each gets an empty MIDI clip of it; groups hold none, and a muted clip there is not covered up. Returns the new clips' IDs. |
| `split` | With a time selection: splits at both selection boundaries on the time-selection tracks and selects clips inside. Otherwise splits selected clips at the playhead; if no clips are selected, uses clips crossing the playhead on the selected track. |
| `slice <clip> <beat>` | Splits the specified clip at an absolute arrangement beat and selects the new right-hand clip. |
| `expand-automation [on\|off]` | Opens or closes the automation lanes of every track that has some, the master's too (A in the arranger; a track's own **A** button does it for that track), and with `on` shows lanes at all, as `show-automation on` does. Without `on\|off` it opens them unless they are all open and shown, then closes them. Each is a step of the history. Replies `on` or `off`; `error no track has automation lanes` where none has. |

`delete-time`, `duplicate-time`, and time-selection `split` require a stored time selection. The split/slice handlers can report `error nothing to do`. A successful time-range command does not necessarily imply any material was affected (for example, the track set may be empty).

| Snap label | Grid in beats |
| --- | --- |
| `Off` | Disabled |
| `Auto` | Follows each view's zoom (below) |
| `1/1` | 4 |
| `1/2` | 2 |
| `1/4` | 1 |
| `1/8` | 0.5 |
| `1/16` | 0.25 |
| `1/32` | 0.125 |

A `D` after a value makes it dotted, a `T` a triplet (`1/8T`); `finer` and `coarser` step from the grid there is. The **Auto** grid (also in the transport's Grid menu), the one mms starts with, changes with the zoom: each view (the arranger, the clip and automation editors) snaps to the finest note value, from a whole note to a 32nd, whose lines stand at least 24 points apart there. Finer and coarser (Cmd+1 and Cmd+2, or `snap finer`/`coarser`) make an automatic grid's lines denser or sparser, two steps either way, each halving or doubling that spacing. Recording's input quantize, the paint view's frame keys and the socket's `quantize` and `notes-edit` snap to it as the arranger shows it.

Sources: [operations](src/ops.rs), [project edits](src/model/mod.rs), [selection and snap](src/session.rs).

### Return tracks and sends

A return is a track that plays what others send to it, through audio effects of its own, so that many tracks share one reverb. It takes no clips, notes or input and stands in no group. **+ Return** at the top left of the arranger, **+** beside the returns in the mixer, or `add-return` adds one; there can be any number. Returns are always the last tracks: at the bottom of the arranger, over the master, and at the right end of the mixer.

Every track, group and return has a send for each return: how much of it goes there, from off to +6 dB, and whether it is taken after its fader, as one starts out, so turned down with the track, or before it (**P** beside its knob). They are on each strip of the mixer and, for the selected track, in the first card of the device panel. A send's amount is automated and modulated as the volume is: right-click its knob, or name it to the socket as `send <return>`, as in `automation-lane 2 send 9` or `modulator 41 0 map send 9 0.5`. A return can send to the other returns, as long as nothing comes back round to where it was: where it would, there is no send.

- A muted track sends nothing, before its fader either. A soloed track is heard with the returns it sends to. A soloed return is heard alone, with what is sent to it from everywhere, though the tracks themselves aren't heard.
- A late device (a look-ahead, a plugin with latency) in a return, a group or a track holds back whatever is mixed with it by as much, so all that is summed is in step to the sample.
- A track's copy sends as it does. Removing a return takes what is sent to it away as well, with its automation and modulation, in one step of the history.
- What a return still plays after its tracks have ended is in a rendered file as every device's tail is.

Sources: [returns](src/model/returns.rs), [what goes where, in which order and how late](src/model/graph.rs), [mixing](src/audio/render.rs).

### Taking sound from another track

A track's input can be the sound of another track, a group and a return among them, or what comes out of any one device on it, however deep: a device in its chain, a pad of a Drum Machine, a band, a layer, a device in the chain on one of those. It is listened in on, so it goes on where it went before as well. The track that takes it treats it as any other input: it is heard as its Monitoring says (Auto, while it is armed; In, always), goes through the track's devices, sends and meter, and is [recorded](#audio-recording). A device's sidechain is picked from the same sources, those on the other tracks; what a [modulator follows](#modulators-that-follow-a-sound) and a [Visualizer](#visualizer) draws from all of them.

The input's menu lists the tracks under **From a Track**. One picks a track with a click, or goes on into what is in it: After Fader, then its devices in their order, a device's outputs, the devices in the chain on each. The track then says where its sound comes from on its input, in its header and its strip, with the whole way there on hover.

| Source | What it is |
| --- | --- |
| A track | What comes out of its devices, before its volume, pan and mute: a group's is all that is in it through the group's effects, a return's what is sent to it through its own. |
| After Fader | The same after them. |
| An audio effect | What it makes of everything that comes to it. One that is off, or a plugin that isn't installed here and has nothing standing in for it, gives what comes to it. |
| An instrument | Its own sound, without the clips and instruments it plays beside. One that is off is silent. |
| An output (pad, band, layer) | What comes out of the chain on it, after its level and pan. |

- Muting a track silences After Fader and leaves the rest as it is, so a track can be heard only through what takes its sound. A solo elsewhere changes nothing about what is taken; the track that takes it, soloed, is heard with it, while the track it is from isn't heard itself.
- What is late (behind a look-ahead or a plugin with latency) is in step to the sample with all the track that takes it plays beside it, and with the rest of the mix. An input that isn't heard makes nothing late.
- A source is the same one wherever it is moved, whatever it is called. A track copied together with the one it takes from takes from that one's copy. When its device or track is removed, or a Drum Machine's or layer device's chain with it, the input goes back to None in the same step of the history, and undoing that brings both back.
- A track can't take what its own sound gets to: itself, its group, a return it sends to, a track that takes from it. Those aren't offered, and the socket says why. A track put in a group it takes from lets go of it, and a return whose sound a track takes isn't there to send to from it.
- Rendered files have it as it is heard. Notes, pictures and the master are no sources.

`audio-sources` lists them for the socket, each by its key and by the names leading to it, either of which `track-input <track> from …`, `sidechain <device> from …` and `modulator <device> <i> sound from …` take:

```
$ audio-sources 3
track:1 Drums
fader:1 Drums "After Fader"
device:4 Drums "Drum Machine"
output:4:1 Drums "Drum Machine" Kick
device:9 Drums "Drum Machine" Kick Reverb
$ track-input 3 from Drums "Drum Machine" Kick Reverb
device:9 Drums "Drum Machine" Kick Reverb
```

Of those with one name the second is called `Kick 2`, and so on. A track can be said by its index, too.

| Command | Behavior |
| --- | --- |
| `audio-sources [<track>]` | Every source there is, or with a track those it can have for its input. |
| `track-input <track> from <source>` | Has the track take it. Its other choices are under [Audio recording](#audio-recording). |
| `sidechain <device> [none \| from <source>]` | What keys a device (the Compressor, the De-esser, the Ducker, the Gate, the Dynamic EQ, the Auto Filter, the Frequency Shifter's Ring, the Vocoder, audio plugins): a source on another track. What a Visualizer draws, too, which can be on its own. Without more, says which; on a device that takes none, says that. |

Sources: [what there is to take](src/model/source.rs), [listening in](src/audio/tap.rs), [the menu](src/ui/sources.rs).

## Devices and plugins

**Audio Units** (macOS): instruments, effects and music effects, version 2 and version 3 (app extensions). mms lists every one macOS has, so there is no folder to set. Version 3 units run in a process of their own that macOS starts, as does any other unit macOS doesn't let mms load itself. A project with an Audio Unit opens on other systems too, where it counts as a plugin that isn't installed.

### Parallel chains

A device with several outputs (a Drum Machine: one per pad, after its level and pan; a Band Split: one per frequency band of what reaches it; an Audio Layer: its input, once per layer) can send each through a chain of audio effects of its own. An Instrument Layer's layers each take a chain that starts with an instrument (or several) followed by audio effects: every instrument plays the track's notes, so one part plays through several instruments at once. The outputs are then lined up (a chain with a late plugin holds the others back to meet it) and mixed, and the mix goes on through the track's own chain. In the device panel, cards sit edge to edge in chain order: in a panel wider than it is tall, in one row, each the panel's whole height, scrolling sideways; in one taller than it is wide, in one column, each the panel's whole width and as tall as what it holds, scrolling down (a plugin's long list of parameters scrolls inside its card). The line between two devices (beside one across, above one down) is where one is added (hovering it shows a +, clicking it opens what fits there) and where a dragged device is dropped, and each chain ends in a + of its own, a row of its own down a tall panel. A device's outputs and the chain shown follow it. The device's **Outputs** card lists them, an output with effects showing how many; clicking one shows its chain beside it as ordinary cards (one output's at a time: clicking another switches to it, clicking the one shown folds it), with + at its end and the lines between its effects to add more or drop a dragged one, underlined in the device's colour, and a **Mix** card where the chains meet. Folding only hides a chain; it keeps playing. The arrow at a device's start folds it to its name, its outputs and the chain shown with it, until it is unfolded, and the one on its modulators folds them to a strip; both are saved with the project and steps of its history (`device-fold`). Effects in a chain are devices like any other: they automate, modulate and keep their presets; `state` marks them `output=<device>:<output>`. Removing the device removes its chains. What comes out of a chain, or of any device in it, can be [another track's input or key a device](#taking-sound-from-another-track). The **Scope** panel (a tab of the Detail panel) draws what the project's Scope devices hear over a window of the song's time, from a 1/16 to 4 bars, that starts on the window's multiples of the song's beats and repeats with the song, so a part that repeats stands still. **Layers** draws each device's sound in its track's colour, **Sum** all of them added up (sample by sample, before they are drawn), **Both** the layers with the sum's edges over them; 1× to 8× enlarges the level. A chip for each device shows or hides its layer, Alt-click shows it alone. With the song stopped it keeps time at the tempo, so notes played live still draw. The devices' sound is only gathered while the panel shows. The two layer devices mix their layers at each layer's level and pan, which their cards list as rows (only for the layers in use), and their **Layers** card names each layer after the first device in its chain (an empty one is Dry on an Audio Layer, Empty on an Instrument Layer). A chain can't hold a device with chains of its own (a Band Split or a layer device). A chain on a band a Band Split has been set without is kept, listed as off and silent, for when it has that band again.

| Command | Behavior / payload |
| --- | --- |
| `plugins` | Lists scan results: index, `clap`/`vst3`/`au`, name, vendor, instrument/effect designation and path (for an Audio Unit, its id: type, subtype and manufacturer). |
| `rescan-plugins` | Requests a rescan; returns before it completes. Inspect `state` for the `scanning` flag and then obtain a fresh `plugins` list. |
| `add-plugin <track> <index\|name> [clap\|vst3\|au]` | Creates a scanned plugin on the track and selects the track. Returns the device ID. Names match exactly ignoring ASCII case, not by substring. Format filters name lookup only; an index directly selects that list entry. An unrecognized format is treated as no filter. Where a name is there in several formats and none is given, an Audio Unit comes last. |
| `add-device <track> <name> [output <device> <output>]` | Adds a built-in device with an exact, case-sensitive name from the catalog below. Returns the device ID. With `output`, the device goes at the end of the parallel chain on that output (from 1) of a multi-output device on the same track: an audio effect, or on an Instrument Layer's layer, an instrument or audio effect. |
| `device-chain <device> main\|<source device> <output> [position]` | Moves an audio effect (or, onto an Instrument Layer's layer, an instrument) into the parallel chain on an output (at a position from 1, else at the end), or back into the track's chain (`main`; without a position, the last place its kind fits). A place that would break the chain's order (note effects, instruments, audio effects, video effects) is refused. |
| `outputs <device> [<output> open\|close]` | A multi-output device's outputs, each with its parallel chain (device IDs and names) and whether it is unfolded in the device panel; `open`/`close` unfolds or folds one. While the device itself is folded none shows. |
| `device-fold <device> [device\|modulators on\|off]` | Folds a device in the device panel to its name, its outputs and their chains with it, or its modulators to a strip. Each is an undoable action. Without more, says which are folded. |
| `remove-device <device>` | Removes the device and its automation lanes, then prunes selections. A device's parallel chains go with it. |
| `set-input <device> <input> [none\|<track>]` | Chooses the track whose picture goes into an input of a video device: an OFX plugin's, a Mask's (`Matte`, for its Track shape), or a Displace's (`Map`, for its Track source). |
| `inputs <device>` | A device's picture inputs, one per line: name, label, whether it is the main one, a mask, and optional, and its source track's ID or `-`; and a plugin's settings that aren't parameters. |
| `handles <device> [off]` | Puts a Mask's or a Transform's handles over the picture in the Preview, or takes them off. |
| `path <mask> [list]` \| `path <mask> add <after> <x> <y> [curve]` \| `path <mask> move <point> <x> <y> [curve]` \| `path <mask> remove <point>` | A Mask's path: lists its points, adds one after another (and says its number), moves one, or takes one out. Points count from 1; x and y are % of half the picture from the mask's middle, across and up; curve is 0–100. Automation and modulators of the other points follow them. |
| `editor <device> open\|close` | Opens/closes the plugin's native editor, or a built-in device's own (every note effect and most instruments and audio effects have one). Only `close` chooses closing; missing/other values attempt to open. Opening can fail, for example if the plugin has no supported editor. |
| `params <device> [filter]` | Lists parameter index, parameter ID, name, normalized value and formatted value. Optional filter is a case-insensitive substring of the parameter name. No match gives an empty payload. |
| `set-param <device> <index> <value>` | Sets a **normalized** value, clamped to 0–1. Returns its formatted value. Does not accept Hz, milliseconds, dB, or a parameter name in place of the index. |

Devices are inserted in kind order: note effects, instruments, audio effects, video effects; new devices of the same kind follow existing ones. The socket has no device-reorder or enable/disable command. Parameter writes set the stored value; existing automation can override the value used during playback.

### Copying devices

In the device panel a click on a device's card (on its name or anywhere nothing else on it takes the click) picks it, and Shift-click adds a device to those picked, or takes it out; Shift-click on a folded device's name picks it rather than unfolding it. Picked cards are tinted and outlined in the theme's accent. Clicking in the device panel gives it the keyboard's editing shortcuts, as clicking the arranger or the editor does theirs, and they act on the devices picked on the track it shows:

| Keys | What they do |
| --- | --- |
| Cmd+C | Copies them, each with everything it carries: its parameters, its plugin's state as it is now, its samples, its kit, pattern, curves and files, its modulators, and the parallel chains on its outputs with their devices (and what stands in for a plugin with it). |
| Cmd+X | Copies them and takes them out. |
| Cmd+V | Pastes copies onto the track the panel shows, with ids of their own, in the order they had, as one step of the history (in a shared project, an edit like any other). The first goes right after the last device picked on that track and each next after the one before it, where its kind keeps that chain in order (note effects, instruments, audio effects, video effects; into a parallel chain only what it takes, and no device with chains of its own); one that can't go there, and every one when nothing is picked there, goes at the end of its kind in the track's own chain. The copies are then the devices picked, so pasting again puts the next copies after them. |
| Delete, Backspace | Removes them, with their parallel chains. |
| Cmd+A | Picks every device on the track. |
| Escape | Picks none. |

A copy leaves off what it took from the track it lands on (a sidechain from that track or anything on it, a video input of its picture) and the modulator mappings to devices not copied with it; mappings to the track's volume and pan stay. A modulator goes on following what it did, or the copy of that where it was copied too. Automation lanes belong to the track and are not copied. The devices copied stay on mms's own clipboard, apart from the clips', so they can be pasted onto tracks of another open project too. Which devices are picked is part of the selection, saved with the project and stepped through by Undo, as the clips picked are.

| Command | Behavior / payload |
| --- | --- |
| `select-devices [<device>...]` | Picks the devices, all on one track, which it selects; with none, none. `state` marks them `selected`. |
| `copy-devices` \| `cut-devices` | Copies the devices picked (cut: and removes them) as Cmd+C and Cmd+X do. Replies with their names. |
| `paste-devices <track> [after <device>]` | Pastes the devices last copied onto the track, as Cmd+V does: after the device given (on that track), else each at the end of its kind. Replies with the ids of the copies, which are then picked. |

### Built-in catalog and parameter order

Built-in devices compute in 64 bit: their filters, envelopes, oscillators and delay lines keep their state and do their arithmetic in double precision, taking and giving the 32-bit blocks passed between devices (which plugins take too). A 40 Hz EQ bell at 96 kHz adds nothing measurable (more than 94 dB under the signal; in 32 bit it added noise 59 dB under). Their parameters glide: an automated or modulated value is given once a block (64 samples), and each device moves from where it was to where it is across the block (filters a 16-sample stretch at a time, the EQs' every sample), so a swept gain or cutoff doesn't buzz at the block rate (an LFO on the EQ's output left a buzz 46 dB under a tone; now more than 80). The thread that renders, live or offline, treats denormals (numbers below the float format's usual range, which a tail dying away to silence is made of and many processors are slow on) as zero.

The **Distortion** shapes at up to four times the output's rate, as the Oversampling setting lets it, so the harmonics a shape makes above what the output holds are filtered away instead of folding back, and takes each curve's average on the way from one sample to the next rather than its value at each (antiderivative antialiasing), which helps most where the oversampling is off: a 1760 Hz tone driven flat out into Soft folds back 58 dB under it at 4x, 43 at 2x and 23 at the output's own rate. Going up and back down makes it 24 samples late at any setting, which the latency compensation makes up for, and its dry signal waits as long, so a Mix between 0 and 100% doesn't comb, with Clean Lows on either. Its Tone at 20000 Hz is open. A Bias moves the middle of the sound along the curve, so the halves of the wave bend differently and even harmonics come in; it moves further the harder the sound is driven, so they stay as strong at any Drive. Tube is lopsided by itself (its second harmonic is 15 to 20 dB under a note driven 6 to 48 dB), and a negative Bias evens it out. In Rectify the Bias is how much of the lower half of the wave is turned up: all of it at −100%, an octave up at any Drive, none at 100%. Crush's Drive takes away bits, from 12 down to 2, as it makes the sound louder.

The **Saturator** gives a sound the colour of tape, a console or a tube, driven gently where the Distortion drives it hard, through the same shaping (as many times faster than the output, as free of what would fold back: of a 1760 Hz tone driven 24 dB nothing over −80 dB at 4x). **Tape** follows a magnet's curve in a loop, another way up than down: Jiles and Atherton's model as Chowdhury runs tape by it (DAFx-19), without the small share of its own field a magnet adds to the one it is in, so each step is solved whole; it stays within 4% of the full equation stepped finely. Its harmonics are odd: of a tone at −12 dBFS the third is 1% at a Drive of 0 dB and 3% at 6. The Speed sets where the head lifts the lows (30, 55 or 105 Hz at 7.5, 15 and 30 ips, by the Head Bump), how much goes missing off the top (some 3, 1.5 and 0.5 dB at 15 kHz), and how soon loud highs wipe themselves out: at a Drive of 12 dB a 10 kHz tone at −12 dBFS comes out 14 dB under one at 1 kHz at 7.5 ips, 5 dB at 15 and 2 at 30. **Console** has each side leak into the other, the highs 7 dB more than the middle, then a transformer that bends the lows (the third harmonic of 40 Hz is over 15 dB above that of 1 kHz), then a stage that bends everything a little. **Tube** is one lopsided triode, its second harmonic ahead of its third (5% and 3% of that tone at 6 dB). The Bias is what tape is recorded with, less of it opening the loop, so it is grittier and quiet sounds sink, more of it cleaner and duller; for the other two it is how lopsided they are. The Tone tilts the sound round 1 kHz by up to 6 dB either way. **Wow** and **Flutter** bend the pitch slowly and quickly, each a sine with something of a wander beside it and never further than its cents; both are where the song has them, so a bar wanders the same way live and in a render. A tape running slow is heard late, so with them the sound comes up to a few milliseconds later than the device says it is (half of 0.48 × the bend ÷ the rate on average: 1.7 ms for 10 cents at 0.8 Hz), and hiss (**Noise**, off to start) runs while the song does. However hard it is driven it comes out as loud as it went in: the drive is made up for by what the shape does to a tone as loud as music, at once, and with the Makeup Mode at Auto by what is measured, up or down, as in the Compressor, within 1 LU from −12 to 36 dB of Drive. It is 40 samples late at any setting, which the latency compensation makes up for, and its dry waits as long.
The **Acid Synth** runs its oscillator, ladder and drive the same way and is 12 samples late, made up for like the Polysynth's; below 10 Hz is taken out of its output, as a 303's is coupled, so the offset its resonance leaves doesn't thump in and out with each note. The **Limiter** keeps the peaks between samples under its ceiling too (true peak), finding them on a copy of its input at up to four times the output's rate; that takes 12 samples on top of its lookahead, which its latency includes. Between that copy's samples it takes the top of the parabola through them, so the steady tones hardest to catch come out within 0.03 dB of the ceiling at 4x and 0.23 dB at 2x (they were up to 0.42 and 1.23 dB over). With Oversampling off it hears sample peaks only. It waits between the peaks of a low tone rather than letting go within its cycle, for as long as they have lately been apart (at most 25 ms), so a bass or an 808 is turned down without being bent: a 40 Hz tone 6 dB over at a 100 ms release comes out with nothing else in it above −100 dB (it was −36 dB, at 20 ms −25). After a hit it lets go in half its Release, and the longer it has been turning down the slower, up to five times it, so a mix pushed into it moves less with every kick: about a quarter less on mms's demo song at the same loudness. The **Transient Shaper** listens to each part of the spectrum on its own, a third of an octave around each frequency, so a hi-hat over a bass is shaped and the bass isn't moved; each part's level is held at its highest over 25 ms and heard as a complex signal, so a steady tone (down to 20 Hz) or a steady noise passes it as it came, and only what starts or dies away is shaped. That takes a frame of 1024 samples (at 44.1 and 48 kHz, 2048 at 96), which it says so the mix lines up. The **Compressor** and **Multiband** hold each peak (or RMS) for half a cycle of the lowest they hear (25 ms; in the Multiband's upper bands, half a cycle an octave under their crossover) before their release lets go, so a fast release turns a low tone down without bending it: a 40 Hz tone through a 0.1 ms attack and 10 ms release comes out with nothing else in it above −100 dB (from RMS it was −33 dB before). They smooth how far they turn down after their curve, in dB, as Giannoulis, Massberg and Reiss recommend (*Digital Dynamic Range Compressor Design*, JAES 2012): so the attack and release take as long on a small step as on a large one (before, a 10 ms attack took 5.5 ms on a 40 dB step and 9.6 ms on a 6 dB one), turning down starts the moment the level crosses the threshold, and the gain never turns sharply between attack and release. The Multiband turns its bands up and down without parting the sound and adding it up again: where nothing is turned down it comes out exactly as it went in, its phase too, so drums keep their peaks (they came out up to 2.4 dB higher) and it can sit beside its dry in a parallel chain. Each band hears a sixth of an octave past its crossovers, so a bass line crossing one stays even (a note there came out 4 dB over the others). Why each works as it does, with the papers, is in [docs/research/dynamics-and-crossovers.md](docs/research/dynamics-and-crossovers.md). The **Delay** and **Time** read their lines between samples as clips are read, so an echo keeps its top end whatever its time, as does Time's slowed or turned-around sound; reading faster than it was written, they are lowpassed so nothing folds back. The **Chorus** reads its copies between samples the same way, so a copy moving keeps its top end, and splits its input at the Low Cut with a Linkwitz-Riley crossover: what is below it comes out as it went in at any Mix, in the middle, and only what is above is copied, so a bass under a chorused pad stays solid. Mix trades the sound above the cut for the copies at equal power, and the copies come out about as loud as the sound however many there are and however much Feedback sends them round again (Feedback colours them; it doesn't turn them up). Changing Voices slides the copies round to their new places and fades the one joining or leaving, so it doesn't click. Its editor shows the wave as a loop with each side's copies on it, how late each copy is over two turns with the Delay and Depth to drag, and the band the copies sing in with both cuts to drag; while it plays, the copies move round with it. The **Reverb**'s Damping sets a cutoff that stays where it is in Hz, so it is as bright at any sample rate; its Decay is how long the lows ring, the highs dying sooner the more it is damped. As a **Hall** it is eight combs and four allpasses a side (Freeverb's), their delays read between samples and swayed slowly by the Modulation, each by its own wave, so it doesn't ring on one note, and the Size glides rather than steps; before them, **Early** reflections off the nearest walls, further apart the bigger the room. In either mode the sound goes in through a **Pre-delay** and a **Low Cut** and the wet comes out through a **High Cut** and a **Width** (at none, in the middle), the dry beside it. As a **Convolution** it plays an impulse response, a file dropped on its editor or loaded there (a room, a plate, a spring as recorded; a stereo file plays each side through its own), for every sound that goes in: cut into 512-sample pieces, each a spectrum, by uniformly partitioned FFT convolution, resampled to the output's rate and scaled to unit energy, up to 8 s of it, **Length** how much of it plays. That makes it 512 samples late, which it says so the mix lines up (the dry is held back as long); as a Hall it isn't late. A preset saves the response beside it as a device's samples are saved.
The **Amp** is an amplifier for a guitar or a bass played in directly, its loudspeakers and a microphone in front of them, and each part can be switched off: the amplifier alone, or a cabinet for what already comes out of one. There are six amplifiers, each its own circuit: **Clean**, **Edge** (little fed back and a supply that gives, so its power amp breaks up, and early), **Crunch**, **Lead**, **High Gain** (five tubes, the lows held back before most of them, so palm mutes stay tight) and **Bass**. The tubes come one after another, each hearing the last through a capacitor: driven until its grid draws current it charges that, which holds the note's peaks and leaves the tube shut a little until the charge has gone, and each turns the wave over, so what one rounds the next cuts. The **Bright** lets highs round the Gain, the more the lower that is. Bass, Middle and Treble are the passive tone stack of such an amplifier with the parts each has, by Yeh and Smith's analysis of it (DAFx-06; a test solves the circuit itself, within 0.1 dB), so each moves what the others do and none of them is flat. The power amp is two halves playing into a loudspeaker, whose resonance and coil change how loud they play; its feedback, which evens that out, is solved for each sample, and the **Presence** and the **Depth** leave the highs and the lows out of it. The **Sag** is how far a hard chord draws its supply down (in some 15 ms), taking loudness and room from everything until it is back (some 150 ms). All that runs at up to four times the output's rate, once up and once down, and each tube is followed from sample to sample as the Saturator's are: of a 2.6 kHz tone into High Gain with its Gain all the way up, what folds back is 74 dB under the rest, where at the output's own rate it would be 48. However it is driven it comes out about as loud as it went in, by what each part does to a tone as loud as a guitar ringing, at once, and with the Makeup Mode at Auto by what is measured.

The cabinets are worked out from how they are built rather than recorded, so the microphone can be moved while they play: the box and the back it may be open at, the waves across the cone (a microphone hears the ring it is in front of, so the middle is bright and the edge dark), the other loudspeakers and the floor a little later the further off it is, more lows the closer (a **Ribbon** the most) and fewer highs turned away. It adds no latency, and it is as loud wherever the microphone is. In place of them it plays an impulse response of your own (**IR**), up to half a second of it, as soon as the sound that asks for it comes, saved with the project like any sample. A gate before the amplifier shuts out hum between notes. A stereo sound has an amplifier for each side, or the **Input** takes both together, or one. It is 24 samples late at any setting, which the latency compensation makes up for, and its dry waits as long.

The **Auto Filter** puts any sound through the Polysynth's filters: low, band and high-pass at 12 and 24 dB an octave, a ladder, a comb and vowel formants, with their drive before them. Two things move the cutoff, by octaves, so a sweep is as wide to the ear wherever it starts. The LFO turns at a rate of its own or once in a note value of the song's tempo, from eight whole notes to a sixty-fourth; synced, it is where the song's beat has it, through the swing, so a sweep falls the same in a bar however playback got there and in an export, and its random steps are the same each time. Stereo starts the right side further round the wave than the left, up to opposite it. The envelope follows how loud the sound is, or a key picked as its sidechain, and opens the filter (or, its Amount below 0, closes it) by as much, up to the whole Amount where it is loud; Sensitivity turns up what it hears. A cutoff that is made to jump, by a square wave or a knob, gets there in a few milliseconds and doesn't click, and another filter fades in over the last. It runs at up to four times the output's rate, as the Oversampling setting lets it, and is 24 samples late for it, which the latency compensation makes up for; the dry sound waits as long, so at Mix 0% it comes out as it went in. Its editor shows what the filter passes over the spectrum of what goes in and comes out, a curve for each side moving with its cutoff, with the Cutoff and the Resonance to drag as one dot and, along the top, how far the LFO and the envelope reach.
The **Pitch Correct** pulls a sung line (or any one voice) onto the notes of a scale. It finds the pitch with YIN every 4 ms from 70 to 1100 Hz, within 4 cents of a sawtooth or a vowel there, vibrato and all (within a cent of a steady one); breath, consonants, noise and silence have no pitch and pass as they are. What it makes of a pitch follows Dynamic Pitch Warping (Perrotin and d'Alessandro, 2016): once the pitch has stayed within the Tolerance for a third of the Humanize time, or its average (which a vibrato doesn't sway) for all of it, a curve through the nearest note of the scale and the notes either side of it bends in over the Speed to put the average on the note, and the pitch moves with it, so a vibrato or a scoop is kept as it was sung around a centre on the note (a ±30-cent vibrato 25 cents flat comes out centred within a cent, 95% as deep). The shorter the Humanize, the less is left of a vibrato: about 80% at 100 ms, nothing at 0. Reaching the next note of the scale lets go where the curve meets the line, so a slide doesn't jump, and a pitch that comes to rest short of it is pulled to the note it is nearest. Speed and Humanize at 0 put every pitch on its note at once (the same vibrato comes out within 1.5 cents of the note). Song follows the song's scale at that point (all twelve notes where none is set); the others are a scale and root picked on it. It moves the pitch by pitch-synchronous overlap-add: two-period grains taken about each pulse of the voice, as far apart as the waveform repeats itself, and laid down a corrected period apart, so the formants stay where they were (moved four semitones, a vowel's harmonics follow its formants within 1.6 dB on average, where a resampler's are about 8 to 9 dB off), next to nothing gets between the harmonics (over 60 dB under them, for a vowel moved a third of a semitone), and where it moves nothing it gives the input back exactly, also the sibilant right after a corrected note. It hears two and a quarter periods of 70 Hz ahead (1548 samples at 48 kHz, 32 ms), which it says so the mix lines up, the dry for its Mix held back as long. Its editor draws the pitch sung and the pitch made scrolling by over the scale's notes, the note each is pulled to under them, and how far it moves the pitch now in cents. It pulls to a scale, not to notes played to it: an effect is given no notes.
The **Dynamic EQ** is the EQ with gains that move: its filters, slopes, places and curves are the EQ's own, and with every Range at 0 it is the EQ to the bit. Each band hears its own part through a filter of its own: a bell what is under it, a low shelf what is below its frequency, a high shelf what is above. It takes the peaks of that, those between samples too, and moves two thirds of a dB for each dB past the threshold (a ratio of 3:1), round a 6 dB corner, until it has gone its Range: with a Range of −12 dB, a tone 12 dB over is 8 dB down and one 21 dB over all 12. A band moves by what comes into the device, not by what the bands before it left. While nothing is past its threshold and its Gain is 0 it passes the sound to the bit. It waits through each cycle of a low tone rather than following it, so a steady tone is held still, and its gain is smoothed twice, so a gain on the move leaves nothing that isn't in the sound: a tone swelling through the threshold three times a second has all that is more than a kilohertz from it over 110 dB under it. It adds no latency. In its editor the thin curve is where the bands rest, the shaded part how far each can go, and the bright curve where they are now; drag a dot for Freq and Gain, scroll on it for Q, and drag the ring by it (or the dot with Alt) for the Range. Under it each band has the level it hears, with its threshold to drag along it, and the chosen one the curve it moves by and **Listen**, which lets out only what it hears.
The **Pitch Shifter** moves a sound up or down by up to two octaves, in one of three ways. Tonal is for chords and whole mixes: it moves each partial of the spectrum by itself, whole and turned on as fast as its new pitch asks for (after Laroche and Dolson, 1999), so a sine or a saw comes out within 0.3 cents with nothing beside it above −73 dB, and a close triad from the C below middle C with 27 dB or more under it an octave down or a fifth up; what starts anew has its phases set from the moment it starts (after Röbel, 2003), so a snare moved five semitones keeps its attack, with what is heard before it 24 dB under it. Voice is for one line, a voice or a bass above 70 Hz: the grains of the Pitch Correct, laid closer or further apart. Grain reads the sound faster or slower a grain at a time, as the first harmonizers did, each taken up where it fits best what was read before, so one line stays clean and a chord flutters; a hit is played once and when it is due, so drums keep theirs as sharp as they came in. Keep Formants leaves the throat and mouth of a voice the size they are as its note moves, and Formants moves them by themselves, in Tonal (the envelope over the partials) and Voice (the grains read faster or slower). Detune moves the left down and the right up by half of it each. What comes out is heard after the Delay and, by the Feedback, goes in again to be moved once more, so each echo climbs or falls by the same step; the echoes are on the Delay's tapes and are cut and held under twice full scale as they go round as its are. They come no closer together than the mode is late: 6159 samples at 48 kHz in Tonal (128 ms), 1564 in Voice, 1936 in Grain, which the latency compensation makes up for, the dry sound waiting as long. Set to move nothing, it passes the sound as it is; the Semitones can be automated and glide without clicks, the Mode can't, as it sets the latency.

The **Vocoder** gives another sound, the carrier, the shape a voice has from moment to moment, so it speaks. The Carrier says which is which: Built-in, a saw, a pulse or noise of its own says what passes through it, on the Note with the Chord over it, on the voice's own pitch (found as the Pitch Correct finds it) or on the note of the song's scale nearest that (without one, the nearest of all); Sidechain, its key says what passes through it; Input, what passes through it says what its key does. Without a key its input is both. It takes both apart into 8 to 40 bands evenly apart in hearing between the Low and the High and turns each of the carrier's up and down as loud as the voice's: about 20 are the clearest, more are a finer picture that follows slower. The carrier can be as dull, as loud or as quiet as it likes: Flatten evens its bands out first, its own loudest over the last seconds is what the voice is laid over (so its notes still start and die away), and what comes out is matched to the voice over the last second. A steady vowel comes out of a chord, a saw, a pulse, a pad, a dull pad or noise with its formants within 3.1 dB on average of how it was said, and as loud as it within 1.5 dB. No synth hisses as an S does, so while the voice has more above 2 kHz than under 800 Hz the bands from 1 kHz up are given noise, as far as the Sibilance says. The Formant moves the voice's bands up or down over the carrier's (a bigger mouth or a smaller one, the notes staying), and Freeze holds the vowel being said for as long as it is on, to be played by the carrier: automate it, as one frozen before anything was said is silent. Its editor draws the voice's and the carrier's level in each band and what comes out, the noise in another colour, with the Low and the High to drag. It is not late.
The **Gate** is a noise gate and a downward expander in one: the Ratio and the Range say which. Its hysteresis is on the level it goes by rather than only on the switch from shut to open: a level rising is followed at once, one falling only by what it falls further than the Hysteresis. So it opens at the threshold and closes that far under it, and an expander half way down holds as still while a dying chord beats, where hysteresis on the switch alone would let it flutter. Its editor draws both ways: the curve it opens along and the one it closes along, the four handles for the threshold, where it closes, the ratio and the range, and the level it hears moving between them; under what comes in and goes out, that level goes by against the lines where it opens and closes. 
The **Delay** works as a tape echo does: what is on its line is heard once the line has run all the way past, at a pace the time sets. Turn the Time, the Offset or the song's tempo while it plays and the echoes on their way bend by as much as the time changed (half the time, an octave up) until they have gone by, so a synced echo falls on its beat even if the tempo changed since it was played. Pick another Division or Feel and it fades over to it in 30 ms and bends nothing. An echo that isn't wobbling is read sample for sample, so it loses nothing however often it goes round. What is sent round again stays as it is up to full scale and is bent toward twice that above it, and any offset is taken out, so a Feedback of 100% holds a note without running away.
The **Note Echo** is a delay made of notes: the instrument plays every echo afresh, so each can be softer or louder, shorter or longer, and higher or lower than the one before it, and sooner or later after it. A note value keeps to the song's tempo and swings with it, the echoes of a swung sixteenth landing on the swung ones after it; a time in milliseconds keeps to the clock. A knob turned moves the echoes still to come. They go on after a clip ends and round a loop with the song, and stop when it stops or is played from elsewhere. A clip's note echoes as long as it is; a key held echoes while it is held, each echo ending as much later as it came, and one on the very key that is still down strikes it again. Climbing or falling past its Range an echo starts over, whole octaves back on the same note, as it does at the ends of the keyboard. When more than Most Echoes would sound at once, the one gone round most often gives way, so a long feedback never takes an instrument's voices from what is being played. Notes with their own expression (MPE, slides) have echoes that bend and swell as they did, each on a member channel of its own, whatever the finger does by then. The editor shows the echoes of the key played last over time, how hard, how long and which each is (drag the first for the time and the second for the velocity), and on a keyboard, which the mouse plays through the track, what sounds of them.
Each numbered parameter below is the index accepted by `set-param`. Ranges are physical values before normalization. Unless labeled otherwise, normalization is linear.

| Device | Parameters (index: name, range) |
| --- | --- |
| `Polysynth` | 0: Volume, −24–6 dB; 1: Cutoff, 20–20000 Hz (**log**); 2: Resonance; 3: Attack, 0–2000 ms (**square**); 4: Release, 0–4000 ms (**square**); 5: Decay, 1–4000 ms (**square**); 6: Sustain; 7: Filter (Low-pass, Band-pass, High-pass, each again at 24 dB an octave, Ladder, Comb, Formant); 8: Filter Env, −100–100%; 9–12: Filter Attack, Decay, Sustain, Release; 13: Key Track; 14: Velocity; 15: Glide, 0–1000 ms (**square**); 16: Chorus; 17: Chorus Rate, 0.1–5 Hz (**log**); 18: Drive (a soft saturation before the first filter, at the level it is played at); 19: Voices (Poly, Mono, Legato); 20: Filter Velocity; 21: Env Pitch, −48–48 st; 22–24: Hold (0–2000 ms, **square**), Curve (−100–100%), Loop (Off, On) of the amp envelope; 25–27: the same of the filter envelope; 28–34: Mod Attack, Hold, Decay, Sustain, Release, Curve, Loop; 35: Filter 2 (as 7); 36: Cutoff 2; 37: Resonance 2; 38: Key Track 2; 39: Filter Env 2; 40: Routing (Series, Parallel); 41: Noise Type (White, Pink); 42: Noise Level; 43: Noise Color, −100–100%; 44: Noise Decay, 1–4000 ms (**square**); 45: Noise Sustain; 46: Noise To (Filter 1, Filter 2, Both, Direct); 47: Sub Wave (Sine, Triangle, Square); 48: Sub Octave (−1, −2); 49: Sub Level; 50: Arp (Off, On); 51: Arp Mode (the Arpeggiator's patterns, played by the same arpeggiator); 52: Arp Rate (a note value); 53: Arp Octaves, 1–4; 54: Arp Gate, 5–100%; 55: Chord (Off, Octave, Fifth, Octave & Fifth, Major, Minor, Sus 2, Sus 4, Major 7, Minor 7, Dominant 7, Minor 9); 56: Delay Division (a note value); 57: Delay Feedback, 0–95%; 58: Delay Mix; 59: Delay Mode (Stereo, Ping-Pong); 60: Reverb Size; 61: Reverb Decay, 0.1–20 s (**log**); 62: Reverb Damping; 63: Reverb Mix; 64: Drift, 0–100 ct (**square**); 65: Tuning (12-TET, Just, Pythagorean, Meantone, Werckmeister III, Kirnberger III, 19-TET, 24-TET, Scale File); 66: Tuning Root, 0–11; 67–70: Macro 1–4; then eight modulation slots of 3 from 71: Source (Off, LFO 1–3, Filter Env, Amp Env, Mod Env, Velocity, Key, Pressure, Timbre, Random, Macro 1–4), Target (Pitch, Cutoff 1, Resonance 1, Cutoff 2, Resonance 2, Drive, Volume, Noise Level, Sub Level, LFO 1–3 Rate, Chorus, Delay Mix, Reverb Mix, Filter Env Amount, then each oscillator's Pitch, Level, Pan, Position, Warp Amount, Morph, Formant, Detune, Tilt), Amount (−100–100%); then three LFOs of 10 from 95: On, Shape (Sine, Triangle, Square, Saw, Random), Rate (0.05–20 Hz, **log**), Sync (Off or a note value), Delay (0–2000 ms, **square**), Key Track, Pitch (0–1200 ct, **square**), Cutoff (−100–100%), Position (−100–100%), Level; then each of four oscillators' 34 from 125 + 34 × (oscillator − 1): On, Mode (Classic, Wavetable, Sample, Granular, Additive), Wave, Table, Position, Octave, Semi, Fine, Level, Pan, Unison (1–8), Detune, Root, Loop, Warp (Off, FM, Sync, Fold, Bend, Crush, Ring), Warp Amount, Warp Source, Grain Size, Density, Spray, Scan, Jitter, Width, Blend, Phase (Random, Reset), Drive, To (Filter 1, Filter 2, Both, Direct), Table B, Morph, Formant, Harmonics (1–32), Tilt (−24–12 dB/oct), Odd/Even (−100–100%), Stretch. Levels and amounts are 0–100%. |
| `FM Synth` | 0: Volume, −24–6 dB; 1: Brightness, −100–100%; 2: Tune, −24–24 st; 3: Voices (Poly, Mono, Legato); 4: Glide, 0–1000 ms (**square**); 5: Unison, 1–8; 6: Detune, 0–100 ct; 7: Width; 8: Blend; 9: Phase (Random, Reset); 10: Drift, 0–100 ct (**square**); 11: Tuning (as the Polysynth's); 12: Tuning Root, 0–11; 13: LFO Shape (Sine, Triangle, Square, Saw, Ramp, Random); 14: LFO Rate, 0.05–50 Hz (**log**); 15: LFO Sync (Off, then the note values); 16: LFO Delay, 0–5000 ms (**square**); 17: LFO Pitch, 0–1200 ct (**square**); 18: LFO Level; 19: Pitch Env, 0–48 st (**square**); 20–23: Pitch Attack, Decay, Fade, Release, 1–120000 ms (**log**); 24–27: Pitch Peak, Break, Sustain, End, −100–100%; 28–33: Op1 Out to Op6 Out; 34–69: the matrix, how far operator *a* moves operator *b* at 34 + 6 × (*a* − 1) + *b* − 1 (*a* itself, its Feedback); then 26 for each operator, the first's from 70: +0: On (Off, On); +1: Ratio (0.25, 0.5, 1, 2 … 31); +2: Fine, 0–100%; +3: Detune, −50–50 ct; +4: Fixed (Off, On); +5: Freq, 1–10000 Hz (**log**); +6: Wave (Sine, Peaked, Half, Pulsed, Triangle, Saw, Square, Noise); +7: Start; +8: Level; +9: Velocity, −100–100%; +10: LFO; +11: Pan, −100–100%; +12: Key Point, 12–120; +13, +14: Key Left, Key Right, −100–100%; +15, +16: Left Curve, Right Curve (Exp, Linear); +17: Key Rate; +18–21: Attack, Decay, Fade, Release, 1–120000 ms (**log**); +22–25: Peak, Break, Sustain, End. Levels and amounts are 0–100 |
| `Kick Synth` | 0: Click Type (Noise, Impulse, Tok, Zap, Sample); 1: Click Level; 2: Click Decay, 1–200 ms (**square**); 3: Click Tone, 200–16000 Hz (**log**); 4: Sub Level; 5: Pitch, 25–150 Hz (**log**); 6: Key Track (Off, On); 7: Sweep, 0–48 st; 8: Sweep Time, 2–400 ms (**square**); 9: Sweep Curve, −100–100%; 10: Shape; 11: Attack, 0–50 ms (**square**); 12: Hold, 0–500 ms (**square**); 13: Decay, 10–3000 ms (**square**); 14: Curve, −100–100%; 15: Drive Mode (Soft, Hard, Fold); 16: Drive; 17: Crush; 18: Tone, 200–20000 Hz (**log**); 19: Velocity; 20: Output, −24–6 dB; 21: Bend, −36–36 st; 22: Bend Time, 5–1000 ms (**square**); 23: Knock Level; 24: Knock Ratio, 1–8× (**log**); 25: Knock Decay, 2–300 ms (**square**); 26: Knock FM; 27–30: Vel Sweep, Vel Click, Vel Drive, Vel Decay; 31: Variation; 32: Gate (Off, On); 33: Release, 5–1000 ms (**square**); 34: Glide, 0–500 ms (**square**); 35: Rumble Level; 36: Rumble Decay, 50–2000 ms (**square**); 37: Rumble Tone, 60–2000 Hz (**log**); 38: Punch; 39: Low Cut, 10–120 Hz (**log**, 10 is off); 40: Width. Levels and amounts are 0–100%. |
| `Drum Synth` | 0: Tune, −24–24 st; 1: Key Track, 0–100%; 2: Length, 10–400% (**log**); 3: Tone Level; 4: Pitch, 30–1500 Hz (**log**); 5: Wave (Sine, Triangle); 6: Overtone, 1–4× (**log**); 7: Overtone Level; 8: Sweep, 0–36 st; 9: Sweep Time, 1–300 ms (**square**); 10: Tone Decay, 5–3000 ms (**square**); 11: Noise Level; 12: Noise Type (White, Pink, Crackle); 13: Noise Filter (Low-pass, Band-pass, High-pass); 14: Noise Cutoff, 100–18000 Hz (**log**); 15: Noise Reso; 16: Noise Decay, 5–3000 ms (**square**); 17: Bursts, 1–5; 18: Burst Gap, 2–40 ms; 19: Metal Level; 20: Metal Type (808, Ring, Cowbell); 21: Metal Pitch, 100–1500 Hz (**log**); 22: Metal Tone, 500–16000 Hz (**log**); 23: Metal Decay, 5–5000 ms (**square**); 24: Model Level; 25: Model Type (Membrane, Plate, Bar); 26: Model Pitch, 30–2000 Hz (**log**); 27: Model Decay, 10–10000 ms (**square**); 28: Model Damping; 29: Model Position; 30: Model Hardness; 31: Model Tension; 32: Model Snares; 33: Click Level; 34: Click Tone, 500–16000 Hz (**log**); 35: Drive; 36: Choke (Off, On); 37: Gate (Off, On); 38: Release, 5–1000 ms (**square**); 39: Velocity; 40: Output, −24–6 dB; 41: Width; 42–45: Vel Sweep, Vel Noise, Vel Cutoff, Vel Drive; 46: Variation; 47: Sample Level; 48: Sample Pitch, −24–24 st; 49: Sample Start; 50: Sample Decay, 5–3000 ms (**square**); 51: Cutoff Env, −100–100%; 52: Env Time, 1–500 ms (**square**); 53: Poles (12 dB, 24 dB); 54: Attack, 0.3–50 ms (**square**); 55: FM; 56: Bend, −36–36 st; 57: Bend Time, 5–1000 ms (**square**); 58: Flam; 59: Flam Time, 5–60 ms; 60: Metal Sweep, 0–36 st; 61: Metal Sweep Time, 1–300 ms (**square**); 62: Wash; 63: Drive Type (Soft, Hard, Fold, Crush); 64: Tone, −100–100%. Model Type adds Shell, Bell and Bowl. Levels and amounts are 0–100%. |
| `String Synth` | 0: Exciter (Pluck, Strike, Bow); 1: Position, 2–50%; 2: Hardness; 3: Pressure; 4: Bow Attack, 5–1000 ms (**square**); 5: Decay, 0.1–30 s (**square**); 6: Damping; 7: Release, 10–3000 ms (**square**); 8: Body (None, Guitar, Violin, Cello, Piano, Harp, Banjo, Koto, Bass, Pickup, Sample); 9: Body Amount; 10: Mic Position, 2–50%; 11: Mic Width; 12: Mic Mix; 13: Tune, −24–24 st; 14: Velocity; 15: Volume, −24–6 dB; 16: Stiffness; 17: Strings, 1–3; 18: Detune; 19: Sympathy; 20: Vibrato; 21: Vibrato Rate, 1–10 Hz (**log**); 22: Voices (Poly, Mono, Legato); 23: Glide, 0–500 ms (**square**); 24: Tension; 25: Noise; 26: Touch (Open, Half, Third, Quarter); 27: Finger; 28: Strum, 0–100 ms (**square**). Levels and amounts are 0–100%. |
| `Wind Synth` | 0: Instrument (Clarinet, Saxophone, Double Reed, Flute, Whistle, Trumpet, Horn); 1: Breath; 2: Embouchure (the reed's stiffness, the jet's length, the lips' tension); 3: Tone; 4: Noise; 5: Attack, 1–1000 ms (**square**); 6: Release, 10–2000 ms (**square**); 7: Vibrato; 8: Vibrato Rate, 1–10 Hz (**log**); 9: Tune, −24–24 st; 10: Velocity; 11: Volume, −24–6 dB; 12: Register (Auto, Low, High); 13: Tongue; 14: Flutter; 15: Growl; 16: Mute (Open, Straight, Cup, Harmon; brass); 17: Voices (Poly, Mono, Legato); 18: Glide, 0–500 ms (**square**). Levels and amounts are 0–100%. |
| `Organ` | 0–8: the drawbars 16', 5 1/3', 8', 4', 2 2/3', 2', 1 3/5', 1 1/3' and 1', each 0 (in) to 8 (all the way out), 3 dB a step; 9: Key Click; 10: Leakage; 11: Percussion (Off, Second, Third); 12: Percussion Level (Normal, Soft); 13: Percussion Decay (Fast, Slow); 14: Vibrato (Off, V1, C1, V2, C2, V3, C3); 15: Swell; 16: Drive, 0–36 dB; 17: Tone, 500–20000 Hz (**log**); 18: Tune, −100–100 ct; 19: Velocity; 20: Speaker (Direct, Rotary); 21: Volume, −24–6 dB; 22–30: its rotary speaker, the `Rotary`'s 0–8, starting at Slow. Amounts are 0–100%. |
| `Sampler` | 0: Volume, −36–12 dB; 1: Transpose, −24–24 st; 2: Fine, −100–100 cents; 3: Attack, 0–4000 ms (**square**); 4: Hold, 0–2000 ms (**square**); 5: Decay, 1–8000 ms (**square**); 6: Sustain; 7: Release, 0–8000 ms (**square**); 8: Curve, −100–100%; 9: Velocity (how much softer the softest note is); 10: Velocity Curve, −100–100%; 11: Voices (Poly, Mono, Legato); 12: Glide, 0–2000 ms (**square**); 13: Filter On (Off, On: off, samples come out as they are); 14: Filter (the Polysynth's); 15: Cutoff, 20–20000 Hz (**log**); 16: Resonance; 17: Drive; 18: Key Track; 19: Filter Env, −100–100%; 20: Filter Velocity; 21–26: Filter Attack, Hold, Decay, Sustain, Release, Curve, as 3–8; 27: LFO Shape; 28: LFO Rate, 0.05–40 Hz (**log**); 29: LFO Sync (Off, then the note values); 30: LFO Delay, 0–4000 ms (**square**); 31: LFO Pitch, 0–100 cents; 32: LFO Cutoff, −100–100%; 33: LFO Level; 34: LFO Pan; 35: Start (how far into its sample a note starts). Amounts are 0–100%. Its zones and its loop are no parameters (see `sampler`). |
| `Drum Machine` | 0: Volume, −24–6 dB; 1: Rate (its patterns' step, 1/16 to start); 2: Feel (Straight, Dotted, Triplet); then each pad's Level, 0–100%, and Pan, −100–100%: 3 + 2 × (pad − 1) and 4 + 2 × (pad − 1) for pads 1–16. Each pad's sound is kept with the pad, not as parameters (see `kit`). |
| `Acid Synth` | 0: Wave (Saw, Square); 1: Tune, −12–12 st; 2: Cutoff, 40–6000 Hz (**log**); 3: Resonance; 4: Env Mod; 5: Decay, 150–2500 ms (**square**); 6: Accent; 7: Slide, 10–300 ms (**square**); 8: Drive; 9: Volume, −24–6 dB; 10: Sequencer (Off, Song, Keys); 11: Rate (note values, 1/16 to start); 12: Feel (Straight, Dotted, Triplet); 13: Gate, 10–100%; 14: Snap (Off, On: to the project's scale). Amounts are 0–100%. |
| `Distortion` | 0: Mode (Soft, Hard, Tube, Fold, Rectify, Crush); 1: Drive, 0–48 dB; 2: Bias, −100–100%; 3: Tone, 500–20000 Hz (**log**); 4: Low Cut, 20–1000 Hz (**log**); 5: Mix, 0–100%; 6: Output, −24–6 dB; 7: Clean Lows, 20–500 Hz (**log**, 20 is off): under it the signal goes round the shaper untouched (a Linkwitz-Riley pair, adding back flat), held back as long as the shaper's path takes |
| `Saturator` | 0: Mode (Tape, Console, Tube); 1: Drive, −12–36 dB; 2: Bias, −100–100%; 3: Tone, −100–100% (a tilt round 1 kHz, 6 dB either way at full); 4: Speed (7.5, 15, 30 ips; Tape's); 5: Head Bump, 0–6 dB (Tape's); 6: Crosstalk, −80–−20 dB at 1 kHz (−80 is none; the Console's); 7: Wow, 0–50 cents at most (**square**); 8: Wow Rate, 0.3–4 Hz (**log**); 9: Flutter, 0–25 cents (**square**); 10: Flutter Rate, 4–40 Hz (**log**); 11: Noise, −100–−30 dB (−100 is none, the default); 12: Makeup Mode (Manual, Auto (the default): matches the loudness of what comes out to what went in, by up to 24 dB either way); 13: Output, −24–12 dB; 14: Mix, 0–100% |
| `Amp` | 0: Amp (Clean, Edge, Crunch, Lead, High Gain, Bass); 1: Gain, 2: Bright, 3: Bass, 4: Middle, 5: Treble, 6: Presence, 7: Depth, 8: Master, 9: Sag, each 0–10; 10: Preamp, 11: Power Amp, 12: Cabinet (each Off, On); 13: Speaker (1x12 Open, 2x12 Open, 2x12 Closed, 4x12 Vintage, 4x12 Modern, 8x10 and 1x15, for a bass, Radio, IR: its one sample, an impulse response); 14: Microphone (Dynamic, Ribbon, Condenser); 15: Position, 0–100% from the cone's middle to its edge; 16: Distance, 0–100 cm (**square**); 17: Angle, 0–60°; 18: Gate, −90–−20 dB (−90 is off, the default); 19: Input (Stereo, Mono, Left, Right); 20: Makeup Mode (Manual, Auto (the default), as the Saturator's); 21: Output, −24–12 dB; 22: Mix, 0–100% |
| `Auto Filter` | 0: Filter (Low-pass, Band-pass, High-pass, each again at 24 dB an octave, Ladder, Comb, Formant); 1: Cutoff, 20–20000 Hz (**log**); 2: Resonance, 0–100%; 3: Drive, 0–100%; 4: LFO Depth, 0–5 octaves either way; 5: LFO Wave (Sine, Triangle, Square, Saw falling, Ramp rising, Random holding each turn, Wander gliding between them); 6: LFO Sync (Off, On); 7: LFO Rate, 0.02–30 Hz (**log**), used when Sync is Off; 8: LFO Division (8/1 to 1/64) and 9: LFO Feel (Straight, Dotted, Triplet), used when it is On; 10: LFO Phase, 0–360°, where in its turn it starts; 11: LFO Stereo, 0–180°, how far round the right side is from the left; 12: Env Amount, −6–6 octaves; 13: Env Sensitivity, 0–36 dB; 14: Env Attack, 0.1–500 ms (**log**); 15: Env Release, 5–2000 ms (**log**); 16: Mix, 0–100%; 17: Output, −24–12 dB. Its envelope follows its sidechain if it has one |
| `Band Split` | 0: Bands (2, 3, 4, 5); 1: Slope (12 dB, 24 dB, 48 dB an octave: Linkwitz-Riley crossovers of the 2nd, 4th and 8th order; 24 dB to start); 2–5: Crossover 1–4, 30–18000 Hz (**log**; 200, 2500, 6000, 12000 to start; each at least half again the one below; those above the bands do nothing and are hidden on its card). Its outputs are its bands (Low, Mid, High; with 2 Low and High, 4 Low, Low Mid, High Mid, High, 5 Sub to High), each for a parallel chain. At a crossover each band is at half (−6 dB). With nothing in their chains the bands add up to its input unchanged in level, within 0.01 dB from 20 Hz to 20 kHz at any slope and number of bands; the sum is turned in phase as the crossovers' allpasses turn it, held back most round the lowest crossover (with 200 and 2500 Hz: about 1.8 ms at 12 dB, 3 ms at 24, 6.7 ms at 48). A crossover moved while it plays, by hand, automation or a modulator, glides there in some 10 ms, the bands adding up on the way, and another number of bands or slope fades in over 30 ms, so neither clicks. |
| `Audio Layer` | 0: Layers (2, 3, 4, 5, 6); then each layer's Level, −60–6 dB (0 to start; −60 is silent), and Pan, −100–100%: 1 + 2 × (layer − 1) and 2 + 2 × (layer − 1). Its outputs are its layers, each a copy of its input for a parallel chain; with nothing in their chains the layers add up, so two at 0 dB are its input twice over. |
| `Instrument Layer` | As the Audio Layer. An instrument that plays nothing itself: its layers' chains each start with an instrument, which plays the track's notes, and are mixed at the layers' levels and pans. |
| `Arpeggiator` | 0: Pattern (Up, Down, Up-Down, Up-Down Double, Down-Up, Converge, Diverge, As Played, Random, Shuffle, Chord); 1: Rate (note values, 1/16 to start); 2: Feel (Straight, Dotted, Triplet); 3: Swing, 0–100% (its own, before the song's: every second step late, at full by a third of a step); 4: Gate, 1–200% (60 to start; over 100 each note lasts into the next); 5: Octaves, 1–4; 6: Octave Order (Up, Down, Up-Down, Each Note, Random); 7: Repeats, 1–8 (each note struck that often before the next); 8: Hold (Off, On); 9: Restart (Song, Keys, Bar; Keys to start). Its steps are kept with the device, not as parameters (see `pattern`). |
| `Strum` | 0: Direction (Up, Down, Alternate, Random; Alternate to start); 1: Time, 0–500 ms (**square**, 60 to start: how long the hand takes over all of the chord, or over all six strings); 2: Sync (Off, On: the time is a note value); 3: Division (1/2 to 1/64, 1/32 to start); 4: Feel (Straight, Dotted, Triplet); 5: Curve, −100–100% (above 0 the hand speeds up on its way, below it slows down); 6: Velocity, −100–100% (−20 to start: how much softer the last note is than the first, or above 0 the first than the last); 7: Within, 0–100 ms (30 to start: how far apart notes start that are one chord); 8: On the Beat (First Note, Last Note); 9: Release (Together, In Turn); 10: Turns Every (1/2, 1/4, 1/4T, 1/8, 1/8T, 1/16, 1/16T; 1/8 to start); 11: Strings (As Played, or a tuning: Standard, Half Step Down, Drop D, DADGAD, Open D, Open G, Nashville, Baritone); 12: Position, 0–12 (the fret the hand is at). See [Strum](#strum). |
| `Chord` | 0: Chord (Custom, then the named ones: see [Chord](#chord); Major to start); 1: Scale (Song, Chromatic, then the scales by name); 2: Root (of a scale by name); 3: Inversion, −6–6; 4: Voicing (Close, Open, Drop 2, Drop 3, Drop 2 & 4); 5: Voice Leading (Off, On); 6: Bass (Off, 1 Octave, 2 Octaves); 7: Bass Velocity; 8: Key Velocity; then its six added notes, each's two from 9 + 2 × (note − 1): Note, −24–24 st from the key (0 is none; a Custom chord's), and Velocity. Velocities are 0–200% of the key's; at 0 the note isn't in the chord. |
| `Humanize` | 0: Timing, 0–60 ms (**square**, 12 to start: how early or late a note comes at the most); 1: Lean, −30–30 ms (all of them before the beat, below 0, or behind it); 2: Drift, 0–100% (60 to start); 3: Velocity, 0–100% (10 to start: how much harder or softer at the most, a share of the whole range); 4: Length, 0–100% (how much longer or shorter at the most, a share of the note's); 5: Octaves, 0–100%, and 6: Steps, 0–100% (how often a note jumps an octave, or to the next note of the song's scale where it is, of all twelve where it has none); 7: Direction (Either, Up, Down) of those; 8: Chance, 0–100% (how likely a note plays); 9: By Velocity, −100–100% (at 100 a note half as hard is half as likely; one as hard as a new note, 80%, has just the Chance; below 0 the hard ones go first); 10: Chords (Each Note, As One: whether a chord's notes are left out and jump each by itself or together); 11: Passes (Alike, Each Anew: whether each pass of the song's loop is as the first); 12: Seed, 1–999. See [Humanize](#humanize). |
| `Transpose` | 0: Semitones, −24–24 st |
| `Key Filter` | 0: Mode (Nearest, Up, Down, Remove): a note outside the scale where it plays goes to the nearest note of it (a tie going down), the next one up or down, or isn't played. The note editor shows what it does, in the clip and timeline views and folded: a note it moves shows faintly, outlined, on the row it sounds on, one it drops is struck through. |
| `Note Echo` | 0: Time, 10–2000 ms (**log**, used with Sync off); 1: Sync (Off, On to start: the time is Division at the song's tempo); 2: Division (note values, 1/8 to start); 3: Feel (Straight, Dotted, Triplet); 4: Repeats, 1–32 (4 to start); 5: Until (Counted: as many as Repeats says; Too Quiet: until they are softer than 2 of MIDI's 127, 128 at most); 6: Velocity, 10–150%; 7: Length, 25–400% (**log**); 8: Spacing, 50–200% (**log**): how hard, how long and how long after it each echo is, of the one before it; 9: Transpose, −24–24 steps from each to the next; 10: Scale those are steps of (Song: the song's; Chromatic, to start: semitones; or one of its own, as Pitch Correct has them); 11: Root of its own; 12: Range, 1–8 octaves from the note played, past which echoes start over; 13: Let Through (Off, On to start): whether the note played is heard too; 14: Most Echoes sounding at once, 1–64 (16 to start) |
| `Quantize` | 0: Grid (note values, 1/16 to start); 1: Amount, 0–100%; 2: Length, 0–100% (how far note lengths snap to the grid); 3: Feel (Straight, Dotted, Triplet); 4: Forgiveness, 0–50% (10 to start). Clip notes go to the nearest line, heard ahead so early ones can be moved back. A note played live is judged where it was heard (the output's delay and the mix's latency before what is being played): within the Forgiveness after a line it was meant for that line, only late, and plays at once; later than that it waits for the next. At 50% it goes to the nearest. Recording bakes in the same lines. |
| `Velocity` | 0: Mode (Curve, Fixed); 1: In Low and 2: In High, 1–127; 3: Outside (Clamp, Drop: what becomes of a note softer or harder than those); 4: Out Low and 5: Out High, 1–127; 6: Drive, −100–100%; 7: Compand, −100–100%; 8: Velocity, 1–127 (100 to start: the one velocity of Fixed); 9: Random, 0–64 (how many steps harder or softer at the most); 10: Key Tilt, −24–24 steps an octave; 11: Key Center (C-2 to G8, C3 to start); 12: Amount, 0–100% (how far each note goes from the velocity it came with). See [Velocity](#velocity). |
| `EQ` | Eight band slots, each's seven from 7 × (band − 1): On (Off, On); Type (Bell, Low Shelf, High Shelf, Low Cut, High Cut, Band-pass, Notch); Freq, 20–20000 Hz (**log**); Gain, −24–24 dB (a bell's and a shelf's); Q, 0.1–18 (**log**); Slope (6, 12, 18, 24, 36, 48 dB an octave: how steeply a cut or a band-pass falls, a shelf steps and a notch deepens, each at 12 the textbook analog filter and steeper Butterworth ones of that order; a bell is the bell it is at 12, has sides half as steep at 6, and past 12 lifts or cuts its band flat across with sides that steep; at every slope it has its whole Gain at Freq and half of it a Q's width apart); Place (Stereo, Mid, Side, Left, Right: where the band works, the middle ((L+R)/2) and the sides ((L−R)/2) taken apart, one filtered, and put back, a Stereo band taking nothing apart; also in a band's right-click menu); then 48: Output, −24–24 dB. Each band sounds as its analog filter does up to Nyquist, rather than squeezed below it as the bilinear transform squeezes it: its poles, and its zeros where they are sharp, where the analog's are, and other zeros fitted to the analog at 0 Hz, Nyquist and its frequency (at 44.1 kHz a +12 dB bell at 15 kHz is within 0.8 dB of the analog everywhere, where it was 7.9 dB under it at 20 kHz). The curve drawn is the one played, at the rate the engine runs at: while every band is Stereo one curve; with a band on the middle or the sides, the middle's (solid) and the sides' (dashed), with one on a side the left's and the right's, each named at its right end, and a band not on both sides has its place's letter beside its handle and in its heading. A band moving steps its filter towards where it is going every sample; dragged, typed or loaded, it glides there over up to 20 ms, so a drag's steps, one a frame of the screen, don't zip. A band switched on or off, or to another Type, Slope or Place, fades from what it was over 10 ms rather than clicking. |
| `Dynamic EQ` | An EQ whose bands' gains move with how loud their own part of the sound is. Six bands, each's thirteen from 13 × (band − 1): On (Off, On); Type (Bell, Low Shelf, High Shelf); Freq, 20–20000 Hz (**log**); Gain, −24–24 dB (where it rests); Q, 0.1–18 (**log**); Slope and Place, all as the `EQ`'s; then Range, −24–24 dB (how far its gain moves from there at most, down or up); Threshold, −80–0 dB (of its part's peaks); When (Above, Below: whether it moves where its part is louder than the threshold, or quieter); Attack, 0.5–200 ms (**log**), and Release, 10–2000 ms (**log**): the time to 1 − 1/e (63%) of the way, in dB, out to where the level puts it and back to rest, whichever way that is; Hears (Key, Itself: what it hears its part of where a sidechain is picked on the device; without one, always itself); then 78: Output, −24–24 dB; 79: Listen (Off, Band 1–6: lets out what that band hears, and only that). The first four are on to start. |
| `Compressor` | 0: Threshold, −60–0 dB; 1: Ratio, 1–20; 2: Attack, 0.1–100 ms (**log**); 3: Release, 10–1000 ms (**log**): each the time to 1 − 1/e (63%) of the way, in dB, whatever the level and however far it turns down. A hit shorter than the attack turns the sound down only as far as it lasts: at 30 ms, a click by nothing and a crack of 3 ms by a fifth of what a longer sound would be, so a slow attack lets transients by without the sound after them ducking for them; 4: Makeup, 0–24 dB; 5: Makeup Mode (Manual, Auto: in Auto it measures the loudness of what comes in and of what it lets out before the makeup, K-weighted as the Meters panel does (BS.1770), and makes up the difference, up to 24 dB, so it comes out as loud as it went in; the Makeup knob is then a trim on top. It goes by the loudness of the last ten seconds or so, gliding to it over a second, so it doesn't follow each hit or pump; a pause, a tail or silence (under −70 LUFS, or 20 LU under what it remembers) holds it where it is; once the settings that change what it lets out have been changed and left for 400 ms it measures afresh. It uses only what it has already heard, so it adds no latency); 6: Lookahead (Off, 1 ms, 5 ms, 10 ms): it hears that far ahead, so it is down before a hit arrives, and is as late. Its latency is compensated like a plugin's (the other tracks, chains and sidechains wait for it), so the lookahead can't be automated or modulated. 7: Knee, 0–24 dB (a soft turn round the threshold); 8: Detect (Peak, RMS: held peaks, or the RMS over 10 ms, held alike); 9: Key Cut, 20–1000 Hz (**log**: a high-pass on what it listens to); 10: Mix, 0–100% (the compressed signal against the dry, delayed alike, for parallel compression; Auto's makeup is on the compressed signal); 11: Link, 0–100% (how far the two sides are turned down together: at full, both by the louder; at half, the quieter one half the way there, in dB; 100 to start); 12: Auto Release (Off, On: the release slows the longer it keeps compressing, as an SSL bus compressor's does: after a short hit it lets go at the Release, after a second or more of compression up to ten times slower). A sidechain picked on the device, as the Ducker's, is what it listens to instead of its input. |
| `Limiter` | 0: Gain, 0–24 dB (into it); 1: Ceiling, −24–0 dB (−0.3 to start); 2: Release, 1–1000 ms (**log**); 3: Lookahead, as the Compressor's (1 ms to start). No peak gets past the ceiling: the gain slides down over the lookahead to meet each one (with it off, it drops at once), and lets go in half the release after a hit, up to five times it (at most 1.5 s, or the release if longer) after turning down for long. 4: Link, 0–100%: how far the two sides are held down together, at full both by the louder. |
| `De-esser` | 0: Low Edge, 1000–12000 Hz (**log**, 4000 to start); 1: High Edge, 2000–20000 Hz (**log**, 14000 to start; at least a quarter over the low one): the band esses are in; 2: Detect (Relative: an ess is where the band stands out over what is more than an octave under it, however loud the voice; Level: where the band itself is loud); 3: Sensitivity, 0–100% (Relative: how far it has to stand out, from 12 dB over at 0% to 28 dB under at 100%, 8 dB under to start); 4: Threshold, −60–0 dB (Level); 5: Amount, 0–24 dB: the most an ess is turned down by, and what a clear one is; 6: Mode (Split: only the band is turned down; Whole: the whole sound); 7: Attack, 0.1–50 ms (**log**); 8: Release, 5–500 ms (**log**); 9: Lookahead, as the Compressor's (5 ms to start); 10: Link, 0–100%: how far the two sides are turned down together, at full both by the louder one's esses; 11: Listen (Off; Taken Out: what it takes away; Band: what it listens to). It listens to its sidechain where it has one. See [De-esser](#de-esser). |
| `Gate` | 0: Threshold, −80–0 dB; 1: Hysteresis, 0–24 dB (how far under the threshold the level has to fall before it closes; 6 to start); 2: Ratio, 1–100 (**log**: each dB under becomes this many, from a gentle expander at 2 to a gate that is open or shut at 100); 3: Range, 0–80 dB (how far down it goes at most; at 80, to silence); 4: Knee, 0–24 dB (the first dB under the threshold, over which the ratio comes in); 5: Attack, 0.05–100 ms (**log**) and 7: Release, 5–2000 ms (**log**): each the time to nine tenths of the way open or shut, but never under a quarter of a cycle of what passes, as anything faster would be a click; 6: Hold, 0–1000 ms (**square**: how long it stays open after the last peak that would keep it open; at least the 25 ms a low tone needs to be one level, less with the Key Low Cut raised over 40 Hz); 8: Key Low Cut, 20–2000 Hz (**log**); 9: Key High Cut, 50–20000 Hz (**log**); 10: Lookahead, as the Compressor's: it opens that far ahead of a hit and closes as if it hadn't; 11: Listen (Off, On: lets out what it listens to, between the key cuts, for setting them by ear). The two sides open together, by the louder. A sidechain picked on the device is what it listens to instead of its input. Open it passes its input to the bit; so it does at a Range of 0. Its presets: Between Phrases, Chopped by Its Key, Kick Alone, Quiet Guitar, Shorter Room, Slammed Shut, Tight Snare, Toms Ring Out and Under the Kick. |
| `Scope` | No parameters. Passes its sound on as it came, and draws it in the **Scope** panel (its card's Show opens it). Put one anywhere in any chain, a track's own, a parallel one or the master's. |
| `Utility` | 0: Gain, −60–24 dB (−60 is silent); 1: Pan, −100–100% (as a track's: as loud all told wherever it is, 3 dB up on a side it is all the way over to); 2: Width, 0–200% (what the sides don't share times that: 0 is mono, at 200% they are twice as far apart; mixed to one it is the same at any); 3: Mono Below, 20–500 Hz (**log**, 20 is off): what is below it plays in the middle; 4: Channels (Stereo, Left, Right: one side on both; Swap; Mono; Mid: what the sides share, which is what Mono plays too; Side: what they don't, as it is on each side, so a Mid and a Side in two layers of an Audio Layer add up to the input); 5: Invert Left and 6: Invert Right (Off, On: that side turned upside down); 7: DC Filter (Off, On: a constant offset taken off, by a first-order cut at 3 Hz). In the order it does them: DC Filter, Invert, Channels, Width, Mono Below, Gain and Pan. As it starts it passes its input to the bit. Adds no latency. |
| `Transient Shaper` | 0: Attack, −24–24 dB; 1: Sustain, −24–24 dB; 2: Output, −24–24 dB. Brings a hit's attack up or down, and its tail, each by its own gain, in each part of the spectrum on its own: what rises by 3 dB or more over a follower catching up behind it takes some of the Attack, all of it from 9 dB, and what falls by 1.5 dB or more under a follower dying away behind it (over 500 ms) takes the Sustain the same way, all of it from 9 dB, so a hit's first milliseconds get the Attack as set and its tail, once it has died away 9 dB, the Sustain as set. The gain comes in where the hit starts, so what sounds under it isn't lifted before it, and each hit is measured on its own: a soft one after a loud one gets its Attack, and isn't taken for the loud one's tail, once it stands out over what still rings. Only a hit's tail, or a sound let go, takes the Sustain; voices beating against each other and steady noise stay nearly as they are. At 0 and 0 it passes its input as it is. Its editor shows a hit as it comes in and as it goes out. 3: Mix, 0–100%. |
| `Ducker` | 0: Amount, 0–100%; 1: Length, 20–2000 ms (**square**); 2: Curve, −100–100%; 3: Attack, 0–50 ms (**square**); 4: Threshold, −60–0 dB; 5: Key Low Cut, 20–2000 Hz (**log**); 6: Key High Cut, 200–20000 Hz (**log**); 7: Duck Below, 50–20000 Hz (**log**). Each hit of its sidechain key over the threshold (listened to between the key cuts, so only the kick ducks) takes what passes through it down by the Amount over the Attack (a millisecond at least, so it doesn't click) and lets it back over the Length, bent by the Curve. A hit is where the key, or what of it is above 600 Hz, jumps by 4 dB or more: a kick ducks once however long it rings, and one that lands in the last one's tail ducks too. A hit before it is back up takes it down again from where it is. With Duck Below under its top, only what is below that is turned down (12 dB an octave) and the rest plays on as it was, for a bass that makes way for the kick without its highs pumping. Its presets: Hard Gate, Kick Only, Lows Only, Sidechain Pump, Subtle Lift and Whole Beat. |
| `Time` | 0: Smooth, 0–50 ms (**square**); 1: Mix, 0–100%. Its map, drawn over a cycle of a 1/16 to 4 bars that repeats from the song's start, says how far back the input played at each moment of the cycle is: none along the top (the input as it comes), a cycle back half way down, two at the bottom, its points moving in steps of an eighth of a cycle on a grid. A line sloping down slows the input (a cycle down over the cycle holds it, silent as a stopped tape is; two plays it backwards), one rising catches up with now. Where the line jumps, and where the cycle starts over, Smooth is how long it fades over to the place jumped to, before the jump, so what starts there keeps its attack; a line that would play more than 32 times as fast is such a jump. It reaches 32 s back (two cycles of four bars at 60 BPM): around a loop to what was heard before it, but not to before the song was started or stopped. It is 16 samples late, which it says so the mix lines up, and keeps to the song's beats after devices that are late too. Its presets: Straight, Reverse, Reverse Beats, Half Speed, Double Time, Freeze (the first sixteenth over and over), Stutter, Roll, Tape Stop, Slow Then Catch Up, Rewind, Scratch and Wow. |
| `Beat Repeat` | 0: Interval (1/8, 1/4, 1/2, 1 bar, 2 bars, 4 bars; 1 bar to start); 1: Offset, 0–63 sixteenths into the interval (12 to start); 2: Chance, 0–100%; 3: Length, 1–64 sixteenths (4 to start: the whole repeat, what is caught included); 4: Grid (note values, 1/16 to start: how long a piece is); 5: Feel (Straight, Dotted, Triplet); 6: Variation, 0–100%; 7: Accelerate, −4–4 oct; 8: Ramp (On Grid, Even); 9: Gate, 5–100%; 10: Decay, 0–24 dB; 11: Pitch, −12–12 st; 12: Reverse, 0–100%; 13: Filter (Off, then the Polysynth's filters: Low-pass, Band-pass and High-pass, the three at 24 dB an octave, Ladder, Comb and Formant); 14: Cutoff, 20–20000 Hz (**log**); 15: Resonance, 0–100%; 16: Cutoff Step, −24–24 st; 17: Mode (Mix, Insert, Only Repeats; Insert to start); 18: Hold (Off, On); 19: Smooth, 1–20 ms (**log**); 20: Seed, 0–99; 21: Mix, 0–100%. See [Beat Repeat](#beat-repeat). |
| `Pitch Correct` | 0: Scale (Song, Chromatic, then Major, Minor and the other scales of the piano roll); 1: Root (C to B, for a scale picked here); 2: Speed, 0–500 ms (**square**: how long a correction takes to bend in); 3: Humanize, 0–1000 ms (**square**: how long the pitch must hold on average before it is corrected, a third of it when it is at rest, and how slow a motion must be to be corrected too: shorter leaves less of a vibrato); 4: Tolerance, 1–50 ct (how far it may wander and still be holding); 5: Amount, 0–100%; 6: Mix, 0–100%. 1548 samples late at 48 kHz. Its presets: Natural, Gentle, Pop Vocal, Glide and Hard Tune. |
| `Harmonizer` | 0: Mode (Line, Chords); 1: Scale, as the Pitch Correct's (Song, Chromatic, Major, Minor and the others); 2: Root (C to B, for a scale picked here); 3: Glide, 0–500 ms (**square**: how long a voice takes from one interval to the next); 4: Breath, 0–100% (how much of what has no pitch the voices have, in Line); 5: Spread, 0–100% (how much of each voice's Pan it has); 6: Dry, −60–6 dB, and 7: Voices, −60–6 dB (−60 is silence); then for each of voices 1 to 4 ten of its own (8–17, 18–27, 28–37, 38–47): Moves By (Off, Steps, Semitones), Steps, −14–14 of the scale, Semitones, −24–24, Level, −60–6 dB, Pan, −100–100%, Formant, −12–12 st, Detune, −50–50 ct, Delay, 0–500 ms (**square**), Timing, 0–60 ms (**square**), Drift, 0–50 ct (**square**). 1556 samples late at 48 kHz for a line, 6151 for chords. |
| `Pitch Shifter` | 0: Mode (Tonal, Voice, Grain); 1: Semitones, −24–24 st; 2: Cents, −100–100 ct; 3: Formants, −12–12 st (how far the formants are moved on top of going along); 4: Keep Formants, 0–100% (how much of the pitch's way they don't go; neither does anything in Grain); 5: Grain, 10–100 ms (**log**: how long the Grain mode's grains are; far up they are shorter, 55 ms at most an octave up and 16 at two); 6: Detune, 0–100 ct (how far apart the sides are); 7: Delay, 0–2000 ms (**square**); 8: Delay Sync (Off, On); 9: Delay Division; 10: Delay Feel: the Delay as a note value of the tempo; 11: Feedback, 0–100%; 12: Low Cut, 20–2000 Hz (**log**); 13: High Cut, 1000–20000 Hz (**log**), both on what goes in again; 14: Mix, 0–100% (all of it to start, so on a track of its own; at 0 the sound is untouched). Its presets: Octave Above, Octave Below, Fifth Above, Wider, Shimmer, Climbing Fifths, Falling Echoes, Deep Voice, Small Voice, Same Note, Other Throat, Old Harmonizer and Heavier Drums. |
| `Vocoder` | 0: Carrier (Built-in, Sidechain, Input: which sound is given the voice's shape); the built-in carrier's: 1: Wave (Saw, Pulse, Noise), 2: Pitch (Note, Voice, Scale), 3: Note, C0–C4, 4: Chord (over the note: Off, then the Chord's named ones; Minor 7 to start), 5: Tune, −24–24 st, 6: Pulse Width, 4–50%, 7: Detune, 0–50 ct (**square**: how far apart its left and right are), 8: Glide, 0–500 ms (**square**: how long it takes to another pitch); 9: Bands, 8–40; 10: Low, 50–1000 Hz (**log**); 11: High, 2000–18000 Hz (**log**); 12: Bandwidth, 25–200% (**log**: of what it takes for each band to meet the next; narrower rings and is hollow, wider blurs); 13: Attack, 0.5–200 ms (**log**), and 14: Release, 5–2000 ms (**log**): how fast the bands follow the voice (2 and 15 ms to start: longer is smoother and less clear); 15: Formant, −12–12 st; 16: Flatten, 0–100% (how far the carrier's own tone is evened out first); 17: Sibilance, 0–100% (how much of a hiss is noise); 18: Depth, 0–100% (less lets the carrier through unshaped); 19: Freeze (Off, On); 20: Output, −24–12 dB; 21: Mix, 0–100% (as loud halfway as at either end; at 0 what comes in goes out untouched). Its presets: Singing Chord, Robot Voice, Choir in the Scale, Synth Talks, Whisper, Old Ten Bands, Giant and Beat on a Chord. |
| `Multiband` | 0: Low Crossover, 40–1000 Hz (**log**); 1: High Crossover, 500–12000 Hz (**log**); then Low, Mid and High each a Threshold, −60–0 dB, Ratio, 1–20, Attack, 0.1–100 ms (**log**), Release, 10–1000 ms (**log**), and Gain, −18–18 dB (2–6, 7–11, 12–16; the attacks 20, 10 and 5 ms and the releases 200, 120 and 80 ms to start, slower the lower the band); 17: Output, −24–12 dB; 18: Makeup Mode (Manual, Auto: as the Compressor's, one makeup for all three bands, matching the loudness after compression, before each band's Gain, to the input's; per band it would undo the change in tone the compression makes. Output and the band Gains are then trims on top; it fades in and out when switched); 19: Lookahead, as the Compressor's. 20: Knee, 0–24 dB; 21: Mix, 0–100% (each band's compressed signal against its own dry). Its bands are as steep as the Band Split's at 24 dB an octave, but turn the phase only where they are turned down apart: at 1:1 its input passes to the bit. |
| `Chorus` | 0: Voices (1–4 copies on each side, 2 to start); 1: Shape (Sine; Ensemble, a slow sine with a fast one on it, as a string machine's; Triangle); 2: Rate, 0.05–8 Hz (**log**); 3: Depth, 0–12 ms (**square**: how far either way the wave moves a copy); 4: Delay, 1–40 ms (**log**: how late the first copy is in the middle of its swing; the others sit a little before and after it); 5: Feedback, 0–90%; 6: Spread, 0–100% (how far round the wave the right side's copies are from the left's); 7: Low Cut, 20–1000 Hz (**log**: what is below it isn't in the copies and comes out as it went in); 8: High Cut, 1000–20000 Hz (**log**); 9: Mix, 0–100% (at 0 the sound is untouched). A copy is never less than 0.5 ms late: a Depth that would bring it nearer moves its whole swing later. 10: Sync (Off, On); 11: Division; 12: Feel: the Rate as a note value of the song's tempo instead. |
| `Rotary` | 0: Speed (Stop, Slow, Fast); 1: Slow Rate, 0.2–3 Hz (**log**) and 2: Fast Rate, 3–12 Hz (**log**: the horn's, the drum turning at 0.83 and 0.86 of them); 3: Run-up, 0–300% (how long the rotors take to change speed, against a real cabinet's); 4: Horn and Drum, −100–100% (the drum alone to the horn alone); 5: Crossover, 200–3000 Hz (**log**); 6: Mic Distance, 5–300 cm (**log**, from the cabinet); 7: Mic Spread, 0–180° (how far apart round it); 8: Horn Tone, 2000–20000 Hz (**log**: how high the horn reaches); 9: Drive, 0–36 dB; 10: Mix, 0–100% (at 0 the sound is untouched); 11: Output, −24–12 dB |
| `Phaser` | 0: Stages (2, 4, 6, 8, 10, 12; 6 to start: a notch for every two); 1: Character (Clean, Pedal, Lamp); 2: Wave (Sine, Triangle, Ramp, Saw, Square, Random, Wander); 3: Centre, 50–10000 Hz (**log**: the middle of the sweep, which the notches lie around); 4: Depth, 0–4 octaves either way; 5: Rate, 0.02–10 Hz (**log**); 6: Feedback, −95–95% (above 0 the peaks between the notches stand out, below it the notches grow narrower); 7: Spread, 0–100% (how far round the wave the right side is from the left, at 100% half a turn); 8: Stage Spread, −100–100% (how far apart the notches are, in pitch: from half as far as those of equal stages to twice); 9: Mix, 0–100% (at 0 the sound is untouched, at 50 the notches are whole, at 100 there are none and the pitch wavers); 10: Sync (Off, On); 11: Division (8/1 to 1/64: eight whole notes to a 64th); 12: Feel (Straight, Dotted, Triplet): synced, a turn is where the song's beat has it, wherever playback started. |
| `Frequency Shifter` | 0: Mode (Shift, Ring); 1: Shift, −5000–5000 Hz (**fine**, 0.3 to start: how far every partial is moved, and in Ring how fast the carrier is); 2: Other Sideband, 0–100% (in Shift: how much of the sound moved as far the other way comes with it; at 100 both alike); 3: Carrier (in Ring: Sine, Triangle, Square, Key: its sidechain, or the sound itself without one); 4: Key Gain, −12–36 dB; 5: Key Track, 0–100% (how far the Shift follows the track's latest note, from where it is set at C3: at 100 an octave up doubles it); 6: Spread, 0–1000 Hz (**fine**: the left side moved that much less and the right that much more); 7: LFO Shape (Sine, Triangle, Square, Saw, Ramp, Random: another value each turn; Wander: gliding from one to the next); 8: LFO Rate, 0.01–20 Hz (**log**); 9: LFO Sync (Off, On); 10: LFO Division; 11: LFO Feel; 12: LFO Depth, 0–2000 Hz (**fine**: how far either way it moves the Shift); 13: LFO Phase, 0–180° (how far round its wave the right side is from the left); 14: Feedback, 0–100%; 15: Delay, 2–1000 ms (**log**: how long until what comes out goes in again); 16: Delay Sync (Off, On); 17: Delay Division; 18: Delay Feel; 19: Low Cut, 20–2000 Hz (**log**); 20: High Cut, 1–20 kHz (**log**): both on what is moved, each time round; 21: Mix, 0–100% (at 0 the sound is untouched) |
| `Delay` | 0: Time, 1–2000 ms (**log**, used with Sync off); 1: Feedback, 0–100%; 2: Mix, 0–100%; 3: Sync (Off, On: the time is Division at the song's tempo); 4: Division (note values, 1/8 to start); 5: Feel (Straight, Dotted, Triplet); 6: Mode (Stereo, Ping-Pong: the input goes in on the left and each echo bounces to the other side); 7: Width, 0–100% (how far apart the echoes are panned). Echoes are at most 6 s. Each echo, and again each time it goes round: 8: Low Cut, 20–2000 Hz (**log**); 9: High Cut, 1–20 kHz (**log**); 10: Mod Depth, 0–10 ms (**square**) and 11: Mod Rate, 0.05–8 Hz (**log**: the time wobbling, a quarter turn apart on the two sides); 12: Duck, 0–100% (the echoes held down while the dry plays, up over 150 ms after); 13: Offset, −50–50% (the right side's echo that much later or earlier); 14: Saturation, 0–100% (echoes rounded off as tape does and held under, the loud ones more; quiet ones go on as long as the Feedback has them). |
| `Reverb` | 0: Size, 0–100%; 1: Decay, 0.1–20 s (**log**); 2: Damping, 0–100%; 3: Mix, 0–100%; 4: Mode (Hall, Convolution); 5: Pre-delay, 0–250 ms (**square**); 6: Low Cut, 20–2000 Hz (**log**); 7: High Cut, 1–20 kHz (**log**); 8: Width; 9: Modulation; 10: Early; 11: Length, 1–100% (of the impulse response, its one sample); 12: Diffusion, 0–100% (how much the hall's allpasses scatter a sound before it goes in and blur the early reflections); 13: Freeze (Off, On: the hall held as it is, its highs too, the walls taking nothing out and nothing more going in) |
| `Freeze` | 0: Mode (Spectral, Grain); 1: Freeze (Off, On: whether it holds, to automate, modulate or map a key or a pedal to); 2: When (Once: one moment, as it is switched on; On Hits: a new one at each hit of its sidechain key, of its own input without one; In Time: at each note value of the song); 3: Threshold, −60–0 dB (how loud a hit has to be); 4: Division (8/1 to 1/64, 1/2 to start); 5: Feel (Straight, Dotted, Triplet); 6: Catch, −500–500 ms (how long after the switch, hit or note value the moment is that is caught; 100 to start, past the attack); 7: Fade In and 8: Fade Out, 0–10000 ms (**square**); 9: Crossfade, 0–5000 ms (**square**: from one moment to the next); 10: Blur, 0–100% (how much of the moments before stays under the newest); 11: Span, 0–500 ms (Spectral: how long a stretch it holds the average of); 12: Drift, 0–100% (how far each partial or grain wanders in pitch, a partial in level too); Grain's 13: Position, 0–3000 ms before the moment (**square**), 14: Size, 10–500 ms (**square**), 15: Density, 1–100 a second (**square**), 16: Spray, 0–1000 ms either way (**square**) and 17: Reverse, 0–100% (how many play backwards); 18: Spread, 0–100% (how far each partial or grain is put to a side of its own); 19: Pitch, −24–24 st; 20: Low Cut, 20–2000 Hz (**log**); 21: High Cut, 500–20000 Hz (**log**); 22: Tilt, −12–12 dB (the highs up and the lows down, about 1 kHz); 23: Width, 0–200%; 24: Level, −24–12 dB; 25: Input (Replaced, Passes: whether what comes in is heard while a moment is held); 26: Mix, 0–100% |
| `Transform` | 0: X, −100–100%; 1: Y, −100–100%; 2: Scale, 0–400%; 3: Rotation, −180–180°; 4: Opacity, 0–100%; 5: Z, −500–100% (nearer or further away); 6: Rotation X and 7: Rotation Y, −180–180° (tilted and turned, in perspective). Its **Handles** in the Preview move, resize and rotate it by hand (see the Mask) |
| `Color` | 0: Brightness, −100–100%; 1: Contrast, −100–100%; 2: Saturation, 0–200%; 3: Hue, −180–180° |
| `Blur` | 0: Radius, 0–100 px |
| `Glow` | 0: Threshold, 0–100% (how bright the picture has to be to glow, by the brightest of a pixel's three colours); 1: Knee, 0–100% (how much of what is under the threshold bends into it); 2: Radius, 4–500 px (**log**: nine tenths of a light's glow fall within it); 3: Intensity, 0–1000% (**square**; at 0 the picture is untouched); 4: Saturation, 0–200%; 5: Tint, 0–100% (how much of the glow is in the Tint Hue rather than its own colours); 6: Tint Hue, 0–360° (red at 0, green at 120, blue at 240); 7: Stretch, 0–100% (a streak: at full four times as far one way and an eighth as far the other); 8: Angle, −90–90° (which way it runs: level at 0, turning clockwise); 9: Blend (Add, Screen, Lighten; Behind: under the picture, showing only where that is see-through); 10: View (Result, Glow: without the picture, over what is behind it). Its presets: Soft Bloom, Dream Haze, Night Lights, Neon, Film Halation, Anamorphic Streak, Slanted Rays and Aura. |
| `Chroma Key` | 0: Key Red, 1: Key Green and 2: Key Blue, 0–255 in whole steps (the screen's colour, a green screen's 0, 177, 64 to start; **Pick** on the device takes it from the picture in the Preview); 3: Strength, 0–200% (how much of the screen goes); 4: Balance, 0–100% (how much straying from the screen's hue keeps a colour: lower takes hues further from it out too, 50 to start); 5: Clip Black, 0–100% (what is this little there is gone, 10 to start); 6: Clip White, 0–100% (what is this much there is there whole, 90 to start); 7: Shrink, −20–20 px (takes the edge in, or below 0 out); 8: Soften, 0–20 px; 9: Despill, 0–100% (how much of the screen's light is taken off what stays, 100 to start); 10: Crop Left, 11: Crop Right, 12: Crop Top and 13: Crop Bottom, 0–50%; 14: View (Result, Matte: white where the picture stays) |
| `Mask` | 0: Shape (Ellipse, Rectangle, Line, Path, Track); 1: Combine (Add, Subtract, Intersect); 2: Invert (Off, On); 3: X and 4: Y, −200–200% (its middle, in half pictures from the picture's); 5: Width and 6: Height, 0–200% of the picture (an Ellipse's and a Rectangle's, 60 to start); 7: Scale, 0–400% (all but a Line's); 8: Rotation, −180–180°; 9: Corner, 0–100% (how round a Rectangle's are); 10: Feather In and 11: Feather Out, 0–500 px (**square**: how far inside its edge and outside it the mask fades); 12: Expand, −200–200 px (moves the edge out, or below 0 in); 13: Opacity, 0–100%; 14: Matte (Alpha, Brightness: what of a Track's picture is the mask); 15: Points (3 to 16, a Path's, 4 to start); then for each of 16 points X and Y, −150–150% (in half pictures from the mask's middle), and Curve, 0–100% (a corner to a curve): 16–18, 19–21 and so on to 61–63. See below |
| `Displace` | 0: Source (Noise, Waves, Twist, Blocks, Track: what moves the picture); 1: Amount X and 2: Amount Y, −1000–1000 px (**fine**, 40 to start: how far it is moved at most, right and up; all but a Twist); 3: Fringe, 0–100% (red is moved this much further than green, and blue as much less); 4: Edges (Transparent, Stretch, Repeat, Mirror: what shows where the picture came from past its edges, Mirror to start); 5: Centre X and 6: Centre Y, −100–100% (in half pictures from the middle: round Waves' and the Twist's); 7: Size, 20–2000 px (**log**, 300 to start: how large the Noise's swirls are, how long a wave is, how high the largest Blocks); 8: Detail, 0–100% (finer swirls on the Noise's); 9: Speed, −8–8 a beat (**fine**, 0.25 to start: how fast the Noise changes, and how many waves pass); 10: Drift, 0–400% (how far the Noise goes along the Angle as it changes once, in its Sizes); 11: Angle, −180–180° (which way the Noise drifts and straight Waves run, clockwise from the right); 12: Pattern, 1–32 (another Noise, or other Blocks); 13: Form (Straight, Round: the Waves'); 14: Reach, 50–3000 px (**log**, 600 to start: how far from the centre round Waves and the Twist go); 15: Twist, −720–720° (90 to start, clockwise); 16: Bulge, −100–100% (swells the middle, or below 0 pinches it); 17: Cut (Rows, Tiles, Both: how the Blocks are cut); 18: Chance, 0–100% (how much of the picture jumps at a step, 40 to start); 19: Division (8/1 to 1/64, 1/8 to start) and 20: Feel: how often the Blocks jump; 21: Hold, 0–100% (how much of a step they stay out of place); 22: Map (Brightness, Colour, Slope: what of a Track's picture moves this one); 23: Soften, 0–200 px (**square**: how far that is smoothed first, 10 to start). See below |
| `Visualizer` | 0: Mode (Waveform, Spectrum, Circle, Pulse; Spectrum to start); 1: Picture (Keep, Hide: whether what it draws over still shows); 2: X, −100–100%; 3: Y, −100–100%; 4: Width, 1–200% of the frame's; 5: Height, 1–200%; 6: Rotation, −180–180°; 7: Thickness, 1–100% (a line's, up to 40 pixels of a 1080-line frame; a bar's, of its place); 8: Bars, 4–128; 9: Mirror (Off, On); 10: Time, 5–200 ms (**log**: how much of the sound the wave shows); 11: Low, 20–20000 Hz (**log**); 12: High, 20–20000 Hz (**log**: the spectrum's ends); 13: Gain, −24–36 dB; 14: Smooth, 0–100%; 15: Opacity, 0–100%; 16–18: Color Red, Green, Blue, 0–255 (where the sound is quiet); 19–21: Loud Red, Green, Blue, 0–255 (where it is loud). Its sidechain is the sound it draws, its own track's without one. See [Visualizer](#visualizer). |

For a desired physical value `v` in `[min, max]`, send:

```text
linear: (v - min) / (max - min)
square: sqrt((v - min) / (max - min))
log:    ln(v / min) / ln(max / min)
fine:   (at(v) - at(min)) / (at(max) - at(min)), where at(x) = asinh(x / m * sinh(9)) / 9
        and m is the larger of |min| and |max|: finest at zero
```

For example, a 2400 Hz Polysynth cutoff is `ln(2400/20)/ln(20000/20)`, about `0.69306`; a 5 ms attack is `sqrt(5/2000) = 0.05`. Use `params` to read current values and confirm the result. Plugin parameters come from the plugin; do not apply built-in ranges to them.

The video effects run on the GPU in the order of the chain, the same in the preview and in a render. Their pixels are those of a 1080-line picture, so a radius looks the same whatever the size of the video or the render.

### FM Synth

The FM Synth has six operators a voice, each a wave (a sine, or one of seven others) at a **Ratio** of the note, as much as **Fine** more, or at a **Fixed** pitch in Hz, with an envelope of its own. What makes the sound is what they do to one another: the **matrix** says how far each moves the phase of every other and of itself, and how much of each is heard. An operator moved by another gets partials either side of its own, as far apart as the other's pitch, more and stronger the further it is moved (J. Chowning, 1973; Bessel functions say how strong, and it keeps to them within 0.1 dB). `fm-algorithm <device> <1-32>`, and Algorithm in its editor, set the matrix as one of the DX7's 32.

Levels are in points, 100 the most and every eight fewer half as much, a modulator's as well as a heard one's: a joint at 100 from an operator at 100 moves the other by 4π, two whole cycles. An envelope goes to its **Peak** over the Attack, its **Break** over the Decay and its **Sustain** over the Fade, and let go to its **End** over the Release, which is how long falling all the way would take; falling, it goes as many decibels each moment, and rising as a DX7's does. **Velocity** at 100% has an operator play 15 dB softer for each halving, and plays it as it is set at 100 of 127; on a modulator that is how much brighter a harder note is. **Key Left** and **Key Right** take its level down or up away from the **Key Point**, by 32 points an octave at full or in a bend that starts slowly, and **Key Rate** has its envelope go sooner up the keys. **Brightness** moves how far everything moves everything else at once, up to eight times as far or an eighth, and is what a note's timbre moves to start with, its pressure the vibrato. The note's own LFO bends its pitch and takes down the operators that follow it (up to 48 dB); a pitch envelope of the same four stages goes up to four octaves either way.

It runs up to four times faster than the output, as the Oversampling setting lets it, 12 samples late like the Polysynth, so partials past what the output holds are filtered away: six radians at eight times a C5 fold back more than 80 dB under it. What goes round in a circle (feedback, or a loop of several) does so about 48000 times a second whatever that rate is, as the mean of the last two, as in a DX7, so a feedback is the same saw, and turns to noise at the same place, at any sample rate and as it did there.

**DX7…** in its editor, and `fm-voice <device> <voice> <path.syx>`, read a voice from a DX7's `.syx` file, single voices and banks of 32 (`fm-voice <device> list <path.syx>` lists them). Its rates, levels, scalings, LFO speeds and pitch envelope are put in the terms above by what others have measured on the instrument. A few things come out otherwise: the LFO is each note's own rather than one for all, and comes in over its delay rather than after it; levels and times aren't in steps; and how a transposed voice is scaled over the keys, and how far its detune goes, are the same all over the keyboard. mms comes with none of those voices; its presets are its own.

### Kick Synth

The Kick Synth is a sine body whose pitch sweeps down under an attack-hold-decay envelope, with a click on top (noise, an impulse, a tok, a zap or a loaded sample), through a drive, a crush and a tone. **Bend** is a second pitch stage under the sweep, up or down three octaves over its own time, for an 808's slow fall under a 909's knock; velocity scales the sweep (Vel Sweep). The **Knock** is a second wave at a ratio of the body (1 to 8 times), dying sooner, and its **FM** bends the body's wave by it, for the beater's woody or metallic tone. Velocity also scales the click, the drive and the decay (Vel Click, Vel Drive, Vel Decay), and **Variation** wanders every hit a little in pitch (30 cents at full), level (down to 3 dB) and click, so a four-on-the-floor isn't four identical hits. The drive's three modes keep the kick's level however far they are turned up, a soft hit's too: it is as much softer as Velocity says, and cleaner. **Gate** ends a hit Release after its note, so a note's length cuts a long kick; ungated it rings on, also when the song's loop comes round. Key-tracked with a **Glide**, a note played or written over one that isn't over yet slides into it, for 808 bass lines; Trap 808 is tuned an octave under the keys. The **Rumble** is a dark tail that makes way for each hit and comes up as it dies away: four delays fed back through a lossless mix, a lowpass at its Tone and a soft clip, falling 60 dB over its Decay. **Punch** pushes up the first 15 ms, over the drive; **Low Cut** is a 12 dB high-pass under the kick; **Width** spreads the noise click and the rumble above 120 Hz, while everything below stays in the middle and is as loud in mono. Its editor draws the hit with the amplitude envelope, the pitch curve and the bend over it, each with handles to drag, the click and the knock beside it, and cards for the pitch, the gate, what velocity moves, the drive and the rumble. Its built-in presets are Tight, House, Punchy House, Techno Rumble, 909, Long 808, Trap 808, Knock, Hardstyle, Deep Sub and Lo-Fi.

### Mask

The Mask keeps a part of its track's picture and takes the rest away, so what is behind shows. Its **Shape** is an Ellipse, a Rectangle with corners as round as you like, a **Line** (what is left of it stays before it is turned, so X moves a wipe across the picture and Rotation turns it), a **Path** of 3 to 16 points, each a corner or a curve (points round a circle with their Curve at 100% make that circle), or another **Track**'s picture: its alpha or its brightness, with that track's own effects, as it lies on the canvas. Mute that track to use it only as a mask; with none chosen the picture stays whole. **Feather In** and **Feather Out** fade the edge each its own way, smoothly, without creases in the corners.

Masks next to one another in the chain make one mask, in their order: **Add** adds what it keeps to what those before it do, **Subtract** takes that away, and **Intersect** keeps only what both do. The first adds to nothing, or takes away from the whole picture. A Mask with another effect between works on what that made: a Blur after a Mask blurs its edge, one before it stays inside. A Mask before a Transform moves with the picture, one after it stays where it is on the canvas.

**Handles** on the device puts its handles over the picture in the Preview (adding a Mask or a Transform does too), until Esc or another click on it. Drag inside the shape to move it, a corner to scale it, a side for its width or height, the ring above it to turn it (with Shift in steps of 15°), the rings at its edge for how far it fades in and out, and the one in a Rectangle's corner to round that. A Path's points are dragged too: double-click its line for a new one, double-click a point to make it a curve or a corner again, right-click it to take it out. A Transform's handles move, scale and turn the picture the same way. What is automated moves at the playhead, by a point in its lane, and only while the song is stopped.

The **Editor** shows the picture as it comes to the mask, dim where that takes it away, with the same handles, and has the point of a Path dragged last with its place and its curve. Everything can be automated and modulated, the points too. Its presets: Iris, Vignette, Split Screen, Card, Letterbox, Soft Wipe, Diagonal, Spotlight, Star, Blob and Brightness.

### Displace

The Displace moves the pixels of its track's picture about. Its **Source** says by what: **Noise**, swirls that turn into one another, for heat, water and thick liquid; **Waves**, straight ones along an Angle or round ones from a centre; a **Twist** round a centre, with a **Bulge** that swells or pinches it; **Blocks**, rows and tiles of all sizes that jump at every step of a note value; or another **Track**'s picture. The Amounts are how far it goes at most, right and up. **Fringe** moves red further and blue less, so the colours part where the picture moves. **Edges** is what shows where the picture came from past its own edges: nothing, its edge stretched, the picture again, or its mirror image.

What moves comes from the song's position, so a place in the song always looks the same, in the Preview and in an exported video. A Speed that is automated is added up along the song: what it moves goes faster and slower and never jumps. A sound doesn't move the Speed, as how loud it was on the way there isn't known; have it move the Amounts. The noise is as lively at every moment, and as smooth late in a long song as at its start. Blocks step on the grid of the song (without its swing), and with a **Hold** under 100% each is back in its place before the next.

By another track, **Brightness** moves the picture right and up where that is bright, the other way where it is dark, and not where it is grey or where there is nothing; **Colour** takes red for across and green for up, as displacement maps are painted; **Slope** bends it along the slopes from dark to bright, as glass of that shape would. **Soften** smooths the map first, so hard edges in it tear nothing. The track is chosen in its input `Map`, and gives its picture with its own effects, as it lies on the canvas; mute it to use it only for this. With none chosen the picture stays as it is.

The picture is read as sharp as it was where it is moved whole or drawn larger, and from smaller copies of it where it is squeezed, so nothing in it flickers. What isn't moved is untouched. The **Editor** shows the picture as it comes out, with a grid moved the same way over it (**Grid** takes that off), and handles for the Amounts, the Size with the Angle, the centre, the Reach and the Twist. Its presets: Heat Haze, Underwater, Liquid, Ripples, Flag, Whirlpool, Fisheye, Glitch, Broken Signal, Shattered, Lens Fringe and Glass.

### Drum Synth

The Drum Synth plays one drum, mixed from a tuned tone (with an overtone and a pitch sweep), filtered noise (in bursts for a clap), metal, a physical model and a click. C3 (MIDI 60) plays it as set; Key Track moves it with the note, so a tom can be played across the keys. The tone, the model and the click sound in the middle; Width spreads the noise, the metal and the model's snares, each side its own, so hats, cymbals, claps and a snare's rattle are wide while the body stays put. The tone, the noise and the metal fall evenly in dB, 30 dB over their Decay and gone by twice that, as a drum rings down or an analog machine's envelope empties; the click is as strong at any Click Tone. What a hit plays at random, its noise and where the metal's squares are in their cycles, comes from its note and where it falls: no two hits in a pattern are the same, and the song plays the same each time. Choke makes each hit cut off the one before. With Gate on, a hit ends Release after its note: short notes play a closed hat, long ones an open one. Its built-in presets are Snare, Acoustic Snare, 909 Snare, Brush Snare, Flam Snare, Crushed Snare, Sidestick, Clap, 909 Clap, Tom, Acoustic Tom, Shell Tom, Electronic Tom, Simmons Tom, Hi-Hat, Open Hat Techno, Open Hat House, Cymbal, Crash, Ride, Cowbell, Agogo, Triangle, Shaker, Hand Drum, Bongo, Timbale, Concert Bass Drum, Woodblock, Claves, Wood Bar, Glockenspiel, Gong, Church Bell, Singing Bowl and Zap. Its editor draws one hit at C3 as clips are drawn (by the GPU, in the colours the Waveforms setting gives them), its time on a square-root scale so the attack has room, with each part's level over it. **Velocity** moves more than the level: a soft hit sweeps less (Vel Sweep), has less noise (Vel Noise) and a darker one (Vel Cutoff, two octaves down at full, and the metal's top one), and drives less (Vel Drive); **Variation** wanders every hit a little in pitch (50 cents at full), level (down to 3 dB), cutoff (half an octave) and where the model is struck and how hard its mallet is (up to 30%), so a repeated hit isn't a machine. A **Sample** in the device's slot is layered over the hit with its own level, pitch (moved with the note), start and decay (played whole for a few decays, then fading over one): a real transient under a synthesized body; a Drum Machine pad's sample does the same for a synth pad. The noise's **Cutoff Env** moves its cutoff up or down (four octaves at full) at the hit, falling back over its time, and **Poles** runs its filter twice for 24 dB; **Attack** (to 50 ms) is every part's, the click's, the sample's and the model's too, for brushes. **FM** lets the overtone bend the tone's wave (half a turn at full) for Simmons and DMX toms; **Bend** is a second pitch stage under the sweep, up or down three octaves over its own time, for an 808 tom's click-then-fall. **Flam** plays a softer grace hit, as dull as one played that softly, the Flam Time before the hit; **Metal Sweep** takes the metal's pitch down from above, for zaps. The model's shapes add **Shell** (an air column's odd harmonics with the wood's modes between), **Bell** (hum, prime, tierce, quint, nominal and the partials over them) and **Bowl** (a singing bowl's few partials), a bell's and a bowl's each a pair a little apart, so they beat as they ring, and **Wash** drives every mode with noise as the model rings down, a cymbal's sizzle. **Drive Type** is Soft (rounding), Hard (clipping), Fold (the wave turned back on itself) or Crush (each sample held for up to half a millisecond, as long at any sample rate, and fewer bits, down to a bit and a half), and **Tone** tilts the highs against the lows into it.

The noise's **Type** is White, Pink (as much power in each octave: darker, fuller) or Crackle (grains, as many as the noise is loud, so they thin out as it dies away, as a shaker's beads do), each through the filter. Noise is as loud per Hz at any sample rate, so a filtered noise sounds as loud at 96 kHz as at 48 (white noise as loud per sample had put half its power above 24 kHz there, 3 dB less under the cutoff). The metal's **Type** is 808 (six square waves at an 808's ratios, its hats and cymbals), Ring (the six multiplied in pairs, as XOR gates do: the sums and differences of their partials, denser and clangier) or Cowbell (two of the six, which at a Metal Pitch of 205 Hz are the 808 cowbell's 540 and 800 Hz, through a band-pass at Tone). As 808 and Ring die away their highest partials go first. The squares are band-limited, so their upper harmonics don't fold back and a cymbal sounds the same at any sample rate; Ring's go half as high, so nothing they make together reaches over 20 kHz.

The **Model** is a membrane (a drum's head held at its rim), a plate (a rectangle held at its edges, its sides in the golden ratio so no two modes share a frequency) or a bar (free at both ends, as a xylophone's or glockenspiel's), struck: up to 96 of the modes it rings in under 20 kHz, each at the frequency its shape gives it (the zeros of the Bessel functions for the membrane, 1 : 2.76 : 5.40 : 8.93 for the bar), falling at its own rate. **Pitch** is the lowest mode's, **Decay** how long it takes to fall 60 dB, **Damping** how much sooner the higher modes die (at none they ring as long as the lowest, as metal does; at full they die far sooner, as on hide or wood). **Position** is where it is struck, from the middle (a head's middle sets only its round modes going, a dull thud) to near the edge (brighter, every mode). **Hardness** is the mallet: half a sine's push from 3 ms (soft: only the low modes) to 0.05 ms (hard: every mode), longer for a softer note as Velocity has it; the push is worked into each mode exactly rather than sampled, so a model plays the same samples at 96 kHz as at 48 (every other one). Wherever and with whatever it is struck it is as loud (up to 13 dB made up for what a soft mallet leaves still), so Position and Hardness change its sound, not its level. **Tension** bends a hit's pitch up, by up to an octave for the hardest, falling back as it rings down, as a head's tension does when it is struck hard. **Snares** rattle under it for as long as it moves, a wide band around 4 kHz. The editor draws the shape with where it is struck, and the modes the strike sets going, each as tall as it starts out loud and fainter the sooner it dies away. A model of 96 modes costs about 0.5% of a core for each hit sounding.

The Polysynth's waves all have their fundamental in phase with a sine, so oscillators on one note, and a table morphing from one wave to another, add up rather than cancel. Each voice runs at twice the output's rate (four times with a warp or Drive) and is filtered back down, so what Fold, Crush, FM, Bend, Sync and Drive add above the output's Nyquist frequency is filtered away rather than folding back into what is heard; Fold and Drive are worked out as their mean between samples, and the steps of Sync and the Formant rounded where they fall, so what they fold back is 50 dB or more under a C5. **Oversampling** in the Audio window caps that at 2× or turns it off, for less DSP load while playing; **When rendering** does the same for renders, bounces and exports (both kept in `config.toml`, 4× by default). Either way the voices are equally late, so changing it doesn't move anything in time; a synced oscillator restarts between samples where its master's cycle ends. That makes it 12 samples late, which the latency compensation makes up for. Its waves are read from band-limited tables by cubic interpolation, crossfading between the table for a pitch and the next fuller one so a sweep is smooth, and a pulse is a saw less the same saw its width later, so it is a true one at any width; Sample and Granular read from halvings of the sample made when it is loaded, so played higher it doesn't fold back, by a windowed sinc, so played lower it keeps its top and gets no mirror of it. Whatever moves a note (knobs, LFOs, envelopes, slots, expression) is worked out every 16 samples and glides between. Each note's MPE pressure, timbre and pitch bend move whatever of the Polysynth's parameters they are mapped to, for that note alone: **Pressure**, **Timbre** and **Pitch** in its editor's Output block start mapping as a modulator's Map does (click a knob to map or unmap it, Alt-drag it to set how far and which way: the whole amount is the parameter's whole range at full pressure, timbre at its top or bottom, or a bend of an octave). They are modulators whose source is a note's expression instead of a cycle, listed among the device's modulators, where any of them can be switched between a cycle and an expression (`modulator <device> <i> source cycle|audio|pressure|timbre|pitch`). A note moves any parameter but a choice and the chorus, which goes over every note at once. Every device's modulators can follow the notes' expression the same way: on one that doesn't play notes apart (an effect, a Drum Synth, a plugin), and for whatever an instrument's own expression modulator maps on other devices, the track's latest note's pitch bend, pressure and timbre move it, for everything at once (from the block after they change). A new Polysynth's pressure and timbre each move its cutoff by a fifth of its range (two octaves). Each note has an **LFO** of its own (in the editor's Amp envelope block), starting with the note and coming in over its Delay: a Sine, Triangle, Square, Saw or Random (a new value each cycle) wave at its Rate that moves the pitch (a vibrato, in cents), the cutoff (three octaves at full), every Classic and Wavetable oscillator's position (a pulse's width, for PWM) and the level (a tremolo). **Voices** (in the Output block) plays notes each on its own (Poly), one at a time with each starting afresh (Mono), or one at a time with a note sliding into the next while a key is held, over the Glide, without starting over (Legato); let go of a key, a Mono or Legato note goes back to the last key still held. **Filter Velocity** scales the filter envelope's amount by the velocity, so a note played harder opens the filter further, and **Env Pitch** has the filter envelope move the pitch too, up to four octaves either way. A **Ring** warp multiplies an oscillator by another. Oscillators and LFOs are added and removed in the editor (up to four and three; each is a slot switched on or off). An **Additive** oscillator sums up to 32 partials at the levels drawn over its picture (the device's cycle, saved with the preset and the project), tilted in dB an octave, odd against even, and stretched apart as a stiff string's are. A Wavetable oscillator morphs toward a second table (**Table B**, **Morph**) and shifts its formants under a window that keeps the note. Each oscillator has up to eight unison voices, spread unevenly over the **Detune** so that five or more don't fall into one beat, and from four on neither side sounds lower than the other, with a **Width**, a **Blend** of the middle one (two of an even number) against the rest and a **Phase** that starts them together or at random, its own **Drive**, and a **To** that sends it to either **filter**, both or neither. There are two filters, each Low-, Band- or High-pass at 12 or 24 dB an octave, a four-pole **Ladder** that sings on its own at full resonance, a **Comb** tuned to its cutoff or a **Formant** whose cutoff moves through the vowels, joined in **Series** or in **Parallel**, with the first filter's Drive before it. **Noise** (white or pink, coloured dark to bright, as loud at any oversampling) has its own decay to its sustain under the amp envelope and goes to a filter like an oscillator; a **Sub** sine, triangle or square sits an octave or two under the note. The three envelopes (amp, filter and a **Mod** envelope for the slots) have a **Hold**, a **Curve** that bends their stages (toward a fast start below zero, a slow one above) and a **Loop** that repeats the attack and decay while the note is held. Three **LFOs** a note each have a shape, a rate or a note value to sync to, a delay, a key tracking of the rate and quick amounts for the pitch, the first cutoff, the oscillators' position and the level; eight **modulation slots** each map a source (an LFO, an envelope, velocity, key, pressure, timbre, a per-note random value or one of four **Macro** knobs) to a target (a pitch or most knobs) by an amount of its range, for that note alone. An **Arpeggiator** steps through the held keys (up, down, both ways, at random, as played, or all at once) at a note value over up to four octaves with a gate, on the song's beat or its own while the song is stopped, and a **Chord** plays its notes with every key (which the arpeggiator steps through too). A **Delay** (synced, with feedback, stereo or ping-pong) and a **Reverb** (size, decay, damping) after the chorus run as the Delay and Reverb devices do, so a preset carries its space. **Drift** wanders each note, and each of its oscillators, from true by its own random amount; **Tuning** plays the keys in just intonation, Pythagorean, quarter-comma meantone, Werckmeister III, Kirnberger III, 19- or 24-tone equal temperament from a **Root**, or in a scale loaded from a Scala `.scl` file (saved with the project and the preset). An oscillator's picture shows what its warp does: Fold, Bend and Crush reshape its cycle, FM reads it where its source (at its pitch against this one's) pushes it, or where its own last sample does when it is its own source, and Sync draws it starting again over one of its source's cycles, raised as Sync raises it (the picture says whose cycle it spans); a Wavetable's picture shows each of its frames so warped. A Granular oscillator's picture shows where its grains come from (Spray either side of the Position, moving with Scan while it plays) and, while its editor is open and it plays, each grain sounding as the stretch of the sample it reads, as bright as it is loud, with a line where it has got to; silent, one grain's length at the Position and how many overlap (24 at most: grains wait for room). A seventeenth note takes the oldest voice, which fades out over 5 ms rather than stopping, as does every voice a chord takes. Notes start on the sample they fall on, not the block's first (64 samples), in every built-in instrument; the output bends over softly above −0.9 dBFS instead of clipping at full scale. Its **Chorus** (Amount and Rate, in the editor's Output block) runs the voices through two short swept delays, one per side sweeping against the other, as on a Juno: it widens a patch without unison, leaving what is below about 180 Hz in the middle. Its presets use it but for the basses, which stay mono. The Kick Synth's presets drop from a couple of hundred Hz to their pitch over tens of milliseconds, so the body sits in the punch most speakers play (60 to 250 Hz) before the sub, with some Shape and Drive for harmonics.

The Polysynth has Warm Pad, Supersaw, Sub Bass, Acid Bass, Pluck, Keys, Brass Stab, Vibrato Lead, Sync Lead, Chip Lead, PWM Strings, Vox Pad, Harmonic Sweep, Wobble Bass, Reese Bass, FM Piano, Tremolo Keys, Organ, Ring Bell, Synth Tom, Laser, Sample & Hold, Riser, Ladder Bass, Vowel Pad, Glass Additive, Piano Strings, Comb Pluck, Arp Sequence, Chord Stack, Breath Flute, Talking Lead, Rhythmic Gate, Just Organ, Morphing Pad, FM Bell, Wide Unison Lead, Quarter-Tone Pluck and Looping Bleeps; the Chord has Scale Triads, Pianist Triads, Lounge Sevenths, Velvet Ninths, Open Sky Pad, Power Chord, Sampled Stab, Suspended Fourths, Thirds Above and Organ Stops; the FM Synth has Tine Piano, Suitcase, Clavi, Tubular Bells, Glass Bells, Music Box, Solid Bass, Rubber Bass, Growl Bass, Brass Section, Horn, Reed Lead, Strings, Drawbars, Church Organ, Nylon Pluck, Koto, Marimba, Vibraphone, Steel Drum, Glass Pad, Choir Pad, Tide, Gong, Log Drum and Metal Hat; the Kick Synth has Tight, House, Punchy House, Techno Rumble, 909, Long 808, Trap 808, Knock, Hardstyle, Deep Sub and Lo-Fi; the Acid Synth has Classic, Rubber, Screamer and Hypnotic, each with its own line; the Distortion has Warm, Overdrive, Fuzz, Wavefolder, Bitcrush, Three Bits, Octave Up, Small Radio, Bass Grit and Drum Smash, all about as loud; the Saturator has Tape Warmth, Mix to Tape, Hot Drums, Worn Cassette, Seasick Keys, Console Glue, Transformer Bass, Tube Vocal and Hot Tube, each as loud as what goes in; the Amp has Sparkling Clean, Edge of Breakup, Small Combo, Crunch Rhythm, Singing Lead, Tight Modern, Slow Doom, Warm Bass, Driven Bass, Electric Piano, Crushed Drums, Small Radio, Cabinet Only and Amp Only; the Auto Filter has Slow Sweep, Touch Wah, Pumping House, Sixteenth Steps, Acid Ladder, Side to Side, Talking, Tuned Pipes and Duck the Lows; the Chorus has Classic, Classic Fast, Subtle Width, Ensemble, String Machine, Doubler, Vibrato, Rotor, Flange and Metal Pipe; the Delay has Dotted Eighth, Crossed Eighths, Ping-Pong, Slapback, Tape Echo, Dub, Behind the Voice and Drifting Wash; the Reverb has Ambience, Small Room, Drum Room, Chamber, Plate, Hall, Cathedral, Dark Space and Endless.

### String Synth

The String Synth plays a string as a digital waveguide (J. O. Smith's): waves run from where it is played to the nut and back and to the bridge and back, each end turning them over, the bridge taking a little of their energy every time they reach it, more of their highs. **Pluck** pushes it with a pick, its harmonics falling as a plucked string's do; **Strike** hits it with a hammer; **Bow** draws a bow across it that sticks and slips by how fast each moves (the bowed string as the STK has it), coming up to speed over its Attack and lifting when the note ends, a harder note bowed faster, so louder and brighter; Pressure is how hard it presses (harder grinds), a note's MPE pressure how fast it is drawn. **Position** is where along it it is played, from the bridge: a harmonic that doesn't move there isn't heard (in the middle, every even one). **Hardness** is how sharp the pick or hammer is, brighter not louder, a softer note touching longer. **Decay** is how long middle C's lowest harmonic takes to fall 60 dB, longer down the keys and shorter up them as strings ring (at 4 s, two octaves down 9 and two up 1.75), and it falls fast at first and then slower: a string moves up and down, which the bridge takes most of, and along the bridge, which it takes less of, so that rings on. **Damping** is how much sooner its highs die: each harmonic rings for about as many of its cycles as the others, by two shelves at the bridge that leave the note itself as long; the string's delays are read between samples through allpasses (Thiran's), which pass every frequency whole, so that filter alone damps it: read by cubics, the top of the keys lost its highs by where between samples each note's delay fell (from C6 up, the second partial rang anywhere from 1.0 to 3.6 s of a 4 s Decay from one semitone to the next), and now rings as its Decay and Damping have it from note to note; **Release** is how quickly a let-go note is damped. What reaches the bridge sounds through a **Body**, as much as its Amount: sixteen resonances and a short diffusion, each side's a little apart, set so that no semitone falls into a hole between them and both sides are as loud. Two **Mics** listen to the string itself, left and right, either side of their **Position** by their **Width**: each hears the string moving where it is, the wave going one way there and the one coming back, so being at different places they hear different harmonics, and the two sides differ as a pair of microphones on an instrument do; **Mix** is them against the body (at no Width, or no Mix, it is in the middle). The body hears the wave as it reaches the bridge, at the same moment as the mics, so mixed they don't cancel. Moving the Position, or the pitch, moves where its delays are read sample by sample, the bridge's damping glides to where Decay or Release has it, and a bow's grip comes and goes with it, so none of them clicks (a lifted bow let go of the string at once). Each note follows its own pitch bend, and its MPE pressure, timbre and pitch bend move any of its parameters they are mapped to for that note alone, as the Polysynth's do (the **MPE** buttons in its Play card), but the body, the mics and the volume, which go over every note together. It is tuned to within a cent at any rate (its delays less what its loss filter, and the allpasses its delays are read through, turn the phase by at the note), plays as loud at any rate and about as loud across the keys, and 16 notes sound at once, an older one fading out to make room. Its editor draws one note at C3 (bowed for a second) as clips are drawn, and the string with where it is played and the first 16 harmonics that leaves it. Its built-in presets are Nylon Guitar, Steel Guitar, 12-String Guitar, Strummed Guitar, Harmonics Guitar, Jazz Guitar, Electric Guitar, Pedal Steel, Ukulele, Mandolin, Banjo, Oud, Koto, Sitar, Harp, Harpsichord, Clavinet, Dulcimer, Cimbalom, Kalimba, Music Box, Soft Mallet, Grand Piano, Bright Piano, Honky-Tonk, Electric Piano, Bass Guitar, Slap Bass, Fretless Bass, Upright Bass Pizz, Pizzicato, Solo Violin, Viola, Cello, Solo Cello, Double Bass, Fiddle, Erhu, Viola da Gamba, Hurdy-Gurdy and String Section. A **stiff** string sends its highs round the loop sooner (four allpasses in it), so its upper partials are sharp by their number squared, as a piano's are at about half: at full, middle C's eighth partial 57 cents, two octaves down 22, and two up its second 28. A note has up to three **Strings** a little apart in tune (**Detune**, 12 cents at full), beating as a piano's do, and **Sympathy** gives each sounding string a share of what the bridge takes from the others, so they set each other ringing: what the bridge takes from a note is shared among the other sounding notes, so a chord held or let go, however many notes, dies away as a dozen strings held together do. **Voices** Poly plays sixteen notes at once; Mono and Legato one, a new note retuning the sounding string over the **Glide**: a slurred pluck is a hammer-on (plucked at half), a slurred bow goes on bowing, and Mono plucks or bows again (the bow slowing to change direction); the note let go falls back to the key still held. **Vibrato** is the left hand's, in pitch, coming in over a third of a second after the onset with a wandering rate. **Tension** takes a hard pluck sharp (60 cents at full for a tall wave) and lets it settle as the note rings down; **Noise** is the pick's scrape, shaped round 3 kHz over the pluck, or the bow's hair rasping, more pressed harder and before the bow is up to speed. A **Touch** at a half, a third or a quarter of the string takes some of its movement there each pass, so the modes that move there die and that harmonic rings on; **Finger** dulls what the nut end sends back, as a finger on a fretless does. The **Body** is one of nine sets of resonances (a guitar's, violin's, cello's, a piano's soundboard, a harp's, a banjo's head, a koto's box, a double bass's, a magnetic pickup), or a sampled one: an impulse response (load an audio file as the device's sample) convolved with what reaches the bridge, a partition late, which the track makes up for. **Strum** spreads a chord's notes across as many milliseconds, low to high.

### Wind Synth

The Wind Synth plays a bore as a digital waveguide, blown four ways, after the STK's clarinet, flute, brass and saxofony (J. O. Smith's and P. Cook's): **Clarinet**, a reed on a cylinder it closes, so only its odd harmonics sound, opening by the difference between the breath and the bore's pressure; **Saxophone** and **Double Reed**, the cones: a reed blowing a part of the way along a bore open at both ends (28% of it at low notes, 36% at high ones, where most of its holes are open), so every harmonic sounds, and heard mostly from its bell, as at the reed the third is all but missing, and the pressure at the reed has no steady part (a cylinder closed by the reed with the cone's apex reflecting as an allpass fed the reed back at every low frequency, and the bore heaved at 20 to 40 Hz); **Flute** and **Whistle**, air across an edge, its jet taking a moment to reach it and pushed in or out by the bore, the bore open at both ends, its jet swinging smoothly from one side of the edge to the other as the bore's sound deflects it, a little off its middle, which gives it its even harmonics, most at its lowest notes, and what it sounds falling away past its second harmonic; **Trumpet** and **Horn**, lips buzzing against a cup, a resonance at the note that opens them by the push across them, damped enough to follow the bore, its bell reflecting the lows back into the bore (a lowpass in the loop, never under one and a half times the note) and radiating the higher harmonics better than the lowest, brighter the harder it is blown (a shelf over 1.2 kHz from 6 dB down to 17 up, a horn's from 8 down to 13 up) and its wave steepening, in the bore and more on its way out of the bell, where a crest gets up to half a millisecond ahead at full pressure. Reeds too are louder and brighter the harder they are blown (a shelf over three times the note, from 20 dB down to 9 to 12 up); through a **Mute** (Straight, Cup or Harmon: what each cuts and the formant it adds, a third quieter, a Harmon half). A note sounds in the **Register** the instrument would at its pitch (Auto): a reed above its break (415 Hz at Tune 0, lower the bigger the instrument) is fingered a twelfth down and overblown, a register hole turning a part of the wave round a period sooner, so that only what repeats with the note stays in the bore; a cone above its octave key (350 Hz) and a flute above D5 an octave down, the flute's jet shortened as the player does; brass's lips pick the bore's partial nearest the note, as valves and lips do (a trumpet's C6 is its eighth), and the bore is fingered for it. The register is the key's, wherever its vibrato and onset take it; a bend changes it a third of a semitone past the break. Low and High force the lower or upper register whatever the note. **Breath** is how hard it is blown, a note's MPE pressure blowing harder; **Embouchure** the reed's stiffness, the jet's length or the lips' tension; **Tone** how much of the highs the bore's open end keeps (and, for brass, its bell), at least up to two and a half times the note, which needs them to sound; **Noise** the breath's turbulence, shaped round 3 kHz, growing faster than the breath, through the bore and straight from the mouth (most of all from a flute's), there mostly in pulses with the air the reed, the lips or the jet let through; Attack and Release the breath's, whose rise sets the bore going at the note's pitch, so that it speaks with the breath and not some tens of milliseconds after it. **Tongue** pushes the breath over its level at the onset and shortens the Attack, more at higher velocity, with a puff of noise; **Flutter** is a flutter tongue, the breath cut 28 times a second; **Growl** a note sung into the bore, under the played one and not a harmonic of it, so they beat. **Vibrato** is as much pitch as each instrument's is (a flute's nearly all breath, brass's the lips) and comes in over a third of a second after the onset. The breath, the pitch (a few cents), and the vibrato's rate and depth drift a little, as a player's do. Its filters are set in Hz, the lips as wide relative to the note at any pitch and opened as far by a steady push, and each note tunes itself as it plays: it listens to its own note and lengthens or shortens its bore (and moves its lips with it) until its period is its note's, as a player lips a note into tune; it is within a few cents from C2 up at any rate, in every register. Let go, its bore dies away over the Release whatever its ends keep. **Voices** Poly plays eight notes at once; Mono and Legato one, a new note retuning the sounding bore over the **Glide** (a trombone's slide at a quarter of a second) while the breath goes on, Mono tonguing it again, and the note let go falling back to the key still held. Each note follows its own pitch bend, its MPE pressure, timbre and pitch bend moving any of its parameters they are mapped to for that note alone (the **MPE** buttons in its Play card), but its volume and glide. Its editor draws one note at C3 blown for a second with the breath over it, and the bore with how it is blown and which harmonics it plays. Its built-in presets are Clarinet, Bass Clarinet, Contrabass Clarinet, Jazz Clarinet and Chalumeau; Alto, Tenor, Baritone and Soprano Sax, Growl Sax, Oboe, English Horn, Bassoon and Bagpipe Chanter; Flute, Alto Flute, Piccolo, Overblown Flute, Flutter Flute, Recorder, Tin Whistle, Pan Flute, Ocarina and Shakuhachi; Trumpet, Harmon Trumpet, Cup Trumpet, Flugelhorn, Slide Trombone, French Horn, Tuba, Didgeridoo and Synth Brass; and Breath Pad. The solo instruments play Legato.

### Organ

A tonewheel organ. One motor turns 91 wheels, each singing one pitch near a sine; a key closes nine contacts, each putting a wheel on one of nine rails, and the **drawbars** say how much of each rail is heard, 3 dB for each of their eight steps. The wheels turn whether they are heard or not, and where they are comes from the song, so a part sounds the same each time it is played and as it renders, and thirty keys cost next to what one does. No key is taken for another: all 61 can be down.

What makes the original what it is comes of how it is built, and is here as it is there. The wheels are tuned by its gears, within a cent of the scale, the highest seven within two. Where a drawbar would ask for a wheel below the lowest or above the highest, it sounds an octave nearer: the lowest octave's 16' is its 8', and the highest keys' 1', 1 1/3' and so on come round again. **Leakage** is what a coil hears of the wheel that shares its axle, four octaves off, and of those beside it, and what the wiring picks up of all of them while a key is down. **Key Click** is how suddenly the nine contacts close and how they bounce, each at its own moment and wherever its wave is: at none they close in 8 ms, without a sound. The **Percussion** strikes the second or the third harmonic with a note played while every other key is up, once until all have been let go again; notes that end where the next starts count as let go. While it is on the 1' drawbar is silent, as the percussion has its contacts, and at Normal the others are 3 dB down. The **Vibrato** is the scanner's: the sound goes down a line of 18 coils and capacitors, and a pickup goes along a third, a half or all of it and back 6.9 times a second (V1 to V3); C1 to C3 mix it with the sound itself. The percussion goes round it.

Then come the **Swell** pedal, which takes less of the lows, a tube amplifier (**Drive**; the shaping it has in common with the other devices that drive a sound) that keeps the level about where it was, a **Tone**, and the rotary speaker below, or the amplifier straight (Speaker at Direct). It is 40 samples late in all, which the mix makes up for. The keys don't hear velocity unless **Velocity** says so, but a softer note's contacts close further apart, as a slower key's do. Each note follows its own pitch bend, on wheels of its own, and its MPE pressure, timbre and pitch bend can move the drawbars for that note alone. A whole step at a time is how the editor's drawbars go; hold Shift to set one between two. Automated or modulated they glide.

Its presets are Jazz Trio, Gospel Shout, Sunday Quiet, Procession, Overdriven Rock, Burning Lead, Soul Comp, House Stab, Dub Bubble, Theatre, Chapel, Bass Pedals and Worn Out.

### Rotary

The Organ's rotary speaker for any sound: a tube amplifier (**Drive**), then a horn for what is above the **Crossover** and a drum for what is below it, each turning on its own motor, the other way round from each other, before two microphones. A mouth coming nearer raises the pitch and one leaving lowers it (the horn's, at 8 m/s, by up to 40 cents), and as it turns away it is quieter and duller, the horn from 2 kHz up most of all, the drum from 200 Hz; the lowest notes hardly move. The horn is heard off the cabinet's back and sides too. The microphones' **Distance** sets how much a mouth coming close stands out, their **Spread** how differently the two sides hear it; neither changes how loud it is overall.

Changing the **Speed**, the horn is there in about a second and the drum, which is heavy, in five; **Run-up** makes both quicker or slower. Running steadily, the rotors are where their speed would have brought them since the song's start, so a part sounds the same each time and as it renders; after a change they are back in step with the song once they are up to speed, and braked they stop facing the microphones. It takes the sound in mono, as the cabinet does, and is 40 samples late, which the mix makes up for (the dry for its **Mix** waits as long).

Both editors show the cabinet from above, the rotors turning as they are heard, and the microphones to drag round it. The presets are Fast Tremolo, Slow Chorale, Guitar Cabinet, Close Mics, Across the Room, Horn Only, Gentle Width, Standing Still, Heavy Belt and Seasick.

### Sampler

Plays samples laid out over the keys and how hard they are played, or one loop cut into slices, a key each. Each **zone** is a sample with the key that plays it as it is (its root), a tuning and how far its pitch follows the keys, the keys and velocities it plays for with a crossfade at each edge (equal power, so two zones that overlap by what they fade are as loud all the way across), a gain and pan, where it starts and ends, and what it does at its end: nothing, go round a loop forward or to and fro for as long as the note sounds, or until it is let go and then on to the sample's end. A loop's end can go over into what comes before its start, as loud all along however alike the two are. Zones of one round robin group a note falls on take turns, and start over every four beats from one the song's place there picks, so a song renders as it played and plays the same from anywhere; those of a choke group cut each other off. A zone can also play to its end however short its note is, or start when the note is let go. A note plays up to 8 zones at once, and 48 notes sound, with 32 more that play to their ends.

A sample is read between its samples through a windowed sinc 24 samples long, from copies at half its rate and half of that wherever it plays an octave or more up, and at twice the output's rate (four times under a drive or the ladder), so nothing folds back however high a key plays it; at its root it comes out as it is, level to 18 kHz. Its file is read in the background at the file's own rate, so a loop said by one goes round exactly there; what is still coming in is silent, and a render waits for it.

**Drop samples on the map**, one or many or a folder of them, from the browser or from outside mms. Those with a note in their names (`Piano C3`, `f#2`, `Bb1`; C3 is middle C, as everywhere in mms, so a library that calls it C4 comes out an octave off, which Transpose sets right) go to it and reach halfway to those either side; those of one note become velocity layers by what else their names say (`v2`, `layer3`, `pp` to `fff`) and take turns by `rr1`, `take2`; those without one get a key each from where they are dropped, and a first one on its own all the keys. A WAV's own root and loop (its `smpl` chunk) are taken over.

**An SFZ instrument** (`.sfz`, dropped or added like samples, or the folder it is in) takes the place of the zones there are: `<control>`, `<global>`, `<master>`, `<group>` and `<region>`, `#include` and `#define`, `default_path`, the keys, velocities, crossfades, tuning, loops, round robins, chokes, triggers, levels and pans of its regions, and what most of them say of the envelopes and the filter, which are the whole Sampler's here. The status line says what was left out: opcodes there is nothing for here, regions on controllers and key switches but the one it starts with, samples that aren't there.

**Slices** cut a loop at the hits heard in it (as the audio editor finds them, how faint a hit still cuts set by the Sensitivity), into equal parts, or by hand, each on a key from the first one up at its own pitch. A hit is whole in its slice and not heard at the end of the one before, and slices played one after another in the loop's time are the loop again. Make Zones of Them turns them into zones to tune and loop one by one.

**In the editor** the map has the keys across and the velocities up: drag a zone, or an edge of it, click again where several lie on each other for the next one down, Shift-click or drag round some to change them together, and press the keyboard to hear a key, harder the nearer to its front. Under it is the picked zone's sample with dots for where it starts, ends and goes round (scroll and pinch to go along it and closer), what sounds running through it, or the loop with its cuts: drag one, double-click to make or take away one, press a slice to hear it. Below is the voice: envelopes, filter, LFO, velocity, glide, and what each note's pressure, timbre and bend move, all made of the Polysynth's parts.

| Command | Behavior / payload |
| --- | --- |
| `sampler <device> [list]` | What it plays, each zone (its number, sample and settings other than a new one's) and the loop with its slices; `loading` and how many while files are on their way. |
| `sampler <device> zones \| slices` | Plays its zones, or the loop's slices; the other is kept. |
| `sampler <device> add <path>... [on <key>]` | Adds samples or folders of them as dropping them does, those without a note from `key` up. Files are gone through in the background; `list` says when they are in. |
| `sampler <device> import <path>` | Takes an SFZ instrument in the place of its zones. |
| `sampler <device> zone <id> [<setting>=<value>...]` | A zone's settings, or sets some: `root`, `keys=C2,E3`, `keyFade`, `velocities=1,80`, `velocityFade`, `tune`, `track`, `gain`, `pan`, `start`, `end`, `loop=off\|forward\|ping-pong\|until-release`, `loopStart`, `loopEnd`, `loopFade` (times in seconds of the file), `robin`, `choke`, `play=held\|whole\|release`, `sample=<path>`; without a value, back to a new zone's. |
| `sampler <device> duplicate <id>... \| remove <id>... \| clear` | Copies zones (replies with their numbers), takes them out, or all of them. |
| `sampler <device> slice <path>` | Slices this loop. |
| `sampler <device> cut hits\|equal\|hand [<seconds>...] \| sensitivity <0..1> \| parts <1-128> \| first <key> \| whole on\|off` | Where the loop is cut, the key of its first slice, and whether a slice plays to its end however short its note is. |

### Drum Machine

Sixteen pads, each on a note of its own, playing a Drum Synth or Kick Synth sound or a sample, with its own level and pan (as loud wherever it is panned, as a track is) and an optional choke group (a hit cuts off the other pads ringing in its group, as a closed hat does an open one). Samples are read between their samples as clips are (a windowed sinc, lowpassed when a pad is tuned up), so one at another rate than the output keeps its top end and folds nothing back; so is a Kick Synth's sampled click. A sample plays whole, as it is, with its **Decay** at its longest (5 s, where it starts), and falls 40 dB over any shorter one. Struck again or choked it fades out in 4 ms, and one that starts past its beginning or ends while it sounds does so over a moment, so none clicks. It starts as a General MIDI kit: Kick on C1 (36), Side Stick C#1, Snare D1, Clap D#1, Closed, Pedal and Open Hat F#1, G#1, A#1, toms, Crash, Ride, Cowbell, Shaker, Conga and an empty Sample pad on E1, the hats, cymbals and percussion mixed under the kick and the snare and set to the sides; the Side Stick, Conga, Cowbell and Shaker play the Drum Synth's model, metal and noise types. Up to sixteen patterns, each 1 to 64 steps of the pads (off, or soft, normal or accent: 30, 70 or 100% of the velocity its note is played at), are played by notes no pad uses: a beat on C0 and a fill on C#0 to start, and New or Duplicate in the editor adds one on the lowest free note. A pattern plays from its first step for as long as its note is held, each step on its sample and sounding as the same note written in a clip would, swung by the song's swing: one a clip plays on the song's grid, one a key or the editor's Play starts from its own first step; one held with no end, as a key or the editor's Play holds it, starts again from its first step when the song starts, and a key's when it stops; it plays on where a looping song comes round. The editor's **Play** holds the chosen pattern's note live on the track (so it plays through the track's devices, as a key would, and is recorded while recording) until Stop, the song stopping, its editor closing, or live notes going to another track. Starting the song (Space, Shift+Space, the top bar's Play or the socket's `play`) while live MIDI plays the machine (its editor's **MIDI** is lit: the one last opened or clicked) starts the chosen pattern with it, unless one plays already, which starts over; recording doesn't. Its length is set by dragging or typing, by the 8–64 buttons, or doubled with ×2 (the steps played again in the new half). The kit is saved with the project and in presets: its built-in ones are the 909, 808, Acoustic, Techno, Trap and Percussion kits, each mixed and panned, with a beat and a fill.

| Command | Behavior / payload |
| --- | --- |
| `kit <device> [list]` | Each pad (number, note, source, name, choke group) and each pattern (number, note, length, rows with steps). |
| `kit <device> pad <1-16> name <text> \| note <note> \| source synth\|kick\|sample \| choke <0-4>` | Renames a pad, moves it to another note, changes what it plays (each source's settings are kept), or puts it in a choke group (0 for none). |
| `kit <device> pad <n> editor open\|close` | Opens or closes a Drum Synth or Kick Synth pad's sound in that synth's own editor (as double-clicking the pad does). Its edits go back into the pad; a Kick's click sample is the pad's sample. |
| `kit <device> pad <n> set <param name> <value> \| preset <name> \| sample <path>` | Sets one of its sound's parameters (by name, in its units), takes a Drum Synth or Kick Synth preset as its sound (a Kick Synth's with its click), or gives it a sample. |
| `kit <device> pattern add` | A new empty pattern on the lowest free note; replies with its number and note. |
| `kit <device> pattern <n> [list] \| note <note> \| length <1-64> \| clear \| double` | A pattern's rows, the note that plays it, its length, every step off, or twice as long with its steps again. |
| `kit <device> pattern <n> duplicate \| remove` | A copy on a free note (replies with its number), or takes the pattern out. |
| `kit <device> pattern <n> play \| stop` | Plays the pattern as the editor's Play does (opening the editor), or stops it. |
| `kit <device> pattern <n> line <pad> <steps> \| step <pad> <step> <level>` | A pad's whole row (`x...x...`: `.` off, `o` soft, `x` normal, `X` accent) or one step (from 1). |

### Folding the piano roll

The editor's **Fold** switch (F, or `fold on|off`) shows only the rows that matter, in clip and timeline view: the notes an instrument on the track names (a Drum Machine's pads and patterns, labelled with their names), else the scale's notes at the playhead, and always the notes there are, so none is hidden. Notes dragged up or down move a row at a time.

The editor's timeline view shows every clip of the tracks selected in the arranger (a group's members' too), whatever clips or time range are selected. In timeline view the editor follows the arranger's time: zoomed and scrolled with it, either way, each beat where the arranger has it across the screen, so stacked under it they line up. The arranger's grid shows the song's swing on its own lines: those the swing moves are drawn where they are heard, tinted. It adds none, so a grid coarser than the swing's steps shows straight. Audio and video clips draw their waves as they sound, through their slices' fades and crossfades and their own fades. Cmd+D on an audio, video or drawn clip open on its own duplicates it after itself; with a time range in it, the range plays again right after the range, as MIDI's does. A range duplicated or pasted past a looped clip's loop grows the loop to take it in. In timeline view a looped MIDI clip's pass under the pointer is the one edited, every pass showing the change. The master has a row of its own in the arranger, under every track, with its **A** button and its automation lanes under it (Show Volume or Pan Automation in its menu); it holds no clips, and a clip or file dropped on it goes on a new track. The socket's `automation`, `automation-lane`, `automation-point` and `select-lane-time` take `master` for a track. An automation lane in the arranger moves its points where they are; new points are drawn there with the pen, and a click with the select tool opens the lane in the automation editor. Tracks have an **Ø** button (in the arranger's header and the mixer, or `track-invert <track> [on|off]`) that inverts the track's output after its fader. What the instruments play at random (the Kick Synth's noise click, the Drum Synth's noise and snares, the Polysynth's unison phases, noise and grains) is drawn from each note, from where it falls in the song and its pitch, and the Polysynth's chorus and the Kick Synth's crush keep time with the song's audio, so a copy of a track plays exactly what it does: inverted, it cancels it, and a render plays as it did live. In timeline view looped clips mark where each pass begins, a faint dashed line from a notch at the top. Clicking a clip, an automation lane or a track in the arranger (or a strip in the mixer) opens its editor in another panel that has it as a tab, never in place of the view clicked in: with no other panel to show it, it is ready there when its tab is opened. Shift-clicking a track only adds it to the selection, or takes it out, and leaves the other panel showing what it did.

### Acid Synth

A 303-style bass line: one saw or square through a resonant four-pole filter with a short, sharp envelope. Accented notes hit louder with a sharper sweep, the loudness falling with the filter's envelope, and a run of accents pushes the filter further each time; a sliding note glides into the next without striking it, there within the Slide time. The resonance is as strong wherever the cutoff is and whatever Oversampling is set to. Its step sequencer plays up to 32 steps, each a note, a tie (holding the note before on) or a rest, accented or sliding or both. Sequencer **Song** runs it with the song, through the song's swing, with held notes transposing it from C3; **Keys** runs it from its first step while a note is held, transposed by the note and swung from that first step; **Off** plays the notes it is sent, a note pressed while another is held sliding to it and a hard one (velocity over 100) accented. Gate is how much of each step a note sounds unless it slides or the next step ties to it.

The editor's step grid shades its rows by the project's scale at the playhead, as the piano roll does, its root picked out and named. With **Snap** on (in the editor's Scale row, or parameter 14), every note it plays goes to the nearest note of the scale where it plays, a tie going down: the pattern's, as transposed by held keys, and notes played on it. Cells clicked in the grid then give the nearest note of the scale, the grid shows the notes where they play, and Random keeps to the scale. Without a scale set, Snap changes nothing.

| Command | Behavior / payload |
| --- | --- |
| `pattern <device> [list]` | The length, then each playing step: index (from 0), note name (C3 is MIDI 60), `note`/`tie`/`rest`, and `accent`/`slide` when set. |
| `pattern <device> length <1-32>` | Sets how many steps play; steps past it are kept. |
| `pattern <device> step <i> <note> [accent] [slide]` | Makes step `i` a note, by name (`C1`, `F#1`, `Bb0`) or number. |
| `pattern <device> step <i> rest\|tie` | Makes step `i` a rest or a tie, keeping its note. |
| `pattern <device> accent\|slide <i> on\|off` | Sets a step's accent or slide. |
| `pattern <device> clear \| random [seed] \| shift <steps> \| double \| transpose <semitones>` | Every step a rest; a new line in a minor scale; the steps moved round; twice as long, the same again in the new half; every note moved. |

Each is an undoable action. The pattern is saved with the project and in the Acid Synth's presets.

### De-esser

Turns down the esses of a voice and leaves its vowels as they are. In **Relative** it finds them by how the band between **Low Edge** and **High Edge** stands against what is more than an octave under it, both measured over 10 ms: a vowel's band lies 15 to 45 dB under the rest of it, an "s" stands 20 to 40 dB over, a "sh" or an "f" around 10 over, so the same setting holds for a whisper and a shout, and a clear ess goes down by the **Amount**, whatever its level. **Level** goes by how loud the band is and turns down what is over the **Threshold**, to the Threshold or by the Amount, whichever is less: for a finished mix, where there is always something under the esses, or for cymbals. What hisses for less than 2 ms isn't an ess, so a vowel setting in keeps its start. With the 5 ms of **Lookahead** it starts with, an ess is half way down half way through its first 10 ms; with none, 5 ms later.

In **Split** only the band goes down, by a filter that turns its middle by all of the reduction and leaves what is an octave under it within a quarter of a dB; in **Whole** the whole sound does, as with a fader. Where nothing is turned down the sound passes to the bit, as late as the Lookahead. The editor shows the band over the spectrum before and after, the reduction now (solid) and at most (dashed), and what an ess is told by against where one starts, each with handles to drag.

### Beat Repeat

The **Beat Repeat** catches a piece of what is playing and repeats it in time. Every Interval, counted from the bar, and Offset into it, it lets a piece as long as Grid through as it comes, and then plays that again and again until Length is over. With Chance below 100% it doesn't every time; Variation cuts that share of the pieces shorter or longer than the grid; Accelerate halves the pieces that many times on the way through the Length (below 0 it doubles them), by note values or, with Ramp at Even, evenly. Of each repeat Gate is how much sounds, Reverse how many play backwards, and Decay, Pitch and Cutoff Step how much quieter, higher or lower, and brighter or duller each is than the one before. In Insert the repeats take the sound's place, in Mix they are over it, and with Only Repeats there is nothing beside them.

**Hold** catches at once, from the grid's line just gone (or the one just ahead, pressed up to 30 ms early), and repeats that until it is off, around loops too and for as long as it takes. It is a parameter like the others, so automation and modulators (a drawn cycle, a key's pressure) switch it; one drawn off on the bar gives the bar's first beat back whole.

What falls by chance is drawn from where it is in the song and the Seed, so the song repeats the same pieces each time it is played, looped, started in the middle and rendered, and the editor draws them before they come: above the sound coming in with what is caught of it marked, below what goes out over each repeat, as tall as it is loud and as wide as its gate leaves it, violet where it plays backwards, and dashed what chance leaves out. The dots between drag Offset and Length.

Pieces fall on the song's swing and keep to the beats when the tempo changes. Each fades over to the next before its line (Smooth is how long that takes), so what starts there keeps its attack. A repeat at its own pitch, forwards and unfiltered is sample for sample what was caught, and so is the sound between repeats. It is 128 samples late, 2.7 ms at 48 kHz, which it says so the mix lines up: enough to know of a Hold drawn on a beat before that beat is played. Its presets: Last Beat Stutter, Every Fourth Bar, Drum Roll, Falling Down, Bouncing Ball, Backwards Answer, Glitches, Dub Repeats, Triplet Turn, Rising Buzz and Hold to Roll.

### Utility

The small things almost every track needs, in one place, to automate and modulate like anything else: gain down to silence, pan, width, one side or the mid or side alone, a side turned over, an offset taken off. Its editor shows the stereo picture of what goes out over what comes in (the Meters panel's goniometer) with how alike the sides are in each, a line where the middle and each side alone come out, to drag for the Pan and the Width, and under it how wide it leaves each frequency over the live spectra of the mid and the side. What is turned or switched while it plays gets there in some 10 ms without a tick.

**Mono Below** parts the mid and the side at that frequency with the Band Split's crossover at 24 dB an octave and leaves out the side's low half. The mid goes through the crossover too, its halves added up, so the two are turned in phase alike: a sound on one side comes nearer the middle the lower it is without the sides falling out of step, and mixed to one it is as loud at every frequency as it was, within 0.02 dB. Taking the lows out of the side alone, as many do, turns it against the mid: a tone on the left at the crossover comes out on the right.

### Arpeggiator

Plays the keys held one after another on the song's grid. **Pattern** is the way it goes through them: Up-Down plays the highest and the lowest once on the way round, Up-Down Double twice; Converge goes from the outside in, Diverge from the middle out; Shuffle plays every note once in an order drawn anew each time round, none twice in a row; Chord strikes them all at once. With more **Octaves**, Octave Order says how they follow one another. What is random is drawn from where the arpeggio began in the song, so it is the same each time that place plays, and rendered as live.

A row of up to 32 steps goes along under the pattern, each step a note, a tie (holding the note before on) or a rest, with a velocity (percent of the key's, up to 200), a ratchet (struck up to 8 times within the step) and a transposition of up to two octaves either way. A rest leaves none of the pattern's notes out: the next step plays the one it would have. **Restart** says where the pattern and the row begin: with the first key pressed when none was held (on the nearest sixteenth, or finer step: a key up to a quarter of that late, at most a tenth of a beat, plays at once and is on the grid from there), at every bar line, or never, so they are where they would be had they played since the song's start. Wherever playback starts it is where it would have been. While the song is stopped it starts with the key. **Hold** plays on once the keys are let go of, until the next ones are pressed. Keys let go of end what they sound, a clip's notes and held ones alike.

The editor shows what it plays over the steps, for the keys held or, with none, a C major chord, the step it is on lit. Dragging across the Velocity, Ratchet and Transpose lanes draws them, and a double click on a bar puts it back.

| Command | Behavior / payload |
| --- | --- |
| `pattern <device> [list]` | The length, then each playing step: index (from 0), `note`/`tie`/`rest`, semitones, `velocity=` and `ratchet=`. |
| `pattern <device> step <i> note\|rest\|tie` | What step `i` plays; the rest of it is kept. |
| `pattern <device> velocity <i> <1-200>` | How hard, in percent of its key. |
| `pattern <device> ratchet <i> <1-8>` | How often it strikes within its step. |
| `pattern <device> semitones <i> <-24..24>` | How far from its key it plays. |
| `pattern <device> length <1-32> \| shift <steps> \| double` | As the Acid Synth's. |
| `pattern <device> clear \| random [seed]` | Every step the same again; new steps with rests, ties, ratchets and jumps. |

### Chord

A note effect: each note plays a chord, all of it at once, ending when the note does. The chord is one with a name (Octave, Fifth, Octave & Fifth, Major, Minor, Diminished, Augmented, Sus 2, Sus 4, Major 6, Minor 6, Major 7, Minor 7, Dominant 7, Half-Diminished, Diminished 7, Minor Major 7, Major 7 Sharp 5, 7 Sus 4, Add 9, Minor Add 9, 6/9, Major 9, Minor 9, Dominant 9, 7 Flat 9, 7 Sharp 9, Minor 11, Dominant 13, Major 13, Stacked Fourths, Stacked Fifths) or, at Custom, up to six notes of your own, each so far from the key.

**Scale**: with the song's scale, or one of the device's own, every note of the chord is one of the scale's: in a scale of seven notes each goes to the degree it stands for, so Major plays the triad that fits each key (C, Dm, Em, F, G, Am, Bdim in C major) and Major 7 the seventh; in other scales each goes to the nearest note there is. A key outside the scale plays the chord of the nearest key in it. With Scale at Song and a song without a scale, or at Chromatic, every key plays the chord as it is named. The scale is the one where the note is played, so a chord follows the song's changes of scale.

**Laying it out**: Inversion turns the chord over (its lowest note up an octave each time, below 0 its highest down), then Voicing spreads it: Open lifts every other note an octave, a Drop takes the second, third or second and fourth note from the top down one. Voice Leading turns each chord over so that its notes move little from those of the one before, drawn back to round where the first lay: a progression sounds the same each time round it, and in fifths round C major a triad's notes move 1.6 semitones a chord rather than 5.9. A key more than an octave off is a new place to stay. Wherever playback starts, the chords are those of playing up to there. Bass plays the root again under it, and stays on the root however the rest is turned.

A note already sounding from another key's chord is struck again and held until the last key that has it is let go. A pitch bend, pressure or slide of one key (MPE) goes to every note of its chord, in the built-in instruments and in plugins. Its editor shows the chord on a keyboard with the notes as they sound; a key held there with the mouse plays through the track's devices.

### Humanize

Players don't stray from the beat at random. They wander: early for a while, late for a while, as much over eight bars as over a beat (1/f noise), and people prefer music shaken that way to music with every note off by itself ([Hennig et al., 2011](https://doi.org/10.1371/journal.pone.0026457)). The Humanize's **Drift** is how much of the timing and the velocity wanders like that; the rest is each note's own. A third of the notes come more than a third of the **Timing** off, none more than all of it. A chord moves as one, its notes within a quarter of that of one another, and a note's end moves with where the next would start, so a line without gaps gets no overlaps for a mono synth to slide over (a **Length** that makes notes longer does make some).

A clip's notes are known beforehand, so they come early as well as late, also through other note effects before the Humanize (a Key Filter, Transpose or Quantize). A key played live can't come before it is played: where it would have been early it plays at once, and the notes of an Arpeggiator before the Humanize are the same. What is still to come when a loop goes round stays in its pass, and a loop's first note never comes before the loop does.

All of it is drawn from where a note is in the song and the **Seed**, so it is the same each time it plays, in a render, and for everyone in a shared project; tracks with the same Seed wander together, as a band does, and another Seed is another player. With **Loop Passes** on Each Anew every pass of the song's loop is drawn otherwise, the first as the song. Notes recorded are written as they were played, before the Humanize. Its editor shows how the notes of the bars the song is in spread in time and velocity, the line they wander along, and which are left out, and on a keyboard the keys down and what they sound; a key held there with the mouse plays through the track's devices. Its presets: Tight Drummer, Laid Back, Pushing Ahead, Loose Fingers, Ghosts Come and Go, Thinned Out, Octave Sparks and Wandering Melody.

### Phaser

The sound added to a copy of itself that went through a chain of allpass stages, which leave its level alone and turn its phase: where the chain has turned it over the two cancel, a notch for every two stages, and the **Wave** sweeps them up and down about the **Centre**. Its notches are where an analog chain of as many stages has them, within a few cents at 44.1, 48 and 96 kHz: it is worked out as the resonators the whole chain comes to, one tuned to each notch, rather than stage by stage. **Feedback** sends what comes out through again with no delay in between, both ways up to 95%, and can't run away; the sound stays about as loud, its peaks standing out over the rest. It is not late, and turned all the way down it passes the sound bit for bit.

**Clean** sweeps evenly in pitch and adds nothing. **Pedal** is swept as transistors are, evenly in Hz, so it lingers high and dips, and its stages lean with the sound going through them, which adds a second harmonic (about 1% at −10 dBFS). **Lamp** goes as a Uni-Vibe's lamp and photocells do: up faster than down, staying low before it swells, its stages far apart (with four, the two notches are 5.7 octaves from each other), and it bites more (about 2.5%). Its editor shows what it does to each frequency on each side as it moves, drawn as it is played. Its presets: Four-Stage Pedal, Lamp Throb, Lamp Vibrato, Funk Keys, Slow Jet, Wide Pad, Two-Bar Sweep, Eighth Steps, Rising, Hairlines, Vowels and A Little Drift.

### Frequency Shifter

It moves every partial of a sound by the same number of Hz, where a pitch shifter multiplies them all by the same number: what was in tune with itself no longer is. It works as Harald Bode's did: a quarter of a cycle is made between two copies of the sound, by two chains of nine allpasses each, and each copy is multiplied by a carrier's own quarter, so the two add up to one sideband and cancel in the other. **Other Sideband** brings that one back; at 100% both are alike, which is a ring modulator with a sine, and **Ring** is one with other carriers too. The other sideband is at least 70 dB under the one asked for from 20 Hz to 18 kHz.

- Moved by less than a Hz and mixed with the sound itself (as it starts), notches climb through the sound without end, or sink with the Shift below zero: a barber pole. A little Feedback with a Delay of a few ms makes them more and deeper; a Spread moves the sides apart.
- With **Feedback** what comes out goes in again after the Delay and is moved once more: with a longer one, or in time with Delay Sync, echoes that climb or sink in spirals. What goes round is turned down by as much as the carrier may turn it up, so at 100% it holds and doesn't run away.
- A **Shift** past zero brings a partial back up from it, as Bode's does, and one past the highest the output holds is filtered away.
- **Key Track** moves the Shift by the interval between the track's latest note and C3, so in Ring a synth's notes keep their bell-like ratios.

It runs at twice the output's rate at most, as the Oversampling setting lets it, and is 24 samples late, which the latency compensation makes up for. When playback starts, the carriers start where they would have got to since the song's start, so a render is what is heard. Its editor draws how far each side is moved over two turns of the LFO, where a tone's partials go, and the spectrum before and after.

### Harmonizer

Up to four voices added to a sung or played line, each moved by **Steps** of a scale or by **Semitones**. By steps a third is the scale's over every note: over C major it is four semitones on C and three on D. The scale is the song's where the song is, or one picked in the device; where there is none a step is a major scale's on the note sung, so two are a major third all through. A voice goes where the line goes, vibrato, scoops and intonation with it, and changes its interval over the **Glide** once the line is on another note. A vibrato of up to a semitone either way doesn't change it, nor does a breath, a consonant or a scoop; a step to a note further off than that does as it gets there, one of a semitone 45 ms after.

Each voice keeps the singer's throat as its pitch moves, or has a larger or smaller one by its **Formant**. **Timing** has it come later than its **Delay** by up to that much and **Drift** has it off its pitch by up to that much, both wandering with where the song is, so it comes out the same each time and in a render. What has no pitch (breath, consonants) is the line's own in every voice, which would come out as many times as loud; it is turned down to what so many singers' would be together, and by the **Breath** further. The dry sound is held back to line up with the voices, and with the voices down it passes bit for bit.

In **Chords** it moves everything it hears alike, partial by partial, for keys, guitars and pads: a chord is on no one note, so a step is as far all through. Its editor shows the pitch sung and each voice's scrolling by over the notes of the scale, and until something is sung what the voices would do up the scale. It follows what is sung, not notes played into it. Its presets: Third Above, Triad, High Stack, Four-Part, Choir Behind, Sung Twice More, Octaves, Giant Below, Cascade, Twin Lead and Wider Chords.

### Reverb

A hall, or in **Convolution** a recorded space played for every sound that goes in: its impulse response, loaded or dropped on the editor, is its one sample, resampled to the output's rate and scaled so a sound comes out about as loud as it went in. The built-in presets whose names start `IR ·` bring an impulse response of their own (a wooden room, a concert hall, a stone church, a steel plate), made for mms: for the rooms, early reflections off the walls of a room of that size, then a tail of noise decaying in each octave over its own time, the highs sooner; for the plate, the 20,000 or so notes a steel plate of 2 by 1 m rings on, of three such at once, their waves running faster the higher they are, so the lows come in behind the highs. They are made by [cargo xtask irgen](xtask/src/irgen.rs), which makes them again in `target/irgen`, the same to the sample; its source says how to put new ones into the presets.

The hall is a feedback delay network: sixteen delay lines, eight a side, whose ends are mixed and go back into all of them, so its echoes are dense within a twelfth of a second and hardly any note of its own stands out. It rings for its **Decay** in a room of any **Size**, the highs less the more **Damping** there is, and early reflections come before it. Everything glides where it is turned while it sounds; what rings while the Size grows falls in pitch, as in a room that grew. At a **Mix** of 100% it is about as loud as what goes in.

| Command | Behavior / payload |
| --- | --- |
| `impulse <device> <path>` | Gives a Reverb or an Amp an impulse response (an audio file) and has it play that: the Reverb in Convolution, the Amp as its cabinet. An undoable action. |

### Freeze

Holds a moment of the sound and lets it hang there for as long as it is on. **Spectral** takes the moment's spectrum from eighth-second frames about it, tells its partials apart and lets each go on turning as fast as it did when it was caught, so a chord hangs as it was: held for two minutes each of its notes is within a cent and 0.7 dB of where it began. What of the sound is noise is found by how much the bins about each peak disagree on its pitch, and is laid down as noise, where held as tones it would ring like metal. **Grain** plays a cloud of short pieces of the last seconds, with the grain engine the Polysynth's Granular oscillator has. Drift has each partial or grain wander a little by itself, slowly, so what hangs is alive.

The moment is caught **Once**, when Freeze goes on (in silence, as the next sound starts), or again **On Hits** or **In Time** with the song's note values and swing, each fading over to the next at equal power and evened out, so a steady tone caught again and again stays level. Catch says how long after that the moment is; below 0 it is from before, so In Time it can be there on the line itself. It adds no latency: a spectrum is heard 74 ms after its moment, and as much longer as half its Span, as half of its frame lies past it, and the editor's Moment picture shows when.

It goes by where in the song it is, so what is random falls the same at the same place each time it is played, looped, started in the middle or rendered. Its editor shows the spectrum of what is held over what comes in, with the cuts and the tilt to drag, or the grains over the seconds they are taken from, with the Position and the Spray. Its presets: Hang the Chord, Endless Pad, New Chord Every Bar, Steps in Sixteenths, After Each Hit, Organ Underneath, Grain Cloud, Octave Shimmer, Backwards Haze and Stuck Record.

### Modulators that follow a sound

A modulator (the column at a device's end, **+ Mod**) moves any parameters of its track by a cycle drawn over the song's time, by a note's expression, or, with its source set to **Audio**, by how loud a sound is. That goes for audio, note and video devices and the track's volume, pan and sends: a filter opens with a voice, a picture jumps with the kick.

The sound is the track's own or any [source there is](#taking-sound-from-another-track): another track, a group or a return before its fader (muted or not) or after it, or what comes out of any one device, a Drum Machine's pad, a band, a layer or a device in the chain on one of those, on its own track as well. So a bus is moved by its own kick alone. Its own is what reaches the device, for an audio effect; for an instrument, a note effect or a video effect, all that the track's devices make, before the fader. When what it follows is removed it is back to its own. With none picked on a Visualizer it follows the sound that draws. **Level** has the modulator stand as far as the sound is loud: nothing at the **Threshold**, all the way a **Range** above it. **Hits** has each hit in the sound (a rise over what sounds on, as the Ducker finds them) send it there and let it go, so a drone under a drum doesn't hold it up. It listens to a band, **All**, **Low** (under 150 Hz: a kick, a bass), **Mid** (250 to 2500 Hz) or **High** (over 5 kHz: hats), or between a **Low Cut** and a **High Cut** of your own, 24 dB an octave steep; **Gain** is what the sound is turned up by first. It rises over the **Attack**, stays for the **Hold**, comes back over the **Release**, and **Smooth** rounds all of that off. As with every modulator, each parameter mapped has an amount of its own, up or down. The card shows the last three seconds: how loud the band was, the threshold and the range over it (drag their dots), and the way the modulator went.

| Command | Behavior / payload |
| --- | --- |
| `modulator <device> <i> source audio` | Has modulator `i` (from 0) of the device follow a sound. |
| `modulator <device> <i> sound none \| from <source>` | Which: its own track's, or any source (`audio-sources` lists them). |
| `modulator <device> <i> band all \| low \| mid \| high` | Sets both cuts to a band's. |
| `modulator <device> <i> set <setting> <value>` | Sets `low cut`, `high cut` (Hz), `follow` (0 level, 1 hits), `gain`, `threshold`, `range` (dB), `attack`, `hold`, `release` or `smooth` (ms), in those units. |
| `modulators <device>` | Lists them; an Audio one with what it hears, its settings and where it is now, 0 to 1. |

**In time.** Audio modulators and Visualizers listen on the audio thread, in the same pass that makes the sound (`src/audio/ears.rs`). There a modulator moves the parameters of sounding devices directly, from one block of 64 samples to the next, a sound from elsewhere held back as a sidechain is where something makes either track late; one from further along its own track moves it from the next block on. What the picture needs is sent out of there, each value and each stretch of sound with the output frame it is heard at: when it was played, and as much later as it still takes through the rest of the mix. The preview looks at the frame coming out of the speakers, the one the playhead is at, so the picture moves with what is heard however late the mix or the sound card is.

**Exported.** An export renders its sound first. Meanwhile it writes everything its Audio modulators and Visualizers heard, by the same output frames, to a file beside the sound (`src/audio/heard.rs`), and then reads that back as it draws picture after picture, each at the frame its moment has in the sound. So an exported picture is the one the preview shows at that moment, whatever the frame rate, and the same every time. A clip exported on its own keeps the tracks its picture follows beside it, unheard.

**Standing still.** Where the song is stopped, or while the playhead is dragged, the picture and the cards show what playing up to there would have: the last three seconds before the playhead are rendered in the background, as an export renders them, of only the tracks that are followed or drawn (`src/audio/standing.rs`). Plugins take no part in that: a plugin instrument's track counts as silent there, though not while it plays, and a plugin effect as passing its sound on. A note played over the stopped song moves everything as it is heard, and once it has died away the picture goes back to where the song stands. An OFX plugin's parameter follows as the others do, as late in the live preview as the plugin takes for a picture.

### Visualizer

Draws a sound over its track's picture, in its place (**Picture** on Hide) or, on a track that has none, as a picture of its own for as long as the song lasts: a **Waveform**, its line starting where the sound comes up through zero so a steady tone stands still; a **Spectrum** of bars from Low to High, evenly spaced to the ear and tilted 4.5 dB an octave as the EQ's is; the same bars round a **Circle**; or a **Pulse**, a disc as big as the sound is loud. The sound is its own track's to start with, and can be any [source there is](#taking-sound-from-another-track), so a pad of a Drum Machine can have a Visualizer to itself. **Smooth** lets what was loud fall slower (over up to two seconds), and takes the finest out of a waveform. It goes from its first colour where the sound is quiet to its second where it is loud. **Mirror** draws it both ways from the middle, and a circle up both sides from its foot. In its editor, drag the dot to move it and the ring to size it.

It is an effect like the others: what follows it in the chain (a Transform, a Blur) works on what it drew, and its parameters automate and modulate, a disc's size by the kick, say. What it draws depends on nothing but the sound up to that moment, so the preview and an export draw the same.

### Strum

A note effect: the notes of a chord one after the other, as a hand goes over strings. Up goes from the lowest note to the highest (what a guitarist calls a downstroke), Down the other way. **Alternate** goes by where the chord is in its bar, as a hand that keeps time does whether it strikes or not: up on the bar's first **Turns Every** and every second one after it, down between them, so a chord goes the same way wherever playback starts, in a loop and in a render. With the song stopped there is no bar to go by and it takes turns chord by chord. Random plays the notes in no order, but in the same one each time.

**What is a chord**: notes that start **Within** so long of the first. A clip's are known before they play, so its strums start on the beat, or with Last Note On the Beat end on it, to the sample; where playback or a loop starts right on such a chord there is no time before it, and it is strummed from there. Keys come one at a time: the first waits as long as Within for the others, and then the strum goes over all of them in order, whichever came first. That makes every key that much later; turn Within down where that is too long, all the way after a Chord device played with one finger, whose notes come at once. A note alone is never changed, only as late.

**How they end**: Together, where they were let go or written to end, or In Turn, each as much later as it came. A chord shorter than its strum is still heard to its last note, which sounds for half as long as the chord was held at least.

**Strings** lays the chord over the six strings of a guitar, as a guitarist would hold it: all its notes there, its lowest note the bass, no string between two left out where it can be helped, within four frets and with four fingers. At Position 0 it takes open strings too, so C, G, D, Am and E are the shapes everyone learns first; further up the neck they are barre chords. A string left out takes the hand as long to pass as one that sounds. Each string ends with the key whose note it is.

It works after the note effects that pass on what they know (Chord, Humanize, Transpose, Key Filter, Quantize), as they do then before their notes fall; after an Arpeggiator, a step of several notes is a chord. Its editor draws the strings over time, each ringing from where the hand gets to it, for the chord last played. Its presets: Campfire, Up the Neck, Loosened, Into the Beat, Harp Roll, Falling Leaves, Sixteenth Chops, Nashville Shimmer and Raindrops.

### Glow

What is bright in a picture shines out over what is around it. The Glow takes the light of what is over its **Threshold** (each pixel on its own, so a small lamp glows as evenly as a large one wherever it falls on the pixels), spreads it as far as the **Radius** and lays it back over the picture. It works in light rather than in the picture's own values, as a lens does: colours stay clean where they fade, and dark parts are lifted more than bright ones. The spread is a pyramid of ever smaller pictures, so a wide glow takes hardly longer than a narrow one (about 1 ms of the GPU for 1080 lines on an M5), has no steps in it, and doesn't flicker as things move.

It reaches over the see-through parts of its picture: round a person keyed with the Chroma Key before it, or round the lines of an animation clip, over whatever is on the tracks behind. It ends where its picture's frame does; to have a picture that is made smaller glow over the whole canvas, put the Glow after the Transform. For a glow all round a keyed person whatever is bright in them, turn the Threshold down to 0 and Blend to Behind, as the Aura preset does.

### Velocity

How hard notes play, before the instrument gets them. A note at In Low goes out at Out Low, one at In High at Out High, and those between them along a curve: **Drive** makes all of them harder (above 0) or softer, **Compand** takes them apart, soft ones softer and hard ones harder, or below 0 together to the middle. At 50% the curve starts out four times as steep as a straight line, at 100% sixteen times; its ends stay where they are, harder in is always harder out, and a Drive takes back exactly what the same one below 0 did. Out Low over Out High turns it round: a soft touch plays loud.

Notes outside the input range go out at its ends (**Clamp**) or aren't played (**Drop**), each by the nearest of the 127 steps: two tracks with the same notes, one taking 1 to 89 and the other 90 to 127, share every note out between them. **Fixed** plays all of them at one velocity, the input range still saying which.

**Key Tilt** then makes keys over the Key Center harder and those under it softer by as many steps an octave (or, below 0, the other way), and **Random** moves each note by up to so many steps either way, evenly; what would go past the output range turns back at it, so nothing leaves the range and nothing piles up at its ends. What a note draws comes from where it is in the song, its pitch and its velocity: it plays the same each time round, and in an export. Notes keep their MPE channels, and a key let go ends what it played however the parameters have moved.

Its editor shows the curve with the notes that lately played as dots on it, fading over the four beats after they end, a cross where one was dropped, and the same notes across the keys, each from how hard it came in to how hard it went out. The ends of the curve are dragged to set both ranges, the rings on it to bend it, and across the keys the centre and the tilt. The keyboard under it says how hard each key down plays, and the mouse plays it through the track (at 100).

Its presets: All the Same, Even Out, Firm Lows, Hard Hits Only, Heavier Touch, Lighter Touch, Never the Same, Soft Notes Only, Upside Down and Wide Dynamics.

### Presets

| Command | Behavior / payload |
| --- | --- |
| `preset <device> [list]` | Lists a built-in device's presets, built-in ones and yours (with their files). Plugins keep their own presets and are refused. |
| `preset <device> load <name>` | Sets every parameter from the preset (case-insensitive name); parameters it doesn't name go back to their defaults. An undoable action. Reports names and choices the device doesn't have, and samples it names that aren't there. |
| `preset <device> next \| previous` | Loads the preset after or before the one the device is on, round the list's ends, and returns its name. An undoable action. |
| `preset <device> save <name>` | Saves how the device is set as one of yours, replacing one of the same name, in one file with the samples it plays. Returns the file. |
| `preset <device> delete <name>` | Deletes one of yours. Built-in presets can't be deleted. |

Your presets are `.mmsd` files in `presets/devices/audio/<device>/` (instruments, note and audio effects) or `presets/devices/video/<device>/` in the config folder, where `<device>` is the device's name in lower case with dashes (`drum-synth`). One with a built-in preset's name replaces it. Like a project's `.mmsp`, each is a zip: `preset.xml`, and under `media/` the samples the device plays, so the one file can be moved or shared. `preset.xml` gives the device's parameters by name, in their own units, a choice by its label:

```xml
<mmsd version="1">
  <preset name="Snare" device="Drum Synth" description="A tuned body under a crack of noise.">
    <param name="Pitch" value="190"/>
    <param name="Noise Filter" value="High-pass"/>
  </preset>
</mmsd>
```

Its `description` shows when it is pointed at in a Presets menu. What else a device keeps is in there with the parameters: its samples by slot (`<sample>`: a Polysynth's by oscillator, a Kick Synth's click, a Drum Machine's by pad, a Sampler's by zone and then the loop), the shape it draws over a cycle (`<cycle>`: the Time device's map, the Polysynth's partials), its line (`<pattern>`: the Acid Synth's), its pads, each with its whole sound, and their patterns (`<kit>`: the Drum Machine's), its zones and the loop it slices (`<sampler>`: the Sampler's) and the scale it is tuned to (`<tuning>`: the Polysynth's). A preset without one of these sets the device back to what it starts with. `<expressions>` is what each note's MPE expressions move of the device's own parameters, each by how far at full, a share of the parameter's range (`<target source="pressure" param="Breath" amount="0.25"/>`): loading the preset maps them so, keeping what the device's expression modulators map on other devices; one without `<expressions>` leaves them as they are. Each `<follower>` is an Audio modulator moving the device's own parameters: how it follows, and what it moves by how much (`<follower><follow><param name="High Cut" value="150"/></follow><target param="Scale" amount="0.04"/></follower>`). Which sound that is belongs to the project, so loading a preset has its modulators hear what those they take the place of did, else their own track's or, on a Visualizer, what it draws; the Audio modulators of a device are as much its preset as its parameters, and one without any takes them away. The String Synth's and Wind Synth's presets map them as each instrument is played (a bowed string's pressure presses the bow and its timbre moves it along the string, a plucked or struck one's brightens it and moves where it is played or hardens the hammer, a wind's blows harder and swells its vibrato, its timbre brightening it), and a new one maps them as its first instrument is.

Loading a preset writes the samples in it out to the media store, as opening a project does. A sample that wasn't there when the preset was saved is looked for where it was, and loading the preset says which are missing. A Kick Synth preset taken as a Drum Machine pad's sound brings its click as the pad's sample. The built-in presets are the `.mmsd` files under the source's `presets/`, built into the program; to make or change one, save it in the app and copy its file there.

The editor windows and device cards have a Presets menu for the same. A note effect's editor, where it has no picture of its own, shows under its parameters the notes that went into it (outlined) and came out of it (filled) over the last eight beats, moving on as they play.

Sources: [device catalog and normalization](src/model/device.rs), [insertion and removal](src/model/mod.rs), [audio DSP](src/audio/dsp.rs), [video preview](src/ui/preview.rs), [audio snapshot/automation](src/audio/snapshot.rs).

## How a clip builds what it plays

A clip plays its own timeline, its **content**, from its offset, and may loop a region of it. Every kind of clip is made of the same things:

- **Slices** cut the content into pieces. Each plays a stretch of the clip's **material**, forwards or backwards, with fades or crossfades. Where no slice is, the clip is silent. An unsliced clip is one slice playing all of its material as it is.
- **Material** is what slices play: a MIDI clip's notes, a drawing's frames, a stretch of an audio or video file. A clip keeps its material on one timeline, and each slice points at a stretch of it.
- Placing a slice over others cuts them back or splits them, as clips do on a track. **Duplicate** makes a slice sharing the original's material: editing a note heard through either changes both. **Copy and paste** sliced into the clip they came from makes linked slices too, playing the same material; pasted into another clip, which can't share it, they get a copy of their own. For a file the copy is the same stretch of the file, so a file's slices paste only into a clip of that file. **Unlink** gives a slice (or every one picked) a copy of its own; **Link** makes the picked slices play what the right-clicked one plays, sharing its material from then on. A note drawn where no slice is, or a frame painted there, gets a new slice filling the gap, with material of its own. **Join** (Cmd+J) makes the picked slices one slice: slices that play on from each other (each the next stretch of the same material, the same way) as they are; a MIDI clip's others as what they play, set down as material of its own; a file's or a drawing's only when they play on from each other.

In the strip of slices, a slice dragged moves (within the clip's content); Shift-dragged it plays another part of its material where it is (by whole steps of the grid; with Option as well, freely); the dots along its top drag fades and the diamonds along its bottom, where two meet, crossfades, their ends landing on the grid unless Option is held. Dragging the edge where two slices meet moves it, on over the next slices when dragged past the other's end, one getting longer as the other gets shorter. A slice's free edge can be dragged over the slices beside it, which give way as they would under a moved slice, and come back if it is dragged back before letting go. Dragged past where the material starts or ends, a slice plays what lies there: more of the file where the clip leaves it out, or silence.

In the note editor the slice tool cuts notes: a click cuts the note under it, and a line dragged across notes cuts each where it crosses it. Shift-click cuts the clip into slices instead.

A MIDI clip builds what it plays in this order: **takes → comp → slices → layers → loop**.

- **Takes** are the raw material. The drawn notes are take 0, and each loop-recording pass adds a take.
- The **comp** picks which take plays over each range of the content. Where it picks none, the drawn notes play. Nothing is copied: picking a range only chooses, and a note held across a range another take has sounds again after it. A note lengthened in the editor past where its take plays takes its take along: the comp picks that take as far as the note now reaches, so it is heard as drawn.
- **Slices** arrange the comped notes. A note drawn or edited in the editor goes into the take the comp plays where it starts, through the slice it is heard in, so every slice playing that part has it; lengthened past the end of that slice, it is heard to the slice's end. Its MPE curves are the note's too: drawn over a note a slice plays only part of (neither its start nor its end, say) or plays backwards, they go into just that stretch of the note, the rest of its curve staying as it was; linked slices share them as they share the notes. A note drawn where no slice is gets a new slice filling the gap, with material of its own.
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
- Join Range (Cmd+J) makes what is heard in the range one new clip of exactly that time on each track, in place, also within one clip; what lies before and after stays clips of their own. Clips that play different files, or time one differently, can't be one, and a range where a file's clip is silent isn't joined.
- Reverse (Shift+R) within one pass of one clip turns that part of the clip around. Over several passes or clips it joins them first and plays the new clip backwards as a whole; clips that can't be one turn around each, the last first.
- Pasting and duplicating put each part into the clip that is there. One reaching past the end of a loop makes the loop longer, and the range is then selected where it is heard. A clip that ends before the copy does gets longer over the free time after it, up to the next clip, which has the rest.
- Where no clip is, and where what is pasted plays another file than the clip there, it becomes clips of its own.

A clip open on its own takes only what can play in it. Join Range makes a new clip of the range there too, which is then open.

`clip-range <clip> copy <start> <end> | cut <start> <end> [sliced] | paste <at> [sliced] | duplicate <start> <end> [sliced]` does the same over the socket, in content beats. Copying and pasting clips, time and slices use mms's own clipboard and leave the system's as it was: Cmd+V pastes whatever the system clipboard holds.

While notes are picked, Delete (or Backspace) and Cmd+D are theirs: they delete or duplicate only the picked notes, and the range stays as it was.

Notes' expression curves (MPE: pitch slide, pressure, timbre) are drawn over them in the editor. They are edited only in **MPE** mode: the MPE button in the editor's header, or E in the editor (Escape leaves it). There, clicks on a note add, move and shape the shown curve's points while the notes hold still. Outside it the curves only show, and clicks select, move and resize the notes.

| Command | Behavior / payload |
| --- | --- |
| `notes <clip>` | The drawn notes (take 0), by ID, with their expression curves. |
| `note-curve pitch\|pressure\|timbre \| show-expression on\|off \| expression-edit on\|off` | Which expression curve (MPE) is drawn over the notes, whether any is, and whether clicks on the notes edit it. |
| `played <clip>` | What the clip plays, in song beats: its comp through its slices and layers, repeated by its loop. |
| `note-layer <clip> [list]` | The clip's layers in the order they apply: index, kind, range in content beats, grid, on/off and settings. |
| `note-layer <clip> add <kind> <start> <end> [grid] \| move <i> <start> <end> \| toggle\|remove <i> \| order <i> <to> \| set <i> <setting> <value>` | Adds, moves (content beats), switches, removes, reorders or sets a layer. |
| `note-layer <clip> apply <i> [start end]` | Writes layer `i` (and the layers above it that it builds on) into the clip, inside the range when given (content beats) or the selected time range. |
| `clip-slice <clip> [list] \| cut <beat> \| remove\|reverse <slice> \| move <slice> <start> \| trim <slice> start\|end <beat> \| meet <left> <right> <beat> \| slip <slice> <source> \| crossfade <left> <right> <length> \| fade <slice> in\|out <length> \| reverse-range <start> <end> \| clear` | The clip's slices: listed with where each plays from (`source`); cut, moved, trimmed (over the slices there, which give way; `meet` moves where two meet, changing both), re-pointed, reversed, faded or taken away. |
| `clip-slice <clip> duplicate <slice> <start> \| join <slice>... \| unlink <slice>... \| link <to> <slice>...` | A linked copy sharing the slice's material; the slices joined into one (see Join); the slices given a copy of their own each; or the slices made to play what `to` plays, sharing its material. |
| `clip-slice <clip> copy <slice>... \| paste <start>` | Copies slices with their material; pastes them linked into the clip they came from, else with material of their own. |

## MIDI input, recording, and takes

| Command | Behavior / payload |
| --- | --- |
| `midi-inputs` | Lists MIDI port names, enabled/connected flags and any input error; finishes with activity count and selected target **track ID** (or `-`). |
| `midi-input <name> on\|off` | Enables/disables the first port whose name contains the supplied case-sensitive substring. Returns the matched full name. Only `off` disables; omitted/other values enable. |
| `midi-send on <pitch> [velocity]` | Queues a live note-on for the selected track. Velocity is divided by 127; omitted or unparsable velocity defaults to 100. Use pitches 0–127 and velocities 1–127. |
| `midi-send off <pitch>` | Queues a live note-off (zero velocity). |
| `midi-send cc <controller> <value>` | Queues a MIDI control change. Use 0–127 for both values. |
| `midi-send bend <value>` | Queues pitch bend. Use 0–16383; center is 8192. |
| `record [on\|off]` | Requests recording on/off; with no argument or any other word, toggles. Notes go into the selected track (a MIDI clip created or reused), and every armed track with an input records it into an audio clip (see [Audio recording](#audio-recording)). Starts playback if needed, with the configured count-in. |
| `takes <clip>` | A MIDI clip: active-note/take counts, each take's ID and `pitch@start+length` notes, comp ranges, and active notes. An audio clip: its file, each take's ID, `shift` (seconds) and file, and the comp ranges. |
| `comp <clip> <take> <start> <end>` | Picks a take (0 for the drawn notes, or an audio clip's own file) to play over a range of the content, in content beats. Nothing is copied: the takes stay whole and the comp only chooses. A reversed/empty range is a no-op after validating the clip and take. |

Live MIDI commands do not insert an arranged note at a specified beat. To capture their timing, enable recording; otherwise they only play live. `midi-send` has no channel or scheduled timestamp argument. MIDI messages sent to plugins use channel 1. These commands do not send to an external MIDI output port.

The handlers parse pitch/controller/value as unsigned 8-bit numbers and bend as an unsigned 16-bit number; they do not uniformly enforce MIDI's smaller ranges. Stay within the ranges above. A failed live-event enqueue returns `error audio engine not running`; that message can also result from a full event queue or unavailable sender, not just a stopped engine.

`record` replies before recording synchronization. Check `state` and `status` to confirm it started; with neither a selected track nor an armed track with an input (and no Clip Launcher slots) the UI status says `Select a track (not a group or a return) or arm one with an input to record into`. `record off` finishes recording but does not itself pause playback. Pausing/stopping also finishes an active recording.

With looping and comping enabled, recording uses a MIDI clip matching the loop range and adds a take per lap that notes were played in; the drawn notes stay as take 0. The comp picks each new take only where it was recorded, a later lap over an earlier one: the first lap from where recording began, the last up to where it stopped, a whole lap over the whole clip, and wherever its notes are (one quantized to before the start, say). Elsewhere the comp stays as it was, so punching in over part of a comped clip replaces only that part. A single take recorded into an empty clip simply becomes its notes. With comping disabled, recorded notes are overdubbed. Without looping, it reuses a MIDI clip containing the playhead or creates one and grows it by bars. Input quantization, when enabled with a non-Off snap grid, snaps newly recorded note starts on finishing. It does not quantize arbitrary existing MIDI clips. MIDI recording captures note events (with MPE expression), not CC/bend automation; a track's audio input is recorded as below.

Sources: [MIDI routing and messages](src/midi_input.rs), [live events](src/audio/mod.rs), [recording synchronization](src/app.rs), [recorder](src/recorder.rs), [comping](src/model/clip.rs).

## Audio recording

Each track (not a group or a return) has an **Input** and **Monitoring**, chosen in its header in the arranger (tall enough to show the row under its name) and at the top of its strip in the mixer. Both are project state: undoable, saved, and shared in a session. In a session each computer plays and records its own input device.

| Command | Behavior |
| --- | --- |
| `audio-inputs` | The input device (`device=`, `channels=`, `open=` whether a track takes from it now), any error, whether System Audio can be had (`system=open\|available\|unavailable (why)`), a `silent`/`system-silent` line while what is open has brought only digital silence, and the `choices` a track's input can be here. |
| `track-input <track> [none\|<n>\|<n>+<n+1>\|system\|from <source>]` | The track's input: none, one channel of the input device counted from 1 (mono, heard in the middle), two neighbouring channels (stereo, the first on the left), `system`, or [another track's sound](#taking-sound-from-another-track). Without a value, prints it. A channel the device lacks is kept (it came from another computer) and is silent. |
| `track-monitor <track> [auto\|in\|off]` | When the input is heard through the track: `auto` (the default) while the track is armed, unless the song plays without recording (then what the track recorded plays instead); `in` always; `off` never. |
| `track-arm <track> [on\|off]` | Arms the track to record; toggles without a value. |
| `settings-set audio-input <name\|auto>` | The input device, by its name as Settings → Audio lists it; `auto` takes the output device's own inputs when it has them (an audio interface), else the system's default input. Kept in `config.toml`. |

**How input reaches the engine.** The input device is opened only while some track takes from it (so the microphone isn't asked for otherwise), at the output's sample rate where it offers it, with up to 32 channels. Its callback writes into a lock-free ring; the audio thread reads it each 64-frame slice, resampling from the input's rate and, only when the ring's fill strays past the swing of the device's own buffers (two devices on clocks that drift apart), slightly faster or slower — an input and output on one clock are read sample for sample. Running dry it reads silence until the ring has filled again; finding it far too full (the audio thread was held up) it skips ahead. Monitored input joins the track's audio before its devices, so it goes through the track's effects (an instrument on the track adds to it), fader, pan and meter, the same path as its clips.

**Latency.** Each recorded frame is placed where the song was *heard* when it came in: the frame sounding at the speakers then (the output buffer's start minus the output delay the driver reports, as Settings → Audio shows it), less how long ago the input frame was captured (what waits in the ring, plus the time since the input callback, plus the capture delay the input driver reports), less the mix's plugin latency. Playing along to what you hear lands on the beat you heard it on. Drivers that report no delay add none; there is no manual offset. Recording ends where the song was heard when Record was pressed again; what was played before that and is still on its way is recorded too. What a track takes of another is recorded where it was heard in the song, to the sample, before the devices of the track that records it: played back from where it was recorded, it lies exactly on what it was taken from.

**What a recording makes.** Every armed track with an input records at once into a 32-bit float WAV of its own (mono for one channel, stereo otherwise) under `recordings/` in the media store, at the output's rate. The clip grows as it comes in, drawn from an outline of what has been written. The whole recording, MIDI included, is one step of the history, shared once it ends; the files are media like imported audio, so the others in a session fetch them. Nothing recorded (no input came) leaves nothing behind.

- **Looping**: into the audio clip that starts and ends with the loop, or a new one over it. Each pass round the loop is a take, and the comp picks the newest where it was recorded: the first pass from where recording began, the last up to where it stopped, every pass between over the whole loop. A new clip's own file (take 0) is the first pass, its file starting with the loop (silence up to where recording began).
- **Not looping, comping on, the playhead in an audio clip** (punch-in): a take of that clip, picked over where it was recorded; the clip grows to hold it. With comping off, or outside any audio clip: a new clip from where recording began, which pushes aside what it covers, as a placed clip does.

**Comping audio.** The audio editor shows a comped clip's takes in a lane under it in clip mode, the clip's own file first: drag across a take to pick it there, click a take to swap the segment under the pointer, click a take's name to pick it everywhere (the MIDI editor's takes lane, shared). `takes`/`comp` do the same over the socket. Each part of the comp plays its take's file; where it switches between takes they crossfade over 10 ms (5 ms each side) at equal power. A take is timed as the clip's own file is — its warp markers or stretch, `shift` seconds later in its own file — so takes stay in step with an unwarped clip; one recorded into a warped or stretched clip follows that clip's timing, which may not be how it was played. Slices, reversing, fades and loops apply to the comp as they do to the clip's file. A comped clip in the clip bank or launcher plays its comp.

**System Audio** records what other programs play. On macOS 14.2 and later it is a Core Audio process tap of everything played except mms itself (so mms's own output and its monitored inputs never feed back), read through a private aggregate device; macOS asks once whether mms may record what the computer plays ("System Audio Recording"). On older macOS the choice is left out and `audio-inputs` says why. On Windows it is the default output device recorded back (WASAPI loopback), which includes mms's own sound; on Linux it is the default output's "Monitor of …" source where PulseAudio or PipeWire lists one. The Windows and Linux paths are untested.

**macOS permissions.** The app bundle declares `NSMicrophoneUsageDescription` and `NSAudioCaptureUsageDescription`, so macOS asks the first time a track takes from the input device or from System Audio (Privacy & Security → Microphone, and → Screen & System Audio Recording). Run from a terminal (`cargo run`), macOS asks for the microphone on behalf of the terminal app; System Audio it can't ask for there, and the tap brings only silence. Denied, either records silence without an error, so while an open input has brought nothing but digital silence for a few seconds, Settings → Audio and `audio-inputs` (`silent …`, `system-silent …`) say so and where to allow it — with nothing playing, System Audio is silent too.

Sources: [inputs](src/model/input.rs), [capture](src/audio/capture.rs), [macOS system audio](src/audio/system_mac.rs), [ring and resampling](src/audio/input.rs), [monitoring and placement](src/audio/render.rs), [writer](src/audio/recording.rs), [recordings into clips](src/audio_recorder.rs), [comped playback](src/audio/snapshot.rs).

## Clip bank

The Clip Bank panel keeps the latest version of every clip that has been on the timeline, of every kind (MIDI, audio, video and animation), also once it is deleted from there. It isn't in the built-in layouts: add it with Panels, as any other panel (`layout place bank right`). Clips with the same in them (duplicates, pasted copies, linked clips) are one entry, however long each is and wherever it is trimmed, so a loop duplicated sixteen times shows once, and copies of it cut to four, six and eight bars show once too, as the copy changed last is; an entry is made anew as its clip is edited, trimmed, renamed or recoloured, while a copy that is edited becomes an entry of its own and the one it was copied from stays. The entries are listed under the track their clip was last on, in the order of the tracks, each with what kind of clip it is, its name, its length and a small picture of its notes, wave, frames or drawings; those of tracks that are gone come last, under Deleted Tracks, by the name the track had. A track's entries fold away with the arrow before its name. The field under the panel's title searches the bank: it keeps the entries with what is typed in their clip's name, their kind (MIDI, Audio, Video, Animation) or their track's name, whatever the case, and shows them in folded tracks too.

Drag an entry onto the arranger to put its clip there as a new clip, on the track under the pointer at the beat the grid snaps to, or on a new track below the last; double-click one (or Place at Playhead in its menu) to put it at the playhead on the selected track. Remove from Bank in its menu, or Remove in the panel's title with one chosen, takes it out of the bank; it stays out until its clip is edited again.

The bank is part of the project: it is saved in the `.mmsp`, with the media of the audio and video clips in it whether they are on the timeline or not, and it is shared in a session as the rest of the project is. It is brought up to date as part of each step of the history, with the clips that step made or changed, so Undo takes back what a step put into it too: taking back the step that made a clip takes its entry out again, while taking back a deletion leaves the bank as it is. Taking an entry out and putting one on the timeline are steps of their own.

| Command | Behavior / payload |
| --- | --- |
| `bank` | Every entry: its ID, then `track=<index> "<name>"` for the track its clip was last on, or `deleted "<name>"` where that track is gone, then the clip's kind, name, length in beats, the clip on the timeline it follows (whose edits make it anew), and its note count, media path or frame count. |
| `bank-place <entry> <track\|new> <beat>` | Puts the entry's clip at an arrangement beat on a track index (in a group, on a new track in it), or on a new track at the end. Returns the new clip's ID. An undoable step. |
| `bank-remove <entry> [entry ...]` | Takes entries out of the bank. Returns how many there were. An undoable step. |

Sources: [the bank](src/model/bank.rs), [the panel](src/ui/bank.rs).

## Clip launcher

The Clip Launcher panel plays clips of the bank as a performance: a grid with a column for each track across the top, in the order of the tracks with their names and colours, and rows of slots going down, eight at first and one empty row always below the last one filled; + under the last row adds one, and − takes the last away while it and the row left below the clips are empty. It is laid out as a table: its cells share their lines, and the heads across the top and the rows' numbers down its start stay in view as it scrolls. It isn't in the built-in layouts: add it with Panels (`layout place launcher center`).

A slot holds a clip of its own, a copy of a bank entry's, so it plays what that entry was, of any kind: MIDI, audio, video or animation. Drag an entry of the Clip Bank onto a slot, empty or full, to put its clip there; or click an empty slot (right-click a full one) for a list of the bank's entries under their tracks, with a field to search them as the Clip Bank's does, and pick one; a full slot's list also has Clear Slot. Drag a slot onto another to move its clip there, or hold the copy modifier (Cmd/Ctrl) to copy it. A group's column holds no clips and is a slim one: a band in the group's colour, with its name, reaches from it over the columns of its tracks, and a click on the band selects the group. Its head has a fold arrow: folded, its tracks' columns are left out of the launcher. Groups are unfolded there at first, and folding them there and in the arranger are apart from each other, so a group folded in the arranger still shows its tracks' columns. Which clip is in which slot is part of the project: it is saved in the `.mmsp` with the media of its audio and video clips, shared in a session, and each change is a step of the history. Deleting a track takes its slots with it, and Undo brings them back.

Click a full slot to launch it: it plays from the next bar (or what Quantize in the panel's title says: none, a beat, one, two or four bars) over and over, round its loop, or the whole clip where it has none, until it is stopped. Click it again while it plays and it stops where its column's stop would stop it; while it waits for its bar, a click takes the launch back; and while it is about to stop (or give way to another slot of its track), a click keeps it playing. One slot plays on a track at a time; launching another there takes over at the next bar, and the square under a column's name stops it there. A row's button at its start launches the row: its slots play and the tracks with nothing in it stop. A group's slot and stop button launch and stop its tracks'. Stop All stops everything. Launching with the song stopped starts it. The launcher plays on its own: from the beat its first slot starts until its last one stops (or the song stops), nothing of the timeline plays. Its clips are silent on every track, not only those with a slot playing, and their pictures are gone from the Preview, and none of its automation moves anything: the volume and pan of tracks, groups and the master, and the parameters of devices, plugins and video effects, stay at their own values, where they are with no automation. Once the last slot stops, the timeline and its automation go on from there; a slot waiting for its bar leaves the timeline playing until then. A slot playing shows how far round its clip is along its foot and is outlined; one waiting for its bar blinks. Playing the launcher is each person's own, as the transport is: it isn't shared in a session and isn't in the history.

What plays goes through the track as its own clips do: MIDI through its note effects and instrument, audio through its effects, video and animation into its picture in the Preview. The launcher lays out what plays and waits to as clips of the arranger (laid out ahead, and further as the song gets there), in a copy of the project with the timeline's clips taken out and its automation held where they play, that the audio engine, the plugins and the Preview are given in place of the project itself. In the song's loop a slot plays on as the loop comes round; launching past the loop's end lands at its start once it comes round.

Record while slots play (with no track selected to record notes into, Record records the launcher alone) and each slot is written into the timeline on its track for as long as it played, once the recording ends: a clip of its own kind from where it started (or where the recording began), looped as it played, over what was there. Switching or stopping a slot, or the song's loop coming round, ends a piece. It is one step of the history with what else was recorded. Notes played into an armed track while the launcher plays are recorded into the timeline as ever, heard as they are played.

With Keys on in the panel's title (Cmd/Ctrl+Shift+L), the computer keyboard launches the slots in view: the row of digits 1 to 0, Q to P, A to ; and Z to / launch the first four rows in view, ten columns each from the first in view (a group's column has no keys and isn't counted), as the key shown on each slot says; a slot's key pressed again stops it or takes it back, as a click on it does. Meanwhile those keys play no notes and do no other shortcut; Space still plays and stops. Turning it on turns Keyboard MIDI off and the other way round. The keys are under Clip Launcher Keys in the shortcuts, to bind elsewhere.

| Command | Behavior / payload |
| --- | --- |
| `launcher` | The launch quantize, whether Keys is on, the column and row the keys start from, and how many rows there are; then each column, `column <n> track=<index> "<name>"` (`group` for a group, `group folded` for one folded in the launcher); each full slot, `slot track=<index> row=<row> clip=<id> <kind> "<name>" length=<beats> idle\|queued\|playing\|recording\|stopping`; and what waits for its beat, `queued track=<index> launch row=<row>\|stop at=<beat>`. |
| `launcher-set <track> <row> <entry>` | Puts a bank entry's clip in a slot (rows from 0). Returns the slot clip's ID. An undoable step. |
| `launcher-clear <track> <row>` | Empties a slot. An undoable step. |
| `launcher-move <track> <row> <to track> <to row> [copy]` | Moves a slot's clip to another slot, or copies it there as a clip of its own. Returns its ID. An undoable step. |
| `launcher-rows [add\|remove]` | Adds a row at the end, or takes the last away where it can go. Returns how many there are. An undoable step. |
| `launch <track> <row> [toggle]` | Launches a slot (a group's: those of its tracks), the song starting if it is stopped. With `toggle`, does what a click on the slot does: one playing or waiting to is stopped or taken back. Returns the beat it starts or stops at (0 where it was taken back). |
| `launch-row <row>` | Launches a row. Returns how many slots it launched. |
| `launcher-stop <track>\|all` | Stops what plays on a track (a group's tracks), or everywhere, where the quantize lands. |
| `launcher-fold <group> [on\|off]` | Folds a group's column in the launcher (its tracks' columns left out), unfolds it, or turns it over. Only the launcher's view: not in the history. |
| `launcher-keys [on\|off]` | The computer keyboard's launching. |
| `launcher-quantize [off\|beat\|bar\|2bars\|4bars]` | Where launches and stops land. |

Sources: [the slots](src/model/launcher.rs), [playing them](src/launch.rs), [the panel](src/ui/launcher.rs).

## Meters

The Meters panel shows live meters of the master's sound, after its fader: a strip of sections that lies along a wide panel (docked at the top or bottom) and stacks down a tall one (at a side), each taking the room it needs and the spectrum, spectrogram and waveform sharing what is over. It isn't in the built-in layouts: add it with Panels, anywhere (`layout place meters top`). It measures only while it shows.

- **Levels**: a bar for each side, its RMS level over 300 ms solid and its peak lighter past it, the highest peak held for a moment and a light at the end that stays lit once a side went over full scale (click the meter to put it out); the peak and RMS in figures. The mixer's meters are the same meter, peaks only.
- **Loudness** (ITU-R BS.1770-4, EBU R 128): the short-term loudness (3 s) large, the momentary (400 ms) and integrated loudness, the loudness range (EBU Tech 3342) and the highest true peak (four times oversampled, red over -1 dBTP), with a graph of the momentary and short-term loudness under them. Click it to start the integrated loudness, its range and the peaks afresh.
- **Waveform**: the latest seconds of the sound, the left side up and the right side down, each moment coloured by how its bass (under 250 Hz), mids and highs (over 4 kHz) mix, in the theme's waveform colours.
- **Spectrum**: the spectrum on a log scale, coloured by the same bands, its peaks held faintly behind it; drawn on the GPU as the EQ's analyser is.
- **Spectrogram**: the spectrum over the last seconds, time across and frequency up on a log scale, the level in colours from the theme. Right-click it for how long it spans (2 to 32 s, 8 by default) and the levels its colours go between (-90 to 0 dB by default), the same for every spectrogram and kept in `config.toml` (`spectrogram_seconds`, `spectrogram_floor`, `spectrogram_ceiling`). It is a shared widget (`widgets::spectrogram`) any panel can feed sound to.
- **Stereo**: the goniometer (the mid up, the sides across) and how alike the two sides are, from -1 (opposite) through 0 (unrelated) to +1 (the same).

The ⚙ in its corner picks what it meters (the master or a track, after the track's fader) and which sections show; those left out are kept in `config.toml` (`hidden_meter_sections`), what it meters for as long as the app runs.

| Command | Behavior / payload |
| --- | --- |
| `meters [source master\|<track>] [section levels\|loudness\|waveform\|spectrum\|spectrogram\|stereo on\|off]` | Sets what it meters and which sections show, then reports what it measured last frame: `source=<name> peak=<L>,<R> rms=<L>,<R>` in dBFS (`-inf` for silence), `momentary= short-term= integrated=` in LUFS, `range=` in LU (`none` until there is one), `true-peak= sample-peak=` the highest since the reset in dBFS, `correlation=` from -1 to +1, and `sections=`. A new source is measured from the next frame. An error while the panel isn't showing. |
| `meters-reset` | Starts the integrated loudness, its range and the highest peaks afresh. |

Sources: [what it measures](src/audio/meter.rs), [the panel](src/ui/meters.rs), [its meters](src/ui/widgets.rs), [the spectrogram](src/ui/spectrogram.rs).

## Browser, import, and preview

| Command | Behavior / payload |
| --- | --- |
| `browse [dir]` | Without a directory: configured roots as `dir <path>`. With one: refreshes/expands it and lists directories followed by supported media files, sorted case-insensitively by name. Hidden names are omitted. Unreadable/missing directories yield an empty listing. |
| `preview-file <path>` | Selects the browser path and creates a file preview. Starts preview playback only if `autoplay` is enabled. Does not import into the project or force the preview panel visible. |
| `preview-stop [close]` | Pauses the file preview. With exactly `close`, also removes the preview. |
| `import-file <track\|new> <beat> <path>` | Imports a MIDI/audio/video file at an arrangement beat onto an existing track index or a newly appended track. Returns the clip ID. New track/clip names come from the file stem. No instrument is added and the handler does not explicitly select/open the imported clip. |
| `set-media <clip> <path>` | Sets the path of an existing audio/video clip and attempts to refit its length from media duration. Returns `length=<beats>`. Rejects MIDI clips. It does not change the clip kind based on the replacement file. |

Supported filename extensions (case-insensitive):

| Kind | Extensions |
| --- | --- |
| MIDI | `mid`, `midi` |
| Audio | `wav`, `flac`, `mp3`, `ogg`, `opus`, `aif`, `aiff`, `m4a` |
| Video | `mp4`, `mov`, `mkv`, `webm`, `avi`, `m4v`, `mpg`, `mpeg` |

MIDI import reads notes into a single MIDI clip, merges notes from file tracks/channels, and rounds clip duration up to a project bar (minimum one bar). It does not set project tempo from the MIDI file, create instruments from program changes, or import CC/bend automation. The reader rejects SMPTE time division.

Audio/video imports initially use four bars, then attempt to fit duration at the current tempo. Audio imports also queue automatic warp when the project's `auto_warp` setting is enabled, so their length/markers can change after import. There is currently no socket `settings-set auto-warp` option.

Import and `set-media` success is not proof that decoding succeeded: the duration-fitting helper returns without an error when metadata is unavailable. Inspect the clip/UI afterward. `set-media` stores the supplied path even if fitting fails.

Sources: [browser](src/ui/browser.rs), [import and fitting](src/ui/media.rs), [MIDI reader](src/midi_file.rs), [extensions](src/model/clip.rs).

## Audio/video timing and analysis

All commands in this table use audio/video clips, except `picture` and `flow`, which require video.

| Command | Behavior / payload |
| --- | --- |
| `stretch <clip> off\|repitch\|beats\|stretch\|tonal` | Sets the clip's stretch mode. A non-Off mode ensures endpoint markers exist, using clip offset + length and the current tempo. Switching Off does not erase markers. |
| `transients <clip>` | Requests/reads transient analysis. Returns space-separated source times in seconds, to four decimal places. May return `error still analysing` while decoding/analysis is pending. |
| `beatgrid <clip>` | Requests/reads beat detection. Returns estimated BPM, steady flag, beat count, downbeat index and the first up to 16 source beat times in seconds. Can report `still analysing` or `no steady tempo found`. |
| `warp-grid <clip>` | Uses detected beats to replace warp markers with a musical beat grid aligned to the detected downbeat. Enables Stretch if mode was Off and adjusts clip length for the mapped source duration. Returns detected BPM, not a project tempo change. May report `still analysing`, `no steady tempo found`, or `still decoding`. |
| `quantize <clip> [strength]` | Quantizes detected audio transients to the current snap grid by replacing interior warp markers. Defaults to strength 1 if missing/unparsable; strength is clamped to 0–1 by the model. Snap Off falls back to 0.25 beats. Enables Stretch if mode was Off. Returns `<n> markers` (interior markers placed). **Not a MIDI-note quantizer.** |
| `markers <clip>` | Returns `mode=... picture=... warped=...` (an animation clip: `warped=...`), followed by marker ID, content beat and source seconds (an animation clip: drawing beats). |
| `marker-add <clip> <beat>` | Adds a marker at a content beat, holding the source moment there; warps the clip first (endpoint markers over offset + length) when it isn't. Works on audio, video and animation clips. Returns the marker ID. |
| `marker-move <clip> <marker> <beat>` | Moves the marker's beat, preserving its source time; clamps between neighboring markers with a 0.001-beat margin. An unknown marker ID silently does nothing. |
| `marker-remove <clip> <marker>` | Removes a marker; refuses when only the two a warp needs are left. |
| `picture <clip> hold\|blend\|flow` | Sets the video clip's picture mode. |
| `flow <clip>` | Starts/polls a cached optical-flow render for the source video. Payload is `ready <path>`, `rendering <percent>%`, or `failed <reason>`. A `failed` payload still follows `ok`. Does not itself change picture mode. |

The stretch modes play a warped or stretched clip's file this way: **Repitch** reads it faster or slower between its samples (a windowed sinc, lowpassed when faster), so pitch moves with speed; **Beats** cuts it at its transients and plays each slice at its own speed from where it falls; **Stretch** overlaps 21 ms grains of it, each placed where it best continues the last (WSOLA); **Tonal** is a phase vocoder of 85 ms frames, its phases locked around each spectral peak. Stretch and Tonal read the file at its own pace around each of its transients (as far as a grain or frame reaches either side, less when transients are close or the stretch is strong) and make up for it in the steady parts between, so a hit comes out whole, once, on the beat it is warped to; Tonal gives a hit's frames the file's own phases only in the bins the hit brings, so what was sounding goes on through it. A 5 ms hit stretched to half speed spread over 9 ms (Stretch) or 30 ms (Tonal) before, with half of it arriving early; now it is 1.5 ms long, as it was, at any speed.

Analysis requests can initiate background work. Poll queries again after pending results; no socket subscription or completion event is provided. Source decoding/analysis failures are not always distinguished from pending work by these handlers. Media processing relies on the application's decoder/render helpers and installed tools such as FFmpeg.

Sources: [command handlers](src/app/commands.rs), [warp model](src/model/clip.rs), [media cache and analysis](src/media_cache.rs).

## Export

| Command | Behavior / payload |
| --- | --- |
| `export-clip <clip> <dir>` | Queues one clip for export and immediately returns `queued`. Clip existence and destination checks happen later. The destination must already be a directory. |
| `exports` | Returns `<n> running`, the count of asynchronous export jobs. It is not a count of queued requests or a success/failure summary. |

Inspect `status` for `Exporting ...`, `Exported <path>`, or `Export failed: ...`, and check the output file. `exports` returning zero does not prove a queued export succeeded; MIDI exports complete synchronously when the queued request is processed, and failures also leave no running job.

| Clip kind | Output and actual scope |
| --- | --- |
| MIDI | `.mid` containing active notes whose starts fall inside the visible content window, shifted to zero and trimmed at the window end; project tempo/time signature are written. Notes starting before the window are omitted, even if sustained into it. No instrument audio, effects, separate takes, or CC automation is rendered. |
| Audio | FFmpeg source trim using clip offset/length converted to seconds at project tempo. WAV (16-bit PCM) or FLAC, selected by `audio-export`. |
| Video | FFmpeg source trim to MP4, H.264 (`libx264`, `veryfast`, at the configured CRF; on macOS VideoToolbox at the quality that matches it), `yuv420p`, and AAC at 192 kb/s. |

Audio/video export is a trim/transcode of source media. It does **not** render track/master devices, volume/pan automation, clip gain, warp markers/stretch processing, video effects, or the full arrangement. There is no full-song mixdown command.

Output names use a sanitized clip name and add ` 2`, ` 3`, etc. if the candidate path already exists. This is not an atomic reservation across simultaneous exports.

Source: [export implementation](src/export.rs), [export scheduling/status](src/app.rs).

## Settings

| Command | Behavior |
| --- | --- |
| `settings` | Prints autoplay, preview volume, export format, video quality, auto-stretch, both oversampling settings, metronome, comping, count-in, input quantize, the audio input device and browser roots. It does not print every field in the settings model. |
| `show-settings [off]` | Opens the Settings UI; only `off` closes it. |
| `settings-root add\|remove <path>` | Adds a root if that exact path is not already present, or removes exact matches. Does not canonicalize paths or validate directory existence. |
| `settings-set <key> <value>` | Changes one supported setting below. |

| Key | Values and implementation behavior |
| --- | --- |
| `autoplay` | File-preview autoplay. Only `true` or `on` enables; any other value disables. |
| `volume` | File-preview volume in dB, clamped to −60–6 (−6 to start). Heard at once, also while a file plays. The same as the Volume row under the preview panel's controls and the Settings window's Preview volume. Not track/master volume. Kept in `config.toml`. |
| `audio-export` | Exactly `wav` or `flac`. |
| `video-quality` | Unsigned integer, the CRF of video export (on macOS turned into VideoToolbox's quality). No range clamp in this handler. |
| `metronome` | `true`/`on` enables; anything else disables. |
| `comping` | `true`/`on` enables loop-take comping; anything else disables. |
| `count-in` | Unsigned bar count, clamped to at most 4. Used when recording starts playback. |
| `input-quantize` | `true`/`on` enables recording note-start quantization; anything else disables. |
| `oversampling` | `off`, `2x` or `4x` (the default): the most times faster than the output built-in devices may run what they shape while playing: the Polysynth's voices, the Distortion's and the Saturator's shaping, the Amp's tubes, the Auto Filter's drive and filter, the Acid Synth's oscillator, ladder and drive, and the copy the Limiter finds peaks between samples on. Kept in `config.toml`, not the project. |
| `render-oversampling` | The same for renders, bounces and exports. |
| `name` | What others see you as in a session; empty for the name you are logged in with. Kept in `config.toml`. |
| `relay` | The address of an iroh relay of your own; empty for the public ones. Kept in `config.toml`. |
| `audio-input` | The input device tracks record and monitor, by name, or `auto`. Kept in `config.toml` (see [Audio recording](#audio-recording)). |

These settings belong to the project and are saved with it. Audio device/host configuration, sample rate, and `auto_warp` are not exposed by this command.

Sources: [settings handlers](src/app/commands.rs), [settings model/defaults](src/model/settings.rs), [preview audio](src/app/preview.rs).

## UI controls and screenshots

| Command | Behavior / payload |
| --- | --- |
| `view arrange\|mix` | Switches the main view. |
| `panel inspector\|detail\|preview on\|off` | Shows/hides that panel. Only `off` hides; omitted/other values show. |
| `tab clip\|devices\|automation\|history` | Selects the detail tab and shows the detail panel. |
| `layout` | Lists the layouts (`>` before the one in use), each with what its docks hold (`<panel>:<share>`) and their sizes in points: `left`, `right`, `top`, `bottom`, `center`, and the panels in windows of their own. |
| `layout place <panel> left\|right\|top\|bottom\|center\|window\|off [x y]` | Puts a view (by its key) or a tabbed panel (by its name) in a dock, at the end of what it holds, in a window of its own (at `x y`), or takes it out. The top dock is as the bottom one is, above the main area: as tall as it is dragged, its panels side by side. |
| `layout size left\|right\|top\|bottom <points>` | Sets a dock's width (left, right) or height (top, bottom). |
| `layout share <panel> <share>` | How much of its dock's length a panel takes, against the others there. |
| `layout add [name]`, `layout remove <name\|index>`, `layout rename <name>` | Copies the current layout as a new one, removes one, renames the current one. |
| `scope [length 1/16\|1/8\|1/4\|1/2\|1bar\|2bars\|4bars] [show sum\|layers\|both] [zoom 1\|2\|4\|8]` | Sets the Scope panel, then reports it: its window, what it shows, and for each Scope device (and the sum) whether it is hidden and the widest range it drew, low to high. |
| `screenshot <path.png>` | Requests a viewport screenshot, writes an RGBA PNG and replies with the path once written. Parent directory must exist; an existing file is overwritten. The encoder writes PNG regardless of extension. On macOS, where the top bar is the window's title bar (drag it to move the window, double-click it as any title bar), the window's close, minimise and zoom buttons are the system's and not in the picture: their place at the bar's left end is empty. |
| `move <x> <y>` | Injects a pointer-move event. Does not move a clip or the OS cursor. |
| `click <x> <y> [right] [double] [shift\|ctrl\|alt ...]` | Injects pointer movement followed by button press/release. Defaults to left button; `right` chooses secondary; `double` emits two press/release sequences. Flags may be combined. |
| `drag <x1> <y1> <x2> <y2> [steps] [middle\|right] [shift\|ctrl\|alt ...]` | Injects a drag with interpolated pointer movement, with the left button or the one named. Defaults to 12 steps when missing/unparsable; minimum 1. |
| `key <name> [shift\|ctrl\|cmd\|alt ...]` | Injects key-down and key-up events with `repeat=false`. Names are parsed by egui's `Key::from_name`. `ctrl` sets both Control and the command modifier; `cmd` sets the command modifier alone (Command on macOS), as the app's Cmd shortcuts expect. With `cmd`, `C` and `X` arrive as copy and cut, and `V`'s key-down is left out, as macOS sends them when the system clipboard holds no text; the app pastes from its own clipboard all the same. |
| `type <text>` | Injects `text` as one text event, as typed: into the field being typed in, or, in an open drop-down's list, to find a choice. |

Input batches are fed into the app's raw input, one batch per GUI update. The reply is deferred until the input queue has drained; it reports event injection, not that a specific widget action succeeded. Coordinates, focus, scroll position, zoom and current tool determine the result. These are app-internal egui events, not general desktop automation or guaranteed input to native plugin windows.

`ctrl` sets both egui's `ctrl` and `command` modifiers, `cmd` the `command` modifier alone. `shift` and `alt` set their respective flags. There is no separate `super` or `meta` flag; unknown modifier words are ignored. `key` does not inject text, clipboard contents, scrolling, or arbitrary Unicode text events.

The locked egui 0.33.3 dependency accepts these key names (plus aliases listed afterward):

- Navigation/control: `ArrowDown`, `ArrowLeft`, `ArrowRight`, `ArrowUp`, `Escape`, `Tab`, `Backspace`, `Enter`, `Insert`, `Delete`, `Home`, `End`, `PageUp`, `PageDown`, `Copy`, `Cut`, `Paste`, `Space`, `BrowserBack`.
- Letters: `A`–`Z` (lowercase also accepted).
- Digits: `0`–`9`, also `Digit0`–`Digit9` and `Numpad0`–`Numpad9` (not `Num0`).
- Function keys: `F1`–`F35`.
- Punctuation: `Colon`, `Comma`, `Minus`, `Period`, `Plus`, `Equals`, `Semicolon`, `Backslash`, `Slash`, `Pipe`, `Questionmark`, `Exclamationmark`, `OpenBracket`, `CloseBracket`, `OpenCurlyBracket`, `CloseCurlyBracket`, `Backtick`, `Quote`; corresponding single-character symbols are accepted by egui, subject to the socket quoting limitations.
- Other aliases: `Down`/`Left`/`Right`/`Up` and `⏷`/`⏴`/`⏵`/`⏶`; `Esc`; `Return`; `Help` for Insert; `Equal`/`NumpadEqual`; `Backquote`/`Grave`; Unicode `−` for Minus; a literal space for Space.

For example, `key Space` invokes the app's play/pause shortcut when focus allows it; `key Z ctrl` invokes undo under the same condition. The `Copy`, `Cut`, and `Paste` key names produce key events, not clipboard payload events.

A drop-down's open list is worked by keys as well as clicks: `ArrowDown`/`ArrowUp` (and `Home`, `End`, `PageUp`, `PageDown`) go from choice to choice, and letters typed (`type a`) go to the next choice starting with them, a few typed within a second to one starting with all of them (`type au` finds Autumn). Each choice gone to is picked at once, exactly as a click on it, so a theme shows as you go and a project setting lands in the history as the click would; the list stays open. `Enter` closes it, as `Escape` does. Lists whose choice does too much to be picked on the way only light the choice the keys go to, and `Enter` picks it (`Escape` leaves without): the audio driver, device and buffer, which open the audio device again, a missing plugin's replacement, which goes to everyone in a session, and the band hits are found in, which analyses the file again. While it is open, keys without Command or Ctrl are its own: they are no shortcuts and play no notes.

Sources: [input construction](src/app/commands.rs), [event delivery and screenshot handling](src/app.rs), [PNG writer](src/control.rs), egui 0.33.3 `src/data/key.rs` in the dependency pinned by [Cargo.lock](Cargo.lock).

## Example: build an editable MIDI arrangement

Given a MIDI file you have already created, the Python `command` helper above can import it and attach an instrument:

```python
# These commands modify the current project; use a fresh project if desired.
track = int(command("add-track", "Snare"))
device = int(command("add-device", track, "Drum Synth"))
command("preset", device, "load", "Snare")
clip = int(command("import-file", track, 0, "/absolute/path/snare.mid"))
print(command("notes", clip))
print(command("params", device))
command("tempo", 132)
command("loop", "on", 0, 16)
command("select", track)
command("open-clip", clip)
command("save", "/existing/directory/My Beat.mmsp")
command("seek", 0)
command("play")
```

Always use returned indexes/IDs. In particular, after `new`, the first `add-track` returns index **2**, because two tracks already exist. A MIDI file supplies note positions, durations and velocities precisely; `midi-send` supplies live events with real-time timing instead.

## Commands that do not exist

The current dispatcher has no direct command for:

- Adding, deleting or editing individual arranged MIDI notes; creating an empty clip; setting clip start/length/offset/name/color.
- Renaming, removing or reordering tracks; setting track/master volume, pan, mute, solo or arm.
- Enabling/disabling/reordering devices, or addressing master-track devices.
- Changing time signature, audio host/device/sample rate, or auto-warp settings.
- Clearing only the time selection, or querying all UI geometry/selection fields.
- Text input, clipboard payloads, mouse-wheel scrolling, or operating-system mouse/keyboard events.
- Full-arrangement audio mixdown, rendering a MIDI instrument to audio, or exporting a processed effect chain.
- Scheduling commands at musical timestamps, transactions, structured JSON replies, or push notifications.

Some edits can be performed indirectly through the existing GUI using the input commands, and MIDI notes can be brought in through MIDI files or recording. That does not make names such as `add-note`, `rename`, `set-volume`, or `export-song` valid socket commands. Unknown commands return `error unknown command <name> (try help)`.
