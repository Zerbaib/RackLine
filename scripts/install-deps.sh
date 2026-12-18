#!/usr/bin/env bash
# Installe tout ce qu'il faut pour compiler RackLine (TUI + GUI) sous Linux :
# outils de compilation, bibliothèques de la GUI (Tauri / WebKitGTK) et Rust.
#
# Distributions prises en charge : Debian, Ubuntu (et dérivées), Fedora,
# AlmaLinux / Rocky / RHEL, Arch (et dérivées), openSUSE, Alpine.
#
# Usage : scripts/install-deps.sh [--yes] [--tests] [--sans-rust] [--dry-run]

set -euo pipefail

RUST_MIN="1.89"

OUI=0
TESTS=0
RUST=1
DRY_RUN=0

aide() {
    cat <<'EOF'
Usage : scripts/install-deps.sh [options]

Installe les dépendances de compilation de RackLine (TUI et GUI).

Options :
  -y, --yes      ne pose aucune question (installation non interactive)
  --tests        ajoute de quoi lancer tous les tests (sftp-server, MariaDB)
  --sans-rust    n'installe pas et ne met pas à jour Rust
  --dry-run      affiche les commandes sans les exécuter
  -h, --help     affiche cette aide

Lancez le script avec votre utilisateur habituel : les paquets système
passent par sudo, Rust (rustup) est installé dans votre dossier personnel.
EOF
}

for arg in "$@"; do
    case "$arg" in
        -y | --yes) OUI=1 ;;
        --tests) TESTS=1 ;;
        --sans-rust) RUST=0 ;;
        --dry-run) DRY_RUN=1 ;;
        -h | --help)
            aide
            exit 0
            ;;
        *)
            echo "Option inconnue : $arg" >&2
            aide >&2
            exit 2
            ;;
    esac
done

info() { printf '\033[1;34m==>\033[0m %s\n' "$*"; }
ok() { printf '\033[1;32m ok\033[0m %s\n' "$*"; }
erreur() { printf '\033[1;31merreur :\033[0m %s\n' "$*" >&2; }

# Exécute une commande, ou l'affiche seulement avec --dry-run.
run() {
    if [ "$DRY_RUN" -eq 1 ]; then
        printf '   + %s\n' "$*"
    else
        "$@"
    fi
}

# Préfixe sudo si on n'est pas root.
SUDO=()
if [ "$(id -u)" -ne 0 ]; then
    if command -v sudo >/dev/null 2>&1; then
        SUDO=(sudo)
    elif [ "$DRY_RUN" -eq 0 ]; then
        erreur "sudo est introuvable : relancez le script en root ou installez sudo."
        exit 1
    fi
fi
root() { run "${SUDO[@]}" "$@"; }

# --- Détection de la distribution ---------------------------------------------

if [ ! -r /etc/os-release ]; then
    erreur "/etc/os-release est introuvable : distribution non reconnue."
    exit 1
fi
# shellcheck disable=SC1091
. /etc/os-release
FAMILLES=" ${ID:-} ${ID_LIKE:-} "

famille() {
    case "$FAMILLES" in
        *" debian "* | *" ubuntu "*) echo debian ;;
        *" fedora "* | *" rhel "* | *" centos "*) echo fedora ;;
        *" arch "*) echo arch ;;
        *" suse "* | *" opensuse "*) echo suse ;;
        *" alpine "*) echo alpine ;;
        *) echo inconnue ;;
    esac
}

FAMILLE="$(famille)"
info "Distribution : ${PRETTY_NAME:-$ID} (famille $FAMILLE)"

# --- Paquets système ----------------------------------------------------------

paquets_debian() {
    local p=(build-essential curl file pkg-config
        libgtk-3-dev libwebkit2gtk-4.1-dev libsoup-3.0-dev
        libjavascriptcoregtk-4.1-dev librsvg2-dev
        libayatana-appindicator3-dev)
    [ "$TESTS" -eq 1 ] && p+=(openssh-sftp-server mariadb-server)
    local y=() env=()
    [ "$OUI" -eq 1 ] && y=(-y) && env=(env DEBIAN_FRONTEND=noninteractive)
    root apt-get update
    root "${env[@]}" apt-get install "${y[@]}" "${p[@]}"
}

paquets_fedora() {
    local y=()
    [ "$OUI" -eq 1 ] && y=(-y)
    # AlmaLinux / Rocky / RHEL : WebKitGTK et libxdo viennent de CRB et EPEL.
    if [ "${ID:-}" != "fedora" ]; then
        info "Activation des dépôts CRB et EPEL"
        root dnf install "${y[@]}" dnf-plugins-core epel-release
        root dnf config-manager --set-enabled crb
    fi
    local p=(gcc gcc-c++ make curl file pkgconf-pkg-config
        gtk3-devel webkit2gtk4.1-devel libsoup3-devel
        librsvg2-devel libappindicator-gtk3-devel)
    [ "$TESTS" -eq 1 ] && p+=(openssh-server mariadb-server)
    root dnf install "${y[@]}" "${p[@]}"
}

paquets_arch() {
    local y=()
    [ "$OUI" -eq 1 ] && y=(--noconfirm)
    local p=(base-devel curl file gtk3 webkit2gtk-4.1 libsoup3
        librsvg libappindicator-gtk3)
    [ "$TESTS" -eq 1 ] && p+=(openssh mariadb)
    root pacman -Sy --needed "${y[@]}" "${p[@]}"
}

paquets_suse() {
    local y=()
    [ "$OUI" -eq 1 ] && y=(-n)
    local p=(gcc gcc-c++ make curl file pkg-config
        gtk3-devel webkit2gtk3-devel libsoup-devel librsvg-devel
        libappindicator3-devel)
    [ "$TESTS" -eq 1 ] && p+=(openssh-server mariadb)
    root zypper "${y[@]}" install "${p[@]}"
}

paquets_alpine() {
    local p=(build-base curl file pkgconf gtk+3.0-dev
        webkit2gtk-4.1-dev libsoup3-dev librsvg-dev
        libayatana-appindicator-dev)
    [ "$TESTS" -eq 1 ] && p+=(openssh-sftp-server mariadb)
    root apk add "${p[@]}"
}

info "Installation des paquets système"
case "$FAMILLE" in
    debian) paquets_debian ;;
    fedora) paquets_fedora ;;
    arch) paquets_arch ;;
    suse) paquets_suse ;;
    alpine) paquets_alpine ;;
    *)
        erreur "distribution « ${ID:-?} » non prise en charge."
        echo "Installez à la main : compilateur C, pkg-config, GTK 3," >&2
        echo "WebKitGTK 4.1, libsoup 3, librsvg et libappindicator (en-têtes de dev)." >&2
        exit 1
        ;;
esac
ok "paquets système installés"

# --- Rust ---------------------------------------------------------------------

# Vrai si la version $1 (x.y[.z]) est au moins $2 (x.y).
version_ok() {
    local a b
    IFS=. read -r a b _ <<<"$1"
    local ma mb
    IFS=. read -r ma mb <<<"$2"
    [ "$a" -gt "$ma" ] || { [ "$a" -eq "$ma" ] && [ "$b" -ge "$mb" ]; }
}

if [ "$RUST" -eq 1 ]; then
    # rustup installé dans ~/.cargo mais pas encore dans le PATH du shell.
    [ -d "$HOME/.cargo/bin" ] && PATH="$HOME/.cargo/bin:$PATH"

    if command -v rustup >/dev/null 2>&1; then
        info "Mise à jour de Rust (rustup, canal stable)"
        run rustup toolchain install stable --profile minimal -c rustfmt,clippy
        run rustup default stable
    elif command -v cargo >/dev/null 2>&1 &&
        version_ok "$(rustc --version | cut -d' ' -f2)" "$RUST_MIN"; then
        ok "Rust $(rustc --version | cut -d' ' -f2) déjà présent (hors rustup)"
    else
        info "Installation de Rust avec rustup"
        if [ "$DRY_RUN" -eq 1 ]; then
            printf '   + %s\n' "curl https://static.rust-lang.org/rustup/rustup-init.sh | sh -s -- -y --profile minimal -c rustfmt,clippy"
        else
            curl --proto "=https" --tlsv1.2 -sSf https://static.rust-lang.org/rustup/rustup-init.sh |
                sh -s -- -y --profile minimal -c rustfmt,clippy
            PATH="$HOME/.cargo/bin:$PATH"
        fi
    fi

    if [ "$DRY_RUN" -eq 0 ]; then
        version="$(rustc --version | cut -d' ' -f2)"
        if ! version_ok "$version" "$RUST_MIN"; then
            erreur "Rust $version est trop ancien : il faut au moins $RUST_MIN."
            exit 1
        fi
        ok "Rust $version (minimum $RUST_MIN)"
    fi
fi

# --- Fin ----------------------------------------------------------------------

echo
ok "Tout est prêt. Pour compiler et installer RackLine :"
cat <<'EOF'
     source "$HOME/.cargo/env"          # si Rust vient d'être installé
     cargo install --path crates/tui    # TUI : rackline et rl
     cargo install --path crates/gui    # GUI : rackline-gui
EOF
