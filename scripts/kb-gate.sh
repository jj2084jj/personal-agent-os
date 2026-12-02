#!/bin/sh
# Planning/policy knowledge-base gate (concept-to-spec Option A).
# Usage:
#   ./scripts/kb-gate.sh           Run strict KB + RAG-chain + shared skill checks
#   ./scripts/kb-gate.sh --test    Also run tools/kb unit tests
set -eu
cd "$(dirname "$0")/.."

node tools/kb/check.mjs --strict
node tools/kb/rag-chain.mjs --strict
node tools/kb/skills.mjs . --dir .agents/skills \
  --skill interview \
  --skill policy \
  --skill spec-review \
  --skill baseline \
  --skill design-guide \
  --skill incremental-implementation \
  --skill test-driven-development \
  --skill debugging-and-error-recovery \
  --skill doubt-driven-development \
  --skill code-review-and-quality \
  --skill code-simplification

if [ "${1:-}" = "--test" ]; then
  node --test \
    tools/kb/check.test.mjs \
    tools/kb/rag-chain.test.mjs \
    tools/kb/guards.test.mjs \
    tools/kb/docs-index.test.mjs \
    tools/kb/skills.test.mjs
fi
