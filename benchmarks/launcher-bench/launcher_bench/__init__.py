"""Lumen Reproducible Black-Box macOS Launcher Benchmark Harness."""

from __future__ import annotations

__version__ = "0.1.0"

SCHEMA_VERSION = 1
DEFAULT_SEED = 42
DEFAULT_QUERIES_PER_CATEGORY = 10
DEFAULT_ROUNDS = 3
SHARD_COUNT = 100
DEFAULT_TOP_K = 5

QUERY_CATEGORIES = (
    "exact_ascii",
    "multiword_camelcase",
    "cjk_fullname",
    "pinyin_initials",
)
