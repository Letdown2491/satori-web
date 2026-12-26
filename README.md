# Satori

Satori is a nostr client that runs on the server instead of in your browser. No SPA, no
framework, no application JavaScript: the server sends HTML, the browser renders it, and
you move around with links and forms. The only client code is two small libraries
(helm.js and hext.js), and nothing else of mine ships to the browser.

It still behaves like a modern client. Likes register the moment you tap them, the feed
scrolls without paging, pictures and videos open full-screen, the composer completes `@`-mentions and
`:`emoji as you type. That is plain HTML and CSS with those two libraries doing the work.
With JavaScript off you can still read, post, zap, and message.

## Why it's built this way

A nostr key is your whole identity, so I didn't want Satori anywhere near mine. It never sees your key: you sign with a NIP-46 bunker or a NIP-07 extension, and the server only ever handles the signed result. No nsec login, and no key of yours is ever stored. It only holds a secret that can spend money if you set up a wallet to zap with. With Lightning that's a connection, and your wallet app decides what it may spend and can revoke it. With Scruple eCash it's the wallet itself, kept encrypted in the data folder with its password beside it, so anyone who gets into your server could spend what's in it. Keeping the browser thin is part of the same idea, less code running there is less that can leak or be turned against you, and a strict CSP stops the page from loading anything off-origin or running inline script.

It also doesn't fish for your attention. There are no like or repost counts, reactions
are off by default, and the home feed ends: when you're caught up it says so instead of
refilling forever. The look is sumi-e, ink on paper, and the build follows the Taoist
uncarved block, leave out whatever doesn't need to be there.

And it's yours to run. Satori is a single-user daemon that lives on your own machine, and
you can reach it from anywhere over Tor as a hidden service only your key can open.

## How it works

The browser loads two scripts. I wrote both for Satori, but neither depends on it:

- [helm.js](https://github.com/Letdown2491/helmjs) is a small htmx-style hypermedia
  engine: swap a fragment, poll, toggle a class. It works on any server-rendered site.
- [hext.js](https://github.com/Letdown2491/hextjs) wires your signer and wallet into the
  page without giving them up: the server sends an unsigned event, your bunker or
  extension signs it, and the signed copy comes back to be verified and published. Any
  HATEOAS nostr app can use it for NIP-07 signing and WebLN payment.

The rest is ordinary hypermedia. An action returns new HTML and helm.js swaps it into
place. An optimistic state is just a CSS class flipped on click and corrected when the
server replies. Infinite scroll is an "older" link that fires when it scrolls into view;
a click on a picture loads the lightbox into the page, and closing it empties that spot again. Because none of it is custom client code, it degrades to plain
links and forms, and it is all reusable.

## What's in it

Close to a full client: feeds, threads, profiles, long-form articles, polls, private DMs, search, zaps, notifications, drafts, bookmarks, follows, and mutes. Pictures, video, calendar events, classifieds, podcasts, highlights, and custom NIPs render as proper cards instead of sending you off to another app. Media goes through the daemon so your browser never connects to a stranger's host (and a dead image can be refetched by its hash). Pictures and videos open in a lightbox you can page through and save from. Pictures and MP4 and MOV videos lose their location and other private details before they are uploaded. Anything the server fetches can be routed over Tor, and a short undo window holds a post before it is actually sent. You can delete your own posts: the deletion request goes to your relays and the post stops rendering everywhere, though a relay that ignores deletions can keep serving its copy. Attestations (what people claim about a post or a person, as Attestr publishes them) show as that person's claim, with where they sit in your network, a profile says who in your network vouches for someone, and you can vouch for people yourself, withdraw it, or say their key was compromised. And relays introduce themselves: a relay's own name and description show up when you browse it, and search skips relays that say they can't search.

It looks and works like Satori for desktop and Android, from the same design. On a wide screen you get desktop's layout, an icon strip beside one centred column or a row of columns, each its own feed; on a phone you get Android's. The composer has desktop's tabs for posts, photos, videos, polls and articles, Settings has the same tabs as the other apps, and a Network page lists who you follow and who you've muted. The post menu sits under ⋮ or a right-click, threads nest with a reply box at the bottom, and a new posts pill replaces a refilling feed. When a relay was down or you were offline, Satori goes back for the posts it missed, and says so where some may still be missing. Notifications open at once, on what it already has. Profiles show the zap address and other ways to pay, each with a QR code. You can zap a post or a person: pick or type an amount, add a message, and choose whether your name shows. Zaps go over Lightning or in Scruple eCash, and the same page lists the other ways to pay them. The Wallet page connects your Lightning wallet and holds a small Scruple one, with sending, receiving and recent payments. Notifications filter by time and kind, and dialogs and messages use the same words. It's checked for contrast, screen readers, keyboard use and large text, with JavaScript on and off.

## Run it

Satori is a Rust server built on satori-core, the same engine Satori for desktop runs, so the two apps read, filter and publish the same way. Install a current stable Rust and run:

```bash
cd server
cargo run --release     # http://127.0.0.1:8787
```

Sign in with a `bunker://` string or a NIP-07 extension (Alby, nos2x, and friends). To zap, connect a Lightning wallet that supports Nostr Wallet Connect, such as Alby, Zeus, Rizful or Minibits. Or set up a Scruple eCash wallet on the Wallet page's Scruple tab.

Scruple is experimental: a mint holds your balance, and could lose or keep it, so only put in what you can afford to lose. Write down the wallet's 24 words, because they're the only way back if you lose the server, and use them in one app at a time. Open Satori over HTTPS, Tor or an encrypted private network such as Tailscale before you use the wallet: over plain HTTP, someone on your network could take over your session and spend from it. Scruple can't connect through Tor, so it's paused while Satori's own Tor setting is on.

It reads its settings from the environment: `HOST` and `PORT`, `SATORI_OWNER=npub1you` to say who may sign in (otherwise the first sign-in claims it), `SATORI_HTTPS=1` when it sits behind HTTPS, and `TOR_SOCKS` to send its traffic through a Tor proxy. Its data lives in `$XDG_DATA_HOME/satori`.

## Self-hosting

Run the Docker stack and it is yours:

```bash
docker compose up -d --build     # http://127.0.0.1:8787
```

Sign in once to claim the server, or set `SATORI_OWNER=npub1you` in `docker-compose.yml` first. Everything except the login page requires a session, so a stranger who finds the address meets a wall, not your data.

To reach it from anywhere, the stack's Tor sidecar publishes a `.onion`, and port 8787 never touches the internet:

```bash
docker compose exec tor cat /var/lib/tor/hidden_service/hostname
```

Add Tor client authorization and the address becomes invisible to anyone without your key. `sh tor/gen-client-auth.sh` makes a key pair. Save the server line it prints as `/var/lib/tor/hidden_service/authorized_clients/me.auth` in the `tor` container, run `docker compose restart tor`, and give Tor Browser the private key when it asks. The same sidecar is the proxy Settings > Privacy routes through.

Running a [Start9](https://start9.com) server? The package at [Letdown2491/satori-startos](https://github.com/Letdown2491/satori-startos) still runs the TypeScript app (0.7). Its move to the Rust server comes in a later release.

## License

[MIT](LICENSE) © 2026 Letdown2491 · changes are tracked in [CHANGELOG.md](CHANGELOG.md).
