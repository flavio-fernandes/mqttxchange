# -*- mode: ruby -*-
# vi: set ft=ruby :
#
# Install/refresh the toolchains: vagrant up --provision
# Run the project checks:         vagrant provision --provision-with mqttx
# The second command uses an existing checkout or clones main into the guest.
# It never pulls, resets, or switches branches in an existing checkout.

# Use libvirt without requiring a command-line provider argument.
ENV["VAGRANT_DEFAULT_PROVIDER"] ||= "libvirt"

Vagrant.configure("2") do |config|
  config.vm.box = "debian/bookworm64"
  config.vm.hostname = "mqttx-dev"

  # Explicit type also replaces libvirt's default NFS synced folder.
  config.vm.synced_folder ".", "/vagrant", type: "virtiofs"

  config.vm.provider "libvirt" do |lv|
    lv.memorybacking :access, :mode => "shared"
    lv.memorybacking :source, :type => "memfd"
    # Host and guest numeric UIDs must permit writing through this shared mount.
    # https://libvirt.org/kbase/virtiofs.html#running-unprivileged

    lv.cpus = ENV.fetch("NUM_CPUS", "4").to_i
    lv.memory = ENV.fetch("NUM_MEM_MB", "4096").to_i
    lv.machine_type = "q35"
    lv.nested = true
  end

  config.vm.provision "system", type: "shell", privileged: true, inline: <<~'BASH'
    #!/bin/bash
    set -euo pipefail
    export DEBIAN_FRONTEND=noninteractive

    arch=$(dpkg --print-architecture)
    if [[ "$arch" != amd64 ]]; then
      echo "Expected amd64 for the native x86_64 musl build. Found $arch." >&2
      exit 1
    fi

    apt-get update
    apt-get install -y --no-install-recommends \
      ca-certificates curl gnupg lsb-release git rsync jq \
      build-essential binutils musl-tools cmake pkg-config libssl-dev python3

    # Keep the original Docker repository and key paths on existing VMs.
    install -m 0755 -d /etc/apt/keyrings
    key=/etc/apt/keyrings/docker.gpg
    if [[ ! -s "$key" ]]; then
      tmp=$(mktemp -d)
      trap 'rm -rf -- "$tmp"' EXIT
      curl -fsSL --retry 3 https://download.docker.com/linux/debian/gpg \
        | gpg --batch --dearmor -o "$tmp/docker.gpg"
      install -m 0644 "$tmp/docker.gpg" "$key"
    fi
    chmod 0644 "$key"
    codename=$(lsb_release -cs)
    echo "deb [arch=$arch signed-by=$key] https://download.docker.com/linux/debian $codename stable" \
      > /etc/apt/sources.list.d/docker.list

    apt-get update
    apt-get install -y --no-install-recommends \
      docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin
    systemctl enable --now docker
    usermod -aG docker vagrant
  BASH

  # Install in the SSH user's home, so interactive cargo and rustup work too.
  config.vm.provision "rust", type: "shell", privileged: false, inline: <<~'BASH'
    #!/bin/bash
    set -euo pipefail
    cd "$HOME"
    export PATH="$HOME/.cargo/bin:$PATH"
    tmp=$(mktemp -d)
    trap 'rm -rf -- "$tmp"' EXIT
    if [[ ! -x "$HOME/.cargo/bin/rustup" ]]; then
      curl --proto '=https' --tlsv1.2 -fsS --retry 3 https://sh.rustup.rs -o "$tmp/rustup.sh"
      sh "$tmp/rustup.sh" -y --profile minimal --default-toolchain none
    fi

    rustup toolchain install stable --profile minimal --component rustfmt --component clippy \
      --target x86_64-unknown-linux-musl
    rustup default stable
    # Match the minimum Rust version job in .github/workflows/ci.yml.
    rustup toolchain install 1.88.0 --profile minimal
    rustc --version
    cargo --version
    rustup target list --installed --toolchain stable

    # Check the compiler and linker even when there is no checkout yet.
    printf 'fn main() { println!("musl smoke test passed"); }\n' \
      | rustc +stable --target x86_64-unknown-linux-musl - -o "$tmp/hello"
    "$tmp/hello"
    echo "On the host, run: vagrant provision --provision-with mqttx"
  BASH

  # Explicit opt-in. Run in a new SSH session after joining the docker group.
  config.vm.provision "mqttx", type: "shell", run: "never", privileged: false, inline: <<~'BASH'
    #!/bin/bash
    set -euo pipefail
    export PATH="$HOME/.cargo/bin:$PATH"
    export RUSTUP_TOOLCHAIN=stable
    export CONTAINER_ENGINE=docker
    docker info >/dev/null
    docker compose version

    # Prefer a shared working tree (including uncommitted changes).
    repo="$HOME/mqttxchange"
    for candidate in /vagrant/mqttxchange /vagrant; do
      if [[ -f "$candidate/Cargo.toml" && -f "$candidate/scripts/ci-local.sh" ]]; then
        repo=$candidate
        break
      fi
    done
    if [[ ! -e "$repo" ]]; then
      git clone --branch main https://github.com/flavio-fernandes/mqttxchange.git "$repo"
    fi
    cd "$repo"
    if [[ ! -f Cargo.lock || ! -x scripts/ci-local.sh || ! -f Containerfile ]] ||
       ! grep -Eq '^name[[:space:]]*=[[:space:]]*"mqttxchange"' Cargo.toml; then
      echo "Expected a complete mqttxchange checkout at $repo" >&2
      exit 1
    fi
    commit=$(git rev-parse --short HEAD)
    echo "Testing $PWD at $commit"
    git status --short
    # The project scripts expect target/debug and target/ci-local in this checkout.
    export CARGO_TARGET_DIR="$PWD/target"

    echo "==> Static release with HTTP metrics"
    target=x86_64-unknown-linux-musl
    cargo build --locked --release --target "$target" --features http-metrics
    binary="$CARGO_TARGET_DIR/$target/release/mqttxchange"
    # Capture first so that a readelf failure cannot pass as an absent match.
    headers=$(LC_ALL=C readelf -l "$binary")
    dynamic=$(LC_ALL=C readelf -d "$binary")
    if [[ "$headers" == *INTERP* || "$dynamic" == *NEEDED* ]]; then
      echo "Unexpected dynamic linkage in $binary" >&2
      exit 1
    fi
    echo "Static linkage verified: $binary"

    echo "==> Formatting, Clippy, Rust tests, examples, hygiene and harness checks"
    scripts/ci-local.sh all
    echo "==> Live MQTT and TLS tests"
    scripts/live-smoke.sh

    echo "==> Minimum supported Rust version"
    cargo +1.88.0 build --locked --all-targets --all-features --target-dir target/msrv

    echo "==> Container image and Compose runtime checks"
    python3 tests/e2e/budgets.py
    docker build -f Containerfile -t localhost/mqttxchange:local .
    python3 -m unittest discover -s tests/containers -p 'test_*.py'
    python3 tests/containers/check.py docker

    echo "==> All end-to-end scenarios using the verified musl binary"
    MQTTX_BIN="$binary" tests/e2e/run.sh
    echo "mqttxchange checks passed."
  BASH
end
