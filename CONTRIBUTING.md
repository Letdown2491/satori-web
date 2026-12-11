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

### Testing without public relays

Anything that publishes (following, muting, posting) should be tried with a throwaway key against a private relay, never public ones. `server/examples/fixtures.rs` runs a relay in memory with two test accounts, Alice and Bob, and `server/examples/fake_extension.rs` stands in for a NIP-07 extension. A podman network made with `--internal` has no internet, so nothing can leak:

```bash
podman network create --internal satori-private
export SPIKE_KEY=<a throwaway hex secret key>
# The relay, reachable on that network as ws://relay:7777.
podman run -d --name relay --network satori-private --network-alias relay ... ./target/debug/examples/fixtures serve 7777 ws://relay:7777
# A data folder whose consent ledger allows the private relay, and whose
# store holds the tester's relay list (run while the server is stopped).
echo '["relay"]' > $XDG_DATA_HOME/satori/direct-relays.json
./target/debug/examples/fixtures store ws://relay:7777
```

Run the server on the same network, and drive it from containers on it. `fixtures people` prints the test accounts' npubs. `fixtures notify ws://relay:7777 <note-hex>` has Alice and Bob reply to, react to, repost and mention one of the tester's posts, for the notifications page. When several containers share a folder, mount it with `:z`: `:Z` relabels it for the newest container only, and the others lose access.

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
