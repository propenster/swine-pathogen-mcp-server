#!/usr/bin/env bash
# One-shot setup for Ubuntu on WSL2.
#
# Installs: Rust, Node, the phylogenetics binaries via micromamba, and Ollama.
# Safe to re-run; each step is skipped if already present.
set -euo pipefail

say() { printf '\n\033[1m==> %s\033[0m\n' "$*"; }
have() { command -v "$1" >/dev/null 2>&1; }

say "System packages"
sudo apt-get update -qq
sudo apt-get install -y --no-install-recommends \
  build-essential pkg-config libssl-dev curl git ca-certificates bzip2

if ! have cargo; then
  say "Rust"
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
  # shellcheck disable=SC1091
  source "$HOME/.cargo/env"
else
  say "Rust already installed: $(cargo --version)"
fi

if ! have node; then
  say "Node 22"
  curl -fsSL https://deb.nodesource.com/setup_22.x | sudo -E bash -
  sudo apt-get install -y nodejs
else
  say "Node already installed: $(node --version)"
fi

# micromamba rather than full conda: one static binary, no base environment,
# and bioconda packages install the same way.
if ! have micromamba && [ ! -x "$HOME/.local/bin/micromamba" ]; then
  say "micromamba"
  mkdir -p "$HOME/.local/bin"
  curl -Ls https://micro.mamba.pm/api/micromamba/linux-64/latest \
    | tar -xvj -C "$HOME/.local" bin/micromamba
  export PATH="$HOME/.local/bin:$PATH"
  grep -q 'micromamba shell hook' "$HOME/.bashrc" 2>/dev/null || {
    echo 'export PATH="$HOME/.local/bin:$PATH"' >> "$HOME/.bashrc"
    echo 'eval "$(micromamba shell hook --shell bash)"' >> "$HOME/.bashrc"
  }
fi
export PATH="$HOME/.local/bin:$PATH"
eval "$(micromamba shell hook --shell bash)"

say "Phylogenetics toolchain (bioconda)"
if micromamba env list | grep -q '^\s*sentinel\s'; then
  echo "  environment 'sentinel' exists; updating"
fi
micromamba create -y -n sentinel -c conda-forge -c bioconda \
  mafft iqtree fasttree treetime nextclade seqkit || \
micromamba install -y -n sentinel -c conda-forge -c bioconda \
  mafft iqtree fasttree treetime nextclade seqkit

if ! have ollama; then
  say "Ollama"
  curl -fsSL https://ollama.com/install.sh | sh
else
  say "Ollama already installed"
fi

say "Pulling the default model (qwen3:4b, 2.5 GB)"
# Ollama does not run as a systemd service under WSL by default.
if ! curl -sf http://127.0.0.1:11434/api/tags >/dev/null 2>&1; then
  echo "  starting ollama serve in the background"
  nohup ollama serve >/tmp/ollama.log 2>&1 &
  for _ in $(seq 1 30); do
    curl -sf http://127.0.0.1:11434/api/tags >/dev/null 2>&1 && break
    sleep 1
  done
fi
ollama pull qwen3:4b

cat <<'DONE'

==> Done.

Every new shell needs the toolchain on PATH:

    micromamba activate sentinel

If ollama is not running (WSL does not start it automatically):

    ollama serve &

Next:

    cargo test --workspace      # 56 tests, no external tools needed
    cargo build --release
    ./scripts/preflight.sh      # confirms what is installed
DONE
