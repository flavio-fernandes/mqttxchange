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
host. The default provider is libvirt; no VirtualBox or NFS setup is needed.
Internet access is needed for the Debian box, packages, Rust toolchains/crates
and container images. Docker is installed inside the guest, not on the host.
Use an otherwise idle VM for the inventory-based tests.

The default guest has four CPUs and 4096 MiB RAM. Set `NUM_CPUS` and `NUM_MEM_MB`
before creation to override these. Nested virtualization is enabled and the
machine type is q35.

Measured cold `vagrant up`: **346 seconds**, using Vagrant 2.4.9,
vagrant-libvirt 0.12.2 and the default four-CPU/4096-MiB guest. This was a newly
created guest with uncached guest packages/toolchains but an already cached
`debian/bookworm64` base box; box download time is not included. It ran `system`
and `rust`, not `mqttx`.

**Verified end to end.** `vagrant provision --provision-with mqttx` reaches
`mqttxchange checks passed.`: a cold `vagrant up` took ~350 s, then the battery ran
`scripts/ci-local.sh all` plus the full container suite inside the guest (T1-T14,
including T8b, all PASS; suite ~515 s, within its budget).

**Give the host room first.** An earlier run failed with only 7.6 GiB free: the guest
disk grew past 8 GiB and libvirt paused the VM on a write error, which looks like a
hang rather than a disk problem. Start with **25 GiB or more** available, and if a
guest ever pauses, check `virsh -c qemu:///system domstate <domain> --reason` and
`df -h` before suspecting the configuration.

## Provisioners

The `debian/bookworm64` VM remains amd64-only and builds the amd64 image; the container also supports native arm64 builds outside this VM (see [container operation](../DEPLOY.md#container-operation)).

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

The host checkout is copied to `/vagrant` through Vagrant's **rsync** synced
folder, including uncommitted source changes and Git metadata. Run `vagrant rsync`
after host edits, before running `mqttx` again (or use `vagrant rsync-auto` while
editing). This is **one-way**, not a live shared mount: guest edits and logs do not
sync back. `.vagrant/`, `target/` and E2E scratch/output are excluded from sync.
The explicit folder type replaces libvirt's default NFS folder.

The supplied draft preferred virtiofs with shared memory backing. That mounted
successfully in verification, but a guest write failed with `Permission denied`:
the host and guest numeric UIDs differed. Rsync is the portable fallback chosen
here, avoiding changes to host ownership/permissions or guest user identities.
No virtiofsd or shared memory backing is required for the committed configuration.

Build products go to the guest checkout's `target/`, which the project harness
expects; per-stage local-check logs are under `target/ci-local/`. Provisioning
prefers `/vagrant/mqttxchange` if that is a complete checkout, then `/vagrant`.
With neither, it uses `~/mqttxchange`, cloning upstream main only if that path
does not exist. It never pulls, resets or switches an existing checkout.

Do not keep credentials in a checkout synced with the disposable VM. `.vagrant/`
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
No Vagrant job runs in project CI; VM execution is a local contributor workflow.
