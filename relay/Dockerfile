# Built from the relay directory only: the client workspace, its lockfile and
# the cuprated git dependency are not needed here.
#
# Bases are pinned to digests so a rebuilt image uses the compiler and libc
# it was tested with, not whatever the tag moves to overnight. To refresh,
# change the digest deliberately and rebuild:
#   curl -s https://hub.docker.com/v2/repositories/library/rust/tags/1-bookworm
FROM rust:1-bookworm@sha256:ee8a3230f0354f37138a93947f3e75893448215e160623e125340aa2da114b1d AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/xmrtui-relay /usr/local/bin/xmrtui-relay

# Nothing is written to disk and no user is needed for TLS.
USER 65534:65534
ENV RELAY_BIND=0.0.0.0:8099
EXPOSE 8099
ENTRYPOINT ["/usr/local/bin/xmrtui-relay"]
