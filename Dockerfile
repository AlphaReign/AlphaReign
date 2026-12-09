# Builds one small image: the front end, then the binary with it embedded.

FROM node:26-slim AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci
COPY web/ ./
RUN npm run build

FROM rust:1-slim AS build
WORKDIR /src
RUN apt-get update && apt-get install -y --no-install-recommends build-essential git && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates/ crates/
COPY --from=web /src/web/dist web/dist
# The commit the image is built from, shown beside the version. .git is not copied in.
ARG AR_COMMIT=
RUN AR_COMMIT="$AR_COMMIT" cargo build --release --locked

FROM debian:stable-slim
# 7-Zip unpacks the archives Usenet posts come in. Repair with par2 is built into AlphaReign.
RUN apt-get update && apt-get install -y --no-install-recommends 7zip ca-certificates ffmpeg \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 1000 --create-home alphareign \
    && mkdir -p /data /media && chown alphareign:alphareign /data /media
COPY --from=build /src/target/release/alphareign /usr/local/bin/alphareign
USER alphareign
# /data holds the database, logs and cache. /media holds the libraries and the downloads:
# mount the folder your Plex or Jellyfin reads there.
# Every setting can be given as a variable too, such as AR_JIT_KEEP_AHEAD=3, or as a file
# with AR_..._FILE for a secret. `alphareign --env-help` prints them all; https://alphareign.com/docs/environment/ has the list.
ENV AR_DATA_DIR=/data AR_MEDIA_DIR=/media
VOLUME ["/data", "/media"]
# 8282 is the web page. 6881 is for torrents: publish it too when you use them.
EXPOSE 8282 6881/tcp 6881/udp
ENTRYPOINT ["alphareign"]
