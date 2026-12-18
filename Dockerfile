FROM rust:1-bookworm AS builder

WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY migrations ./migrations

RUN cargo build --release --bin inferra

FROM debian:bookworm-slim AS runtime

RUN useradd --create-home --shell /bin/bash inferra && \
    mkdir -p /data && chown -R inferra:inferra /data

COPY --from=builder /app/target/release/inferra /usr/local/bin/inferra

USER inferra
WORKDIR /data
EXPOSE 8080

ENTRYPOINT ["/usr/local/bin/inferra"]
CMD ["demo"]
