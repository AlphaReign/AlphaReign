# Builds one small image: the front end, then the binary with it embedded.

FROM node:26-slim AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci
# The page is built for the server's version, which it reads from Cargo.toml.
COPY Cargo.toml /src/Cargo.toml
COPY web/ ./
# The commit, written into the page so the server can tell it carries the page of its own build.
ARG AR_COMMIT=
RUN AR_COMMIT="$AR_COMMIT" npm run build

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
# Its RAR decoder comes from Debian non-free (7zip-rar): non-free only because the unRAR terms
# forbid using it to build a RAR compressor. Without it a compressed RAR fails "Unsupported Method".
# ffmpeg is jellyfin-ffmpeg (GPL-3), from Jellyfin's own Debian repository: it has what streaming
# needs and Debian's ffmpeg lacks (Intel Quick Sync and its driver, VAAPI, NVENC, libass for
# subtitles drawn into the picture, zimg and its fast tone mapping for HDR).
# tini runs as PID 1 to reap short-lived ffmpeg/ffprobe/7z child processes cleanly, and Noto fonts
# give libass fallback glyphs for Latin and CJK subtitle burn-in.
RUN sed -i 's/^Components: main$/Components: main non-free/' /etc/apt/sources.list.d/debian.sources \
    && apt-get update && apt-get install -y --no-install-recommends ca-certificates curl \
    && mkdir -p /etc/apt/keyrings \
    && curl -fsSL https://repo.jellyfin.org/jellyfin_team.gpg.key -o /etc/apt/keyrings/jellyfin.asc \
    && printf 'Types: deb\nURIs: https://repo.jellyfin.org/debian\nSuites: %s\nComponents: main\nSigned-By: /etc/apt/keyrings/jellyfin.asc\n' \
       "$(. /etc/os-release && echo $VERSION_CODENAME)" > /etc/apt/sources.list.d/jellyfin.sources \
    && apt-get update && apt-get install -y --no-install-recommends \
       7zip 7zip-rar jellyfin-ffmpeg8 tini fonts-noto-core fonts-noto-cjk \
    && ln -s /usr/lib/jellyfin-ffmpeg/ffmpeg /usr/local/bin/ffmpeg \
    && ln -s /usr/lib/jellyfin-ffmpeg/ffprobe /usr/local/bin/ffprobe \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 1000 --create-home alphareign \
    && mkdir -p /data /media && chown alphareign:alphareign /data /media
COPY --from=build /src/target/release/alphareign /usr/local/bin/alphareign
USER alphareign
# /data holds the database, logs and cache. /media holds the libraries and the downloads:
# mount the folder your Plex or Jellyfin reads there.
# Every setting can be given as a variable too, such as AR_JIT_KEEP_AHEAD=3, or as a file
# with AR_..._FILE for a secret. `alphareign --env-help` prints them all; https://alphareign.com/docs/environment/ has the list.
# HOME is set too: a user given with --user often has no home folder, and nothing may write
# outside /data and /media. AlphaReign itself keeps everything in the data folder.
ENV AR_DATA_DIR=/data \
    AR_MEDIA_DIR=/media \
    HOME=/data \
    AR_STREAMING_FFMPEG_PATH=/usr/lib/jellyfin-ffmpeg/ffmpeg \
    NVIDIA_DRIVER_CAPABILITIES=compute,video,utility
VOLUME ["/data", "/media"]
# 8282 is the web page. 6881 is for torrents (TCP and UDP): publish it too when you use them.
# When 6881 is taken on the host, publish another, such as 6882:6881, and set
# AR_TORRENTS_ANNOUNCE_PORT=6882 so that peers are told the port that reaches AlphaReign.
EXPOSE 8282 6881/tcp 6881/udp
HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
  CMD curl -fsS "http://127.0.0.1:${AR_PORT:-8282}/api/v1/health" || exit 1
ENTRYPOINT ["/usr/bin/tini", "--", "alphareign"]
