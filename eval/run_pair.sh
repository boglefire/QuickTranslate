#!/usr/bin/env bash
# Usage: run_pair.sh <results-dir> <variant>...  (from src-tauri)
set -u
R=$1; shift
M="${QT_EVAL_MODELS:-claude/claude-haiku-5-5|none;deepseek/deepseek-flash|none;openrouter/deepseek/deepseek-v4.1-flash-1017|none;openrouter/meta/muse-ember-1.1|low}"
for v in "$@"; do
  QT_EVAL_VARIANT=$v QT_EVAL_OUT=$R QT_EVAL_MODELS="$M" cargo test -q --lib eval_run -- --ignored --nocapture 2>&1 | grep -E "ERROR|panicked|^error"
done
QT_EVAL_OUT=$R cargo test -q --lib eval_judge -- --ignored --nocapture 2>&1 | grep -vE "^judged|^\s*$|running [0-9]|^test |test result"
