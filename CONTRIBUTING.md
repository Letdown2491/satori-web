# Contributing

Thanks for your interest. A few things about this codebase that are worth knowing up front.

## Setup

```bash
npm install
npm run dev        # http://127.0.0.1:8787, restarts on change
npm run typecheck  # tsc --noEmit (strict) - the quality gate
```

**No build step.** Node runs the TypeScript directly via type-stripping, so there is no
compile/bundle. Requires **Node >= 22.18** (global `WebSocket` + native TS stripping without a flag).
Because `tsc` passing does not guarantee the runtime *loads* every module, the project
also boots the server in CI as a smoke test; `npm start` locally does the same check.

## The Rust server (0.8.0 and later)

Satori for the web is being rebuilt in Rust in `server/`, on `satori-core`, the same core Satori for desktop runs. The TypeScript app above keeps running until the Rust server replaces it in 0.9.0.

`server/Cargo.toml` pins the core to a commit on satori-desktop's main. To work on the core and the web app together, clone satori-desktop next to this repo and point the build at it with `server/.cargo/config.toml`, which isn't committed:

```toml
[patch."https://github.com/Letdown2491/satori-desktop"]
satori-core = { path = "../../satori-desktop/crates/core" }
```

```bash
cd server
cargo run          # http://127.0.0.1:8787
cargo clippy --all-targets -- -D warnings
cargo test
```

Set `XDG_DATA_HOME` to keep a test server's data apart from anything else on your machine. Core changes land in satori-desktop first, then the pin moves. CI builds against the pin on every push, and against satori-desktop's main every day.

The pages follow Satori's shared design (satori-desktop's `docs/design.md`) and must work with JavaScript off. helm.js and hext.js are the only scripts, and anything they can't express becomes a generic helm.js attribute, never app script.

## How it's built

- **Zero-JS baseline.** Every feature must work, or degrade gracefully, with JavaScript
  off. The browser runs only two general-purpose libraries (`public/helm.js`,
  `public/hext.js`); there is no application-specific client JavaScript, and PRs should
  not add any (no inline `<script>`, no `on*=` handlers).
- **helm.js / hext.js are vendored, not edited here.** They are separate libraries
  shipped as static assets. New generic hypermedia capability belongs in them, not in a
  one-off here; app behavior belongs server-side.
- **Escape by construction.** All output goes through the `html\`\`` tagged template,
  which escapes every interpolation. The only un-escaped sinks are `raw()` (for
  already-trusted markup) and nested `html\`\`` templates, never for user or relay
  content. URLs go through `safeUrl`.
- **Server is the source of truth.** Optimism is a presentation concern; the server's
  response reconciles it.

## Conventions

- Match the surrounding code's style, comment density, and naming.
- Reuse the shared helpers rather than re-rolling them (URL/tag/nip19/render/cache
  utilities already exist); do not over-abstract bespoke logic.
- Keep parity across equivalent surfaces (notes and articles, bunker and NIP-07) and
  across signing modes.

## Before opening a PR

- `npm run typecheck` is clean.
- The server boots (`npm start`) and the change works with JS both on and off.
- No secrets, and nothing under `.data/` (runtime state, gitignored) is committed.
