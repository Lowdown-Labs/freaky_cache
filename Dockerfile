FROM rust:1-slim-bookworm AS builder

RUN apt-get update \
    && apt-get install -y --no-install-recommends musl-tools \
    && rm -rf /var/lib/apt/lists/*

RUN rustup target add x86_64-unknown-linux-musl

WORKDIR /build

COPY . .

RUN cargo build --release --target x86_64-unknown-linux-musl \
    --bin freakyd --bin freaky-router --bin freaky-export

FROM scratch AS runtime

COPY --from=builder \
    /build/target/x86_64-unknown-linux-musl/release/freakyd \
    /build/target/x86_64-unknown-linux-musl/release/freaky-router \
    /build/target/x86_64-unknown-linux-musl/release/freaky-export \
    /

ENV FREAKY_BIND=0.0.0.0:6969

EXPOSE 6969

ENTRYPOINT ["/freakyd"]
