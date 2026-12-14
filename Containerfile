FROM docker.io/library/rust:1-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends musl-tools \
    && rustup target add x86_64-unknown-linux-musl
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --locked --release --target x86_64-unknown-linux-musl --features http-metrics \
    && ! readelf -l target/x86_64-unknown-linux-musl/release/mqttxchange | grep 'INTERP' \
    && ! readelf -d target/x86_64-unknown-linux-musl/release/mqttxchange | grep 'NEEDED'

FROM docker.io/library/alpine:3
# BusyBox supplies wget for the healthcheck; CA roots support TLS brokers.
RUN apk add --no-cache ca-certificates \
    && addgroup -g 10001 mqttxchange \
    && adduser -D -H -u 10001 -G mqttxchange mqttxchange \
    && mkdir -p /etc/mqttxchange /run/mqttxchange /var/lib/mqttxchange \
    && chown 10001:10001 /run/mqttxchange /var/lib/mqttxchange \
    && chmod 0750 /run/mqttxchange /var/lib/mqttxchange
COPY --from=build /src/target/x86_64-unknown-linux-musl/release/mqttxchange /usr/local/bin/mqttxchange
USER 10001:10001
HEALTHCHECK --interval=5s --timeout=3s --start-period=10s --retries=3 \
    CMD wget -q -O /dev/null http://127.0.0.1:9090/healthz || exit 1
ENTRYPOINT ["/usr/local/bin/mqttxchange"]
CMD ["--brokers", "/etc/mqttxchange/brokers.example.yaml", "--rules", "/etc/mqttxchange/rules.example.yaml", "--metrics-listen", "127.0.0.1:9090", "--status-socket", "/run/mqttxchange/status.sock", "--status-file", "/var/lib/mqttxchange/status.yaml"]
