#!/usr/bin/env bash
# Fetch and build the Code-OSS extension host (pinned tag) into .cache/code-oss. Reference build only; never committed.
set -euo pipefail
cd "$(dirname "$0")/../../.."
TAG=1.143.1
DEST=.cache/code-oss
if [ ! -d "$DEST/.git" ]; then
  mkdir -p .cache
  git clone --depth 1 --branch "$TAG" https://github.com/microsoft/vscode "$DEST"
fi
cd "$DEST"
# Override the repo's .npmrc (targets Electron): natives must load in plain Node.
export npm_config_runtime=node
export npm_config_target="$(node -p process.versions.node)"
export npm_config_disturl=https://nodejs.org/dist
# .nvmrc wants Node 24.18.0 or newer; same major is enough for this build.
export VSCODE_SKIP_NODE_VERSION_CHECK=1
if [ ! -d node_modules/typescript ] || [ -n "${FORCE_NPM_CI:-}" ]; then
  # Full install builds every native module (some need Spectre libs). The ext host needs only
  # two of them, so fall back to --ignore-scripts and rebuild just those.
  if ! npm ci; then
    # the failed attempt leaves a half-removed tree and Windows may still hold files (EBUSY): retry
    for i in 1 2 3 4 5 6; do sleep 5; rm -rf node_modules && break; done
    [ ! -e node_modules ]
    npm ci --ignore-scripts
    # --ignore-scripts also skipped the build/ tools (esbuild) that transpile-client needs
    (cd build && npm ci --ignore-scripts)
    # The two natives demand Spectre-mitigated MSVC libs (an optional VS component). Build them without.
    for m in @vscode/spdlog @vscode/native-watchdog; do
      sed -i "s/['\"]SpectreMitigation['\"]: *['\"]Spectre['\"]/'SpectreMitigation': 'false'/" "node_modules/$m/binding.gyp"
      (cd "node_modules/$m" && npx --yes node-gyp rebuild) || echo "WARN: native build failed for $m"
    done
  fi
fi
npm run transpile-client
ls out/bootstrap-fork.js out/vs/workbench/api/node/extensionHostProcess.js
