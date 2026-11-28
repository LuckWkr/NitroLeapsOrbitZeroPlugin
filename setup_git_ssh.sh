#!/usr/bin/env bash
# Configure local Git repository to use the LuckWkr SSH key (~/.ssh/id_logfile26) and token
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT"

KEY_PATH="$HOME/.ssh/id_logfile26"
TOKEN_PATH="$HOME/.gh_token_luckwkr"

if [ ! -f "$KEY_PATH" ]; then
    echo "ERROR: SSH key not found at $KEY_PATH" >&2
    exit 1
fi

if [ -f "$TOKEN_PATH" ]; then
    export GH_TOKEN="$(cat "$TOKEN_PATH" | tr -d '\r\n')"
    export GITHUB_TOKEN="$GH_TOKEN"
fi

# Configure local git repository to use the LuckWkr SSH key
git config core.sshCommand "ssh -i $KEY_PATH"
echo "--> Configured git core.sshCommand: ssh -i $KEY_PATH"

# Configure user identity for LuckWkr
git config user.name "LuckWkr"
git config user.email "luckwkr@users.noreply.github.com"

# Filter commit history to LuckWkr author if working tree is clean
if [ -z "$(git status --porcelain)" ]; then
    FILTER_BRANCH_SQUELCH_WARNING=1 git filter-branch -f --env-filter '
        GIT_AUTHOR_NAME="LuckWkr"
        GIT_AUTHOR_EMAIL="luckwkr@users.noreply.github.com"
        GIT_COMMITTER_NAME="LuckWkr"
        GIT_COMMITTER_EMAIL="luckwkr@users.noreply.github.com"
    ' --tag-name-filter cat -- --all || true
fi

# Set correct origin URL
git remote set-url origin git@github.com:LuckWkr/NitroLeapsOrbitZeroPlugin.git

# Test SSH connection to GitHub
echo "--> Testing GitHub SSH authentication..."
ssh -i "$KEY_PATH" -T -o StrictHostKeyChecking=accept-new git@github.com || true

echo "=== SUCCESS: Git repository is configured to push using $KEY_PATH ==="
