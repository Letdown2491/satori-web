# Contributing

Thanks for your interest. A few things about this codebase that are worth knowing up front.

## Setup

Satori for the web is a Rust server in `server/`, built on `satori-core`, the same core Satori for desktop runs. `server/Cargo.toml` pins the core to a commit on satori-desktop's main. To work on the core and the web app together, clone satori-desktop next to this repo and point the build at it with `server/.cargo/config.toml`, which isn't committed:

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

Anything that publishes (following, muting, posting) should be tried with a throwaway key against a private relay, never public ones. `server/examples/fixtures.rs` runs a relay in memory with four test accounts: Alice takes Lightning and other payments, Carol only Lightning, Bob only Venmo, and Dave nothing. `server/examples/fake_extension.rs` stands in for a NIP-07 extension. A podman network made with `--internal` has no internet, so nothing can leak:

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

Run the server on the same network, and drive it from containers on it. `fixtures people` prints the test accounts' npubs. `fixtures notify ws://relay:7777 <note-hex>` has Alice and Bob reply to, react to, repost and mention one of the tester's posts, for the notifications page. `fixtures post ws://relay:7777 <seconds-ago> <words>` has Alice post at a time in the past: stop the server, post, pause the relay and start the server again to see where posts may be missing. `fixtures serve 7777 ws://relay:7777 450` starts the relay with that many extra posts, more than one load brings. `fixtures media ws://relay:7777` and `fixtures videos ws://relay:7777` post pictures and videos whose files don't exist, so a browser test answers for `/img` and `/video` itself. `fixtures wallet ws://relay:7777` runs a pretend Nostr Wallet Connect wallet on the relay and prints its connection string, so the wallet can be tried with no money involved. Add `quiet` for a wallet that hides its balance, `empty` for one with 5 sats, or `silent` for one that never answers a payment. For Scruple eCash, set `SATORI_SCRUPLE_TEST_MINT` to the address of a test mint on `127.0.0.1` in the server's environment. Only debug builds read it, and the wallet then uses a network where money is worth nothing. The core has such a mint in `crates/core/src/scruple/test_mint.rs`. Never test with a real mint. When several containers share a folder, mount it with `:z`: `:Z` relabels it for the newest container only, and the others lose access.

The pages follow Satori's shared design (satori-desktop's `docs/design.md`) and must work with JavaScript off. helm.js and hext.js are the only scripts, and anything they can't express becomes a generic helm.js attribute, never app script.

## How it's built

- **Zero-JS baseline.** Every feature must work, or degrade gracefully, with JavaScript off. The browser runs only two general-purpose libraries (`server/static/helm.js`, `server/static/hext.js`); there is no application-specific client JavaScript, and PRs should not add any (no inline `<script>`, no `on*=` handlers, and no inline `style=`, which the page's CSP blocks).
- **helm.js / hext.js are vendored, not edited here.** They are separate libraries
  shipped as static assets. New generic hypermedia capability belongs in them, not in a
  one-off here; app behavior belongs server-side.
- **A link's `href` is the address helm.js asks for.** On an `<a>`, `h-get` only says to swap the answer in; its value is ignored. Give the link the piece's own address, and have its handler send a plain visit to a whole page.
- **Escape by construction.** Pages are written with maud, which escapes every interpolation. `PreEscaped` is only for markup the server built itself (rendered markdown goes through a sanitizer first), never for user or relay content.
- **Server is the source of truth.** Optimism is a presentation concern; the server's
  response reconciles it.

## Conventions

- Match the surrounding code's style, comment density, and naming.
- Reuse the shared helpers rather than re-rolling them (URL/tag/nip19/render/cache
  utilities already exist); do not over-abstract bespoke logic.
- Keep parity across equivalent surfaces (notes and articles, bunker and NIP-07) and
  across signing modes.

## Before opening a PR

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` are clean in `server/`.
- The server runs and the change works with JavaScript both on and off.
- No secrets, and no data folder (runtime state, gitignored) is committed.
