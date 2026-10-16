#!/usr/bin/env bash
set -euo pipefail
for host in nodejs.org static.rust-lang.org registry.npmjs.org archive.ubuntu.com; do
  getent hosts "$host" >/dev/null || { echo "DNS unavailable: $host" >&2; exit 2; }
done
available=$(df -Pk "$HOME" | awk 'NR==2 {print $4}')
if (( available < 15728640 )); then
  echo 'At least 15 GiB free disk space is required; 25 GiB recommended.' >&2
  exit 2
fi
mkdir -p "$HOME/ssh-forward-build/tools"
apt_options=(-o DPkg::Lock::Timeout=180)
if [[ "${APT_OFFICIAL_SOURCE:-0}" == 1 ]]; then
  sources="$HOME/ssh-forward-build/tools/ubuntu-build.list"
  printf '%s\n' \
    'deb https://archive.ubuntu.com/ubuntu jammy main universe' \
    'deb https://archive.ubuntu.com/ubuntu jammy-updates main universe' \
    'deb https://security.ubuntu.com/ubuntu jammy-security main universe' > "$sources"
  apt_options+=(-o "Dir::Etc::sourcelist=$sources" -o Dir::Etc::sourceparts=-)
fi
sudo apt-get "${apt_options[@]}" update
sudo apt-get "${apt_options[@]}" install -y build-essential curl ca-certificates pkg-config libssl-dev libwebkit2gtk-4.1-dev librsvg2-dev libayatana-appindicator3-dev patchelf xz-utils
cd "$HOME/ssh-forward-build/tools"
node_version=v22.22.2
archive="node-${node_version}-linux-x64.tar.xz"
curl --fail --location --retry 3 -O "https://nodejs.org/dist/${node_version}/${archive}"
curl --fail --location --retry 3 -O "https://nodejs.org/dist/${node_version}/SHASUMS256.txt"
grep " ${archive}$" SHASUMS256.txt | sha256sum -c -
tar -xf "$archive"
curl --fail --location --retry 3 https://sh.rustup.rs -o rustup-init.sh
sh rustup-init.sh -y --profile minimal
"$HOME/.cargo/bin/rustup" component add rustfmt clippy
echo "Setup complete. Node: $HOME/ssh-forward-build/tools/node-${node_version}-linux-x64/bin"
