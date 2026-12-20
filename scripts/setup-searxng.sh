#!/usr/bin/env bash
# Optional, owner-started local search service for Ubuntu under WSL2.
set -euo pipefail
umask 077
root="${ARK_SEARXNG_DIR:-$HOME/.local/share/ark/searxng}"
case "${1:-}" in
  install)
    command -v git >/dev/null
    command -v python3 >/dev/null
    mkdir -p "$root"
    if [[ ! -d "$root/source/.git" ]]; then
      git clone --depth 1 https://github.com/searxng/searxng.git "$root/source"
    fi
    python3 -m venv "$root/venv"
    "$root/venv/bin/python" -m pip install --upgrade pip setuptools wheel
    "$root/venv/bin/python" -m pip install pyyaml msgspec typing-extensions pybind11
    "$root/venv/bin/python" -m pip install --use-pep517 --no-build-isolation -e "$root/source"
    if [[ ! -f "$root/settings.yml" ]]; then
      secret=$(python3 -c 'import secrets; print(secrets.token_hex(32))')
      cat > "$root/settings.yml" <<YAML
use_default_settings: true
server:
  bind_address: "127.0.0.1"
  port: 8888
  secret_key: "$secret"
  limiter: false
  public_instance: false
search:
  formats: [html, json]
YAML
    fi
    printf 'Installed local SearXNG revision %s\n' "$(git -C "$root/source" rev-parse HEAD)"
    printf 'Start with: bash scripts/setup-searxng.sh start\n'
    ;;
  start)
    [[ -f "$root/settings.yml" && -x "$root/venv/bin/python" ]] || { printf 'Run install first.\n' >&2; exit 1; }
    export SEARXNG_SETTINGS_PATH="$root/settings.yml"
    cd "$root/source"
    exec "$root/venv/bin/python" -m searx.webapp
    ;;
  *) printf 'Usage: bash scripts/setup-searxng.sh install|start\n' >&2; exit 2 ;;
esac
