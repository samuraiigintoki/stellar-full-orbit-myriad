# Myriad — one contract, a million deposit addresses

**Myriad gives every user of a custodial service their own Stellar deposit address on a single
Soroban contract, using Protocol 30 muxed contract addresses (CAP-84).** No memo, no relayer, no
per-user contract deployment.

A deposit address looks like a normal `C…` contract address except it starts with `W` and carries a
64-bit id:

```
WBJCLW7X46KVERGB7I4V4JCKBKGT2B7AHRJINWGQBJUVS2Y6SZQQAAAAAAAAAAAAAESM4
```

A user sends XLM (or any Stellar Asset Contract token) to that `W…` address from any wallet. The
Stellar Asset Contract credits the one Myriad contract and records the id in the `transfer` event.
Myriad tracks each id's balance on-chain, so the id's registered owner — and only that owner — can
withdraw it. The operator never has to sweep funds or move money on anyone's behalf.

## Who it is for

Exchanges, on/off-ramps, custodial wallets and apps moving to Soroban smart accounts. Historically
they tagged deposits with a memo, and a smart-account deposit cannot carry a memo, so they run a
relayer that forwards pooled funds to each user's contract account. CAP-84 removes that layer: one
address per user, on one contract.

## Live on Stellar testnet

The full demo ran on Stellar testnet on 2026-12-19. Record: [`deployments/testnet.json`](deployments/testnet.json).

| item | value |
|---|---|
| Myriad contract | `CBJCLW7X46KVERGB7I4V4JCKBKGT2B7AHRJINWGQBJUVS2Y6SZQQB3OS` |
| Token | native XLM SAC `CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC` |
| Deposit address for id 1 | `WBJCLW7X46KVERGB7I4V4JCKBKGT2B7AHRJINWGQBJUVS2Y6SZQQAAAAAAAAAAAAAESM4` |

| step | transaction |
|---|---|
| upload contract wasm | [`f899227b…`](https://stellar.expert/explorer/testnet/tx/f899227b02002eae8be980fd766078eaca94a04e516cda05b0d549e3ef382802) |
| deploy Myriad instance | [`bea73fae…`](https://stellar.expert/explorer/testnet/tx/bea73fae89ac685201d7612dc7c494663edb20e6f43b388e583c59ce6f5937be) |
| `init(admin, XLM)` | [`952545e8…`](https://stellar.expert/explorer/testnet/tx/952545e8fba2153de05201eccafb84766cd1bf23576770fa3ae491414a952d9c) |
| `register(id=1 → alice)` | [`8c53c694…`](https://stellar.expert/explorer/testnet/tx/8c53c694fcf76a6c7d42fde18e0e66987c87c432145a4d033a1ed7bd381c9692) |
| path A: `deposit(from=bob, to=W(id=1), 10 XLM)` | [`1d8d696c…`](https://stellar.expert/explorer/testnet/tx/1d8d696cfae77d4743cc7aad3b1a57eab9ca772db88588fd040cd26130e23256) |
| path B: plain SAC transfer `bob → W(id=1)` 5 XLM (no Myriad call) | [`f9fd88a0…`](https://stellar.expert/explorer/testnet/tx/f9fd88a0f83d7fa02bc78bb6fa85326870ac68029837cddbed7d8d4933dbffa3) |
| `reconcile(id=1, 5 XLM)` by operator | [`9f8f37ec…`](https://stellar.expert/explorer/testnet/tx/9f8f37ecc82e92fc0cb2388093d2f0980c9a82e8798c630cee7757daac5c61bc) |
| `withdraw(id=1, 15 XLM)` by alice | [`7fe10493…`](https://stellar.expert/explorer/testnet/tx/7fe1049357ff0e5e6ec875245cb4405ae6ba822ccd4f34f54d1667595a01c42f) |

Full hashes and observed events are in `deployments/testnet.json`.

## How it works

Two ways funds arrive, both carrying the id in the transfer's `to_muxed_id`:

1. **Call `deposit(from, to, amount)` on Myriad.** The payer passes the `W…` address; Myriad checks
   it points at this contract, invokes the SAC `transfer` with the muxed address, and credits the id
   in the same transaction. The credit is immediate.
2. **Send straight to the `W…` address** from any wallet (a plain SAC `transfer`). No contract code
   runs, so the id lives only in the SAC event. `scanMuxedDeposits` reads `to_muxed_id` from those
   events, and the operator credits the id on-chain with `reconcile(id, amount)` — bounded by the
   pool's real token balance, so the operator can never allocate money the pool does not hold.

The contract (`contracts/contracts/myriad/src/lib.rs`) is a single pool:

| function | caller | purpose |
|---|---|---|
| `init(admin, token)` | once | set the operator and the token held |
| `register(id, owner)` | admin | bind a deposit id to the address that may withdraw it |
| `deposit(from, to: MuxedAddress, amount) -> u64` | payer | move funds in and credit the id in one tx |
| `withdraw(id, amount)` | id's owner | pay the owner's credited balance |
| `reconcile(id, amount)` | admin | attribute a plain `W…` send within the pool balance |
| `owner_of(id)`, `credit_of(id)`, `pooled()`, `total_credit()`, `config()`, `token()` | anyone | reads |

Invariants (enforced in the contract and covered by tests):

- `sum(credit[id]) == total_credit() <= token.balance(myriad)` — `reconcile` rejects over-allocation.
- `credit[id]` can never go negative; `withdraw` rejects over-credit.
- Only `owner_of(id)` can withdraw id's credit (`owner.require_auth()`).
- `deposit` only accepts a `W…` address whose underlying contract is Myriad, with an id.
- `deposit` and `reconcile` only credit ids with a registered owner.
- Deposit ids are permanent and must never be reused after assignment; the operator-side
  allocator must enforce this before calling `register` (see `contracts/README.md`).
- Storage TTL extension delays archival but does not prevent it; see `contracts/README.md`
  for the verified network limits, restore steps, and the lack of an on-chain keeper.
- The admin has no function that can move funds out; it can only attribute existing pool funds.

## How to run

Requirements: **Node.js 22.12 or newer** (tested on Node 24.21). No Rust and no Stellar CLI are
needed for the demo — the compiled contract is committed at `artifacts/myriad.wasm`.

```sh
cd sdk
npm install
npm run demo
```

That one command creates three fresh testnet accounts (operator/admin, alice, bob — funded by
friendbot), deploys Myriad from the committed wasm, registers id 1 for alice, prints her `W…`
deposit address, runs **both** deposit paths, scans the SAC events, reconciles the plain send,
lets alice withdraw, and prints every transaction hash with a stellar.expert link. The run is
recorded in `demo-out/last-run.json`.

The demo uses the public Stellar testnet RPC and friendbot, so it needs internet access. Any
funds are testnet-only.

### Using the SDK as a library

```ts
import { Keypair } from "@stellar/stellar-sdk";
import {
  createMyriadClient,
  muxedDepositAddress,
  submit,
  unwrap,
} from "@myriad/sdk";

const contractId = "CBJCLW7X46KVERGB7I4V4JCKBKGT2B7AHRJINWGQBJUVS2Y6SZQQB3OS";
const aliceDepositAddress = muxedDepositAddress(contractId, 1n); // W…

const admin = await createMyriadClient({ contractId, signer: operatorKeypair });
await submit(await admin.register({ id: 2n, owner: aliceKeypair.publicKey() }));

const reader = await createMyriadClient({ contractId });
const credit = await (await reader.credit_of({ id: 1n })).result; // bigint (stroops)
const total = unwrap(await (await reader.total_credit()).result);
```

`scanMuxedDeposits(server, { tokenId, contractId, startLedger })` reads the plain-send events;
`transferToMuxed(...)` performs a plain wallet-style transfer to a `W…` address.

### Contract development

Requires Rust **1.91+** (MSRV from the locked `soroban-sdk 30.1.0`; tested with Rust 1.100.1)
with the `wasm32v1-none` target and Stellar CLI 30.x. See `contracts/README.md` for TTL and
archival operations and deposit-id rules.

```sh
cd contracts
stellar contract build          # -> target/wasm32v1-none/release/myriad.wasm
cargo test -p myriad            # 18 host tests
cargo clippy -p myriad --all-targets -- -D warnings
cargo fmt --all -- --check
```

`artifacts/myriad.wasm` is a copy of the release build the demo deploys.

## Repository layout

```
contracts/contracts/myriad/src/lib.rs   Soroban contract (#![no_std])
contracts/contracts/myriad/src/test.rs  18 host tests (deposit/rejections/withdraw/reconcile/auth/ttl/overflow/invariant)
sdk/src/myriad.ts                       typed client, W-address derivation, submit/unwrap helpers
sdk/src/tx.ts                           raw deploy + plain SAC transfer to a W… address
sdk/src/events.ts                       SAC event indexer for to_muxed_id
sdk/src/demo.ts                         the one-command testnet demo
artifacts/myriad.wasm                   compiled contract the demo deploys
deployments/testnet.json                recorded testnet run (contract id, deposit address, tx hashes)
```

## Status and limits

This is a v1 focused on the deposit-address lifecycle:

- The operator is the admin and assigns ids (`register`). Permissionless registration or
  operator keys managed by a multisig is a next step; the admin can never withdraw user funds.
- The contract holds one token per deployment.
- One plain `W…` send leaves funds uncredited until `reconcile`; the demo's indexer is a single
  `getEvents` page keyed on the token contract and the Myriad address, enough to show the
  attribution path, not a production indexer.
- Deposit ids are permanent: assign once and never reuse them, even after withdrawal,
  account closure, or archival. The operator-side allocator/registration service must enforce
  this before `register`; no production operator backend is in this repo, and the testnet demo
  deploys a fresh contract with id 1 per run. See `contracts/README.md`.
- Storage TTL extension (`100_000` threshold / `500_000` target) only delays archival. Network
  limits were checked on 2026-12-19; see `contracts/README.md` for values, restore steps, and
  the lack of an on-chain keeper.
- Tested on Stellar testnet only; no mainnet deployment.
