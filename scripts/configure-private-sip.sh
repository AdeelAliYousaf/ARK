#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 2 || ( $1 != --apply && $1 != --check ) ]]; then
  echo "Usage: sudo bash scripts/configure-private-sip.sh --apply|--check TAILNET_IPV4" >&2
  exit 2
fi
mode=$1
address=$2
if [[ $EUID != 0 ]]; then
  echo "Run with sudo on the dedicated Asterisk Linux host." >&2
  exit 2
fi
if [[ ! $address =~ ^100\.([0-9]{1,3})\.[0-9]{1,3}\.[0-9]{1,3}$ ]]; then
  echo "Enter the Asterisk host's Tailscale IPv4 address." >&2
  exit 2
fi
second=$((10#${BASH_REMATCH[1]}))
if ((second < 64 || second > 127)) ||
   ! ip -4 -o addr show dev tailscale0 | awk -v wanted="$address" '{split($4,a,"/"); if(a[1]==wanted) found=1} END{exit !found}'; then
  echo "That IPv4 address is not assigned to tailscale0 on this Linux host." >&2
  exit 2
fi

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
templates="$root/infrastructure/asterisk"
configs=(ari extensions http pjsip rtp modules)
credential_dir=/etc/asterisk/ark-private

if [[ $mode == --apply ]]; then
  command -v asterisk >/dev/null
  command -v openssl >/dev/null
  umask 077
  install -d -m 0700 "$credential_dir"
  backup=$(mktemp -d /etc/asterisk/ark-backup.XXXXXX)
  stage=$(mktemp -d /tmp/ark-private-sip.XXXXXX)
  trap 'case "$stage" in /tmp/ark-private-sip.*) rm -rf -- "$stage";; esac' EXIT
  for kind in "${configs[@]}"; do
    if [[ -f /etc/asterisk/$kind.conf ]]; then cp -p -- "/etc/asterisk/$kind.conf" "$backup/"; fi
    cp -- "$templates/$kind.conf.example" "$stage/$kind.conf"
  done
  if [[ ! -s $credential_dir/ari-password ]]; then openssl rand -hex 24 > "$credential_dir/ari-password"; fi
  if [[ ! -s $credential_dir/sip-password ]]; then openssl rand -hex 24 > "$credential_dir/sip-password"; fi
  ari_password=$(<"$credential_dir/ari-password")
  sip_password=$(<"$credential_dir/sip-password")
  if [[ ! $ari_password =~ ^[a-f0-9]{48}$ || ! $sip_password =~ ^[a-f0-9]{48}$ || $ari_password == "$sip_password" ]]; then
    echo "Existing lab credentials do not match the expected format or are identical." >&2
    exit 2
  fi
  python3 - "$stage" "$credential_dir" "$address" <<'PY'
from pathlib import Path
import sys
stage, secrets = map(Path, sys.argv[1:3])
for name, replacements in {
    "pjsip.conf": {"TAILNET_IPV4": sys.argv[3], "REPLACE_WITH_UNIQUE_SIP_PASSWORD": (secrets / "sip-password").read_text().strip()},
    "ari.conf": {"REPLACE_WITH_DIFFERENT_ARI_PASSWORD": (secrets / "ari-password").read_text().strip()},
}.items():
    file = stage / name
    body = file.read_text()
    for old, new in replacements.items():
        body = body.replace(old, new)
    file.write_text(body)
PY
  systemctl stop asterisk
  for kind in "${configs[@]}"; do
    install -o root -g asterisk -m 0640 "$stage/$kind.conf" "/etc/asterisk/$kind.conf"
  done
  printf 'Previous configuration backed up to %s\n' "$backup"
  systemctl start asterisk
  printf 'Private passwords are in %s, readable only by root.\n' "$credential_dir"
fi

systemctl is-active --quiet asterisk
asterisk -rx 'pjsip show transport ark-private' | grep -F "$address:5060"
asterisk -rx 'http show status' | grep -E '127[.]0[.]0[.]1:8088'
for module in res_ari_channels res_ari_bridges chan_pjsip chan_rtp func_pjsip_aor; do
  asterisk -rx "module show like $module.so" | grep -E 'Running|1 modules loaded' >/dev/null
done
asterisk -rx 'pjsip show aor ark-owner'
echo 'Local configuration checks passed. Verify the registered phone and RTP from the Calling Center.'
