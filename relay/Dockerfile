# Built from the relay directory only: the client workspace, its lockfile and
# the cuprated git dependency are not needed here.
#
# Bases are pinned to digests so a rebuilt image uses the compiler and libc
# it was tested with, not whatever the tag moves to overnight. To refresh,
# change the digest deliberately and rebuild:
#   curl -s https://hub.docker.com/v2/repositories/library/rust/tags/1-bookworm
FROM rust:1-bookworm@sha256:e8e9a26557403bec5a37ba8b0c3f57ec0992f984ade7dee820071ab418a86b85 AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/xmrtui-relay /usr/local/bin/xmrtui-relay

# Nothing is written to disk and no user is needed for TLS.
USER 65534:65534
ENV RELAY_BIND=0.0.0.0:8099
EXPOSE 8099
ENTRYPOINT ["/usr/local/bin/xmrtui-relay"]
