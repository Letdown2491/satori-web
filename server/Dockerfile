# Satori for the web: the Rust server in one small image.
#
# Build from server/ (docker-compose.yml at the repo root does). The core
# comes from the satori-desktop commit Cargo.toml pins, so the build needs
# the network; a local server/.cargo/config.toml is never copied in.

FROM docker.io/library/rust:1-slim-trixie AS build
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked \
    && cp target/release/satori-web /satori-web

FROM docker.io/library/debian:trixie-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home-dir /data satori \
    && mkdir -p /data \
    && chown satori:satori /data \
    && chmod 700 /data
COPY --from=build /satori-web /usr/local/bin/satori-web
USER satori
# Pages, styles, fonts and scripts are all inside the binary; the data
# folder holds the event store, your session, drafts, the Lightning wallet's
# connection secret, and the Scruple eCash wallet with the password that
# opens it. Back it up like money, and let nobody else read it.
ENV HOST=0.0.0.0 PORT=8787 XDG_DATA_HOME=/data
VOLUME /data
EXPOSE 8787
CMD ["satori-web"]
