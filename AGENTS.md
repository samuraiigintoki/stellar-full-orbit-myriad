# Myriad — agent instructions

Myriad gives every user of a custodial service their own `W…` deposit address on one Soroban
contract (CAP-84 muxed contract addresses). See `README.md` for the product overview and the
recorded testnet run.

## Run the demo (one command)

```sh
cd sdk && npm install && npm run demo
```

Needs Node.js 22.12+ and internet access. No Rust or Stellar CLI needed — the contract binary is
committed at `artifacts/myriad.wasm`. The demo deploys a fresh contract on testnet, runs both
deposit paths, indexes the muxed transfer events, reconciles, and withdraws. Output: every tx hash
plus `demo-out/last-run.json`.

## Contract

```sh
cd contracts
stellar contract build          # -> target/wasm32v1-none/release/myriad.wasm
cargo test -p myriad
cargo clippy -p myriad --all-targets
cargo fmt --all -- --check
```

- `contracts/contracts/myriad/src/lib.rs` — contract (`#![no_std]`, soroban-sdk 30)
- `contracts/contracts/myriad/src/test.rs` — host tests
- Build with `stellar contract build` from `contracts/`; do not substitute `cargo build --target`.
- When the contract changes, copy `contracts/target/wasm32v1-none/release/myriad.wasm` to
  `artifacts/myriad.wasm` and re-run `npm run typecheck` + `npm run demo` in `sdk/`.

## SDK

```sh
cd sdk
npm run typecheck
npm run demo
```

- `sdk/src/myriad.ts` — typed client, `muxedDepositAddress`, `submit`, `unwrap`
- `sdk/src/tx.ts` — `deployContract`, `transferToMuxed` (plain SAC transfer to a `W…` address)
- `sdk/src/events.ts` — `scanMuxedDeposits` (reads `to_muxed_id` from SAC transfer events)
- `sdk/src/demo.ts` — the one-command demo

Notes:
- Contract functions returning Rust `Result<T, E>` decode to SDK `Ok`/`Err` objects; `submit`
  unwraps them, and reads need `unwrap(...)`.
- A write call must use as its signer the address that authorizes it (payer for `deposit`, owner
  for `withdraw`, admin for `register`/`reconcile`); the client sets it as the transaction source.
- The SDK's embedded SAC spec types `transfer.to` as a plain `Address`, so a plain send to a `W…`
  address must be built as a raw operation (`transferToMuxed`), not through the generated client.
- RPC `getEvents` topic filters match the full topic count; SAC transfer events have four topics
  `[transfer, from, to, asset]`, so list all four segments.
