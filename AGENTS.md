# Working on Chinchilla

Chinchilla is a clipboard-first screenshot translator: copy an image, press the
global shortcut, get a small always-on-top panel. The UI is built with egui; all
icons are painted shapes or text, there are no image icon assets and no overlays
over the rest of the screen.

## Product constraints

- The panel opens on the right of the screen, on top of normal windows, and can
  always be hidden. It must never be a full-screen overlay.
- Captures come from the system clipboard only. Do not add screenshot backends,
  browser extensions, tray icons or a separate clipper.
- One shortcut toggles the panel every time (X11 grab, GNOME custom shortcut or
  the `chinchilla toggle` IPC command).
- Settings follow `docs/wireframes/wireframes.html`: General, Actions, Providers,
  Web and Data. Providers use the wide 700 px layout; the other tabs use 560 px.
  General also carries the two user-requested global controls: a custom system
  prompt appended to every conversation/action, and a reasoning-effort selector
  (`default`, `low`, `medium`, `high`, `xhigh`).
- The panel opens 404x780 by default and is resizable from its left, right and
  bottom edges and the bottom-right grip; `Ctrl+Shift+Arrow` is the fallback.
  Persist the chosen `panel_width`/`panel_height` across restarts.
- Web search is an agent tool, not a separate search window. The switch in the
  panel toolbar only allows the model to call the tool for that conversation.
  The tool loop starts `npx -y dsh-google-chrome-search mcp`, exposes only its
  search/fetch tools, and must never expose the server's visible `login` helper.
- Providers include OpenAI, Anthropic, OpenRouter, GitHub Copilot and a custom
  OpenAI-compatible endpoint. Copilot must work without an API key: it uses the
  GitHub device-flow sign-in, exchanges that login for short-lived Copilot
  tokens, and never presents a key field as if it were required. Never report
  Copilot as connected before a GitHub login exists. Once signed in, the MODEL
  row lists the chat models the subscription exposes instead of asking for a
  free-text model name.

## Visual verification is mandatory

Never claim that a view matches the wireframe from reading Rust or from memory.
The source is not evidence; only the rendered pixels are.

1. **Render the app** for the view you changed:

   ```sh
   export PATH="$HOME/.cargo/bin:$PATH"
   cargo build --features screenshot

   LIBGL_ALWAYS_SOFTWARE=1 CHINCHILLA_DEMO=settings \
     EFRAME_SCREENSHOT_TO=/tmp/chinchilla-shots/settings.png \
     CHINCHILLA_CONFIG_DIR=/tmp/chinchilla-test/config \
     CHINCHILLA_DATA_DIR=/tmp/chinchilla-test/data-shot \
     CHINCHILLA_STATE_DIR=/tmp/chinchilla-test/state-shot \
     timeout 30 ./target/debug/chinchilla
   ```

   Demo names: `1` (thread), `history`, `settings`, `settings-actions`,
   `settings-providers`, `settings-web`, `settings-data`.

2. **Render the wireframe itself.** Chrome headless is available. Copy
   `docs/wireframes/wireframes.html` to `/tmp`, remove every `.frame` except the
   one being checked, make the target `.panel` or `.settings` static, and take
   a screenshot at its natural size. Example for General (frame index 6):

   ```sh
   google-chrome --headless=new --disable-gpu --no-sandbox --hide-scrollbars \
     --window-size=596,636 --screenshot=/tmp/chinchilla-shots/wire-general.png \
     file:///tmp/wire-general.html
   ```

   Frame indices: 1 = panel idle, 3 = streaming thread, 6 = General, 7 =
   Actions, 8 = Providers. Keep the wireframe crops in `/tmp`, not in the repo.

3. **Ask isolated reviewer agents to compare the images.** Start one reviewer per
   view with `subagent` (not a fork), give only the two absolute PNG paths and
   the instruction below, and do not show them the source. They must report
   visible differences in layout, spacing, typography, colour, borders and
   control states. They must not infer from code.

   > You are a visual design reviewer. Compare the target wireframe image with
   > the implementation screenshot at the same scale. List every visible
   > difference, ordered by how much it hurts fidelity. Do not read source code.
   > Do not assume anything that is not visible. End with a verdict: pass or
   > fail, and the three most important fixes.

4. **Fix, re-render, re-review.** A view is done only when the reviewer sees no
   material difference and returns pass. If a difference is intentional (for
   example real provider state instead of the wireframe's sample state), say so
   in the review request and keep the visual structure identical.

5. **Record the screenshots.** Run the demo after the final change and update
   `docs/screenshots/panel.png`, `settings.png`, `settings-actions.png`,
   `settings-providers.png`, `settings-copilot.png` and
   `settings-copilot-models.png`. Stale screenshots are a bug.

## Checks before handing off

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

Kill test instances with `pkill --exact chinchilla`; leave the release app
running if it was running before.
