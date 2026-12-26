//! Satori for the web: a single-user Nostr client, rendered on the server
//! from `satori-core`, the same core Satori for desktop runs (D155).
//!
//! The pages are plain HTML and CSS and work without JavaScript; helm.js
//! and hext.js are the only scripts, and they only enhance. Settings come
//! from the environment, as in 0.7:
//!
//! - `HOST`, `PORT`: where to listen (default `127.0.0.1:8787`).
//! - `SATORI_OWNER`: who may sign in (npub or hex). Without it, the first
//!   account to sign in claims the server.
//! - `SATORI_HTTPS=1`: the server sits behind HTTPS, so cookies are `Secure`.
//! - `XDG_DATA_HOME`: where the data folder goes (`$XDG_DATA_HOME/satori`).

mod assets;
mod auth;
mod cards;
mod core_prefs;
mod form;
mod lightbox;
mod markdown;
mod media;
mod pages;
mod payto;
mod render;
mod shell;
mod signer;
mod state;

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use axum::Router;
use axum::routing::{get, post};
use satori_core::manager::Core;

use crate::state::App;

fn main() {
    // No Secret Service on a server: secrets stay in their 0600 files.
    satori_core::secrets::use_files_only();
    // The core runs its own runtime, and resuming a saved sign-in blocks on
    // it, so both happen before the web server's runtime starts.
    let core = Arc::new(Core::new());
    let (session, notice) = core.init();
    match (&session, notice) {
        (Some(_), _) => eprintln!("[web] signed in again from the saved session"),
        (None, Some(n)) => eprintln!("[web] {n}"),
        (None, None) => {}
    }
    let https = auth::behind_https();
    // Only the owner may sign in. The core asks right after a signer
    // approves, before it saves anything or replaces the signed-in account,
    // so a stranger's bunker can't sign the owner out.
    let owner = Arc::new(auth::Owner::load());
    let gate = Arc::clone(&owner);
    core.set_sign_in_gate(Arc::new(move |pk| gate.admit(pk)));
    // The core owns a runtime, which must not be dropped inside the web
    // server's async context: this reference outlives it, so the core is
    // dropped at the end of main instead.
    let core_outlives_server = Arc::clone(&core);
    satori_core::nip::attestation::set_use_attestr_relay(pages::settings::prefs().attestr_relay);
    let app = Arc::new(App {
        core,
        owner,
        sessions: auth::Sessions::load(https),
        signer: signer::Hub::default(),
        bootstrapped: AtomicBool::new(false),
        new_posts_paused: AtomicBool::new(false),
        flash: Default::default(),
        held: Default::default(),
        held_reposts: Default::default(),
        notif_unread: Default::default(),
        notif_check: Default::default(),
        notif_seen_before: Default::default(),
        readings: Default::default(),
        notif_pending: Default::default(),
        notif_parents: Default::default(),
        videos: Default::default(),
        attachments: Default::default(),
        gif_results: Default::default(),
        fresh_column: Default::default(),
        held_drafts: Default::default(),
        drafts_syncing: Default::default(),
        wallet_pending: Default::default(),
        zap_codes: Default::default(),
        scruple_work: Default::default(),
    });

    let router = Router::new()
        .route("/", get(pages::home::page))
        .route("/new-posts", get(pages::home::new_posts_piece))
        .route("/new-posts/hide", post(pages::home::hide_new_posts))
        .route("/notifications", get(pages::notifications::page))
        .route(
            "/notifications/show/{hex}",
            post(pages::notifications::show_anyway),
        )
        .route("/search", get(pages::search::page))
        .route("/search/results", get(pages::search::live))
        .route("/relays", get(pages::relays::browse))
        .route("/relay", get(pages::relays::page))
        .route("/relay/star", post(pages::relays::star_relay))
        .route(
            "/settings/search-relays",
            post(pages::settings::search_relays),
        )
        .route("/settings", get(pages::settings_tabs::page))
        .route("/columns/set", get(pages::columns::set))
        .route("/columns/add", post(pages::columns::add))
        .route("/columns/close", post(pages::columns::close))
        .route("/columns/toggle", post(pages::columns::toggle))
        .route("/settings/pref", post(pages::settings_tabs::set_pref))
        .route("/settings/kinds", post(pages::settings_tabs::set_kinds))
        .route("/settings/pattern", post(pages::settings_tabs::pattern))
        .route(
            "/settings/unhide-spammer",
            post(pages::settings_tabs::unhide_spammer),
        )
        .route("/settings/undo", post(pages::settings_tabs::set_undo))
        .route("/settings/relays", post(pages::settings_tabs::set_relays))
        .route(
            "/settings/private-relays",
            post(pages::settings_tabs::set_private_relays),
        )
        .route(
            "/settings/revoke-direct",
            post(pages::settings_tabs::revoke_direct),
        )
        .route(
            "/settings/text-size",
            post(pages::settings_tabs::set_text_size),
        )
        .route("/settings/backup", get(pages::settings_tabs::backup))
        .route("/settings/restore", post(pages::settings_tabs::restore))
        .route(
            "/settings/retention",
            post(pages::settings_tabs::set_retention),
        )
        .route(
            "/settings/media-cache",
            post(pages::settings_tabs::clear_media),
        )
        .route("/settings/rebuild", post(pages::settings_tabs::rebuild))
        .route("/network", get(pages::network::page))
        .route("/network/follow", post(pages::network::follow))
        .route("/network/mute", post(pages::network::mute))
        .route("/settings/mute-rule", post(pages::settings::mute_rule))
        .route("/settings/theme", post(pages::settings::set_theme))
        .route("/settings/new-posts", post(pages::settings::set_new_posts))
        .route(
            "/settings/attestr-relay",
            post(pages::settings::set_attestr_relay),
        )
        .route("/notifications/dot", get(pages::notifications::dot))
        .route("/messages", get(pages::messages::page))
        .route("/messages/to", get(pages::messages::to))
        .route("/messages/dot", get(pages::messages::dot))
        .route(
            "/m/{id}",
            get(pages::messages::thread).post(pages::messages::send),
        )
        .route("/settings/dm-relays", post(pages::settings::dm_relays))
        .route(
            "/settings/media-servers",
            post(pages::settings::media_servers),
        )
        .route("/settings/privacy", post(pages::settings::set_privacy))
        .route("/e/{id}", get(pages::thread::page))
        .route("/p/{id}", get(pages::profile::page))
        .route(
            "/profile/edit",
            get(pages::edit_profile::page).post(pages::edit_profile::save),
        )
        .route("/p/{id}/posts", get(pages::profile::posts_fragment))
        .route(
            "/p/{id}/attestations",
            get(pages::profile::attestations_fragment),
        )
        .route("/p/{id}/copy/{what}", get(pages::profile::copy_page))
        .route("/p/{id}/follow", post(pages::profile::follow))
        .route("/p/{id}/mute", post(pages::profile::mute))
        .route(
            "/p/{id}/vouch",
            get(pages::profile::vouch_page).post(pages::profile::vouch),
        )
        .route("/e/{id}/replies", get(pages::thread::replies_fragment))
        .route("/e/{id}/reply", post(pages::thread::reply))
        .route("/e/{id}/comments", get(pages::kinds::comments_piece))
        .route("/e/{id}/comment", post(pages::kinds::comment))
        .route("/e/{id}/poll", get(pages::kinds::poll_piece))
        .route("/e/{id}/vote", post(pages::kinds::vote))
        .route("/e/{id}/rsvp", post(pages::kinds::rsvp))
        .route("/e/{id}/goal", get(pages::kinds::goal_piece))
        .route("/embed/{id}", get(pages::kinds::embed))
        .route("/a/{id}", get(pages::kinds::address))
        .route("/yt/{id}", get(media::youtube_player))
        .route("/login", get(pages::login::page).post(pages::login::bunker))
        .route("/login/connect", post(pages::login::nostrconnect))
        .route("/login/wait", get(pages::login::wait))
        .route("/login/cancel", post(pages::login::cancel))
        .route("/login/nip07", post(pages::login::nip07))
        .route("/login/nip07/verify", post(pages::login::nip07_verify))
        .route("/logout", post(pages::login::logout))
        .route(
            "/e/{id}/react",
            get(pages::actions::react_menu).post(pages::actions::react),
        )
        .route("/e/{id}/lists", get(pages::actions::lists_page))
        .route("/e/{id}/list", post(pages::actions::list))
        .route("/e/{id}/repost", post(pages::actions::repost))
        .route(
            "/e/{id}/zap",
            get(pages::zap::post_page).post(pages::actions::zap),
        )
        .route(
            "/p/{id}/zap",
            get(pages::zap::person_page).post(pages::zap::zap_person),
        )
        .route("/e/{id}/zap/tabs", get(pages::zap::post_tabs))
        .route("/p/{id}/zap/tabs", get(pages::zap::person_tabs))
        .route("/zap/button", get(pages::zap::button))
        .route("/zap/balance", get(pages::zap::balance))
        .route("/zap/amounts", post(pages::zap::amounts))
        .route("/zap/instant", post(pages::zap::instant))
        .route("/e/{id}/delete", post(pages::actions::delete))
        .route("/e/{id}/menu", get(pages::post_menu::page))
        .route("/e/{id}/copy/{what}", get(pages::post_menu::copy_page))
        .route("/e/{id}/mute-thread", post(pages::post_menu::mute_thread))
        .route("/e/{id}/mute-author", post(pages::post_menu::mute_author))
        .route("/e/{id}/pin", post(pages::post_menu::pin))
        .route("/e/{id}/engagement", get(pages::post_menu::engagement))
        .route("/counts", get(pages::post::counts))
        .route("/missing", get(pages::gaps::load))
        .route("/missing/check", get(pages::gaps::check))
        .route("/new", get(pages::compose::page))
        .route("/post", post(pages::compose::submit))
        .route("/new/redraw", post(pages::compose::redraw))
        // A video may be up to the core's upload cap, 25 MB.
        .route(
            "/upload",
            post(pages::compose::upload)
                .layer(axum::extract::DefaultBodyLimit::max(26 * 1024 * 1024)),
        )
        .route("/bookmarks", get(pages::library::bookmarks))
        .route("/lists", get(pages::library::lists))
        .route("/lists/{d}", get(pages::library::list))
        .route("/lists/{d}/private", get(pages::library::private))
        .route("/wallet", get(pages::wallet::page))
        .route("/wallet/status", get(pages::wallet::status))
        .route("/wallet/balance", get(pages::wallet::balance))
        .route("/wallet/connect", post(pages::wallet::connect))
        .route("/wallet/allow", post(pages::wallet::allow))
        .route("/wallet/scruple/create", post(pages::scruple::create))
        .route("/wallet/scruple/import", post(pages::scruple::import))
        .route(
            "/wallet/scruple/words",
            get(pages::scruple::words).post(pages::scruple::reveal),
        )
        .route(
            "/wallet/scruple/words/saved",
            post(pages::scruple::words_saved),
        )
        .route("/wallet/scruple/ready", get(pages::scruple::ready))
        .route("/wallet/scruple/settings", get(pages::scruple::settings))
        .route("/wallet/scruple/receiving", post(pages::scruple::receiving))
        .route("/wallet/scruple/mint", post(pages::scruple::add_mint))
        .route("/wallet/scruple/delete", post(pages::scruple::delete))
        .route(
            "/wallet/scruple/send",
            get(pages::scruple::send_page).post(pages::scruple::send),
        )
        .route(
            "/wallet/scruple/receive",
            get(pages::scruple::receive_page).post(pages::scruple::receive),
        )
        .route("/wallet/scruple/payments", get(pages::scruple::payments))
        .route("/wallet/scruple/payment", get(pages::scruple::payment))
        .route("/wallet/scruple/shared", post(pages::scruple::shared))
        .route("/wallet/scruple/retry", post(pages::scruple::retry))
        .route("/wallet/disconnect", post(pages::wallet::disconnect))
        .route("/draft", post(pages::drafts::save))
        .route("/drafts", get(pages::drafts::page))
        .route("/drafts/list", get(pages::drafts::list_piece))
        .route("/drafts/{handle}/delete", post(pages::drafts::delete))
        .route("/upload/remove", post(pages::compose::remove_attachment))
        .route("/post/{token}", get(pages::compose::status))
        .route("/undo/{token}", post(pages::compose::undo))
        .route("/compose/suggest", get(pages::compose::suggest))
        .route("/toast", get(pages::compose::toast_clear))
        .route(
            "/scheduled/{token}/cancel",
            post(pages::compose::cancel_scheduled),
        )
        .route("/signer/next", get(signer::next))
        // A batch answer carries a mailbox of decrypted messages.
        .route(
            "/signer/{id}",
            post(signer::answer).layer(axum::extract::DefaultBodyLimit::max(8 * 1024 * 1024)),
        )
        .route("/img", get(render::img))
        .route("/video", get(media::video))
        .route("/lightbox", get(lightbox::open))
        .route("/lightbox/close", get(lightbox::close))
        .route("/lightbox/save", get(lightbox::save))
        .route("/assets/{*path}", get(assets::serve))
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&app),
            auth::gate,
        ))
        .with_state(Arc::clone(&app));
    let watched = app;

    let host = std::env::var("HOST").unwrap_or_else(|_| "127.0.0.1".into());
    let port = std::env::var("PORT").unwrap_or_else(|_| "8787".into());
    let addr = format!("{host}:{port}");
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(async move {
            pages::notifications::watch(Arc::clone(&watched));
            pages::messages::watch(watched);
            let listener = match tokio::net::TcpListener::bind(&addr).await {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("[web] can't listen on {addr}: {e}");
                    std::process::exit(1);
                }
            };
            eprintln!("[web] Satori {} on http://{addr}", assets::VERSION);
            axum::serve(listener, router)
                .with_graceful_shutdown(shutdown())
                .await
                .expect("serve");
            eprintln!("[web] stopped");
        });
    drop(core_outlives_server);
}

/// Stop on Ctrl+C or SIGTERM (what `podman stop` and service managers send).
/// Requests in flight get a few seconds to finish; one waiting on a signer
/// can't hold the server open.
async fn shutdown() {
    let mut term =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(5));
        eprintln!("[web] stopped with requests still open");
        std::process::exit(0);
    });
}
