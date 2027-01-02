#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
(
  cd blood
  blood pkg fetch
  blood check --frozen
  blood lint --frozen
  blood test --frozen
  blood build --frozen
)
cargo test --locked --bin skill-forge blood_tests:: -- --ignored
python3 scripts/test-blood-recovery.py
cargo test --locked --test collection persistence::blood_m0_ -- --ignored --nocapture
cargo test --locked --bin skill-forge runner::tests::blood_runner_contract -- --ignored --exact
cargo test --locked --bin skill-forge m1_tests::rehearsal -- --ignored --exact
python3 -IB scripts/test-m2-storage.py
