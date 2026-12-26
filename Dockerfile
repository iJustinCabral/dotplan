FROM rust:1-slim-bookworm AS builder

WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY assets ./assets
COPY src ./src

RUN cargo build --release --locked

FROM debian:bookworm-slim

RUN useradd --system --home-dir /var/lib/dotplan --create-home --shell /usr/sbin/nologin dotplan

COPY --from=builder /src/target/release/dotplan /usr/local/bin/dotplan

USER dotplan
WORKDIR /var/lib/dotplan

EXPOSE 2222

ENTRYPOINT ["/usr/local/bin/dotplan", "serve"]
CMD ["--listen", "0.0.0.0:2222", "--host-key", "/var/lib/dotplan/host_key"]
