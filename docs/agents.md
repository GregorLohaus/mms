# Agents

While mms is open, coding agents on the same computer can use it: it is a server of the [Model Context Protocol](https://modelcontextprotocol.io) (MCP), with tools to look at the project, change it and work the window. What an agent does shows at once, and Undo takes an edit back.

An agent can do nearly all that the user can: write a song note by note, mix it, draw its automation, cut and time its clips, export it, and look at the window. Each thing it does that changes the project is a step of the undo history of its own. What there is no tool for it can click and type with `input`, after a look with `screenshot`. Out of its reach are a plugin's own editor and the system's dialogs, and it isn't told by itself when something is done: exports, scans and analyses go on after the answer, and it asks again.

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

A tool has several actions that are about one thing, picked by `action`. Everything is called by its id, time is in beats, and in what is told, what is off, empty or none is left out. Which tools there are and what each takes, the server tells an agent itself.

Sources: [what a tool is](../src/mcp/tool.rs), [the tools](../src/app/tools/mod.rs), [the server](../src/mcp/server.rs), [the agents](../src/mcp/agents.rs).

## Clicks and keys from agents

`input` gives mms pointer movements, clicks, drags, scrolling, keys and text as if the user had made them, some each frame, and answers once all have been taken in. That says nothing of what came of them: where things are, what has the keyboard, the zoom and the tool decide, so it takes a `screenshot` before and after. They stay within mms: the system's pointer doesn't move, and neither a plugin's own editor nor a dialog of the system gets any.

On macOS, where the top bar is the window's title bar (drag it to move the window, double-click it as any title bar), the window's close, minimise and zoom buttons are the system's and not in a screenshot: their place at the bar's left end is empty. On Windows the top bar is the title bar too, with the buttons at its right end.

With `ctrl` held, both Ctrl and Cmd are; `cmd` is Cmd alone, as mms's shortcuts on macOS are. Cmd with C, X and V copies, cuts and pastes with mms's own clipboard.

The keys are called:

- Navigation/control: `ArrowDown`, `ArrowLeft`, `ArrowRight`, `ArrowUp`, `Escape`, `Tab`, `Backspace`, `Enter`, `Insert`, `Delete`, `Home`, `End`, `PageUp`, `PageDown`, `Copy`, `Cut`, `Paste`, `Space`, `BrowserBack`.
- Letters: `A`–`Z` (lowercase also accepted).
- Digits: `0`–`9`, also `Digit0`–`Digit9` and `Numpad0`–`Numpad9` (not `Num0`).
- Function keys: `F1`–`F35`.
- Punctuation: `Colon`, `Comma`, `Minus`, `Period`, `Plus`, `Equals`, `Semicolon`, `Backslash`, `Slash`, `Pipe`, `Questionmark`, `Exclamationmark`, `OpenBracket`, `CloseBracket`, `OpenCurlyBracket`, `CloseCurlyBracket`, `Backtick`, `Quote`; or the character itself.
- Other aliases: `Down`/`Left`/`Right`/`Up` and `⏷`/`⏴`/`⏵`/`⏶`; `Esc`; `Return`; `Help` for Insert; `Equal`/`NumpadEqual`; `Backquote`/`Grave`; Unicode `−` for Minus; a literal space for Space.

A drop-down's open list is worked by keys as well as clicks: `ArrowDown`/`ArrowUp` (and `Home`, `End`, `PageUp`, `PageDown`) go from choice to choice, and letters typed go to the next choice starting with them, a few typed within a second to one starting with all of them (`au` finds Autumn). Each choice gone to is picked at once, exactly as a click on it, so a theme shows as you go and a project setting lands in the history as the click would; the list stays open. `Enter` closes it, as `Escape` does. Lists whose choice does too much to be picked on the way only light the choice the keys go to, and `Enter` picks it (`Escape` leaves without): the audio driver, device and buffer, which open the audio device again, a missing plugin's replacement, which goes to everyone in a session, and the band hits are found in, which analyses the file again. While it is open, keys without Command or Ctrl are its own: they are no shortcuts and play no notes.

Sources: [input construction](../src/app/tools/window.rs), [event delivery and screenshots](../src/app.rs), egui 0.33.3 `src/data/key.rs` for the names of keys.

## Example: a beat by an agent

Each line is a tool with what it is given, and what it gives back where that is of use:

```
tracks       {"action": "add", "name": "Drums"}                                       → {"track": 4}
devices      {"action": "add", "track": 4, "name": "Drum Machine"}                    → {"device": 5}
get_device   {"action": "kit", "device": 5}                                           → {"pads": [{"pad": 1, "name": "Kick", "note": "C1", …}, …]}
clips        {"action": "add", "track": 4, "kind": "midi", "start": 0, "length": 4}   → {"clip": 6}
notes        {"action": "add", "clip": 6, "notes": [
                {"pitch": 36, "start": 0, "length": 0.25},
                {"pitch": 38, "start": 1, "length": 0.25, "velocity": 0.6},
                {"pitch": 36, "start": 2, "length": 0.25},
                {"pitch": 38, "start": 3, "length": 0.25}]}                           → {"note_ids": [1, 2, 3, 4]}
edit         {"action": "select_time", "start": 0, "end": 4, "tracks": [4]}
edit         {"action": "duplicate_time"}
tracks       {"action": "set", "track": 4, "volume": -6}
song         {"action": "tempo", "bpm": 98}
transport    {"action": "loop", "on": true, "start": 0, "end": 8}
transport    {"action": "play"}
screenshot   {}
```

The history then has a step for each of them that changed the project, from Add Track to Tempo, which `edit` with `undo` takes back one by one.
