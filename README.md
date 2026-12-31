# mms

mms is a digital audio workstation with video, for macOS, Windows and Linux. Audio, MIDI, video and drawn animation are clips on one timeline, others can edit a project with you over the internet, and coding agents can work in it beside you.

- **Arranger and clip launcher** over the same clips: takes and comping, warping, slices, the notes of a sung line to edit, automation, modulators, groups, returns and sidechains from anywhere.
- **62 built-in devices** with over 700 presets: synths, a sampler and a drum machine, note, audio and video effects, and [scripts](docs/scripts.md) in Luau to write your own.
- **Plugins**: CLAP, VST3, Audio Units on macOS, and OFX for video.
- **Recording** of inputs, MIDI, what the computer or a single program plays, and screens and windows as video clips.
- **One file** for a project, `.mmsp`, with its media and its undo history in it.

## Install

On a Mac with Apple Silicon:

```sh
brew install --cask gregorlohaus/tap/mms
```

It brings the `ffmpeg` it needs along, and `mms song.mmsp` opens a project from a terminal.

For Windows and Linux, download `mms-windows-x64.zip` or `mms-linux-x86_64.AppImage` from the [latest release](https://github.com/GregorLohaus/mms/releases/latest). Both need a processor with AVX2, and `ffmpeg` and `ffprobe` installed (`winget install Gyan.FFmpeg`, or your distribution's package). The AppImage needs glibc 2.39 or later.

## Agents

While mms is open it is an MCP server on your computer. Settings → Agents has the command that adds it to Claude Code, Codex, Antigravity, Pi or OpenCode; the tools tell an agent themselves what they do. [More about agents](docs/agents.md).

## Build

```sh
cargo run
```

It takes `ffmpeg` and `ffprobe` in the PATH. [What Linux and Windows need besides, packages and releases](docs/building.md).

## Manual

- [Arranging](docs/arranging.md): tracks, clips, the mixer, returns, the launcher, the browser, meters, export
- [Recording](docs/recording.md): audio, MIDI, programs, screens and windows
- [Devices and plugins](docs/devices.md): [instruments](docs/instruments.md), [note effects](docs/note-effects.md), [audio and video effects](docs/effects.md), [scripts](docs/scripts.md), [every parameter](docs/parameters.md)
- [Multiplayer](docs/multiplayer.md)
- [Reporting a problem](docs/reports.md)
