#!/usr/bin/env bash
set -euo pipefail

test_name=platform::unix_keyring::tests::round42_secret_service_isolated_session

if [[ ${1:-} == --actor ]]; then
    mode=$2
    sandbox=$3
    shift 3
    export HOME="$sandbox/home" XDG_DATA_HOME="$sandbox/data"
    export XDG_CONFIG_HOME="$sandbox/config" XDG_RUNTIME_DIR="$sandbox/runtime"
    export XDG_CACHE_HOME="$sandbox/cache" GSETTINGS_BACKEND=memory
    unset GNOME_KEYRING_CONTROL GNOME_KEYRING_PID
    mkdir -m 700 "$HOME" "$XDG_DATA_HOME" "$XDG_CONFIG_HOME" "$XDG_RUNTIME_DIR" "$XDG_CACHE_HOME"
    # 测试钥匙串使用独立会话和目录，固定的解锁口令只经标准输入。
    gnome-keyring-daemon --foreground --unlock --components=secrets <<< 'Cloudleaf Round 42 isolated keyring' &
    owner=$!
    trap 'kill "$owner" 2>/dev/null || true; wait "$owner" 2>/dev/null || true' EXIT
    gdbus wait --session --timeout 10 org.freedesktop.secrets
    if [[ $mode == denied ]]; then
        CLOUDLEAF_R42_KEYRING_SCENARIO=denied cargo test -p cloudleaf-translation-panel --lib --locked --offline "$test_name" -- --exact --nocapture
        exit
    fi
    gdbus call --session --dest org.freedesktop.secrets --object-path /org/freedesktop/secrets \
        --method org.freedesktop.Secret.Service.SetAlias default /org/freedesktop/secrets/collection/login
    CLOUDLEAF_R42_KEYRING_SCENARIO=unlocked cargo test -p cloudleaf-translation-panel --lib --locked --offline "$test_name" -- --exact --nocapture
    if (( $# )); then CLOUDLEAF_R42_KEYRING_SCENARIO=unlocked "$@"; fi
    gdbus call --session --dest org.freedesktop.secrets --object-path /org/freedesktop/secrets \
        --method org.freedesktop.Secret.Service.Lock "['/org/freedesktop/secrets/collection/login']"
    CLOUDLEAF_R42_KEYRING_SCENARIO=locked cargo test -p cloudleaf-translation-panel --lib --locked --offline "$test_name" -- --exact --nocapture
    exit
fi

export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}" CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
sandbox=$(mktemp -d)
trap 'rm -rf -- "$sandbox"' EXIT
mkdir "$sandbox/allowed" "$sandbox/denied"

cat > "$sandbox/denied.conf" <<'CONF'
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
  "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <policy context="default">
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
    <allow own="*"/>
    <deny send_destination="org.freedesktop.secrets"/>
  </policy>
</busconfig>
CONF

dbus-run-session -- bash "$0" --actor allowed "$sandbox/allowed" "$@"
dbus-run-session --config-file="$sandbox/denied.conf" -- bash "$0" --actor denied "$sandbox/denied"
