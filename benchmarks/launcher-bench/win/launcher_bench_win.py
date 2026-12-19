#!/usr/bin/env python3
"""Python CLI entrypoint for Windows black-box launcher-bench."""

from __future__ import annotations

import sys
from pathlib import Path

WIN_ROOT = Path(__file__).resolve().parent
BENCH_ROOT = WIN_ROOT.parent
for entry in (str(BENCH_ROOT), str(WIN_ROOT)):
    if entry not in sys.path:
        sys.path.insert(0, entry)

from win_bench.cli import main  # noqa: E402


if __name__ == "__main__":
    raise SystemExit(main())
