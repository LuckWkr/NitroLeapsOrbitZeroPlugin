#!/usr/bin/env bash
# Configure local Git repository to use the LuckWkr SSH key (~/.ssh/id_logfile26)
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT"

KEY_PATH="$HOME/.ssh/id_logfile26"

if [ ! -f "$KEY_PATH" ]; then
    echo "ERROR: SSH key not found at $KEY_PATH" >&2
    exit 1
fi

# Configure local git repository to use the LuckWkr SSH key
git config core.sshCommand "ssh -i $KEY_PATH"
echo "--> Configured git core.sshCommand: ssh -i $KEY_PATH"

# Configure user identity
git config user.name "Nassim MOUALEK"
git config user.email "nmoualek@gmail.com"

# Set correct origin URL
git remote set-url origin git@github.com:LuckWkr/NitroLeapsOrbitZeroPlugin.git

# Test SSH connection to GitHub
echo "--> Testing GitHub SSH authentication..."
ssh -i "$KEY_PATH" -T -o StrictHostKeyChecking=accept-new git@github.com || true

echo "=== SUCCESS: Git repository is configured to push using $KEY_PATH ==="
