# GPUI screens

The three screens of the GPUI port, drawn from `zapfast`'s own model types and runnable on synthetic data with `--demo`, without a WhatsApp account or a backend:

- **Login**: the pairing QR code (the `qrcode` crate, painted as GPUI quads, black on white in both themes) with the steps to scan it, and "Conectar com número de telefone": the number typed becomes `Action::PairWithPhone` and the code the backend answers with (`LinkStatus::Unlinked { pair_code }`) is shown as `ABCD-EFGH`.
- **Chat list**: avatar (the picture file the backend saved, decoded off the UI thread; initials otherwise), name, preview with a chip for non-text content (`📷 Foto`, `🎤 Mensagem de voz (1:27)`), time as WhatsApp writes it (clock, `Ontem`, weekday, date), delivery ticks, unread badge or dot, pin and mute marks, pinned chats first, local search ignoring case and accents.
- **Conversation**: header, day separators, the unread divider, bubbles with sender name in groups, reply quote (a click jumps to the quoted message), reactions, time and delivery ticks (pending clock, sent, delivered, read); non-text messages as chips; older messages load when the top comes on screen (the view stays where it was); reading marks the chat read on opening; send (Enter) and reply from the hover button or the right-click menu; react with six quick emoji from the hover button or the menu (the same emoji again takes it back); the spike's selection across messages, copied as `[HH:MM, D/M/YYYY] Name: text`, and its composer with IME.

## How it fits the backend

`state::UiState` is one GPUI entity. `UiState::apply_event` takes the backend's own `Event`s (`Link`, `Chats`, `ChatUpdated`, `Messages { older, complete }`, `MessageUpdated`, `Avatar`, `OlderFetched`, `HistoryUnavailable`; the others are ignored) and `UiState::dispatch` takes the model's `Action`s (`OpenChat`, `MarkRead`, `LoadOlder`, `SendText { quoting }`, `React`, `PairWithPhone`, `CloseChat`) and hands them back as `StateEvent::Action` for whoever owns the backend. The views never touch a protobuf and never talk to the backend. `src/app.rs`'s `apply_backend_event` is the egui twin of `apply_event`; this crate does not change it.

`--demo` puts `demo::DemoBackend` on the other side: it answers `OpenChat` with the newest page, `LoadOlder` with the previous one, `SendText` with a pending message that becomes sent, delivered and read (one-shot timers, none when nothing is in flight), `React` with the updated message. Its data is deterministic (a seeded generator, fixed "now" 2026-09-01 15:00 UTC, UTC clock) and enters the state as real `Event`s, so a demo run takes the path a real account takes.

To join the app crate, move `src/` (minus `main.rs`, `run.rs`, `cli.rs`, `demo.rs`) into it, replace `DemoBackend` with the bridge that maps `StateEvent::Action` to `Command`s and `backend::Event`s to `UiState::apply_event`, and call `timefmt::use_system_zone()` instead of the demo's fixed offset.

## Run

```
cargo run -- --demo                       # chat list and conversations on synthetic data
cargo run -- --demo --start login         # starts on the QR login; the demo "links" on the snapshot run
cargo test
cargo clippy --all-targets -- -D warnings
```

| Flag | Effect |
| --- | --- |
| `--demo` | Required: these screens bring no backend of their own. |
| `--start chats\|login` | What the demo starts with. |
| `--appearance light\|dark` | Forces a palette instead of following the OS. |
| `--bench idle --seconds N` | Prints `BENCH idle renders=<renders in the last N-2 s> seconds=N` and quits. Renders within 300 ms of a focus change are not counted (GPUI redraws every view then). |
| `--snapshot DIR` | Saves PNGs (`render_to_image`): `chats` (or `login-qr`, `login-phone`, `connected`), `chat`, `chat-selection`, `chat-reply`, `chat-reactions`. |

Automated runs (`--bench`, `--snapshot`) never take focus on macOS: an Accessory app, the window unfocused in the bottom-right corner.

Measured on this Mac: `BENCH idle renders=0 seconds=8` with the group open.

## Tests

Headless GPUI tests (`TestAppContext`, `VisualTestContext`): events to state (merging, prepending, live messages, mark read once, one `LoadOlder` in flight, reply quoting, reaction toggle); the list (order, search, click opens and marks read); the conversation (first page at the bottom, paging to the top keeps the view and the row bookkeeping, paging to the start of the chat, send then the receipts, reply, react, right-click menu, reaction bar, chips, drag/double-click/shift-click selection and copy, Edit menu actions, idle never re-renders); login (QR modules, the phone asks for a code); the shell (login gives way to the chats once linked).

## Not done here

- The backend bridge, real accounts and the isolation from the installed ZapFast belong to the app crate.
- Media (photos, voice playback, documents, stickers, location maps) is Phase 3; the screens show chips. The spike's media components are not used here.
- Not in these screens: chat filters (all, unread, groups), archived, new chat and menus behind the `+` and `...` buttons, call buttons, in-chat search, message info, forwarding, editing, deleting, starring, emoji picker, attachments, typing and presence, drafts, link previews, mentions, keyboard navigation of the list, window-focus aware read marking (a message arriving in the open chat is marked read at once).
- Dates and clocks use the system zone only after `timefmt::use_system_zone()`; the demo pins UTC.

## Manual checklist (macOS)

- [ ] `cargo run -- --demo`: chat list, opening each chat, scrolling up loads older messages without jumping, the scroll-to-bottom button.
- [ ] Hover a message: the react and reply buttons appear; right-click opens the menu; the six emoji react and the same one takes it back; Esc or a click elsewhere closes the menu.
- [ ] Reply: the bar above the composer, the caret goes to the box, sending quotes the message, the X cancels.
- [ ] Type in the composer: `ã ç é`, dead keys, Option+e then a vowel, the emoji picker (Ctrl+Cmd+Space), Japanese IME; Enter sends, Shift+Enter breaks the line.
- [ ] Select across bubbles with the mouse (and the edge auto-scroll), Cmd+C, paste in the composer: `[HH:MM, D/M/YYYY] Name: text`; Cmd+A in the list; Esc clears.
- [ ] Search box: `familia` finds `Família Souza`; the empty-result message.
- [ ] `cargo run -- --demo --start login`: QR drawn sharp at 1x and 2x; switching to the phone number and back.
- [ ] Light and dark: switch macOS appearance with the app open.
- [ ] VoiceOver (Cmd+F5): the chat list reads name, preview and unread count; a message reads `Name, HH:MM: text`, then who it answers, reactions and delivery; the QR has a label.
- [ ] Activity Monitor: CPU near 0% idle, focused and unfocused, with a chat open.
