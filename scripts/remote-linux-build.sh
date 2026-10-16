#!/usr/bin/env bash
set -euo pipefail
export PATH="$HOME/ssh-forward-build/tools/node-v22.22.2-linux-x64/bin:$HOME/.cargo/bin:$PATH"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
export CARGO_PROFILE_DEV_DEBUG=0
export CARGO_PROFILE_TEST_DEBUG=0
export CARGO_INCREMENTAL=0
root="$HOME/ssh-forward-build"
run="${1:?build ID required}"
[[ "$run" =~ ^[a-zA-Z0-9-]+$ ]] || exit 2
cd "$root/runs/$run"
exec 9>"$root/build.lock"
flock -n 9 || { echo 'Another remote build is active' >&2; exit 2; }
export CARGO_TARGET_DIR="$root/target"
node scripts/check-version.mjs
node scripts/check-ipc-contract.mjs
node scripts/check-code-size.mjs
node scripts/check-schema.mjs
node scripts/test-release-tools.mjs
cargo fmt --all -- --check
cargo clippy --locked --workspace -- -D warnings
cargo test --locked --workspace
cd apps/desktop
npm ci
npm run check
npm test
npm run build
npx --no-install tauri build --bundles deb
version=$(node -p "JSON.parse(require('fs').readFileSync('package.json','utf8')).version")
out="$root/artifacts/$run"
mkdir -p "$out"
shopt -s nullglob
packages=("$CARGO_TARGET_DIR/release/bundle/deb/"*"_${version}_"*.deb)
(( ${#packages[@]} > 0 )) || { echo 'No matching package produced' >&2; exit 1; }
cp "${packages[@]}" "$out/"
cd "$out"
sha256sum ./*.deb > SHA256SUMS
echo "Artifacts: $out"
