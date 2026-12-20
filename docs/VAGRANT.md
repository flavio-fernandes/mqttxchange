# Vagrant development VM

From the repository root of a fresh clone:

```sh
vagrant up
vagrant provision --provision-with mqttx
```

The first command creates a Debian Bookworm (`debian/bookworm64`) VM and installs
its toolchains. It does **not** run the project battery. The second command runs
that battery in a new SSH session, after membership in the guest's `docker` group
has taken effect. Success ends with `mqttxchange checks passed.` Any failed stage
stops provisioning; no hard stage is optional.

## Host requirements

Use an x86-64 Linux host with working KVM/libvirt, Vagrant, and the
`vagrant-libvirt` plugin (`vagrant plugin install vagrant-libvirt`). Your account
must already have access to libvirt and KVM, and `rsync` must be installed on the
host for the synced folder. The default provider is libvirt; no
VirtualBox setup is needed. Internet access is needed for the Debian box,
packages, Rust toolchains/crates and container images. Docker is installed inside
the guest, not on the host. Use an otherwise idle VM for the inventory-based tests.

The default guest has four CPUs and 4096 MiB RAM. Set `NUM_CPUS` and `NUM_MEM_MB`
before creation to override these. Nested virtualization is enabled and the
machine type is q35.

Cold `vagrant up` timing is **not yet measured**. Verification of this checkpoint
stopped before boot because the test host lacked `rsync`; successful provisioning
and the full battery remain unverified. This is not a completed VM proof.

## Provisioners

- **system** runs as root in the guest: native compiler, binutils, musl, CMake,
  OpenSSL development headers, Python, Git, rsync, jq, and Docker Engine with
  Compose/Buildx. It enables Docker and adds `vagrant` to its group.
- **rust** runs as the SSH user: stable Rust with rustfmt, Clippy and the native
  x86-64 musl target, plus Rust 1.88.0. A compiled musl smoke test verifies the
  compiler/linker. Use `vagrant up --provision` to refresh these toolchains.
- **mqttx** is explicitly `run: "never"`. Select it by name with the second
  command above. It builds and checks static linkage of the musl release with HTTP
  metrics; runs `scripts/ci-local.sh all` (including disposable-root packaging
  contracts and the Compose quickstart); runs live MQTT/TLS tests; builds all
  targets/features on Rust 1.88.0; builds the container and checks its runtime;
  then runs every end-to-end scenario against the verified musl binary.

## Checkout and logs

The host checkout is copied to `/vagrant` through Vagrant's rsync synced folder,
including uncommitted source changes and Git metadata. Run `vagrant rsync` after
host edits, before running `mqttx` again (or use `vagrant rsync-auto` while editing).
This is **one-way**, not a live shared mount: guest edits and logs do not sync back.
The draft's virtiofs mount could not start: libvirt reported
`Unable to find a satisfying virtiofsd`. Rsync avoids that additional host daemon
and its UID mapping requirements; shared memory backing is no longer necessary.
`.vagrant/`, `target/` and E2E scratch/output directories are excluded from sync.
Build products go to the guest checkout's `target/`, which the project harness expects;
per-stage local-check logs are under `target/ci-local/`. Provisioning prefers
`/vagrant/mqttxchange` if that is a complete checkout, then `/vagrant`. With neither,
it uses `~/mqttxchange`, cloning upstream main only if that path does not exist.
It never pulls, resets or switches an existing checkout.

Do not keep credentials in a checkout shared with the disposable VM. `.vagrant/`
contains machine-local state and the generated SSH identity and is git-ignored.
Use `vagrant ssh` for interactive work. The Docker group grants root-equivalent
access **inside this disposable guest**.

## Stop or destroy

```sh
vagrant halt       # keep the disk for another session
vagrant destroy -f # delete this guest and its disk
```

Destroying the VM deletes guest edits, build products and logs; save anything you
need first. It does not delete the host checkout or the cached base box.
No Vagrant job runs in project CI; VM execution is a local
contributor workflow.
