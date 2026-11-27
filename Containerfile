FROM alpine:latest AS builder

RUN apk add --no-cache \
    rust \
    cargo \
    build-base \
    cmake \
    pkgconf \
    sqlite-dev \
    xz-dev \
    bzip2-dev \
    zstd-dev \
    perl

WORKDIR /src
COPY . .

RUN cargo build --release

FROM alpine:latest

RUN apk add --no-cache \
    sqlite-libs \
    xz-libs \
    bzip2-libs \
    zstd-libs \
    bubblewrap

COPY --from=builder /src/target/release/wright /usr/bin/wright
RUN chmod 0755 /usr/bin/wright

ENTRYPOINT ["wright"]
