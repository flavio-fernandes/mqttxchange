FROM --platform=$BUILDPLATFORM docker.io/library/rust:1-bookworm AS build
ARG TARGETARCH
ARG RUST_TARGET
# Keep no-argument native builds working (including the Compose quickstart).
# TARGETARCH is supplied by BuildKit; never attempt a cross-link or emulation.
RUN case "${TARGETARCH:-$(uname -m)}" in \
        amd64|x86_64) arch=x86_64 ;; \
        arm64|aarch64) arch=aarch64 ;; \
        *) echo 'unsupported native image architecture' >&2; exit 1 ;; \
    esac \
    && test "$arch" = "$(uname -m)" \
    && target="${arch}-unknown-linux-musl" \
    && test "${RUST_TARGET:-$target}" = "$target" \
    && printf '%s\n' "$target" > /rust-target \
    && apt-get update && apt-get install -y --no-install-recommends musl-tools \
    && rustup target add "$target"
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN target="$(cat /rust-target)" \
    && cargo build --locked --release --target "$target" --features http-metrics \
    && ! readelf -l "target/$target/release/mqttxchange" | grep 'INTERP' \
    && ! readelf -d "target/$target/release/mqttxchange" | grep 'NEEDED'
# Normalise the output path when no explicit target was passed by the caller.
RUN mkdir -p "/out/${RUST_TARGET:-native}" \
    && cp "target/$(cat /rust-target)/release/mqttxchange" "/out/${RUST_TARGET:-native}/mqttxchange"

FROM docker.io/library/alpine:3
# BusyBox supplies wget for the healthcheck; CA roots support TLS brokers.
RUN apk add --no-cache ca-certificates \
    && addgroup -g 10001 mqttxchange \
    && adduser -D -H -u 10001 -G mqttxchange mqttxchange \
    && mkdir -p /etc/mqttxchange /run/mqttxchange /var/lib/mqttxchange \
    && chown 10001:10001 /run/mqttxchange /var/lib/mqttxchange \
    && chmod 0750 /run/mqttxchange /var/lib/mqttxchange
ARG RUST_TARGET
COPY --from=build /out/${RUST_TARGET:-native}/mqttxchange /usr/local/bin/mqttxchange
USER 10001:10001
HEALTHCHECK --interval=5s --timeout=3s --start-period=10s --retries=3 \
    CMD wget -q -O /dev/null http://127.0.0.1:9090/healthz || exit 1
ENTRYPOINT ["/usr/local/bin/mqttxchange"]
CMD ["--brokers", "/etc/mqttxchange/brokers.example.yaml", "--rules", "/etc/mqttxchange/rules.example.yaml", "--metrics-listen", "127.0.0.1:9090", "--status-socket", "/run/mqttxchange/status.sock", "--status-file", "/var/lib/mqttxchange/status.yaml"]
