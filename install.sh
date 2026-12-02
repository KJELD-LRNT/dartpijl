#!/usr/bin/env bash
# Dartpijl installer and updater (same layout as the kwartje installer).
#
#   curl -fsSL https://raw.githubusercontent.com/KJELD-LRNT/dartpijl/main/install.sh | sudo bash
#   curl -fsSL …/install.sh | sudo bash -s -- --version v0.1.1
#
# Run it again on an installed machine to update. Options: see --help.
set -Eeuo pipefail

SCRIPT_VERSION="1"
REPO="${DARTPIJL_REPO:-KJELD-LRNT/dartpijl}"
API="https://api.github.com/repos/${REPO}"

BIN=/usr/local/bin/dartpijl
LIB=/usr/local/lib/dartpijl
DOC=/usr/local/share/doc/dartpijl
ETC_DIR=/etc/dartpijl
CONFIG=$ETC_DIR/dartpijl.toml
DATA=/var/lib/dartpijl
DB=$DATA/dartpijl.db
BACKUPS=$DATA/backup
UNITS=/etc/systemd/system
LOG=/var/log/dartpijl-install.log
SVC_USER=dartpijl

ASSUME_YES=0
WANT_VERSION=""
MODE=""
PURGE=0
ARCHIVE="${DARTPIJL_ARCHIVE:-}"
INCLUDE_PRE=0
WORK=""
HAS_SYSTEMD=1

# ---------- output ----------

if [ -t 1 ]; then
  B=$'\e[1m'; DIM=$'\e[2m'; RED=$'\e[31m'; GRN=$'\e[32m'; YEL=$'\e[33m'; BLU=$'\e[34m'; R=$'\e[0m'
else
  B=""; DIM=""; RED=""; GRN=""; YEL=""; BLU=""; R=""
fi

log() { printf '%s %s\n' "$(date '+%F %T')" "$*" >>"$LOG" 2>/dev/null || true; }
say() { printf '%s\n' "$*"; log "$*"; }
step() { printf '\n%s==> %s%s\n' "$B$BLU" "$*" "$R"; log "== $*"; }
ok() { printf '%s✓%s %s\n' "$GRN" "$R" "$*"; log "ok: $*"; }
warn() { printf '%s! %s%s\n' "$YEL" "$*" "$R"; log "warn: $*"; }
die() { printf '%s✗ %s%s\n' "$RED" "$*" "$R" >&2; log "error: $*"; exit 1; }

cleanup() { [ -n "$WORK" ] && rm -rf "$WORK"; return 0; }
trap cleanup EXIT
# Never stop silently: an unexpected failure names the line.
trap 'printf "%s✗ Onverwachte fout op regel %s: %s (zie %s)%s\n" "$RED" "$LINENO" "$BASH_COMMAND" "$LOG" "$R" >&2; log "unexpected failure at line $LINENO: $BASH_COMMAND"' ERR

# Questions are read from the terminal, also with `curl | bash` (stdin is
# then the script): fd 3 for answers, fd 4 for prompts. DARTPIJL_TTY=<file>
# reads the answers from a file instead (tests).
TTY_OK=0
open_tty() {
  if [ -n "${DARTPIJL_TTY:-}" ]; then
    exec 3<"$DARTPIJL_TTY" 4>&2; TTY_OK=1
  elif { exec 3</dev/tty 4>/dev/tty; } 2>/dev/null; then
    TTY_OK=1
  fi
}
have_tty() { [ "$TTY_OK" = 1 ]; }

# ask "Question" "default" -> REPLY
ask() {
  local q="$1" def="${2:-}"
  if [ "$ASSUME_YES" = 1 ]; then REPLY="$def"; say "$q [$def] (--yes)"; return; fi
  have_tty || die "Geen terminal om vragen te stellen. Draai het script interactief, of gebruik --yes."
  if [ -n "$def" ]; then printf '%s [%s]: ' "$q" "$def" >&4; else printf '%s: ' "$q" >&4; fi
  IFS= read -r -u 3 REPLY || REPLY=""
  [ -z "$REPLY" ] && REPLY="$def"
  log "ask: $q -> $REPLY"
}

# ask_secret "Question" -> REPLY, without echo (answers files are read as is)
ask_secret() {
  local q="$1"
  have_tty || die "Geen terminal om vragen te stellen. Draai het script interactief, of gebruik --yes."
  printf '%s: ' "$q" >&4
  if [ -n "${DARTPIJL_TTY:-}" ]; then
    IFS= read -r -u 3 REPLY || REPLY=""
  else
    IFS= read -rs -u 3 REPLY || REPLY=""
    printf '\n' >&4
  fi
  log "ask: $q -> (verborgen)"
}

# confirm "Question" y|n (default) -> 0 for yes
confirm() {
  local q="$1" def="${2:-n}" hint
  if [ "$def" = y ]; then hint="J/n"; else hint="j/N"; fi
  if [ "$ASSUME_YES" = 1 ]; then say "$q [$hint] (--yes: $def)"; [ "$def" = y ]; return; fi
  have_tty || die "Geen terminal om vragen te stellen. Draai het script interactief, of gebruik --yes."
  printf '%s [%s]: ' "$q" "$hint" >&4
  local a; IFS= read -r -u 3 a || a=""
  a="$(printf '%s' "$a" | tr '[:upper:]' '[:lower:]')"
  [ -z "$a" ] && a="$def"
  log "confirm: $q -> $a"
  case "$a" in j|ja|y|yes) return 0 ;; *) return 1 ;; esac
}

usage() {
  cat <<EOF
Dartpijl installer (script $SCRIPT_VERSION)

Gebruik:  curl -fsSL https://raw.githubusercontent.com/$REPO/main/install.sh | sudo bash [-s -- opties]

Zonder opties: nieuwe installatie, of bijwerken als Dartpijl al geïnstalleerd is.

  --version TAG     deze release installeren of erheen bijwerken (ook een oudere)
  --list            beschikbare releases tonen
  --update          direct bijwerken naar de nieuwste release (zonder menu)
  --uninstall       Dartpijl verwijderen; data, back-ups en configuratie blijven staan
  --purge           met --uninstall: ook alle data, back-ups, configuratie en de gebruiker
  --pre             ook test-releases (pre-releases) tonen
  --archive FILE    een lokaal releasepakket (.tar.gz) gebruiken in plaats van te downloaden
  --yes             geen vragen: standaardkeuzes (proxy op deze machine, poorten 8080/8081)

Zonder vragen (sudo -E): DARTPIJL_PUBLIC_URL=https://…, de eerste beheerder met
DARTPIJL_ADMIN_EMAIL, DARTPIJL_PASSWORD en eventueel DARTPIJL_ADMIN_NAME, en
automatische uitslagen met DARTPIJL_DATASPORTSAPI_KEY=sk_live_….
Een andere repo: DARTPIJL_REPO=eigenaar/naam.
  -h, --help        deze hulp

Log: $LOG
EOF
}

parse_args() {
  while [ $# -gt 0 ]; do
    case "$1" in
      --version) WANT_VERSION="${2:-}"; [ -n "$WANT_VERSION" ] || die "--version verwacht een release, bijv. v0.1.2"; shift ;;
      --list) MODE=list ;;
      --update) MODE=update ;;
      --uninstall) MODE=uninstall ;;
      --purge) PURGE=1 ;;
      --pre) INCLUDE_PRE=1 ;;
      --archive) ARCHIVE="${2:-}"; [ -f "$ARCHIVE" ] || die "--archive: bestand niet gevonden: $ARCHIVE"; shift ;;
      --yes|-y) ASSUME_YES=1 ;;
      -h|--help) usage; exit 0 ;;
      *) die "Onbekende optie: $1 (zie --help)" ;;
    esac
    shift
  done
  if [ "$PURGE" = 1 ] && [ "$MODE" != uninstall ]; then die "--purge hoort bij --uninstall"; fi
}

# ---------- checks ----------

preflight() {
  [ "$(id -u)" = 0 ] || die "Draai dit script als root (sudo bash)."
  mkdir -p "$(dirname "$LOG")"; touch "$LOG"; chmod 0600 "$LOG"
  log "---- install.sh $SCRIPT_VERSION, args: ${ORIG_ARGS:-}"
  command -v apt-get >/dev/null || die "Dit script werkt met apt (Debian en afgeleiden). Zie deploy/INSTALL.md voor een handmatige installatie."
  local arch; arch="$(uname -m)"
  [ "$arch" = x86_64 ] || die "Er zijn alleen releases voor x86-64; deze machine is $arch. Bouw zelf vanaf de broncode (README)."
  if [ -d /run/systemd/system ]; then HAS_SYSTEMD=1; else
    HAS_SYSTEMD=0
    warn "systemd draait niet (container zonder init?). Bestanden worden geïnstalleerd, maar de service wordt niet gestart."
  fi
}

osr() { sed -nE "s/^$1=\"?([^\"]*)\"?$/\1/p" /etc/os-release 2>/dev/null | head -1; }

check_os() {
  local id ver name like
  id="$(osr ID)"; ver="$(osr VERSION_ID)"; name="$(osr PRETTY_NAME)"; like="$(osr ID_LIKE)"
  if [ "$id" = debian ] && { [ "$ver" = 12 ] || [ "$ver" = 13 ]; }; then
    ok "Besturingssysteem: $name"
  elif [ "$id" = debian ]; then
    warn "Besturingssysteem: $name. Getest op Debian 12 en 13; andere versies kunnen werken."
    confirm "Toch doorgaan?" y || die "Gestopt."
  else
    warn "Besturingssysteem: ${name:-onbekend}${like:+ (lijkt op: $like)}. Dartpijl is getest op Debian 12 en 13."
    confirm "Toch doorgaan?" y || die "Gestopt."
  fi
  # The release binary is built on Debian 12 (glibc 2.36).
  local glibc; glibc="$(ldd --version 2>/dev/null | head -1 | grep -oE '[0-9]+\.[0-9]+$' || true)"
  if [ -n "$glibc" ] && [ "$(printf '%s\n%s\n' 2.36 "$glibc" | sort -V | head -1)" != 2.36 ]; then
    die "glibc $glibc is te oud; de release heeft glibc 2.36 of nieuwer nodig (Debian 12 of nieuwer)."
  fi
}

apt_install() {
  local missing=() p
  for p in "$@"; do dpkg -s "$p" >/dev/null 2>&1 || missing+=("$p"); done
  [ ${#missing[@]} -eq 0 ] && return 0
  say "Installeren: ${missing[*]}"
  DEBIAN_FRONTEND=noninteractive apt-get update -qq >>"$LOG" 2>&1 || die "apt-get update mislukt (zie $LOG)"
  DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends "${missing[@]}" >>"$LOG" 2>&1 \
    || die "Installeren van ${missing[*]} mislukt (zie $LOG)"
}

base_packages() {
  apt_install ca-certificates curl jq tar gzip sqlite3 tzdata iproute2
  ok "Basispakketten aanwezig"
}

# ---------- releases ----------

installed_version() {
  [ -x "$BIN" ] || { echo ""; return; }
  "$BIN" --version 2>/dev/null | awk '{print $2}'
}

norm() { printf '%s' "$1" | sed -E 's/^v\.?//'; }   # v0.1.2 -> 0.1.2

# newer A B: true when A > B
newer() { [ "$1" != "$2" ] && [ "$(printf '%s\n%s\n' "$1" "$2" | sort -V | tail -1)" = "$1" ]; }

RELEASES_JSON=""
fetch_releases() {
  [ -n "$RELEASES_JSON" ] && return 0
  local out
  out="$(curl -fsSL -H 'Accept: application/vnd.github+json' "$API/releases?per_page=30" 2>>"$LOG")" \
    || die "Releases ophalen van github.com/$REPO mislukt. Is de machine online? (zie $LOG)"
  RELEASES_JSON="$(printf '%s' "$out" | jq -c --argjson pre "$INCLUDE_PRE" \
    '[.[] | select(.draft == false) | select($pre == 1 or .prerelease == false)
      | {tag: .tag_name, date: (.published_at // "" | .[0:10]), pre: .prerelease,
         body: (.body // ""),
         asset: ([.assets[] | select(.name | endswith("-x86_64-debian12.tar.gz"))][0].browser_download_url // ""),
         sha: ([.assets[] | select(.name | endswith("-x86_64-debian12.tar.gz.sha256"))][0].browser_download_url // "")}
      | select(.asset != "")]')"
  [ "$(printf '%s' "$RELEASES_JSON" | jq length)" -gt 0 ] || die "Geen releases met een Debian-pakket gevonden op github.com/$REPO."
}

list_releases() {
  fetch_releases
  local cur; cur="$(installed_version)"
  printf '%s' "$RELEASES_JSON" | jq -r '.[] | "\(.tag)\t\(.date)\t\(if .pre then "test-release" else "" end)"' |
    while IFS=$'\t' read -r tag date pre; do
      local mark=""; [ -n "$cur" ] && [ "$(norm "$tag")" = "$cur" ] && mark=" ← geïnstalleerd"
      printf '  %-12s %s %s%s\n' "$tag" "$date" "$pre" "$mark"
    done
}

# choose_release [only-newer-than] -> TAG
choose_release() {
  local floor="${1:-}"
  fetch_releases
  local tags=() t
  while IFS= read -r t; do
    if [ -z "$floor" ] || newer "$(norm "$t")" "$floor"; then tags+=("$t"); fi
  done < <(printf '%s' "$RELEASES_JSON" | jq -r '.[].tag')
  if [ -n "$WANT_VERSION" ]; then
    printf '%s' "$RELEASES_JSON" | jq -e --arg t "$WANT_VERSION" 'any(.[]; .tag == $t)' >/dev/null \
      || die "Release $WANT_VERSION niet gevonden. Beschikbaar: $(printf '%s' "$RELEASES_JSON" | jq -r '[.[].tag] | join(", ")')"
    TAG="$WANT_VERSION"; return
  fi
  if [ ${#tags[@]} -eq 0 ]; then TAG=""; return; fi
  say "Beschikbare releases:"
  local i=1
  for t in "${tags[@]:0:10}"; do
    local d; d="$(printf '%s' "$RELEASES_JSON" | jq -r --arg t "$t" '.[] | select(.tag == $t) | .date')"
    printf '  %2d) %-12s %s%s\n' "$i" "$t" "$d" "$([ $i = 1 ] && echo '  (nieuwste)')"
    i=$((i + 1))
  done
  ask "Kies een release (nummer of tag)" 1
  if [[ "$REPLY" =~ ^[0-9]+$ ]] && [ "$REPLY" -ge 1 ] && [ "$REPLY" -le "${#tags[@]}" ]; then
    TAG="${tags[$((REPLY - 1))]}"
  elif printf '%s' "$RELEASES_JSON" | jq -e --arg t "$REPLY" 'any(.[]; .tag == $t)' >/dev/null; then
    TAG="$REPLY"
  else
    die "Onbekende keuze: $REPLY"
  fi
}

show_notes() {
  local tag="$1" body
  body="$(printf '%s' "$RELEASES_JSON" | jq -r --arg t "$tag" '.[] | select(.tag == $t) | .body' | head -25)"
  [ -n "$body" ] && printf '%s\n%s\n%s\n' "${DIM}--- release notes $tag ---" "$body" "---${R}"
  return 0
}

# download TAG -> PKG (unpacked folder with dartpijl + deploy/)
download() {
  local tag="$1" url sha
  WORK="$(mktemp -d /tmp/dartpijl-install.XXXXXX)"
  chmod 0755 "$WORK"   # the dartpijl user runs the new binary for the restore test
  if [ -n "$ARCHIVE" ]; then
    cp "$ARCHIVE" "$WORK/pkg.tar.gz"
    [ -f "$ARCHIVE.sha256" ] && cp "$ARCHIVE.sha256" "$WORK/pkg.tar.gz.sha256"
    say "Lokaal pakket: $ARCHIVE"
  else
    url="$(printf '%s' "$RELEASES_JSON" | jq -r --arg t "$tag" '.[] | select(.tag == $t) | .asset')"
    sha="$(printf '%s' "$RELEASES_JSON" | jq -r --arg t "$tag" '.[] | select(.tag == $t) | .sha')"
    say "Downloaden: $url"
    curl -fsSL --retry 3 -o "$WORK/pkg.tar.gz" "$url" || die "Downloaden mislukt"
    [ -n "$sha" ] && curl -fsSL --retry 3 -o "$WORK/pkg.tar.gz.sha256" "$sha"
  fi
  if [ -f "$WORK/pkg.tar.gz.sha256" ]; then
    local want got
    want="$(awk '{print $1}' "$WORK/pkg.tar.gz.sha256")"
    got="$(sha256sum "$WORK/pkg.tar.gz" | awk '{print $1}')"
    [ "$want" = "$got" ] || die "Controlegetal (SHA-256) klopt niet: het pakket is beschadigd of aangepast. Gestopt."
    ok "Controlegetal (SHA-256) klopt"
  else
    [ -n "$ARCHIVE" ] || die "Geen .sha256 bij deze release; niet veilig om te installeren."
    warn "Geen .sha256 naast het lokale pakket; controle overgeslagen"
  fi
  tar xzf "$WORK/pkg.tar.gz" -C "$WORK"
  PKG="$(find "$WORK" -mindepth 1 -maxdepth 1 -type d -name 'dartpijl-*' | head -1)"
  [ -n "$PKG" ] && [ -x "$PKG/dartpijl" ] && [ -d "$PKG/deploy" ] || die "Onverwachte inhoud van het pakket"
  NEW_VERSION="$("$PKG/dartpijl" --version | awk '{print $2}')" || die "De nieuwe binary start niet op deze machine (glibc?)"
  ok "Dartpijl $NEW_VERSION uitgepakt"
}

# ---------- access ----------

this_ip() {
  ip -4 route get 1.1.1.1 2>/dev/null | awk '{for (i = 1; i < NF; i++) if ($i == "src") {print $(i + 1); exit}}'
}

port_free() { ! ss -ltnH 2>/dev/null | awk '{print $4}' | grep -qE "[:.]$1\$"; }

valid_ip() { [[ "$1" =~ ^([0-9]{1,3}\.){3}[0-9]{1,3}$ ]] || [[ "$1" =~ : ]]; }

as_cidr() { if [[ "$1" == *:* ]]; then printf '%s/128' "$1"; else printf '%s/32' "$1"; fi; }

# ask_port "Question" default -> REPLY (a free port)
ask_port() {
  local q="$1" def="$2"
  while :; do
    ask "$q" "$def"
    if ! [[ "$REPLY" =~ ^[0-9]+$ ]] || [ "$REPLY" -lt 1024 ] || [ "$REPLY" -gt 65535 ]; then
      warn "Kies een poort tussen 1024 en 65535."; [ "$ASSUME_YES" = 1 ] && die "Ongeldige poort"; continue
    fi
    if ! port_free "$REPLY"; then
      warn "Poort $REPLY is al in gebruik."; [ "$ASSUME_YES" = 1 ] && die "Poort $REPLY bezet"; continue
    fi
    return
  done
}

choose_access() {
  cat <<EOF

${B}Hoe bereiken deelnemers de poule?${R}
Dartpijl spreekt zelf HTTP; HTTPS regelt je reverse proxy (Pangolin, Caddy, …).
Inloggen werkt alleen via HTTPS: de sessiecookie is beveiligd.

  ${B}A) De proxy (of Pangolin Newt) draait op deze machine${R} (aanbevolen)
     Dartpijl luistert alleen op 127.0.0.1 en vertrouwt alleen 127.0.0.1 als proxy.

  ${B}B) De proxy draait op een andere machine${R}
     Dartpijl luistert op het netwerkadres van deze machine en vertrouwt alleen
     het adres van die proxy.

Beheer (/admin) gaat ${B}niet${R} via de proxy maar via Tailscale: Dartpijl opent daarvoor
een tweede poort op 127.0.0.1, die 'tailscale serve' met HTTPS op je tailnet zet.

EOF
  ask "Kies A of B" A
  ACCESS="$(printf '%s' "$REPLY" | tr '[:lower:]' '[:upper:]')"
  ask_port "Poort voor deelnemers" 8080; PORT="$REPLY"
  while :; do
    ask_port "Poort voor beheer (alleen 127.0.0.1)" 8081; ADMIN_PORT="$REPLY"
    [ "$ADMIN_PORT" != "$PORT" ] && break
    warn "Kies een andere poort dan $PORT."; [ "$ASSUME_YES" = 1 ] && die "Poorten gelijk"
  done
  case "$ACCESS" in
    A) BIND="127.0.0.1:$PORT"; TRUSTED="127.0.0.1/32" ;;
    B)
      local me; me="$(this_ip)"
      ask "Netwerkadres van deze machine waarop Dartpijl luistert" "$me"; valid_ip "$REPLY" || die "Ongeldig IP-adres: $REPLY"
      BIND="$REPLY:$PORT"
      ask "IP-adres van de proxy (alleen dat adres wordt vertrouwd)" ""
      valid_ip "$REPLY" || die "Ongeldig IP-adres: $REPLY"
      TRUSTED="$(as_cidr "$REPLY")"
      warn "Leg het IP-adres van deze machine vast (DHCP-reservering), anders kan de proxy Dartpijl na een herstart niet vinden."
      ;;
    *) die "Kies A of B" ;;
  esac
  while :; do
    ask "Publiek adres van de poule (voor de uitnodigingslinks)" "${DARTPIJL_PUBLIC_URL:-https://dartpijl.example.nl}"
    [[ "$REPLY" =~ ^https?://[^/[:space:]]+$ ]] && break
    warn "Bijvoorbeeld https://poule.example.nl (zonder / aan het eind)."; [ "$ASSUME_YES" = 1 ] && die "Ongeldig adres"
  done
  PUBLIC_URL="$REPLY"
  ok "Deelnemers: $BIND (via de proxy), beheer: 127.0.0.1:$ADMIN_PORT (via Tailscale)"
}

# ---------- tailscale ----------

setup_tailscale() {
  local port="$1"
  if ! command -v tailscale >/dev/null; then
    cat <<EOF

${B}Tailscale installeren?${R}
- Het script draait dan het officiële installatiescript van Tailscale
  (https://tailscale.com/install.sh); dat voegt hun pakketbron toe en
  installeert 'tailscale'. Dartpijl heeft geen band met Tailscale Inc.
- Je hebt een eigen Tailscale-account nodig en gaat bij het inloggen akkoord
  met hun voorwaarden (https://tailscale.com/terms).
EOF
    [ -c /dev/net/tun ] || warn "/dev/net/tun ontbreekt. In een Proxmox-LXC moet je die eerst doorgeven; zie deploy/INSTALL.md §1."
    # Never accept a third party's software and terms on someone's behalf.
    if [ "$ASSUME_YES" = 1 ]; then
      say "--yes: Tailscale wordt niet automatisch geïnstalleerd (dat vraagt jouw eigen akkoord)."
      say "Later: curl -fsSL https://tailscale.com/install.sh | sh && tailscale up && tailscale serve --bg $port"
      return
    fi
    if ! confirm "Tailscale nu installeren?" y; then
      say "Overgeslagen. Later: curl -fsSL https://tailscale.com/install.sh | sh && tailscale up && tailscale serve --bg $port"
      return
    fi
    curl -fsSL https://tailscale.com/install.sh | sh >>"$LOG" 2>&1 || { warn "Tailscale installeren mislukt (zie $LOG)"; return; }
    ok "Tailscale geïnstalleerd"
  fi
  if [ "$HAS_SYSTEMD" = 1 ] && ! tailscale status >/dev/null 2>&1; then
    say "Log in bij Tailscale: open de link die zo verschijnt en meld je aan."
    ask "Naam van deze machine in je tailnet" dartpijl
    tailscale up --hostname "$REPLY" </dev/null || { warn "tailscale up mislukt; draai het later zelf"; return; }
  fi
  if tailscale serve --bg "$port" >>"$LOG" 2>&1; then
    ok "tailscale serve: HTTPS op je tailnet → 127.0.0.1:$port (beheer)"
    TS_URL="$(tailscale serve status 2>/dev/null | grep -oE 'https://[^ ]+' | head -1 || true)"
  else
    warn "tailscale serve lukte niet. Zet in de Tailscale-console MagicDNS en HTTPS-certificaten aan en draai: tailscale serve --bg $port"
  fi
}

# ---------- automatic results ----------

SYNC_API="https://api.datasportsapi.com"

valid_key() { [[ "$1" =~ ^[A-Za-z0-9_-]{10,200}$ ]]; }

# test_key KEY -> prints the HTTP status (000 = no connection). The key goes
# to curl through a private header file, never on its command line.
test_key() {
  local hdr code
  hdr="$(mktemp)"; chmod 0600 "$hdr"
  printf 'Authorization: Bearer %s\n' "$1" >"$hdr"
  code="$(curl -s -m 20 -o /dev/null -w '%{http_code}' -H "@$hdr" "$SYNC_API/v2/leagues?category=1007939" || true)"
  rm -f "$hdr"
  printf '%s' "${code:-000}"
}

# choose_sync -> SYNC_KEY (empty = enter results by hand)
choose_sync() {
  SYNC_KEY=""
  if [ "$ASSUME_YES" = 1 ]; then
    if [ -n "${DARTPIJL_DATASPORTSAPI_KEY:-}" ]; then
      valid_key "$DARTPIJL_DATASPORTSAPI_KEY" || die "DARTPIJL_DATASPORTSAPI_KEY bevat ongeldige tekens."
      SYNC_KEY="$DARTPIJL_DATASPORTSAPI_KEY"
      ok "Automatische uitslagen aan (sleutel uit DARTPIJL_DATASPORTSAPI_KEY, niet gecontroleerd)"
    else
      say "Automatische uitslagen: uit (geen DARTPIJL_DATASPORTSAPI_KEY). Later aan te zetten, zie INSTALL.md §5b."
    fi
    return
  fi
  cat <<TXT

${B}Automatische uitslagen?${R}
Met een gratis sleutel van DataSportsAPI (https://datasportsapi.com, 100
verzoeken per dag) vult Dartpijl zelf speeltijden, uitslagen, 180's, hoogste
uitgooi en gemiddelde in. Een uitslag die je zelf invoert, gaat altijd voor.
Maak een account op datasportsapi.com en kopieer daar de ${B}secret key${R}
(begint met sk_live_). Laat leeg om alles zelf in te voeren.

TXT
  local tries=0 code
  while [ $tries -lt 3 ]; do
    tries=$((tries + 1))
    ask_secret "DataSportsAPI-sleutel (leeg = zelf invoeren)"
    REPLY="$(printf '%s' "$REPLY" | tr -d '[:space:]')"
    if [ -z "$REPLY" ]; then say "Automatische uitslagen: uit. Later aan te zetten, zie INSTALL.md §5b."; return; fi
    if ! valid_key "$REPLY"; then warn "Dat ziet er niet uit als een sleutel (alleen letters, cijfers, _ en -)."; continue; fi
    case "$REPLY" in
      pk_*) warn "Dit is een publieke widgetsleutel (pk_…). Gebruik de secret key (sk_live_…)."; continue ;;
      sk_*) ;;
      *) warn "Een secret key van DataSportsAPI begint met sk_live_. Weet je zeker dat dit de goede is?" ;;
    esac
    say "Sleutel controleren bij DataSportsAPI (1 verzoek)…"
    code="$(test_key "$REPLY")"
    case "$code" in
      200) SYNC_KEY="$REPLY"; ok "Sleutel werkt; automatische uitslagen aan"; return ;;
      401|403) warn "DataSportsAPI weigert deze sleutel (HTTP $code)." ;;
      429) SYNC_KEY="$REPLY"; warn "Limiet van DataSportsAPI bereikt; de sleutel is wel bekend. Automatische uitslagen aan."; return ;;
      *)
        warn "Kon de sleutel niet controleren (HTTP $code; geen internet?)."
        if confirm "Toch deze sleutel gebruiken?" y; then SYNC_KEY="$REPLY"; ok "Automatische uitslagen aan (niet gecontroleerd)"; return; fi ;;
    esac
  done
  warn "Geen werkende sleutel; automatische uitslagen blijven uit. Later aan te zetten, zie INSTALL.md §5b."
}

has_sync_key() { grep -qE '^datasportsapi_key = "' "$CONFIG"; }

# put SYNC_KEY into an existing config (update path)
store_sync_key() {
  if grep -qE '^#? ?datasportsapi_key = ' "$CONFIG"; then
    sed -i -E "s|^#? ?datasportsapi_key = .*|datasportsapi_key = \"$SYNC_KEY\"|" "$CONFIG"
  else
    printf '\n# Automatic results (DataSportsAPI)\ndatasportsapi_key = "%s"\n' "$SYNC_KEY" >>"$CONFIG"
  fi
  has_sync_key || die "Sleutel opslaan in $CONFIG mislukt"
  ok "Sleutel opgeslagen in $CONFIG"
}

# ---------- install ----------

install_files() {
  local d="$PKG/deploy"
  id "$SVC_USER" >/dev/null 2>&1 || useradd --system --home-dir "$DATA" --shell /usr/sbin/nologin "$SVC_USER"
  install -d -o "$SVC_USER" -g "$SVC_USER" -m 0750 "$DATA" "$BACKUPS"
  install -d -o root -g "$SVC_USER" -m 0750 "$ETC_DIR"
  install -d -m 0755 "$LIB" "$DOC"
  install -m 0755 "$PKG/dartpijl" "$BIN"
  install -m 0755 "$d"/restore.sh "$LIB/"
  install -m 0644 "$d"/INSTALL.md "$d"/dartpijl.example.toml "$DOC/"
  local changed=0 f
  for f in "$d"/*.service "$d"/*.timer; do
    if ! cmp -s "$f" "$UNITS/$(basename "$f")"; then install -m 0644 "$f" "$UNITS/"; changed=1; fi
  done
  [ "$HAS_SYSTEMD" = 1 ] && [ "$changed" = 1 ] && systemctl daemon-reload
  ok "Programma, herstelscript en systemd-units geïnstalleerd"
}

write_config() {
  if [ -f "$CONFIG" ]; then ok "Bestaande configuratie behouden: $CONFIG"; return; fi
  local tmp; tmp="$(mktemp)"
  sed -e "s|^database_path = .*|database_path = \"$DB\"|" \
      -e "s|^bind = .*|bind = \"$BIND\"|" \
      -e "s|^# admin_bind = .*|admin_bind = \"127.0.0.1:$ADMIN_PORT\"|" \
      -e "s|^public_url = .*|public_url = \"$PUBLIC_URL\"|" \
      -e "s|^trusted_proxies = .*|trusted_proxies = [\"$TRUSTED\"]|" \
      -e "s|^backup_dir = .*|backup_dir = \"$BACKUPS\"|" \
      -e "s|^cookie_secure = .*|cookie_secure = true|" \
      "$PKG/deploy/dartpijl.example.toml" >"$tmp"
  if [ -n "${SYNC_KEY:-}" ]; then sed -i -E "s|^# datasportsapi_key = .*|datasportsapi_key = \"$SYNC_KEY\"|" "$tmp"; fi
  install -o root -g "$SVC_USER" -m 0640 "$tmp" "$CONFIG"; rm -f "$tmp"
  grep -q "^bind = \"$BIND\"" "$CONFIG" && grep -q "^admin_bind = " "$CONFIG" || die "Configuratie schrijven mislukt"
  ok "Configuratie geschreven: $CONFIG"
}

as_svc() { runuser -u "$SVC_USER" -- "$@"; }

# create_admin NAME EMAIL PASSWORD -> 0 on success, else the reason on stdout.
# The password goes in on stdin, never as an argument.
create_admin() {
  local out
  if out="$(printf '%s\n' "$3" | as_svc "$BIN" --config "$CONFIG" create-user --name "$1" --email "$2" --admin 2>&1 >/dev/null)"; then
    return 0
  fi
  printf '%s' "$out" | sed -n 's/^Error: //p' | head -1
  return 1
}

first_admin() {
  as_svc "$BIN" --config "$CONFIG" migrate >>"$LOG" 2>&1 || die "Database aanmaken mislukt (zie $LOG)"
  local n; n="$(sqlite3 "$DB" 'SELECT COUNT(*) FROM users' 2>/dev/null || echo 0)"
  if [ "$n" != 0 ]; then ok "Database bevat al $n deelnemer(s)"; return; fi
  local why
  if [ "$ASSUME_YES" = 1 ]; then
    if [ -n "${DARTPIJL_ADMIN_EMAIL:-}" ] && [ -n "${DARTPIJL_PASSWORD:-}" ]; then
      why="$(create_admin "${DARTPIJL_ADMIN_NAME:-Beheerder}" "$DARTPIJL_ADMIN_EMAIL" "$DARTPIJL_PASSWORD")" \
        || die "Beheerder aanmaken mislukt: $why"
      ADMIN_EMAIL="$DARTPIJL_ADMIN_EMAIL"
      ok "Beheerder $ADMIN_EMAIL aangemaakt"
      return
    fi
    ADMIN_LINK="$(as_svc "$BIN" --config "$CONFIG" invite --admin --days 7 --note "eerste beheerder" 2>>"$LOG")" \
      || die "Uitnodiging aanmaken mislukt (zie $LOG)"
    ok "Uitnodiging voor de eerste beheerder gemaakt (7 dagen geldig)"
    return
  fi
  say "Maak je eigen account aan. Dit wordt de ${B}beheerder${R}: die zet het toernooi klaar, voert de loting in en maakt de uitnodigingen voor de deelnemers."
  local name email pw pw2 tries=0
  while :; do ask "Naam (zichtbaar in het klassement)" ""; name="$REPLY"; [ -n "$name" ] && break; warn "Vul een naam in."; done
  while :; do ask "E-mailadres (om mee in te loggen)" ""; email="$REPLY"; [[ "$email" == ?*@?*.?* ]] && break; warn "Vul een geldig e-mailadres in."; done
  while [ $tries -lt 3 ]; do
    tries=$((tries + 1))
    ask_secret "Wachtwoord (minimaal 10 tekens, wordt niet getoond)"; pw="$REPLY"
    ask_secret "Herhaal het wachtwoord"; pw2="$REPLY"
    if [ "$pw" != "$pw2" ]; then warn "De wachtwoorden komen niet overeen."; continue; fi
    if why="$(create_admin "$name" "$email" "$pw")"; then
      ADMIN_EMAIL="$email"
      ok "Beheerder $email aangemaakt"
      return
    fi
    warn "${why:-Account aanmaken mislukt (zie $LOG).}"
  done
  ADMIN_LINK="$(as_svc "$BIN" --config "$CONFIG" invite --admin --days 7 --note "eerste beheerder" 2>>"$LOG")" \
    || die "Uitnodiging aanmaken mislukt (zie $LOG)"
  warn "Geen account aangemaakt; je krijgt aan het eind een uitnodigingslink."
}

health() {
  local addr="$1" host port i
  port="${addr##*:}"; host="${addr%:*}"
  for i in $(seq 1 20); do
    if [ "$(curl -s -o /dev/null -w '%{http_code}' "http://$host:$port/healthz" || true)" = 200 ]; then return 0; fi
    sleep 1
  done
  return 1
}

current_bind() { sed -nE 's/^bind = "([^"]+)".*/\1/p' "$CONFIG" | head -1; }
current_admin_port() { sed -nE 's/^admin_bind = "[^"]*:([0-9]+)".*/\1/p' "$CONFIG" | head -1; }

start_services() {
  if [ "$HAS_SYSTEMD" = 0 ]; then warn "Geen systemd: start Dartpijl zelf met: runuser -u $SVC_USER -- $BIN --config $CONFIG serve"; return; fi
  systemctl daemon-reload
  systemctl enable --now dartpijl.service >>"$LOG" 2>&1
  systemctl enable --now dartpijl-restore-test.timer >>"$LOG" 2>&1
  if health "$(current_bind)"; then ok "Dartpijl draait"; else
    journalctl -u dartpijl.service -n 30 --no-pager || true
    die "Dartpijl start niet (zie hierboven en $LOG)"
  fi
  if as_svc "$BIN" --config "$CONFIG" backup >>"$LOG" 2>&1; then
    ok "Eerste back-up gemaakt in $BACKUPS (daarna elk uur vanzelf)"
  else
    warn "Eerste back-up mislukt (zie $LOG)"
  fi
}

do_install() {
  step "1/8 Controles"
  check_os
  base_packages
  step "2/8 Release kiezen"
  if [ -n "$ARCHIVE" ]; then TAG="(lokaal)"; else choose_release; fi
  [ -n "$TAG" ] || die "Geen release gevonden"
  [ -z "$ARCHIVE" ] && show_notes "$TAG"
  download "$TAG"
  if [ "$(cat /etc/timezone 2>/dev/null || timedatectl show -p Timezone --value 2>/dev/null || true)" != Europe/Amsterdam ]; then
    if confirm "Tijdzone op Europe/Amsterdam zetten? (alleen voor de logboeken; Dartpijl rekent zelf in Nederlandse tijd)" y; then
      if [ "$HAS_SYSTEMD" = 1 ]; then timedatectl set-timezone Europe/Amsterdam; else ln -sf /usr/share/zoneinfo/Europe/Amsterdam /etc/localtime; echo Europe/Amsterdam >/etc/timezone; fi
      ok "Tijdzone Europe/Amsterdam"
    fi
  fi
  step "3/8 Toegang"
  choose_access
  step "4/8 Automatische uitslagen"
  choose_sync
  step "5/8 Installeren"
  install_files
  write_config
  step "6/8 Database en eerste beheerder"
  ADMIN_LINK=""
  ADMIN_EMAIL=""
  first_admin
  step "7/8 Starten"
  start_services
  TS_URL=""
  step "8/8 Tailscale (beheer)"
  setup_tailscale "$ADMIN_PORT"
  summary
}

summary() {
  cat <<EOF

${GRN}${B}Dartpijl $(installed_version) is geïnstalleerd.${R}

  Deelnemers:      $PUBLIC_URL  → proxy naar http://$(current_bind)
  Beheer:          ${TS_URL:-https://<naam>.<tailnet>.ts.net}/admin  (tailscale serve → 127.0.0.1:$ADMIN_PORT)
  Configuratie:    $CONFIG
  Data:            $DATA   (back-ups elk uur in $BACKUPS, hersteltest elke nacht)
  Logboek:         journalctl -u dartpijl.service -f
  Bijwerken:       draai dit script opnieuw
  Handleiding:     $DOC/INSTALL.md
EOF
  if has_sync_key; then
    say "  Uitslagen:       automatisch via DataSportsAPI (status: Beheer → Automatische uitslagen)"
  else
    say "  Uitslagen:       zelf invoeren (automatisch kan later, zie INSTALL.md §5b)"
  fi
  if [ -n "${ADMIN_EMAIL:-}" ]; then
    cat <<EOF

${B}Beheerder:${R} log in met $ADMIN_EMAIL op ${TS_URL:-https://<naam>.<tailnet>.ts.net}/admin
Zet daar het toernooi klaar, importeer de loting en maak de uitnodigingen
voor de deelnemers (Beheer → Uitnodiging maken).
EOF
  fi
  if [ -n "${ADMIN_LINK:-}" ]; then
    cat <<EOF

${B}Eerste beheerder:${R} open deze link en maak je account aan (7 dagen geldig):
  $ADMIN_LINK
Werkt de proxy nog niet? Vervang het begin door je Tailscale-adres:
  ${TS_URL:-https://<naam>.<tailnet>.ts.net}/invite/${ADMIN_LINK##*/invite/}
EOF
  fi
  say ""
  say "Proxy: stuur $PUBLIC_URL naar http://$(current_bind); blokkeer daar /admin (INSTALL.md §3)."
  return 0
}

# ---------- update ----------

do_update() {
  local cur="$1"
  step "Bijwerken"
  base_packages
  say "Geïnstalleerd: Dartpijl $cur"
  if [ -n "$ARCHIVE" ]; then TAG="(lokaal)"; else
    fetch_releases
    local latest; latest="$(printf '%s' "$RELEASES_JSON" | jq -r '.[0].tag')"
    say "Nieuwste release: $latest"
    if [ -n "$WANT_VERSION" ]; then choose_release
    elif newer "$(norm "$latest")" "$cur"; then
      if [ "$MODE" = update ]; then TAG="$latest"; else choose_release "$cur"; fi
    else
      ok "Je hebt de nieuwste versie."
      say "Een andere versie kiezen kan met --version <tag> (zie --list)."
      return 0
    fi
    show_notes "$TAG"
  fi
  download "$TAG"
  if [ "$NEW_VERSION" = "$cur" ]; then
    confirm "Versie $cur is al geïnstalleerd. Opnieuw installeren?" n || return 0
  elif newer "$cur" "$NEW_VERSION"; then
    warn "Je gaat TERUG van $cur naar $NEW_VERSION."
    warn "Heeft de nieuwere versie de database al bijgewerkt, dan weigert de oudere te starten;"
    warn "dan kun je alleen terug met de back-up van vóór de update (INSTALL.md §7)."
    confirm "Toch teruggaan?" n || die "Gestopt."
  fi
  confirm "Bijwerken naar $NEW_VERSION?" y || die "Gestopt."

  say "Verse back-up maken…"
  local snapshot
  snapshot="$(as_svc "$BIN" --config "$CONFIG" backup 2>>"$LOG")" || die "Back-up mislukt; er is niets veranderd (zie $LOG)"
  ok "Back-up: $snapshot"
  say "Hersteltest met de nieuwe versie (je echte gegevens blijven onaangeroerd)…"
  as_svc "$PKG/dartpijl" --config "$CONFIG" restore-test --file "$snapshot" >>"$LOG" 2>&1 \
    || die "Hersteltest mislukt met $NEW_VERSION; er is niets veranderd. Zie $LOG."
  ok "Hersteltest geslaagd"

  cp -p "$BIN" "$BIN.vorige"
  install_files
  new_settings
  if ! has_sync_key && [ "$ASSUME_YES" != 1 ] && confirm "Automatische uitslagen (DataSportsAPI) aanzetten?" n; then
    choose_sync
    [ -n "$SYNC_KEY" ] && store_sync_key
  fi
  if [ "$HAS_SYSTEMD" = 0 ]; then ok "Bijgewerkt naar $NEW_VERSION (start de service zelf)"; return; fi
  systemctl restart dartpijl.service
  if health "$(current_bind)"; then
    ok "Dartpijl $NEW_VERSION draait. De vorige versie staat als $BIN.vorige."
    return 0
  fi
  warn "Dartpijl $NEW_VERSION start niet. Terugzetten…"
  journalctl -u dartpijl.service -n 30 --no-pager || true
  systemctl stop dartpijl.service || true
  local aside; aside="$DB.mislukt-$(date +%Y%m%d-%H%M%S)"
  mv "$DB" "$aside"; rm -f "$DB-wal" "$DB-shm"
  install -o "$SVC_USER" -g "$SVC_USER" -m 0640 "$snapshot" "$DB"
  warn "Database teruggezet van $snapshot (de bijgewerkte staat bewaard als $aside)"
  install -m 0755 "$BIN.vorige" "$BIN"
  systemctl start dartpijl.service
  if health "$(current_bind)"; then die "Teruggezet naar $cur; Dartpijl draait weer. Meld het probleem met de uitvoer hierboven."; fi
  die "Terugzetten lukte niet. Zie journalctl -u dartpijl.service en INSTALL.md §7."
}

new_settings() {
  local k missing=()
  while IFS= read -r k; do
    grep -qE "^#? ?$k = " "$CONFIG" || missing+=("$k")
  done < <(sed -nE 's/^#? ?([a-z_]+) = .*/\1/p' "$DOC/dartpijl.example.toml" | sort -u)
  [ ${#missing[@]} -gt 0 ] && say "Nieuwe instellingen in deze versie (optioneel): ${missing[*]} — zie $DOC/dartpijl.example.toml"
  return 0
}

# ---------- uninstall ----------

do_uninstall() {
  step "Dartpijl verwijderen"
  cat <<EOF
Dit verwijdert:
  - de service en timer (dartpijl*.service, dartpijl*.timer)
  - $BIN, $LIB, $DOC
EOF
  if [ "$PURGE" = 1 ]; then
    cat <<EOF
${RED}${B}en met --purge ook ALLES hieronder, definitief:${R}
${RED}  - $DATA      (database met alle teams, voorspellingen en uitslagen, en de back-ups)
  - $ETC_DIR          (configuratie)
  - de systeemgebruiker '$SVC_USER'${R}
Snapshots in Proxmox Backup Server worden niet aangeraakt.
EOF
  else
    say "Blijft staan: $DATA (data en back-ups) en $ETC_DIR (configuratie)."
  fi
  say "${B}Dit kan niet ongedaan worden gemaakt.${R}"
  [ "$ASSUME_YES" = 1 ] && die "Verwijderen vraagt altijd om bevestiging; --yes werkt hier niet."
  confirm "Weet je zeker dat je Dartpijl wilt verwijderen?" n || die "Gestopt; er is niets verwijderd."
  local word=verwijderen; [ "$PURGE" = 1 ] && word="ALLES VERWIJDEREN"
  ask "Typ '$word' om te bevestigen" ""
  [ "$REPLY" = "$word" ] || die "Niet bevestigd; er is niets verwijderd."

  if [ "$HAS_SYSTEMD" = 1 ]; then
    local u
    for u in $(systemctl list-unit-files 'dartpijl*' --no-legend 2>/dev/null | awk '{print $1}'); do
      systemctl disable --now "$u" >>"$LOG" 2>&1 || true
    done
  fi
  rm -f "$UNITS"/dartpijl*.service "$UNITS"/dartpijl*.timer
  [ "$HAS_SYSTEMD" = 1 ] && systemctl daemon-reload
  rm -f "$BIN" "$BIN.vorige"; rm -rf "$LIB" "$DOC"
  ok "Programma en services verwijderd"
  if [ "$PURGE" = 1 ]; then
    rm -rf "$DATA" "$ETC_DIR"
    id "$SVC_USER" >/dev/null 2>&1 && userdel "$SVC_USER" 2>/dev/null || true
    ok "Data, back-ups, configuratie en gebruiker verwijderd"
  fi
  command -v tailscale >/dev/null && say "Tailscale blijft geïnstalleerd. 'tailscale serve' stoppen: tailscale serve reset"
  return 0
}

# ---------- main ----------

main() {
  ORIG_ARGS="$*"
  parse_args "$@"
  [ "$ASSUME_YES" = 1 ] || open_tty
  printf '%sDartpijl installer%s %s(script %s, github.com/%s)%s\n' "$B" "$R" "$DIM" "$SCRIPT_VERSION" "$REPO" "$R"
  preflight
  case "$MODE" in
    list) apt_install ca-certificates curl jq; list_releases; exit 0 ;;
    uninstall) do_uninstall; exit 0 ;;
  esac
  local cur; cur="$(installed_version)"
  if [ -n "$cur" ]; then
    [ -f "$CONFIG" ] || die "$BIN bestaat maar $CONFIG niet; los dat eerst op of verwijder Dartpijl (--uninstall)."
    do_update "$cur"
  else
    [ "$MODE" = update ] && die "Dartpijl is nog niet geïnstalleerd; draai het script zonder --update."
    do_install
  fi
}

main "$@"
