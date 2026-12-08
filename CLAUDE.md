# Nai Ma Speak (fork of cherryroots/Translate)

The app is shown as "Nǎi Mā Speak" (奶媽, healer in Chinese players' slang) in its own window, and written without tone marks wherever people may search for it: file names, the addon list, chat output. The addon's folder, .toc and saved variables are named NaiMaSpeak (Translate before 0.4.0, which the updater and the addon still recognise by its title).

WoW chat translation: a Lua addon (`addon/NaiMaSpeak`) draws Chinese chat lines as a pixel strip, and a Rust companion (`companion/`) reads the strip off the screen, translates it and shows an overlay.

## Layout

- `addon/NaiMaSpeak/`: `Core.lua` (events, saved settings, slash commands), `Chat.lua` (which lines go to the overlay and how they are worded), `Strip.lua` (the pixel strip and its queue), `Block.lua` (the text block: chat the game keeps from addons, drawn in the code font `Code.ttf` for the companion to read), `Layout.lua` (chat window positions, mouse wheel), `Tabs.lua` (the tab kept empty for the overlay, making one), `Buttons.lua` (in-game buttons, typed replies), `Links.lua` (the links panel: the players and links of the chat, to click, since the overlay cannot be), `Minimap.lua` (the minimap button and its menu), `Options.lua` (options panel).
- `companion/src/`: `strip.rs` (finds and decodes the strip), `block.rs` (reads the text block), `protocol.rs` (what the addon's lines mean; the format is documented at its top), `worker.rs` (translation queue), `translate.rs` and `backends/` (prompts, slang, and the services: Claude, OpenAI-compatible, and in `free.rs` the two that need no account, Bing and Google), `app.rs` (the companion window, the overlay, the reply box), `theme.rs` and `fonts.rs` (look), `layout.rs` (placing the overlay on a chat tab), `focus.rs` (is WoW visible), `mouse.rs` (the mouse wheel and the scroll bar's drag over the overlay, heard from the system: macOS, Windows, X11), `markup.rs` (WoW color codes), `update.rs` (releases, replacing the addon and the companion), `config.rs`, `diag.rs` (log file).
- `tools/codefont.py` writes `addon/NaiMaSpeak/Code.ttf`; the glyph layout is described there and in `block.rs`.
- The addon and the companion only meet in the strip's line format and the text block. Change both sides together.

## Commands

- `cargo test --locked` in `companion/` — must stay green after every commit
- `cargo clippy --all-targets` in `companion/` — no warnings
- `lua5.1 tests/addon_test.lua` from the repository root — the addon's logic against stand-ins for the game's functions. The addon cannot be run outside the game, so this and playing are the only checks it gets.
- `cargo build --release --locked` in `companion/` — output: `target/release/nai-ma-speak`
- `python3 tools/codefont.py addon/NaiMaSpeak/Code.ttf` — writes the code font again, after a change to its glyphs (needs fontTools)
- `./macos-app.sh [folder]` in `companion/` — builds `Nai Ma Speak.app` (opens without a Terminal window) into the folder, default `target/release`

Needs Rust 1.95 or newer.

## Running it

- `./macos-app.sh <folder>` installs the app into a folder of its own; its `config.json` sits next to the app (holds API keys; never commit it).
- The companion writes `nai-ma-speak.log` next to `config.json`: panics, a window pass that never finishes ("STUCK") and passes running without pause ("BUSY", with what asked for them).
- To see the companion window without sitting at the screen: `open -n "<folder>/Nai Ma Speak.app" --env NAIMASPEAK_SHOTS=<pictures folder>` saves a picture of each tab, one of the reply box, and `report.txt`, what the Status tab's Copy report button copies, and quits. It draws no overlay.
- For a picture of the overlay at work: `open -n "<folder>/Nai Ma Speak.app" --env NAIMASPEAK_GAME_SHOT=<file.png>` saves the game's window as it is on screen and quits. It uses the app's own Screen Recording permission, so it works where a shell's `screencapture` does not.
- With the certificate from `./macos-signing-cert.sh` in the login keychain, the app is signed the same way each build, so the Screen Recording permission survives rebuilds. Without it the build is signed ad hoc and needs the permission again each time.
- Where the app and the addon are installed on a given computer belongs in `CLAUDE.local.md`, which is not committed.

## Rules

- Read-only toward the game: never send chat or press keys for the player. Replies go through the clipboard.
