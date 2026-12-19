# Myriad contract

The Soroban contract in `contracts/myriad` gives one pool a `register(id, owner)` binding,
`deposit`, `reconcile`, `withdraw`, and read getters. The product overview and one-command
testnet demo are in the repository root `README.md`.

## Requirements and toolchain

- Rust **1.91 or newer**: the minimum supported Rust version comes from the locked
  `soroban-sdk 30.1.0` dependency (`rust-version = "1.91.0"`); `cargo metadata --locked`
  reports 1.91.0 as the maximum `rust_version` in the dependency graph. Verified and tested
  with the installed `rustc 1.100.1`.
- The `wasm32v1-none` Rust target and Stellar CLI 30.x.
- Node.js 22.12 or newer is needed only for the SDK/demo, not to build or test the contract.

## Build and test

Run from this `contracts/` directory:

```sh
stellar contract build          # -> target/wasm32v1-none/release/myriad.wasm
cp target/wasm32v1-none/release/myriad.wasm ../artifacts/myriad.wasm
cargo test -p myriad            # 18 host tests
cargo clippy -p myriad --all-targets -- -D warnings
cargo fmt --all -- --check
```

Do not substitute `cargo build --target wasm32v1-none`; `stellar contract build` applies the
flags and metadata the network expects.

## TTL, archival, and restore operations

- **TTL extension delays archival; it does not prevent archival indefinitely.** An `Owner(id)`
  or `Credit(id)` entry (or the contract instance) that is not touched by a committed
  transaction before its `live_until` ledger is archived. Transactions referencing archived
  entries fail until those entries are restored. Read-only RPC simulation
  (`simulateTransaction`) does not persist TTL extensions.
- Current constants: `TTL_THRESHOLD = 100_000`, `TTL_EXTEND_TO = 500_000` ledgers (~5.8 days
  threshold / ~28.9 days target at 5s ledgers). The host only applies the extension when an
  entry's remaining TTL is `<= 100_000`, and clamps persistent entries to the network's
  `max_entry_ttl`. New persistent entries start at the network `min_persistent_ttl`; a
  committed touch after the remaining TTL falls to `<= 100_000` renews it to `500_000`.
- **Network check (2026-12-19 UTC, public RPC `getLedgerEntries` on the `ConfigSetting`
  StateArchival key):** testnet has `max_entry_ttl = 3_110_400` and
  `min_persistent_ttl = 120_960` (~7 days at 5s); mainnet has `max_entry_ttl = 3_110_400` and
  `min_persistent_ttl = 2_073_600` (~120 days at 5s). `TTL_EXTEND_TO = 500_000` is therefore
  below the current `max_entry_ttl` on both networks and is not clamped today. This is a
  point-in-time setting, not a guarantee: network configuration can change, so re-verify
  before deploying or relying on it.
- **Restore:** after archival, restore the contract itself with:

  ```sh
  stellar contract restore --contract-id <contract> --source-account <operator> --network <network>
  ```

  Pass archived data entries with `--key` / `--key-xdr`, or use RPC `restoreFootprint` with the
  archived ledger keys; then retry the failed operation. Alert on archived-entry errors and
  restore promptly.
- There is no on-chain keeper or permissionless TTL-bump entrypoint yet. A keeper must submit
  committed transactions touching active ids inside the threshold window. Host tests cover
  TTL refresh only in a small local ledger window and cannot reproduce real network archival
  or restore.

## Deposit IDs are permanent

Deposit ids must never be reused after assignment. A late plain SAC transfer to a `W…` address
can carry an old `to_muxed_id` and be reconciled to that id later, so reusing an id for another
owner can misattribute funds. The contract checks only current on-chain state: `register`
rejects a different owner while a live `Owner(id)` exists (`IdTaken`) and rejects a missing
`Owner(id)` with non-zero `Credit(id)` (`OrphanedCredit`), but does not retain a permanent
tombstone after archival.

Enforce this in the operator's id allocator / registration service before it calls `register`:
assign ids monotonically from a persistent sequence, persist `id -> owner`, and never delete,
recycle, or re-issue an id after full withdrawal, account closure, or archival. This repository
has no production operator backend; the only operator flow is the testnet demo
`sdk/src/demo.ts` (step 2 deploys a fresh contract per run and registers id `1`), which must not
be adapted to reuse ids on a shared contract. `sdk/src/myriad.ts` exposes the low-level
`register` client but provides no id allocator.
