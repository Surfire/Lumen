#!/bin/sh
set -eu

cd "$(git rev-parse --show-toplevel)"
hook=.githooks/pre-commit
if [ ! -f "$hook" ]; then
  printf 'error: missing %s\n' "$hook" >&2
  exit 1
fi

# core.hooksPath applies to all hooks in the clone, including linked worktrees.
if current="$(git config --get core.hooksPath)"; then
  if [ "$current" != .githooks ]; then
    printf 'error: refusing to replace core.hooksPath=%s\n' "$current" >&2
    exit 1
  fi
else
  for existing in "$(git rev-parse --git-path hooks)"/*; do
    case "$existing" in *.sample) continue ;; esac
    if [ -f "$existing" ] && [ -x "$existing" ]; then
      printf 'error: installing .githooks would disable %s\n' "$existing" >&2
      exit 1
    fi
  done
fi

chmod +x "$hook"
git config --local core.hooksPath .githooks
printf 'Installed .githooks for this clone.\n'
