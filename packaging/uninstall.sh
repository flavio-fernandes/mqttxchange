#!/usr/bin/env bash
# Based on the reviewed uninstall draft: remove installer-owned artifacts;
# keep configuration, persistent counters and accounts unless explicitly opted in.
set -Eeuo pipefail
umask 077
stage=arguments
# Administrative tools (groupadd, useradd, userdel, groupdel) live in /usr/sbin or
# /sbin, which a non-root PATH omits on Debian and its derivatives. They are only ever
# invoked through as_root, where sudo's secure_path finds them, so checking the
# caller's bare PATH tested the wrong thing. Here it is userdel/groupdel behind
# --remove-user, which aborted with "missing required command: userdel" on a host
# that has it. Measured on debian/bookworm64: PATH=/usr/local/bin:/usr/bin:/bin:/usr/games.
for dir in /usr/sbin /sbin; do
    if [[ -d $dir ]]; then
        case ":$PATH:" in *":$dir:"*) ;; *) PATH="$PATH:$dir" ;; esac
    fi
done
export PATH
cleanup() {
    local rc=$?
    trap - EXIT
    if (( rc != 0 )); then
        printf 'uninstall: FAILED during %s (exit %s)\n' "$stage" "$rc" >&2
    fi
    exit "$rc"
}
trap cleanup EXIT
fail() { printf 'uninstall: %s\n' "$*" >&2; exit 1; }
usage() {
    printf 'usage: %s [--dry-run] [--purge] [--remove-user] [--config-dir /absolute/path] [--user NAME] [--group NAME] [--help]\n' "${0##*/}"
}
run() {
    if $dry_run; then
        printf 'DRY-RUN:'; printf ' %q' "$@"; printf '\n'
    else
        "$@"
    fi
}
as_root() {
    if (( EUID == 0 )); then run "$@"; else run sudo -n -- "$@"; fi
}
exists() { [[ -e $1 || -L $1 ]]; }
remove_path() {
    local path=$1
    if exists "$path"; then
        as_root rm -f -- "$path"
        $dry_run || printf 'uninstall: removed %s\n' "$path"
    fi
}
# Ignore only the service manager's absent-unit conditions, not permission,
# transport or stop failures. LC_ALL makes diagnostics stable across locales.
service_action() {
    local action=$1 output rc
    if output=$(LC_ALL=C as_root systemctl "$action" mqttxchange.service 2>&1); then
        [[ -z $output ]] || printf '%s\n' "$output"
    else
        rc=$?
        case "$action:$output" in
            'stop:Failed to stop mqttxchange.service: Unit mqttxchange.service not loaded.'|\
            'disable:Failed to disable unit: Unit file mqttxchange.service does not exist.'|\
            'disable:Failed to disable unit: Unit mqttxchange.service not loaded.'|\
            'disable:Unit mqttxchange.service is not enabled.')
                printf 'uninstall: %s already satisfied for mqttxchange.service\n' "$action" ;;
            *) printf '%s\n' "$output" >&2; return "$rc" ;;
        esac
    fi
}

dry_run=false
purge=false
remove_user=false
config_dir=/etc/mqttxchange
unit_file=/etc/systemd/system/mqttxchange.service
dropin_dir=/etc/systemd/system/mqttxchange.service.d
dropin_file=$dropin_dir/10-user.conf
binary=/usr/local/bin/mqttxchange
state_dir=/var/lib/mqttxchange
service_user=mqttxchange
service_group=mqttxchange
user_set=false
group_set=false
while (( $# )); do
    case $1 in
        --dry-run) dry_run=true; shift ;;
        --purge) purge=true; shift ;;
        --remove-user) remove_user=true; shift ;;
        --config-dir) (( $# >= 2 )) || fail '--config-dir requires a path'; config_dir=$2; shift 2 ;;
        --user) (( $# >= 2 )) || fail '--user requires a name'; service_user=$2; user_set=true; shift 2 ;;
        --group) (( $# >= 2 )) || fail '--group requires a name'; service_group=$2; group_set=true; shift 2 ;;
        --help|-h) usage; exit 0 ;;
        *) usage >&2; fail "unknown argument: $1" ;;
    esac
done
stage=validation
# Match install.sh exactly: dots (including /etc/mqttx.d) are not accepted there.
[[ $config_dir =~ ^/([A-Za-z0-9_-]+/)*[A-Za-z0-9_-]+$ ]] || fail 'config directory must be an absolute path of letters, digits, underscores, hyphens and slashes (no trailing slash)'
case "$config_dir/" in
    /home/*|/root/*|/tmp/*|/var/tmp/*|/run/*) fail 'config directory must be persistent and outside home, root, tmp and run trees' ;;
esac
# Use the installer's constrained data parser; never source or echo its contents.
# Only account removal needs to infer identity. Explicit flags override each field.
if $remove_user && exists "$dropin_file"; then
    [[ -f $dropin_file && ! -L $dropin_file && -r $dropin_file ]] || fail 'managed account drop-in must be a readable regular file'
    seen_user=false; seen_group=false; seen_section=false
    while IFS= read -r line || [[ -n $line ]]; do
        case $line in
            '[Service]') $seen_section && fail 'duplicate drop-in section'; seen_section=true ;;
            User=*) if ! $seen_section || $seen_user; then fail 'invalid drop-in user'; fi; seen_user=true
                if ! $user_set; then service_user=${line#User=}; fi ;;
            Group=*) if ! $seen_section || $seen_group; then fail 'invalid drop-in group'; fi; seen_group=true
                if ! $group_set; then service_group=${line#Group=}; fi ;;
            *) fail 'unrecognized managed account drop-in; review it before uninstalling' ;;
        esac
    done < "$dropin_file"
    if ! $seen_user || ! $seen_group; then fail 'incomplete managed account drop-in'; fi
fi
[[ $service_user =~ ^[a-z_][a-z0-9_-]{0,31}$ ]] || fail 'invalid service user name'
[[ $service_group =~ ^[a-z_][a-z0-9_-]{0,31}$ ]] || fail 'invalid service group name'
if $remove_user; then
    for tool in getent id userdel groupdel; do
        command -v "$tool" >/dev/null || fail "missing required command: $tool"
    done
    if getent passwd "$service_user" >/dev/null; then
        [[ $(id -u "$service_user") != 0 ]] || fail 'refusing to remove a privileged user'
    fi
    if entry=$(getent group "$service_group"); then
        IFS=: read -r _ _ gid _ <<< "$entry"
        [[ $gid != 0 ]] || fail 'refusing to remove a privileged group'
    fi
fi
if $purge; then
    # Reject symlinks BEFORE any service changes, identically in dry-run mode.
    command -v realpath >/dev/null || fail 'missing required command: realpath'
    for path in "$config_dir" "$state_dir"; do
        [[ $(realpath -m -- "$path") == "$path" ]] || fail "purge path must not contain symlinks: $path"
    done
    # Installation can use a broad directory, but recursively deleting a system
    # tree is never a safe inverse. Such installations require manual data removal.
    for protected in /etc /usr /var /opt /srv /boot /dev /proc /sys \
        /etc/systemd/system /usr/local/bin /var/lib; do
        [[ $protected/ != "$config_dir/"* ]] || fail 'refusing to purge a system directory or an ancestor of installed artifacts'
    done
    # List ALL existing removal paths before deleting anything. Do not follow nested
    # symlinks or print file contents. Read permission is required even for dry-run;
    # fail closed rather than present an incomplete inventory of private config.
    for path in "$unit_file" "$dropin_dir" "$binary" \
        /usr/local/bin/reload_config_mqttxchange.sh /usr/local/bin/tail_log_mqttxchange.sh \
        "$config_dir" "$state_dir"; do
        if exists "$path"; then
            find -P "$path" -print0 | while IFS= read -r -d '' item; do
                printf 'uninstall: will delete %q\n' "$item"
            done
        fi
    done
fi
stage=prerequisites
if ! $dry_run; then
    command -v rm >/dev/null || fail 'missing required command: rm'
    if (( EUID != 0 )); then sudo -n true || fail 'noninteractive sudo is required'; fi
fi
stage=service
touched=false
# An absent installation needs no service manager (and must be quiet on rerun).
if exists "$unit_file"; then
    service_action stop
    service_action disable
    touched=true
fi
# RuntimeDirectory=/run/mqttxchange is removed by systemd on stop, not by us.
stage='unit-removal'
remove_path "$unit_file"
if exists "$dropin_dir"; then
    # Intentionally includes co-located operator drop-ins; see DEPLOY.md.
    as_root rm -rf -- "$dropin_dir"
    $dry_run || printf 'uninstall: removed %s and its directory %s (including other drop-ins)\n' "$dropin_file" "$dropin_dir"
    touched=true
fi
stage=reload
if $touched; then as_root systemctl daemon-reload; fi
stage='binary-removal'
for path in "$binary" /usr/local/bin/reload_config_mqttxchange.sh /usr/local/bin/tail_log_mqttxchange.sh; do
    remove_path "$path"
done
if $purge; then
    stage=purge
    for path in "$config_dir" "$state_dir"; do
        if exists "$path"; then
            as_root rm -rf -- "$path"
            $dry_run || printf 'uninstall: purged %s\n' "$path"
        fi
    done
else
    printf 'uninstall: kept %s (including brokers.yaml, rules.yaml and any mqttxchange.env)\n' "$config_dir"
    printf 'uninstall: kept %s (including status.yaml and all-time counters)\n' "$state_dir"
fi
if $remove_user; then
    stage=account
    # No userdel -r: files outside this service are never recursively removed.
    if getent passwd "$service_user" >/dev/null; then
        as_root userdel -- "$service_user"
        $dry_run || printf 'uninstall: removed user %s\n' "$service_user"
    fi
    if getent group "$service_group" >/dev/null; then
        as_root groupdel -- "$service_group"
        $dry_run || printf 'uninstall: removed group %s\n' "$service_group"
    fi
else
    printf 'uninstall: kept service account (passwd and group entries; use --remove-user to delete)\n'
fi
stage=summary
if $dry_run; then
    printf 'uninstall: dry-run complete; nothing was removed and no service action was taken\n'
else
    printf 'uninstall: complete; requested artifacts removed (already-absent paths are harmless)\n'
fi
