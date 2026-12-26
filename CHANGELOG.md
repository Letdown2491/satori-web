# Changelog

All notable changes to this project are documented here. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.13.0] - 2026-12-25

A Scruple eCash wallet, a new zap page, and a Zap button on profiles, matching Android and desktop.

### Added

- **Scruple eCash** (#55). The Wallet page has a Scruple tab with a small wallet inside Satori: create one, or import the 24 words of one you have, such as from Android, desktop or Scroop. Zap in grains, send and receive as eCash or on-chain, and see your recent payments. Scruple is experimental, so keep only what you can afford to lose.
- **Get zapped in Scruple,** even while you're offline. It's off until you turn it on, and Satori asks before replacing a wallet another app set up. These zaps show in your notifications once the money has arrived.
- **Zap a person from their profile** (#55), not only their posts.
- **Other ways to pay have their own tab.** It lists the person's payment targets, such as Bitcoin, Monero or Cash App, each with a QR code, the address, Copy and Open in wallet. Satori can't see these payments, so they don't show up as zaps.
- **Your balance on the zap page,** if your wallet shares it. It says so when there isn't enough.
- **Satori asks before a large zap,** above 10,000 sats or 1,000,000 grains.
- **Edit your saved amounts from the zap page,** with the pencil beside them. They're still in Settings too.

### Changed

- **A new zap page:** a large amount you can type over, your saved amounts, a message, who can see the zap, and a button that says what it sends.
- **The bolt opens the zap page when you have no wallet,** so you can still see the other ways to pay. It used to open the wallet page.
- **A clearer wallet page,** with a tab each for Lightning and Scruple. It says what a wallet is for, which ones work, and that the connection lets Satori spend from it.
- **Built on Satori 0.22.0's core.**

### Fixed

- **A zap page pays only once.** Pressing Zap twice, or going back to a page that has already paid without reloading it, no longer pays again. Choose another amount there, and it says that zap was already started.
- **Satori no longer says "Zapped" when it doesn't know.** If your wallet doesn't answer in time, it tells you to check there before you try again.
- **Zaps shared between several people wait for every payment,** and say how many were paid when some weren't. Before, only the first counted.
- **Forms work again with JavaScript off** in browsers that hide where a form came from, such as Chromium. Satori refused them as if another site had sent them.
- **Signing out doesn't wait for a zap** any more. It could take up to 30 seconds.
- **Two signing requests at once** each show how they ended. Answering one used to lose the other's page.
- **With a bunker, a slow zap no longer holds up** a like or a post in another tab.

## [0.12.2] - 2026-12-24

A private key pasted by mistake is no longer sent anywhere. If you've ever pasted your real key into search, treat it as exposed.

### Security

- **A private key pasted by mistake goes nowhere.** If you paste your private key (nsec) into search, a post, a reply, a comment, a message or any other form, Satori now stops and warns you. Search was the worst case: it searches as you type, so the key went to the search relays after a short pause.

## [0.12.1] - 2026-12-24

Videos you upload lose private details in a few places 0.12.0 missed.

### Security

- **Uploaded videos lose private details in a few more places** (#42): file paths and unknown data deep inside MP4 and MOV files, and leftover data in the kind screen recorders make. WebM and MKV videos still go up as they are, and files you've already uploaded don't change.

## [0.12.0] - 2026-12-23

Photos you upload no longer say where you took them, your timeline goes back for posts it missed, and pictures and videos open in a lightbox.

### Added

- **Load missing posts** (#45), as on desktop. After time offline, or when a relay was slow or down, a stretch of posts could be skipped with nothing to show for it. Satori now remembers which periods each relay has answered for and goes back for the rest. Where no relay answers, a row in the timeline says "Some posts may be missing here." and lets you try again. It works in columns and without JavaScript. The first scroll through older posts after this update asks relays for more than usual.
- **`blossom:` picture links show as pictures** (#43), instead of a long line of text. Satori looks on the servers in the link, then on the poster's own, and only shows a file that is exactly the one named. A `blossom:` video plays from the server its link names.
- **Pictures and videos open in a lightbox,** as on desktop. Click a picture, or the button in a video's corner, to see it over the whole window. The arrow keys or ‹ and › go to the post's others, Save keeps the original file, and Escape, ✕ or a click beside it closes. Without JavaScript, a picture still opens by itself in a new tab.

### Changed

- **Uploads lose their private details first** (#42). Phones record where and when a photo or video was taken, and on what device. Satori now removes that before uploading JPEG, PNG, WebP and GIF pictures and MP4 and MOV videos, without lowering the quality. Any subtitles in a video are removed too, because some drones write their position there, and HDR photos are sent in standard range. Files Satori can't clean aren't uploaded, and it says so. WebM and MKV videos aren't cleaned yet, so they still go up as they are.
- **Notifications open at once** (#46), on the newest ones Satori has. They used to wait up to 8 seconds for your relays. What the relays add joins the list without moving what you're reading or closing a menu you opened.
- **Built on Satori 0.21.0's core.**

### Fixed

- **Settings says where uploads go** (#44): to the first media server in your list. It used to say they went to all of them.
- **Older posts get the time they need.** A slow relay could end the scroll with "The relays didn't answer in time." while Satori was still reading.
- **A picture that can't be found says so,** instead of leaving an empty box.
- **Slow relays no longer mean an empty feed.** A first visit to Articles or Polls could say nobody had posted, while Satori was still asking. It now keeps loading.
- **Notifications light the dot at once after you sign in again.** Until the server restarted, they could take up to 15 minutes to.
- **Words of a deleted post** no longer linger in Notifications.
- **YouTube videos play in the post.** Pressing Play did nothing since 0.9.0.
- **"Check again" and "Retry"** under slow replies, comments and profile posts work. They used to put a second copy of the page inside the first.
- **New stays New.** Filtering notifications by kind or time counted as another visit, so everything moved to Earlier.
- **Large photos taken upright** on a phone no longer lie on their side.
- **Links to other files on media servers,** such as PDFs, stay links instead of becoming an empty picture.

## [0.11.0] - 2026-12-16

Attestations, desktop's Settings, columns and composer, and a page for who you follow and mute.

### Added

- **Settings in tabs** (#32): Feed, Posting, Relays, Wallet, Appearance, Privacy and Data, as on desktop and Android. Wide screens show them as tabs; on phones Settings opens on the list of groups, and Back goes to it. New here: which kinds of posts your feed shows and hiding machine notes, filter patterns, spam signals with the people held back for repeating themselves, the trust and notification switches, the undo window, public bookmarks, your relay list with read and write per relay and how fast each answers, private relays, direct-relay exemptions, zap presets and instant zap, text size from 90% to 150%, list backup and restore, the feed history window, the media cache and a store rebuild. Settings that sync between apps sync from here too.
- **Columns on wide screens** (#33), as desktop has them. The strip's Columns button turns Home into a row of columns, each as wide as the reading column, and the row scrolls sideways. A column is a feed with its own source menu, type tabs, paging and new posts pill, or Notifications, or Search, and each changes in place. The strip's + opens a menu to add a feed column, Notifications or Search, or a feed of a hashtag or relay; a new column is scrolled to and washed for a moment, and a hashtag or relay that already has a column is shown instead of added twice. While columns are on, the strip leaves out Home, and Search and Notifications once they have a column. The first time, you get Follows, Articles and Notifications. Up to six, each with a × to close it, and they're kept for next time. Phones have no columns: there the first feed column is Home.
- **The composer's tabs** (#36): Post, Photo, Video, Poll and Article, each publishing its own kind. Switching tabs keeps what you've typed, drafts keep their tab, and a blank composer offers "Resume draft" for the newest one. A bar under the field holds + Attach media, GIF, Schedule, Save draft and a vermilion Publish. GIFs come from nostr.build's GIF service, through this server, in builds that have the service's key.
- **Network** (#39), in your menu: who you follow and who you've muted, with their counts, and Mute, Unmute and Unfollow on each row. The muted accounts list moved here from Settings.
- **Attestation cards.** An attestation (kind 31871, as Attestr and others publish them) shows its status in words and a shield (Valid, Invalid, Revoked or Verifying), "Bob's claim. Satori hasn't checked it." with where Bob sits in your network (nothing for people you follow), the dates it is valid between, the post it is about as a quote or a link to the person, and Bob's reason. Satori checks nothing itself, and the card says so.
- **What people say about someone**, on their profile under the about text: "2 people in your network vouch for Alice", up to three of their attestations, and the rest behind "3 more from others" with Show and Hide. It counts people, not attestations, and it only appears when someone has said something. It finds attestations about the person, their profile and their recent posts, and newer versions of each, so a withdrawal that names nothing still replaces what it withdraws. It asks the relays the profile already uses, and works without JavaScript.
- **Vouch for someone.** A profile's ⋮ menu has "Vouch for Alice…", a page with an optional reason. Later you can withdraw the vouch, or say their key was compromised, which asks you to confirm first because apps like Nevermore warn that person's followers. Each one replaces the last, so everyone who saw your vouch sees the change, and the profile shows your current word on them first. Vouches follow the draft Attestation NIP, so Attestr, Amethyst, Ditto, Feather and Nevermore read them. It works without JavaScript.
- **Attestr's relay, if you want it.** Settings, Feed, under Trust, can turn on Attestr's relay, which collects attestations from public relays: profiles look there too and your vouches go there as well. It's off by default, since each profile you open would tell that relay whose attestations you're looking at.
- **Attestr links open in Satori.** An `naddr` link now tries the relay it names first, then the author's relays, so attestations kept only on their own relay open.

### Changed

- **Built on Satori 0.20.0's core.** Zap notifications and the hidden list name the person who zapped, not the zap service.

### Fixed

- **Signed actions say how they went again.** Signing with a browser extension hid every answer that came after it, so a post's status line and Undo never showed. This was broken in 0.10.0.
- **Only notes are replies.** A card of another kind that names a post, such as an attestation, no longer says "Replying to".
- **Profile buttons fit on phones** (#41): Follow, Message and the menu get their own row under the name instead of squeezing it.

### Security

- **Restoring a backup re-signs only your lists.** A restore signs each event again, so it now takes only follows, mutes, relay lists and bookmarks that are yours and correctly signed. Before, a file that merely claimed your key, or held a profile or a deletion, could have been signed again.
- **Links from other sites can't change a column.** Changing a column's source is a link, so it now has to come from Satori's own pages, as every form already does.

## [0.10.0] - 2026-12-12

Satori for the web looks and works like Satori for desktop, following the design the apps share.

### Added

- **The post menu**, under ⋮ at the end of each post's header or a right-click anywhere on the post (Shift+right-click keeps the browser's menu): Copy text, Copy post ID, Copy link, Copy JSON, Mute thread, then Mute author on other people's posts, or Pin to profile and Delete on yours. Copies go straight to the clipboard, and a browser that can't copy opens a page with the text ready to select. Where a pointer can hover, the ⋮ shows on hover and focus; on touch screens it always shows.
- **Reply counts** beside the reply button, the only count a post shows.
- **The chevron** at the end of a post's buttons opens who reacted, zapped and reposted, beneath them.
- **A verified tick** after a name whose NIP-05 address checks out.
- **Home's source and type.** The feed's title is its source, Follows, a hashtag or a relay, with a menu of the ones picked before and fields for a new one. Tabs under it pick the type: All, Notes, Articles, Photos, Videos or Polls. Relays can't be filtered by type yet, so the tabs are greyed out there.
- **The new posts pill.** New posts no longer need a reload: "↑ 3 new posts" appears at the top of Home, and a click brings them in. Right-click it to hide it until Satori restarts or for good, and Settings, Feed brings it back.
- **Back to top**, a round button at the bottom right once you're a few posts down. On phones, Home leaves it out, as Android does.
- **Threads nest.** Replies nest to depth 3, each with a rail to its parent, dashed at the top when the parent isn't the post directly above. Deeper replies fold behind "2 more replies", which opens in place. Muted, spam and out-of-network replies sink below the rest, and replies from outside your network start collapsed.
- **A reply box** pinned to the bottom of each thread answers the opened post, with the same undo window as any post. Threads show reply counts too.
- **Tall pictures** are limited to a portrait shape in feeds, with a note saying how much is hidden, and show in full in the opened post, where pictures are never cropped to squares.
- **An ALT badge** on pictures that have a description opens it in place.
- **Videos keep their size** while they load: the shape their post gives, or 16:9. A tall video narrows instead of growing past the column.
- **How to pay someone.** Profiles show the zap address with "click to copy", then the person's other payment targets (NIP-A3) in three columns, each with its mark: Monero, Scruple, Bitcoin and the rest, with test networks labelled and Scruple addresses that fail their checksum left out. A target opens a card with a QR code of the address, the address itself, Copy and Open in wallet. The cards work without JavaScript.
- **Notifications filter by time and kind.** A "7d ▾" picker chooses 24 hours, 7 days or 30 days, and a chip for each kind in that time (Replies, Mentions, Reactions, Reposts, Quotes, Polls, Zaps) shows its count and filters to it. At the foot, "12 hidden, see why" lists what your trust and spam settings held back, each with the reason and Show anyway for this session.
- **The zap sheet.** "Zap an amount" in a post's menu opens desktop's sheet: a big amount field, preset pills that fill it (yours, or 21 to 5,000 sats), your recent amounts, a message, an anonymous zap switch, and the author's other ways to pay, which stay useful with no wallet connected. "+ Save preset" keeps an amount and its message, and Edit presets takes them away. Turn off "Instant zap on tap" there and the bolt opens the sheet instead of sending 21 sats.
- **Edit profile**, on the right of your own profile: picture, banner, name, display name, about, website and NIP-05. Fields another app added stay as they were.
- **Confirmations are dialogs**, with a question, a sentence and a button that says what it does ("Delete post", "Delete draft", "Disconnect wallet"). They work without JavaScript too, so deleting a post always asks first.

### Changed

- **Desktop's icon strip.** On wide screens the labelled sidebar is now desktop's narrow strip of icons, right beside the page and centred with it: your avatar, then Home, Search, Notifications, Messages and a vermilion pencil for New post, with a vermilion bar beside the current screen. The page has no side lines, and your menu opens beside the strip, with Sign out in vermilion.
- **Posts take desktop's layout.** No lines between posts, only space. A small avatar sits inline with the name, the time goes to the right, and the text runs from the post's left edge. "Replying to" moves under the name, quoted posts nest with a rail on the left instead of sitting in a bordered card, and "Show more" is a quiet line under the fade. In a thread the opened post loses its card too, keeping only its larger text, and the page is called Thread.
- **Notification rows** follow desktop's: a glyph for what happened (a speech bubble, the reaction's own emoji, a bolt), then the avatar, the name and "replied" or "zapped 21 sats", then "On your post" with your words, then a reply's own words with its buttons.
- **Built on Satori 0.19.0's core.** Threads find replies to replies however deep they go, and look on the author's relays too. Undo repost takes a repost back. Drafts sync more reliably and say when your relays can't be checked. Relays that were down reconnect, comments name the post they answer so other apps place them right, two quick changes to your follows or mutes no longer lose one, and search skips relays that can't search.
- **Loading looks like desktop's**: where posts, replies, comments or notifications are on their way, four quiet placeholder rows (a circle and three bars) stand in for them, with no motion. Screen readers still hear "Loading posts…".
- **Search** follows desktop's: the field with a vermilion Search, then Posts and People tabs. People are one line each (a small picture, the name, the NIP-05 address) under "From the profiles your relays have sent", and the tab stays as you type.
- **Profile headers** follow desktop's: on a panel, a large avatar beside the name, a ✓ before a verified NIP-05 address, and the npub with "click to copy".
- **"‹ Back · Title".** Every page below Home starts with a Back link and its name. Back returns to the page you came from, with its place kept, and on a page opened from a link it goes to Home. On phones, the tabs' own screens keep your avatar.
- Messages that pass on the core's own words now read as sentences.
- helm.js is updated from 0.16.0 to 0.18.0, for copying to the clipboard, right-click menus that stay open on Linux and macOS, a start-up fix, and Back links.
- **Links in posts** are muted and underlined, turning vermilion on hover, as desktop's are. Vermilion links were under the contrast bar in the light theme.
- **Accessibility pass.** Primary buttons meet AA contrast in dark mode, radios show a focus ring, text fields show focus with an ink border, pictures without a description are still named, and the zap button says when you've zapped. Small text stays at 12px or more.
- **Narrow screens and large text.** Nothing scrolls sideways at 320px with large text: closed menus take no room, the menus under a post stay on screen, replies indent less, and long names truncate.
- **Errors** for comments and bookmarks gained a Retry button, and an empty thread says "No replies yet. Be the first."
- **Back to top** shows with reduced motion on, without the fade.

### Fixed

- **Quoted posts named their author by key** when the author's profile was already known but no relay sent it again in time. Pages now use the profiles Satori holds before asking the relays.
- **Reposts that only name their post.** Some apps send a repost without the post inside it, just its id. Those showed "Satori can't show kind 6 yet" under a wrong "Replying to" line. Satori now fetches the post and shows it under "Bob reposted", reposts of other kinds (kind 16) included, and a post reposted several times shows once.
- **Pictures on networks with broken IPv6.** Since 0.9.0's in-process transport, a connection tried only the first address a name gave, so pictures, uploads and GIFs could fail where IPv6 is broken. Every address is tried now, IPv4 and IPv6 in turn.
- **A relay you allow at home stays a relay.** Allowing a relay on your own network also let pictures in other people's posts reach that machine. Only relay connections are exempt now; every picture and file fetch is screened.

## [0.9.0] - 2026-12-11

Satori for the web is now the Rust server alone. It catches up with the TypeScript app on everything that matters (messages, Tor, media, search, every kind of post, drafts, the wallet and Docker), and the TypeScript app is retired.

### Removed

- **The TypeScript app**, which stays in Git history. Nothing is imported from its data folder: it all refills from your relays, except the old app's local drafts and scheduled posts. The Start9 package still runs the TypeScript app until a later release moves it to the Rust server.

### Added

- **Messages** (NIP-17), with Inbox and Requests: people you follow or have written to are in the inbox, everyone else waits as a request. Older NIP-04 messages show too, read only. Start a conversation from a profile's Message button or from an npub. Decrypted messages stay in memory and never reach the disk.
- **Tor**, in Settings > Privacy: Off, Balanced or Strict, each explained. Relays, your bunker, your wallet and every fetch follow it, and `.onion` addresses always go through Tor. Set `TOR_SOCKS` to point the server at a Tor proxy.
- **Pictures and videos** in a gallery under each post. Videos play through the server, with seeking, so your browser never contacts the media host. A picture whose Blossom server is gone comes back from another of the author's servers, checked against its hash (NIP-B7).
- **Uploads** from the composer to your media servers, which Settings > Relays can change.
- **Search**, with `#tag`, `by:`, `p:`, `has:image`, `site:`, `since:` and `until:`. People come first, then posts. Search relays can be changed in Settings > Relays.
- **Browse a relay**: its name and description from its NIP-11 document, whether it's paid or asks you to sign in, a star, and its timeline.
- **A card for every kind of post**: pictures, videos, files, voice notes, podcasts, code, polls, zap goals, highlights, articles, wiki pages, custom NIPs, listings, repositories and calendar events. Polls take votes, events take RSVPs, and articles open to read in full. A kind Satori doesn't know shows its description (NIP-31). Content warnings veil any kind.
- **Comments** (NIP-22) on everything that isn't a note, held for the undo window like posts.
- **Drafts** (NIP-37). The composer saves as you type, and Save draft also syncs the draft to your relays, encrypted. Undo puts a post back in Drafts. Drafts opens notes, replies and quotes in the composer, and shows other kinds read only.
- **Bookmarks** and **Lists**, with a list's private members decrypted through your signer.
- **Docker**: `docker compose up -d --build` runs the server with a Tor sidecar, which publishes it as a `.onion` (with optional client authorization) and is the proxy Settings > Privacy uses. The image is the server alone, running as an unprivileged user, with its data in a volume.
- **A wallet**, through Nostr Wallet Connect, on its own page and in Settings. It shows the wallet's name and balance, and zaps pay through it. A wallet relay on a private network asks before Satori connects to it.

### Changed

- Zap buttons link to the Wallet page until a wallet is connected, instead of staying dim.
- Zap failures say what went wrong in plain words.

### Fixed

- A connected wallet, and the marks on posts you've zapped, now come back after the server restarts.
- Podcasts with an `audio` tag play, all-day events show their days instead of the day after they end, and an RSVP replaces your earlier answer instead of adding a second one.

### Known gaps

- WebLN, paying zaps with a browser extension's wallet, isn't back yet. Connect a wallet with Nostr Wallet Connect instead.
- The composer writes notes, replies and quotes. Drafts of other kinds, written in another app, show read only.
- Bookmark sets other than your main bookmarks can't be browsed yet.

## [0.8.0] - 2026-12-11

The Rust foundation: a new server in `server/`, built on satori-core, the engine Satori for desktop runs. It covers what you need every day. The TypeScript app is unchanged and keeps running beside it until 0.9.0 replaces it.

### Added

- **Sign-in** with a bunker link, a code for your signer app to scan, or a browser extension. The server never sees your key. The first account to sign in claims the server, or `SATORI_OWNER` names who may.
- **Home** shows the people you follow, newest first, and keeps loading as you scroll until it reaches the end of their history, where it says you're caught up. Long posts fold after about 12 lines.
- **Threads** show the earlier posts, the opened post and its replies as one list.
- **Profiles** show the banner, bio and pinned posts, with Follow, and Mute in the ⋮ menu.
- **The composer** writes new posts, replies and quotes. `@` completes people you follow and `:` completes emoji. A post waits out an undo window with a countdown, and can be scheduled minutes, hours or days ahead.
- **Buttons under posts**: reply, react, zap, repost or quote, and add to a list, plus Delete on your own posts. Each changes at once and settles when the server answers. A repost can be undone, during its undo window or after.
- **Notifications** list replies, mentions, quotes, reposts, zaps and poll votes, with the post each one is about. A dot on Notifications lights as soon as someone mentions you.
- **Settings** for your account, muted accounts, words and hashtags, and the theme.
- Posts hidden by a muted word, hashtag or thread show why, with Show.
- Everything works without JavaScript. With it, helm.js and hext.js make it quicker, and they're still the only scripts.

### Known gaps

- DMs, Tor, media, search, the content cards, drafts, the wallet and Docker come in 0.9.0. Zap buttons stay dim until a wallet can be connected.

## [0.7.2] - 2026-12-07

Satori now ships helm.js 0.16.0, up from 0.14.4. It brings the fixes from helm.js's first full audit. Nothing else changes.

### Fixed

- A quick second click can no longer skip a confirmation, such as the one before deleting your own post.
- Leaving a page now stops its polling and infinite scroll. Before, they kept running in the background after each move within Satori.
- Going back or forward no longer shows posts twice in a feed.
- helm.js no longer leaves its internal names on the page, where other scripts could overwrite them.

### Changed

- helm.js 0.16.0 can also show back-to-top pills, open menus on right-click and handle keyboard shortcuts. Satori doesn't use these yet. They're for the One Satori design, which comes in a later release.

## [0.7.1] - 2026-12-07

A maintenance release that brings the dependencies and Node up to date. Nothing about how Satori works has changed.

### Changed

- Node 22.18 or newer is now required, up from 22.6. Node runs the TypeScript without the `--experimental-strip-types` flag from that version on, so the flag is gone from every script. The Docker image moves to Node 26, the current LTS.
- nostr-tools is updated to 2.26 and ws to 8.23. TypeScript 7 now does the type checking.

### Security

- The SOCKS library that carries traffic to Tor depended on a version of `ip-address` with several advisories, including ones about telling private addresses from public ones. Satori's own SSRF guard never used it, and the SOCKS library only parses the address of your own Tor proxy with it, so the practical risk was low. It is updated to the fixed version anyway.

## [0.7.0] - 2026-08-01

### Added

- Relays introduce themselves (NIP-11). Every relay can serve an identity document - name,
  description, and what it requires and supports - and Satori now reads it. The Relays settings
  rows show each relay's name with auth/paid chips where declared, the browse picker and a
  relay's timeline header lead with the relay's own name and description, and search got its
  first capability gate: a relay whose document lists supported NIPs without NIP-50 is skipped
  by search queries (it would never answer) and its settings row says so. Documents are fetched
  over the same guarded, Privacy-Mode-aware path as everything else, cached for a day, and a
  relay without one just stays a bare URL.
- Unknown event kinds explain themselves when they can (NIP-31). An event Satori can't render
  used to show only "Unsupported event" and a kind number; when the author attached an `alt`
  summary, that text now speaks for the event - in the fallback card and in embeds - so the
  frontier card tells you what the thing is, not just that we can't draw it.
- You can delete your own posts (NIP-09). Every post of yours - notes, articles, pictures, any
  kind - now carries a small trash glyph at the end of its action row. Clicking it arms an inline
  confirm (nothing is signed yet); confirming publishes a deletion request to your relays and the
  post disappears from your own views immediately. Relays that honor deletion requests drop the
  event; ones that don't can keep serving it to others, which is nostr's deal, not ours.
- Deletion requests are honored when reading. Satori never asked relays about kind:5 at all, so a
  deleted event rendered forever, including from its own half-hour caches. Deletions now take
  effect three ways: any deletion arriving in a normal query is recorded on the spot, a cheap
  background check asks about the events just fetched (remembered for 30 minutes, so repeat views
  cost nothing), and recorded deletions persist across restarts. Only the author's own deletion
  counts - someone else publishing a deletion request for your event has no effect, checked both
  on the way in and at render. A side effect worth having: reactions you retracted can no longer
  sneak back in when engagement state is rebuilt from relays.

### Fixed

- Wiki topic slugs now follow the NIP-54 rules. The old normalization flattened everything to
  ASCII, so a Japanese or Cyrillic topic collapsed to an empty slug, and punctuation became
  dashes where the spec removes it ("what's up" is "whats-up", not "what-s-up"). Non-Latin
  titles work now, and new slugs match what other wiki clients produce. Articles published
  under an old mangled slug are still readable; links to them just normalize to the correct
  form now.
- Liking an article survives a session restart. Reaction state rebuilt from relays keyed your
  addressable reactions by their event id instead of the article's address, so the heart showed
  empty and clicking it published a second like instead of retracting the first.
- Poll tallies can't be inflated by a crafted vote. On a single-choice poll only the first
  response tag counts now, and duplicate response tags in one vote collapse to one - previously
  a single event could add arbitrarily many votes to its options.
- Highlights with commentary render the commentary. The NIP-84 `comment` tag was ignored
  entirely; it now shows as the highlighter's words above the quoted passage, the way the spec
  wants it (a quote-repost shape). The source citation also prefers the url marked `source` and
  never cites a `mention`-marked url from the commentary as the source.
- Picture posts (kind 20) only accept images, as the spec requires. The composer's file picker
  is shared with notes (which do take video), so a video reaching the picture route is now
  rejected with an explanation instead of being published in an event kind that means "image".
- Replying to a picture, video, or comment whose details couldn't be fetched no longer falls
  back to a plain kind:1 reply, which NIP-22 forbids on those kinds. The reply stays a proper
  comment with the best scope we have.
- Hex ids and pubkeys are lowercased where they enter from other people's events. An uppercase
  p-tag in your follow list silently matched nothing in relay filters (that follow's posts just
  never arrived), and replying under a parent with uppercase tag values republished them
  verbatim into the new event.
- Sealed DMs verify the seal's signature (NIP-59). The seal is the only signed layer of a
  gift-wrapped message, so it's what actually proves the sender; both the bunker and the
  extension decrypt paths now check it instead of trusting the decrypted shape.
- Toggling a follow, mute, bookmark, or pin can no longer wipe the list it lives in. When none of
  your relays answered the "what's my current list" read in time, an empty result used to look
  identical to "you have no list yet", and the toggle would publish a one-entry list over your real
  one. The two cases are now told apart: a read that timed out empty is treated as unknown, the
  toggle is refused with an error instead of guessing, and trying again re-reads. A genuinely empty
  list (your relays confirmed there is none) still lets a first toggle create it.

## [0.6.4] - 2026-08-01

### Changed

- Relays that refuse to serve reads are now noticed and routed around. Write-only blast relays
  (sendit and friends) show up in lots of people's relay lists, and the feed router used to keep
  querying them anyway: every request was denied, and every follow assigned to one silently lost
  half their redundancy. Satori now learns a relay is read-dead two ways, from traffic it already
  sends: the relay explicitly refuses a request (remembered for 12 hours), or its track record
  shows it never delivers and never finishes (the blast-relay signature). Read-dead relays are
  dropped from feed routing, single-note lookups, and profile fetches, and the people routed to
  them move to their real relays instead. Quiet-but-healthy relays are unaffected, and your
  private relay is never demoted, so Only mode keeps working while it waits for you to
  authenticate. Auth-walled and paywalled relays we can't read get the same treatment, which also
  quiets the repeated authentication errors in the logs.
- Authentication log lines now name the relay. "no background auth signer" told you something was
  declined but not what; the log now reads like "NIP-42 declined for wss://relay.example: not one
  of your relays", so you can tell a deliberate privacy refusal from a real problem at a glance.

### Fixed

- Adding an auth-required relay to your relay list now takes effect immediately. The set of relays
  Satori is willing to authenticate to was only computed at login, so a relay added in Settings
  would not be authenticated to until the next restart. Editing or restoring your relay list now
  refreshes it on the spot.

## [0.6.3] - 2026-07-09

Performance release: a full review of the hot paths, then fixes across the board. No new features,
everything just gets faster and leaner.

### Changed

- Pages and partial updates are now gzip-compressed on the wire. Feed and thread HTML shrinks to a
  fraction of its old size, which matters most over Tor and .onion where every navigation was paying
  full price.
- Looking up a single note (a quoted note, a thread parent, an /e/ link) returns as soon as any relay
  produces it, instead of waiting for the slowest relay in the set to answer. Misses still wait out
  the full window before giving up, so nothing is declared absent early.
- People with no published relay list no longer slow you down. Satori now remembers "asked, found
  none" for an hour instead of re-asking the indexers on every profile view, reply, and embed that
  touches them.
- Quoted articles and wiki pages in the feed are cached like quoted notes already were, so revisiting
  a feed stops re-fetching the same article from relays every time.
- Styles and scripts revalidate with ETags: an unchanged file is a tiny 304 now, not a full
  re-download on every hard load.
- Best-effort fetches keep their short time budget under Tor (doubled, not replaced by the 12-second
  default), so embed previews fail fast to their fallback link instead of stalling the page.
- Notifications and search open faster on a fresh session: the list lookups (mutes, bookmarks, pins)
  run alongside the main query instead of one after another.
- Zap notifications got cheaper to render: each receipt's signature is verified once and remembered,
  instead of re-verified several times per page and again on every bell poll.
- Profiles with content filters fill in one bigger fetch instead of several back-to-back ones, the
  same way the feed already does.
- Relay-list discovery for large follow sets is split into chunks, so relays that cap filter sizes
  can't silently drop authors from the lookup.
- Assorted per-page rendering work got cheaper: repeated escaping, rebuilt icons, double-parsed
  article cards, and word-counting whole article bodies per card.

### Fixed

- The Tor sidecar could no longer join the Tor network. The prebuilt image it used
  (dperson/torproxy) had not been updated since 2020, and a Tor that old no longer recognizes
  enough of the network's directory authorities to validate the consensus - it hung at 30%
  bootstrapped, logging "Consensus not signed by sufficient number of requested authorities",
  and .onion relays, Privacy Mode, and the hidden service went dark with it. The sidecar is now
  a small image of our own (tor/) on Alpine's current Tor; rebuild it with
  `docker compose build --no-cache tor` to pick up future Tor releases. Existing .onion
  addresses, keys, and client authorizations carry over unchanged.
- The avatar cache no longer grows past its size cap. Files written just before a restart could
  become invisible to the cache's bookkeeping and pile up forever; startup now cleans up those
  leftovers and the books stay balanced.
- Replying to someone who shares a relay with you no longer logs that relay as rejecting the reply.
  The shared relay was sent the event twice (once as yours, once as theirs) and the duplicate was
  counted as a failure.
- A note whose link is followed by a long run of closing brackets no longer freezes rendering.
  Malformed or malicious text shaped like that could stall the server for seconds.
- Pending cache writes hit disk within a minute even during constant activity, so a crash loses at
  most the last minute of learned data (seen relays, profiles) instead of a whole session's worth.
- Expired events are now honored on read (NIP-40). An event carrying an expiration timestamp in the
  past is dropped at fetch time everywhere (feeds, threads, embeds, live subscriptions), and cached
  events are re-checked so one can't linger past its expiry mid-session. Satori already wrote the
  tag where the spec calls for it (synced drafts); now it respects everyone else's too.
- Draft-relay lists (NIP-37, kind 10013) are read the way the spec writes them: encrypted. The
  relay set you designate for private drafts lives NIP-44-encrypted in the event's content, and
  Satori was only reading plaintext relay tags - so a list published by another client parsed as
  empty and synced drafts fell back to your public write relays and the indexers, leaking their
  existence to relays you'd routed around. Bunker sessions decrypt it directly; a NIP-07 session
  decrypts it in the same browser batch that already unlocks your drafts. Plaintext tags still
  work as a fallback. Draft reads also now use the own-data policy, so a private relay in Only
  mode can't hide wraps that live on your designated draft relays.

## [0.6.2] - 2026-07-07

### Fixed

- The feed no longer comes back empty after your computer sleeps. When a laptop suspends, its
  connections to relays die quietly, and Satori kept trying to use those dead connections after you
  woke it back up, so pages loaded blank and Private relay's Fetch missing pulled nothing from your
  normal relays. Satori now notices the gap and reopens fresh connections as soon as you're back, so
  the feed fills in like usual.
- Private relay in Only mode with Fetch missing on now fills every gap in a batch. Opening a set of
  bookmarks would stop short if your private relay held even one of them, leaving the rest blank. It
  now fetches whichever ones your private relay is missing from your normal relays.

## [0.6.1] - 2026-07-06

### Fixed

- Article timelines are ordered by publish date again. Long-form posts (articles, wikis, custom NIPs)
  carry two dates: when they were first published and when they were last edited. The timeline was
  sorting by last edit, so when someone re-saved or re-broadcast a batch of old articles those posts
  jumped to the top of the feed while still showing their original dates. You'd see a run of a
  year-old, then months-old, then recent posts from one person before everyone else appeared in order.
  Feeds and profiles now sort long-form posts by their publish date, so they land where their dates
  say they should. Regular notes are unaffected.

## [0.6.0] - 2026-07-06

### Added

- Private relay. In Settings > Relays, point Satori at one personal relay of your own (an aggregator,
  outbox, or blaster) by ws://, wss://, or .onion URL. A live status line tells you whether it's
  reachable and serving. Turn it on with Enable, then set Read and Write to
  Add or Only: Add uses it alongside your normal relays; Only routes exclusively to it, skipping the
  outbox and your NIP-65 relays, so your whole feed and posting run through a relay you control. It
  stays private, never added to your published relay list. Private relays that require NIP-42 auth work
  on both signing families: a bunker login authenticates itself; with a browser extension you click
  Authenticate once (a prompt appears when it's needed). In Only mode, an off-by-default Fetch missing
  toggle fills gaps from your normal relays (a non-follow's profile, a quoted note, reply avatars) so
  pages aren't blank; your own mutes, follows, and relay lists always read completely.

### Changed

- Following feeds route around dead relays. Satori already tracks which of your follows' relays actually
  return notes; it now uses that when choosing which relays to read from. A relay that always comes back
  empty loses its place to one that delivers, and a follow whose relays get crowded out is read from
  their own relays instead of the shared indexers. The result is fewer missing notes and less time spent
  waiting on relays that have nothing for you.
- The Relays settings tab is now a two-pane hub: a left sidebar (General, DMs, Search, Private) with the
  chosen section on the right, one URL each (/settings/relays/dm, and so on). Search relays moved here
  into Relays > Search, so the separate Search settings tab is gone (its old URL redirects).

### Changed (defaults)

- Pictures now has its own timeline by default. The header switcher shows a Pictures entry (picture
  posts from the people you follow), so you can keep pictures out of your main feed but still browse
  them in one place. Turn it off in Settings > Content if you don't want it.

### Removed

- The Followers timeline. The header switcher now lists Following plus your promoted content-type
  timelines; the "who follows you" view has been dropped from it.

### Fixed

- Bookmarks and pins now remember the note's author and where it was seen, not just its id, so they
  still load later even after the note leaves the relays you saw it on. Bookmarks saved before this
  update stored only the id, so some of them may not load; the Bookmarks count now reflects what
  actually loads instead of the raw number saved, so it no longer claims more than you can see.
- Picture posts that also carry the image URL in their caption no longer show the image twice: the
  caption renders as text and the picture shows once.
- Relay trust score chips in Settings load reliably again, fetching as soon as the list renders. They
  also resolve correctly while a private relay is routing reads, since trust lookups always go to the
  scoring provider's relays.

## [0.5.0] - 2026-07-03

### Added

- Custom timelines. Any content type in Settings > Content can be given its own entry in the header
  switcher, showing that type from the people you follow. So you can, for example, keep Pictures out of
  your main feed but still have a Pictures timeline, or add a Custom NIPs timeline. It's the third
  checkbox ("Own timeline") next to Feeds and Profile. Articles is on by default, which is the old
  Longform tab, now just one of these timelines.
- Per-post relay targeting on the Poll, Article, and Picture composers, matching Notes. A
  globe toggle reveals your write relays as chips (all checked by default) plus a one-off
  "wss://…" field, so you can send a post to a chosen subset of relays instead of all of
  them. Empty selection still means all your write relays (never nowhere). Works on both
  signing families (extension and bunker).
- Scheduling on the Picture composer: pick a future time and the daemon broadcasts the
  picture then, even with your browser closed, via the same sweep that already handles
  scheduled notes and articles. (Polls stay non-schedulable by design: a poll's end time is
  baked in when it's signed, so a scheduled poll would arrive already counting down.)
- A page `<meta name="description">`.
- A `feedRecovery` counter at the login-gated `GET /metrics` (landings, notes surfaced, notes
  recovered by the slow-relay backfill, and the recovery rate) so the feed-reliability work can be
  measured and tuned on real numbers instead of estimates.

### Changed (defaults)

- "Load nostr videos inline" now defaults ON, so the timeline shows real video frames out of
  the box (a first-frame fetch to the video host, no different from any media load). Turn it
  off in Settings to keep the no-fetch play facade. YouTube is unaffected (always its own
  facade), and Strict privacy mode still suppresses video regardless.

### Changed

- Renamed the "Appearance & Behavior" settings tab to "General".
- Each Settings tab now has its own URL (`/settings/relays`, and so on), so a reload keeps you on the tab
  you were on and you can bookmark or link straight to one. Before, every tab lived at `/settings` and a
  reload snapped back to General.
- Settings > Content is easier to use. The content-type toggles now save the moment you flip them (with a
  quiet "Saved ✓"), so there's no Save button to hunt for; the keyword/regex filter keeps its own Save, since
  you don't want that saved mid-typing. The type list shows the common types (Notes, Polls, Articles,
  Pictures, Videos) with the niche kinds behind a "Show more" toggle, so it stays compact as more are added.
- Minor visual polish across the settings tabs (tidier button sizing, a clearer "Show more" toggle).
- The following feed is faster to first paint and more complete on slow connections. The
  landing now paints on a tight deadline (whatever the fast relays return), while the
  off-feed new-notes poll searches harder, on an adaptive per-relay timeout learned from how
  each relay actually responds, and folds any slow-relay notes it catches into a buffer that
  the "N new notes" indicator counts and the feed then renders. So a followed author whose
  notes live on a slow or laggy relay surfaces within seconds instead of being dropped, and
  the indicator can no longer promise notes the feed then fails to load. Observation-only
  groundwork for this shipped in 0.4.2; this turns it on. The per-relay timeouts self-calibrate
  to how each relay actually behaves - notably, they now bail out fast on relays that
  consistently deliver nothing for your feed instead of waiting on them - and keep adapting as
  your follows move relays around.
- Compose UI consistency across all four composers: the action bars are now a matching
  rounded card; the schedule and relay-picker sections carry their own panel background so
  they look the same in the in-feed modal and on the full `/compose` page; the type pills
  (Note · Picture · Poll · Article) get consistent spacing off the first field; and the
  Article composer's section spacing, button order, and foot now match the other tabs. The
  Article schedule (clock) icon also picks up the same muted color as the others.
- Bumped the bundled helmjs to v0.14.4. No API changes, all passive hardening we benefit from:
  a fix for `h-sync="abort"` letting two concurrent requests slip through (helps search-as-you-type
  and the feed poll), an `IntersectionObserver` leak fix for non-`once` intersect triggers, and a
  bound (cap 50) on the `h-prefetch` speculative cache. Its new security note (untrusted HTML in a
  swap can smuggle live `h-*` directives) does not affect us: all rendered content goes through the
  `SafeHtml` escaping helper and the markdown/asciidoc parsers honor no raw-HTML passthrough, so
  user content can never become a live element.

### Fixed

- Recipes and other gated posts no longer show up as podcasts. Kind 54 is used both for podcast episodes
  and, in the wild, for lightning-gated content with no audio (zap.cooking recipes and the like), so a
  Podcasts timeline or feed could surface a recipe rendered as a playerless podcast. A kind:54 event is now
  treated as a podcast only if it actually has an audio track; the rest are dropped from feeds, timelines,
  profiles, and relay browsing.
- Zap notifications are now validated instead of trusted. A kind:9735 receipt's zapper name and sats
  come from an embedded zap request that anyone can forge in a receipt addressed to you, so a fake
  "Jack zapped you 1,000,000 sats" was possible. The embedded request's signature is now verified and
  its target checked against the receipt; the amount is taken from the paid invoice (authoritative). An
  unverifiable zap shows as an anonymous "someone zapped you N sats" with the real amount, never a
  spoofed name. (Found in a NIP-57 read-side audit.)
- Trailing punctuation after a link no longer becomes part of the link. A URL written with normal
  punctuation, e.g. `https://nostr21.com,` or `(https://nostr21.com)`, was linked including the comma or
  paren, so clicking it went to the wrong address; the trailing characters now stay as text. Balanced parens
  inside a URL (e.g. a Wikipedia `..._(disambiguation)` link) are preserved. Applies to notes and article
  bodies (markdown + asciidoc).
- A `nostr:nsec…` (or other non-standard `nostr:` entity) pasted or quoted in a note's content is no longer
  turned into a clickable link. Previously the raw bech went into an `href` to njump.me, so an nsec (a private
  key) could be leaked to a third party on click; it now renders inert, and secret types are redacted rather
  than echoed. (Found in a NIP-21 read-side audit.)
- Edited articles (and other addressable events) no longer show twice in the longform feed or on profiles. The
  outbox fan-out merges events from multiple relays, so a stale copy and the edited copy - different event ids,
  same `d` coordinate - were both kept; addressable kinds now collapse by their (kind, author, d) coordinate,
  keeping only the newest, per NIP-01. (Found in a NIP-01 read-side audit.)
- Reply cards ("in reply to an earlier note") now resolve the parent more often. NIP-10 replies weren't
  passing the parent's author to the embed resolver, so a reply whose `e` tag had no relay hint could only be
  searched on your own relays and often failed to fill in. It now includes the parent author (so the resolver
  can use their outbox/write relays), matching how NIP-22 comment parents already resolved.
- The relay-favorite star and the Undo buttons work again. The helmjs 0.14.2 bump (in 0.4.2) had regressed
  `h-post` on bare buttons - it only bound the mutating verbs on `<form>` elements - which silently disabled
  every form-less mutation. Fixed in helmjs 0.14.3 (mutating verbs now bind on any element, like `h-get`
  already did) and re-bundled.
- Extensionless media (a Blossom hash URL) in a note now renders as the image/video it is instead of a plain
  text link. The content tokenizer classifies media by file extension, so a URL with no extension was missed;
  it now also honors the NIP-92 `imeta` `m` (mime) type, so such media groups into galleries and gets a
  lightbox like any other. (Found in a NIP-92 read-side audit.)
- Vertical short videos (NIP-71 kind 22 / 34236) with no `dim` in their `imeta` now render in portrait
  instead of defaulting to landscape - the video kind is used as the orientation fallback.
- Article topics (NIP-23 `t` tags) are now shown on the article reader as a row of hashtag chips, each
  linking to a search for that tag. They were parsed but never displayed.
- Dislike reactions (NIP-25 `-`) are no longer surfaced in notifications at all. A stranger's thumbs-down
  carries no reply/zap/conversation value and is pure agitation, so omitting it is consistent with hiding the
  like button and reaction counts. Positive and custom-emoji reactions still show (when reaction notifications
  are enabled, which is off by default).
- The thread "root" link for old, unmarked (deprecated positional NIP-10) replies now points at the true
  thread root (the first `e` tag) rather than the immediate parent.
- A `nostr:`-prefixed reference is no longer tokenized when it sits mid-word (e.g. `foonostr:...`), matching
  the existing guard on bare `npub1...`/`note1...` references; and a NIP-22 comment that quotes an event no
  longer risks mistaking that `q`-quoted event for its parent. (Found in NIP-27 / NIP-22 read-side audits.)

### Security

Isolation fixes that matter when more than one account uses the same instance, and groundwork for
multi-tenancy:

- Undo-window tokens are now tied to the session. A pending (about-to-publish) note can only be read
  or cancelled by the account that created it, not by anyone else who holds its token.
- Logging out clears only your own cached data. It used to wipe every signed-in account's decrypted-DM
  and emoji caches; it now leaves other accounts' caches alone and rewrites the on-disk DM cache without
  your messages.
- `GET /metrics` is restricted to the instance owner. Its instance-wide counters were readable by any
  logged-in user; now only the owner (`SATORI_OWNER`, or whoever first claimed the instance) can see them.

## [0.4.2] - 2026-07-02

### Added

- Per-relay latency profiling (observation only, no behavior change): Satori now records how quickly each
  relay responds to the feed queries it already runs, into a small persisted profile (`.data/relay-latency.json`,
  override with `SATORI_RELAY_LATENCY_FILE`). Nothing uses it yet; it's the groundwork for adaptive per-relay
  timeouts, so a relay that's genuinely slow can be given more time without slowing the fast majority (which
  will make following feeds more complete on slow connections/hosts). Set `SATORI_REQ_LOG=1` to see the
  per-relay timings in the logs.

### Removed

- Removed "The Commons" timeline. It was a curated trending feed backed by a single hardcoded external
  relay (`feeds.nostrarchives.com`), which ran against the goal of not hardcoding relays; it also
  wasn't pulling its weight. The tab, its route (`/commons`), the trending fetch, its cached page, and
  its empty-state quote are all gone. Following, Followers, and Longform are unaffected.

### Changed

- The header title is now a dropdown on every page, not just the timelines. On a timeline it's the same
  tab switcher as before; on any other page (Drafts, Bookmarks, Muted, Settings, a profile, an article,
  etc.) the title opens a menu showing the current page, then the timelines (Following / Followers /
  Longform) and "Browse a relay…" below, so you can jump to a feed from anywhere without going Home first.
- Bumped the bundled helmjs to v0.14.2, adding general primitives now used here: `H-Current-URL` (the
  server can tell which page an action fired from), trigger-relative `H-Retarget` (`closest`/`this`/
  `find`), and `h-dismiss` (opt-in light-dismiss for `<details>` dropdowns, close on outside click or
  Escape). Also picks up a helmjs fix where a declined `h-confirm` fell through to a native form submit.

### Fixed

- The timeline switcher and the account (avatar) dropdowns now close when you click elsewhere on the
  page or press Escape, instead of staying open. Native `<details>` don't light-dismiss on their own;
  the new `h-dismiss` attribute handles it (also applied to the draft-delete confirm).
- Fixed the composer's draft sync getting stuck on "syncing…" forever with nip07 signers. The sync ran
  as an automatic background sign, but browser extensions gate signing on a user gesture (auto-approve
  doesn't bypass that), so the background sign silently stalled and the status never cleared. Now the
  "Save draft" click itself drives the sync: the encrypt/sign/publish chain runs inside that gesture, so
  signing works and can't hang, and the status settles on "Draft saved ✓" (or "Draft saved · not synced"
  if the relay publish failed) with no second button to press. Bunker still syncs automatically and
  silently. Covers note, poll, and article drafts.
- Literal `<br>` tags in article and wiki content now render as line breaks instead of showing as
  escaped text. Authors commonly type `<br />` for spacing; the safe-subset renderer escaped it (correct
  for security) but displayed it verbatim. The bare, attribute-less break (`<br>` / `<br/>` / `<br />`)
  now emits a real line break; any `<br>` carrying attributes stays escaped, so there's no HTML injection.
- Markdown headings written in the underline (Setext) style now render as headings in articles and
  custom-NIP events: a line underlined with `=` becomes an H1 and `-` becomes an H2. Previously only
  `#`-style headings were recognized, so pasted NIP specs and READMEs (which commonly use the underline
  style, e.g. `NIP-54` over `======`) showed the underline as literal text plus a stray horizontal rule.

- Deleting a draft now collapses the row out of the list (a smooth height transition) with the count
  shown in the header ("Drafts · N"), matching the Bookmarks and Muted pages. Deleting the last draft
  shows the empty state in place instead of a blank list (it previously went blank until reload).
  Applies to both signing modes.
- Replaced the draft-delete confirmation: instead of the browser's native "are you sure" dialog, the ✕
  now reveals an inline "Delete" (a two-tap confirm) that matches the app's look, is keyboard-accessible,
  and works with JavaScript off. Clicking ✕ again cancels.
- Unbookmarking an item on the Bookmarks page now collapses it out of the list (a smooth height
  transition) instead of leaving it behind as an un-filled card. Removing the last bookmark shows the
  empty state in place (no reload), and the bookmark count now lives in the header ("Bookmarks · N")
  where it stays live. Works in both signing modes and for both note and article bookmarks.
- The Muted page count moved to the header ("Muted · N") to match Bookmarks, replacing the in-list
  "N muted" row; it stays live as you unmute (the row still collapses as before). Unmuting the last
  person now shows the empty state in place instead of leaving a blank list until reload. Bookmarks and
  mutes now share one removal path (collapse-in-place + live header count).

## [0.4.1] - 2026-07-01

### Fixed

- The composer's "Picture" mode is now reachable from the Article screen. The four compose tabs
  (Note, Picture, Poll, Article) were built in two places, and the Article page's copy had drifted:
  it listed only Note, Poll, and Article, so switching to Article dropped "Picture" from the row and
  you had to back out to Note or Poll to find it again. All four composers now render the tab strip
  from a single shared helper, so the set stays identical everywhere and cannot drift again.

## [0.4.0] - 2026-07-01

### Added

- You can now compose and post picture events (NIP-68, kind 20), not just images inline in a note. A
  new "Picture" mode in the composer (next to Note and Poll) takes a title, a caption, and one or more
  images and publishes a proper kind-20 picture post, with a content-warning toggle for sensitive
  images. Uploaded images now also record their pixel dimensions (a NIP-92 `dim` tag), so pictures and
  other media can render at the right aspect from the start. Works in both signing modes with the same
  undo window as a note. (Composing video is a later phase.)
- Git repositories (NIP-34, kind 30617) now render as a first-class addressable card instead of an
  "unsupported kind" fallback. A repository announcement gets a card in feeds and on profiles (a git
  glyph, the repo name, and description), a detail page (name, description, a Browse action for the
  repo's web page, copyable clone URLs, topics, maintainers, and relays), and a clean preview when referenced
  inline, plus like/zap/bookmark
  and NIP-22 comments keyed by the repo's address. Read-only for now (browse and reference repos);
  issues and patches are a later phase. Repositories default to showing on profiles but not the main
  feed (a per-kind toggle in Settings, like articles and wikis).
- Wiki articles (NIP-54, kind 30818) now render like an article instead of a bare "open in another
  app" link. These are collaborative, topic-slugged articles with an AsciiDoc body: Satori gives
  them the full reader (title, byline, rendered body), a card in feeds and on profiles, and a clean
  preview when one is quoted or referenced inline, plus the usual reply/like/zap/bookmark keyed by
  the article's coordinate. A pragmatic AsciiDoc renderer (headings, lists, links, quotes, code,
  images, inline bold/italic/monospace, and `[[wikilinks]]`) reuses the same escaped, no-innerHTML
  pipeline as the Markdown reader. Wikilinks render as clean links (no raw `[[ ]]` brackets) that
  navigate in-app to the same author's wiki article on that topic, styled with a dotted underline so
  they read distinctly from ordinary (solid-underlined) external links. Wiki articles default to showing on profiles but not the main feed (a per-kind
  toggle in Settings, like articles). This also fixes notes that quote a wiki article: the reference
  now shows a wiki card rather than a generic event link.

### Changed

- A thread or profile URL containing a bare hex id (for example, pasted from a client that does
  not use bech32) now redirects to its canonical `nevent` / `npub` form instead of showing an
  error or serving the raw hex, so the address bar self-heals to the app's bech32 convention.
- The reader-side relay widening (querying your own relays for an event with a stale hint) now
  also covers addressable events - articles, custom NIPs, calendar events, videos - reached
  directly (`/a/`) or as a quoted or embedded reference, not just plain notes and their threads.
- Satori now remembers which relays it has actually seen each author's events on and reuses them
  when fetching that author's notes or articles later. So an event living on a relay the author
  does not advertise in their relay list (and that carries no relay hint in the reference) becomes
  findable once you have encountered that author there, for example by browsing that relay's
  timeline. This is the read side of the outbox model, learned from experience rather than only
  from declared relay lists, and it is remembered across restarts.

### Fixed

- Browsing a single relay now shows its content across every kind you can render (articles, wiki
  articles, and the rest), not just notes and polls. A long-form-only relay - one that serves
  articles and wikis but no plain notes - previously read as an empty timeline; now you see what is
  actually there. As a side benefit this lets Satori learn (see below) which relay an author's
  long-form events live on, just by visiting that relay.
- Notes referenced by an `nevent` that carries no author and a stale relay hint (the hinted
  relay no longer has the event) no longer show "Note not found" when the note is alive on a
  relay you are connected to. Opening a thread, and loading a quoted or replied-to preview,
  now also queries your own read/write relays, not just the shared indexer relays - the
  reader-side of the outbox model. Replies hosted on your relays surface for the same reason.
- Replies and NIP-22 comments whose parent reference is not a resolvable event id (a bech32
  string in the id slot, an address coordinate, a malformed pubkey, or junk) no longer render
  a stray "↗ link" placeholder that points nowhere, and no longer trigger an internal error.
  Satori now cleanly omits the unresolvable "in reply to" context card instead.

- Write-side NIP spec-compliance pass (a multi-NIP audit of the events Satori builds and signs):
  - Replies (NIP-10) now carry the thread **root** marker and the full ancestor participant list, not
    just the immediate parent. A top-level reply is marked `root`; a deeper reply carries both `root`
    and `reply`, so other clients group your replies into the correct thread and every prior
    participant is notified.
  - Reactions (NIP-25) now carry relay + author-pubkey hints on their `e`/`a`/`p` tags and the reacted
    event's real `kind` (previously hardcoded to 1, so a like on a picture, video, or comment was
    mislabeled as a like on a note). Reactions to an addressable event (an article or other
    parameterized-replaceable kind) now also carry the required `e` tag (the specific event id,
    resolved best-effort), not just the `a` coordinate.
  - Zap requests (NIP-57) now include the recommended `lnurl` tag (the recipient's pay endpoint,
    bech32-encoded), so zap receipts can be cross-validated.
  - Synced drafts (NIP-37) now carry a NIP-40 `expiration` (90 days, refreshed on each save) so relays
    can purge stale private drafts. Your local draft is unaffected.
  - Picture posts (NIP-68) always carry a `title` tag now; if you leave the title blank it is derived
    from the caption's first line.

### Security

- The relays Satori learns from experience (see "remembers which relays" above) are screened against
  private / loopback / link-local hosts before being remembered, so a crafted event's relay hint can
  never teach the daemon to keep re-contacting an internal address.
- Private DMs (NIP-17) are now published only to the recipient's own relays, never to public indexer
  relays. Gift-wrapped messages go to the recipient's kind:10050 DM-inbox relays (and your own for your
  kept copy); if a recipient has published no DM-inbox list, delivery falls back to their declared
  NIP-65 read relays rather than broadcasting to indexers, and if they have neither the send fails
  loudly instead of leaking the encrypted wrap (and its recipient metadata) onto shared relays.

## [0.3.1] - 2026-06-30

### Added

- Custom NIPs (kind 30817) now render like an article instead of an "unsupported kind"
  fallback. These are community-authored protocol notes (NUDs): a Markdown body with a
  title and an optional list of the event kinds the NIP defines. Satori gives them the
  full reader (title, byline, rendered Markdown, and chips naming the kinds the NIP
  defines), a card in feeds and on profiles, and a clean preview when one is quoted or
  referenced inline. They get the same affordances an article does - NIP-22 comments,
  like/zap/bookmark, and reply presence - all addressed by the event's `kind:pubkey:d`
  coordinate. Custom NIPs default to showing on profiles but not the main feed (a per-kind
  toggle in Settings, like articles).

### Changed

- Your engagement state (replies, reposts, likes) now reflects correctly on every
  addressable event kind, not just articles - so a calendar event, classified listing, or
  addressable video you have already replied to or liked shows as engaged. Internally, the
  per-kind special-casing was replaced with a single "is this addressable?" check, which is
  what let custom NIPs reuse the article machinery.

## [0.3.0] - 2026-06-29

### Added

- NIP-22 comments (kind 1111) now render as a proper comment card - the comment body
  (reusing the note content pipeline) with an "in reply to <parent>" link to whatever
  it comments on - instead of an "unsupported kind" fallback. Applies wherever a
  comment is encountered (a quoted/embedded reference, or viewing one directly).
  Previously Satori only understood kind 1111 as the comment thread under an article.
- NIP-22 comments are now folded into note and picture threads: opening a note's (or
  picture's) thread shows kind:1111 comments alongside the kind:1 replies, nested by
  their NIP-22 parent. (See "Replies now follow NIP-22 on the write side" below for what
  Satori posts when you reply.)
- Per-post relay targeting: a "Relays" button (globe) in the note composer, next to
  Schedule, reveals your NIP-65 write relays as toggle chips - all selected by default
  - plus a one-off "wss://…" field, so you can post a single note to a chosen subset
  instead of broadcasting to every write relay. The picker resets to all-selected each
  time you compose, an empty selection still posts to all your write relays (never to
  nowhere), only relays in your own write set are honored, and a custom relay is
  validated (private/loopback hosts rejected). Works in both signing modes. Notes only
  for now; polls and articles still post to all write relays.
- Relay timelines: browse any relay's feed directly. The feed switcher's "Browse a
  relay…" opens a picker where you type any relay URL (or pick a favorite / one of your
  own relays); while viewing a relay you can star it to favorite it for quick re-entry.
  It's all inline - nothing in settings. Each relay opens a chronological timeline at
  `/relay?r=…`, a plain infinite-scroll feed that reuses the existing machinery (your
  per-kind visibility prefs, mutes, content filters, and Privacy Mode/Tor routing all
  apply). Favorites are stored on this server only; relay URLs are validated and
  private/loopback hosts are rejected.

### Changed

- People search dropped `nostr.wine` from its default relay set (it appears effectively dead); it
  now defaults to relay.ditto.pub, relay.vertexlab.io, and antiprimal.net. A custom search-relay
  list you set in Settings is unchanged.
- Settings cleanup: the Media servers editor (your Blossom upload hosts) moved out of the Relays
  tab into Appearance & Behavior, next to the other media settings - media servers aren't relays.
  Relay trust assertions are now always on (the per-user toggle was removed and is no longer needed);
  an operator can still disable the feature instance-wide by setting `SATORI_TRUST_PROVIDER` empty.
- Quote reposts can now be scheduled too: the quote composer gained the same clock "Schedule"
  control as notes (a quote is a top-level post to your write relays, so it schedules like one;
  replies still can't, being thread-bound). Photo/video and content-warning were already there.
- Scheduling now works for articles, not just notes. The article composer gained the same clock
  "Schedule" control: pick a future time and the daemon signs it now and broadcasts it at that
  moment, even with your browser closed. Cancelling a queued post (note or article) reverts it to an
  editable draft - an article keeps its slug so re-publishing updates the same piece. Both signing
  modes. (Polls aren't schedulable: a poll's end date is fixed when it's signed, so holding it for a
  later send would make the countdown start from compose time.) The schedule control's revealed row
  is also tidier across both composers - a "Publish on" label, an accent Schedule button, and a
  legible datetime picker on the dark theme.
- Replies now follow NIP-22 on the write side: replying to a kind:1 note still posts a kind:1
  NIP-10 reply (the spec requires this - "Comments MUST NOT be used to reply to kind 1 notes"),
  but replying to anything else - an existing comment, a picture (kind 20), or a video (kind
  21/22) - now posts a proper kind:1111 comment instead of a kind:1. A reply to a comment
  inherits that comment's root scope so it nests correctly; a reply to a picture/video is a
  top-level comment on it. This makes your replies thread properly in clients that use NIP-22
  comments (picture/video apps), where a kind:1 reply would not have shown as a comment at all.
  Works in both signing modes; the parent's kind rides along in the reply's `nevent` so the
  common note-reply path needs no extra lookup.
- Quote posts now carry a relay hint on their NIP-18 `q` tag (and a read-relay hint on
  the quoted author's `p` tag), resolved from the quoted author's NIP-65 write relay the
  same way replies already do. Previously the hint was blank, so a client rendering the
  quote had to fall back to a relay-list lookup to find the quoted note; now the quote is
  self-resolving. Behavior is unchanged when the quote already carried a hint.
- The wallet page now hides the WebLN payment method entirely when no WebLN extension
  is detected, instead of showing it with a disabled "Not detected" badge. It's
  capability-based (revealed the moment `window.webln` is present), so an installed
  extension still surfaces it - including the rare mobile browser that has one - while
  the common no-extension case (most mobile) just shows NWC.
- NIP-22 comments (kind 1111) now appear in timelines, on profiles, and in
  notifications alongside kind:1 replies - a comment is the NIP-22 equivalent of a
  reply, so it's fetched with notes and shown by default, and a comment on your post
  now lights the notifications bell. The "hide replies" setting now governs both reply
  forms (it previously only matched NIP-10 replies). The standalone "Comments" content
  toggle was removed in favor of this replies model.
- Empty timelines now use the same calm "clearing" look as the notifications page - a
  contemplative line in quotation marks over the ensō seal - instead of the old
  ensō-over-a-plain-line. Applies to the feed tabs and profile timelines (the Following
  feed already used this look).
- Conversation faces (the reply-presence avatars) now appear reliably across every
  timeline (Following, Followers, The Commons, Longform, relay timelines) and on
  profiles, not just the frequently-visited Following feed. They hydrate lazily after
  paint via a small background request, so there's no added first-paint latency - and
  they now also show under Privacy Mode (Tor), where they previously almost never did.
- The NIP-46 (bunker) connect request now sends fuller client metadata - `name`, the
  project `url`, and an `image` (the ensō icon) - so the remote signer's approval
  screen can show Satori's name and icon, not just the name.
- The "caught up" clearing (feed + notifications) now reaches older history through an
  explicit "View older posts" / "View older notifications" text link, instead of a
  hidden tappable ensō that people didn't realize they could click. A smaller ensō
  seal sits just below the link as the closing mark (and stands alone, full size, in
  the terminal state when there is nothing more to load). The "You're all caught up."
  caption was dropped - the contemplative line and the seal already convey it - and
  that line now reads inside quotation marks.
- The left header button is now a Home button (house icon, labeled "Home") instead
  of the "Notes" button, which people read as a notes feature rather than "go to your
  timeline". Behavior is unchanged: it still links to your timeline and carries the
  new-notes dot.
- `styles.css` is now minified on the fly before gzip (comments stripped, whitespace
  collapsed), cutting the gzipped stylesheet roughly in half (~35KB to ~17KB). The
  minify is string-safe and conservative (it leaves `calc()` spacing and descendant
  selectors intact), runs CSS-only (the served JS is already minified), and is cached
  by file mtime, so the source stays readable and live-editing still works with no
  build step.

### Fixed

- The Messages screen no longer mixes conversations across accounts on the browser-extension
  (NIP-07) signing path. The decrypted-DM cache is process-global, and the NIP-07 conversation
  list wasn't scoped to the active account - so a daemon used by more than one npub (your own
  multiple identities, or a trusted multi-user instance) showed every account's conversations in
  one undifferentiated list. Each NIP-07 cache entry is now stamped with the account that decrypted
  it, and every read filters to the active account - matching the isolation the bunker path already
  had. (On a multi-user instance this also closes a cross-user DM exposure on the NIP-07 path.)

## [0.2.0] - 2026-06-27

### Added

- Nostr Wallet Connect (NIP-47) as a browser-side zap payment method alongside WebLN.
  The connection string is held only in the browser and is never sent to the daemon;
  nip04/nip44 encryption is negotiated from the wallet's info event; `pay_invoice` and
  `get_balance` are supported. When both WebLN and NWC are connected, you explicitly
  choose which one pays your zaps (no silent default).
- A redesigned wallet page: one "Payment method" card presenting WebLN and NWC as
  peers, each a selectable card when both are connected, with a labeled NWC balance.

### Changed

- Posting a top-level note or poll from the timeline now stays put instead of
  re-rendering the feed (which could bounce you to the "caught up" boundary). Posting
  from the full compose page still lands on the feed.
- CSP `connect-src` now permits `wss:` for the browser's NWC wallet socket.
- hext.js updated to 0.2.0 (NIP-07 signing, WebLN, and NWC over hypermedia).

### Fixed

- The "Sign in with extension" button is now hidden unless a NIP-07 extension is
  detected, instead of always showing a dead button.
- An empty-timeline glitch after posting, where a mark-seen could advance the feed
  boundary mid-render and blank the timeline.

## [0.1.0] - 2026-06-27

First public release: a complete, server-rendered hypermedia (HATEOAS) nostr client
with a zero-JS baseline.

### Core

- NIP-46 bunker and NIP-07 extension sign-in; the signing key never touches the server.
- NIP-65 outbox routing across Following / Followers / Commons / Longform feeds, with
  infinite scroll, a live "new notes" indicator, and a "caught up" boundary.
- Profiles (pinned + articles strips, kind:0 editor), threads, and NIP-22 comments.
- Rich compose: notes, replies, quotes, content warnings, polls, media upload, and
  `@`-mention / `:`emoji autocomplete.
- Optimistic UI for like / bookmark / pin / follow / mute / poll-vote, reconciled
  against the server and rolled back on failure.

### Content kinds

- NIP-23 long-form (reader + composer), NIP-68 pictures, NIP-71 video (with an optional
  load-inline toggle), NIP-52 calendar events (RSVP + `.ics` export), NIP-99
  classifieds, podcasts, and NIP-84 highlights (rendered via a declarative card engine
  with hand-coded handlers where a kind earns one).
- Media galleries, a pure-CSS full-screen lightbox, NIP-36 content-warning blur, and a
  privacy-preserving image proxy with NIP-B7 healing (a dead Blossom link is recovered
  from the author's other servers, SHA-256 verified).

### Messaging and discovery

- Private DMs (NIP-17 gift wrap), for both signing modes.
- NIP-50 search (people + notes), live as-you-type, with rich operators.
- Notifications with an unread bell; drafts (local + NIP-37 cross-device sync);
  bookmarks, follows, mutes (with feed/thread/notification filtering).

### Zaps and wallet

- NIP-57 zaps via Lightning invoice or WebLN one-tap, with `:`emoji in the zap message.
- A no-custody wallet view (no spending key is ever stored).

### Privacy and infrastructure

- Server-wide Tor privacy mode (off / balanced / strict) and `.onion` relays over Tor.
- Relay trust assertions read from nostr (kind:30385), with no third-party API call.
- NIP-42 relay AUTH for bunker sessions.
- Scheduled posts and server-side content filters.
- An undo window that holds a signed event before publishing.
- Self-hostable as a single-user daemon, with owner-locked access control and an
  optional Tor hidden service.

[0.3.1]: https://github.com/Letdown2491/satori/releases/tag/v0.3.1
[0.3.0]: https://github.com/Letdown2491/satori/releases/tag/v0.3.0
[0.2.1]: https://github.com/Letdown2491/satori/releases/tag/v0.2.1
[0.2.0]: https://github.com/Letdown2491/satori/releases/tag/v0.2.0
[0.1.0]: https://github.com/Letdown2491/satori/releases/tag/v0.1.0
