#!/usr/bin/env bash
# Construit le dépôt APT signé de RackLine à partir de paquets .deb.
#
# Le dépôt produit est statique (publié sur GitHub Pages par le workflow
# Release) et suit la disposition Debian classique :
#
#   <sortie>/
#   ├── dists/stable/InRelease, Release, Release.gpg
#   ├── dists/stable/main/binary-amd64/Packages(.gz)
#   ├── pool/main/r/rackline/*.deb
#   ├── rackline.gpg, rackline.asc    (clé publique, binaire et texte)
#   └── index.html                    (mode d'emploi)
#
# La clé de signature doit déjà être dans le trousseau GnuPG courant.
#
# Usage : scripts/depot-apt.sh <dossier des .deb> <sortie> <identifiant de clé> [url]

set -euo pipefail

aide() {
    cat <<'EOF'
Usage : scripts/depot-apt.sh <dossier des .deb> <sortie> <identifiant de clé> [url]

Construit un dépôt APT signé (distribution « stable », composant « main »)
avec tous les .deb du dossier donné.

  <dossier des .deb>     paquets à publier (plusieurs versions possibles)
  <sortie>               dossier du dépôt, vidé puis recréé
  <identifiant de clé>   clé GnuPG de signature (empreinte, id ou nom)
  [url]                  adresse publique du dépôt, pour la page d'accueil
                         (par défaut https://zerbaib.github.io/RackLine)
EOF
}

case "${1:-}" in
    -h | --help)
        aide
        exit 0
        ;;
esac

if [ $# -lt 3 ]; then
    aide >&2
    exit 2
fi

DEBS=$1
SORTIE=$2
CLE=$3
URL=${4:-https://zerbaib.github.io/RackLine}
DISTRIB=stable
COMPOSANT=main

for outil in apt-ftparchive dpkg-deb gpg gzip; do
    command -v "$outil" > /dev/null || {
        echo "Outil manquant : $outil (paquets apt-utils, gnupg)" >&2
        exit 1
    }
done

shopt -s nullglob
paquets=("$DEBS"/*.deb)
if [ ${#paquets[@]} -eq 0 ]; then
    echo "Aucun .deb dans $DEBS" >&2
    exit 1
fi

rm -rf "$SORTIE"
mkdir -p "$SORTIE/pool/$COMPOSANT/r/rackline"

# Architectures présentes dans les paquets (amd64 aujourd'hui).
archs=()
for deb in "${paquets[@]}"; do
    arch=$(dpkg-deb -f "$deb" Architecture)
    nom=$(dpkg-deb -f "$deb" Package)
    version=$(dpkg-deb -f "$deb" Version)
    # Nom de fichier normalisé : nom_version_arch.deb.
    cp "$deb" "$SORTIE/pool/$COMPOSANT/r/rackline/${nom}_${version}_${arch}.deb"
    case " ${archs[*]} " in
        *" $arch "*) ;;
        *) archs+=("$arch") ;;
    esac
    echo "Paquet : $nom $version ($arch)"
done

cd "$SORTIE"

for arch in "${archs[@]}"; do
    dossier="dists/$DISTRIB/$COMPOSANT/binary-$arch"
    mkdir -p "$dossier"
    apt-ftparchive --arch "$arch" packages "pool/$COMPOSANT" > "$dossier/Packages"
    gzip -9kn "$dossier/Packages"
done

apt-ftparchive \
    -o "APT::FTPArchive::Release::Origin=Rackline" \
    -o "APT::FTPArchive::Release::Label=Rackline" \
    -o "APT::FTPArchive::Release::Suite=$DISTRIB" \
    -o "APT::FTPArchive::Release::Codename=$DISTRIB" \
    -o "APT::FTPArchive::Release::Architectures=${archs[*]}" \
    -o "APT::FTPArchive::Release::Components=$COMPOSANT" \
    -o "APT::FTPArchive::Release::Description=Paquets Rackline" \
    release "dists/$DISTRIB" > Release.tmp
mv Release.tmp "dists/$DISTRIB/Release"

# InRelease (signature intégrée) et Release.gpg (signature détachée).
gpg --batch --yes --local-user "$CLE" --digest-algo SHA512 \
    --clearsign -o "dists/$DISTRIB/InRelease" "dists/$DISTRIB/Release"
gpg --batch --yes --local-user "$CLE" --digest-algo SHA512 \
    --armor --detach-sign -o "dists/$DISTRIB/Release.gpg" "dists/$DISTRIB/Release"

gpg --batch --yes --export "$CLE" > rackline.gpg
gpg --batch --yes --armor --export "$CLE" > rackline.asc
empreinte=$(gpg --batch --with-colons --fingerprint "$CLE" | awk -F: '$1 == "fpr" { print $10; exit }')

# GitHub Pages : servir les fichiers tels quels, sans Jekyll.
touch .nojekyll

cat > index.html <<EOF
<!DOCTYPE html>
<html lang="fr">
<head>
<meta charset="utf-8">
<title>Dépôt APT Rackline</title>
<style>
body { font-family: system-ui, sans-serif; max-width: 52rem; margin: 2rem auto; padding: 0 1rem; line-height: 1.5; }
pre { background: #f3f3f3; padding: .8rem; overflow-x: auto; }
code { font-size: .95em; }
</style>
</head>
<body>
<h1>Dépôt APT Rackline</h1>
<p>Ajouter le dépôt (une seule fois) :</p>
<pre><code>sudo install -d -m 0755 /etc/apt/keyrings
curl -fsSL $URL/rackline.gpg | sudo tee /etc/apt/keyrings/rackline.gpg &gt; /dev/null
echo "deb [signed-by=/etc/apt/keyrings/rackline.gpg] $URL $DISTRIB $COMPOSANT" \\
  | sudo tee /etc/apt/sources.list.d/rackline.list
sudo apt update
sudo apt install rackline</code></pre>
<p>Ensuite, <code>sudo apt update &amp;&amp; sudo apt upgrade</code> installe les nouvelles versions.</p>
<p>Empreinte de la clé de signature : <code>$empreinte</code></p>
<p><a href="https://github.com/Zerbaib/RackLine">Code source et releases</a></p>
</body>
</html>
EOF

echo "Dépôt APT prêt dans $SORTIE (clé $empreinte)"
find . -type f | sort
