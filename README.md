# Myriad — one contract, a million deposit addresses

**Myriad gives every user of a custodial service their own Stellar deposit address on a single
Soroban contract, using Protocol 30 muxed contract addresses (CAP-84).** No memo, no relayer, no
per-user contract deployment.

A deposit address looks like a normal `C…` contract address except it starts with `W` and carries a
64-bit id:

```
WAS4ZKXKTCGCQVOORZUZUEAXB7VNUT4HWSGDCXELAW22JSSDWRXGAAAAAAAAAAAAAHFXO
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
| Myriad contract | `CAS4ZKXKTCGCQVOORZUZUEAXB7VNUT4HWSGDCXELAW22JSSDWRXGAMLO` |
| Token | native XLM SAC `CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC` |
| Deposit address for id 1 | `WAS4ZKXKTCGCQVOORZUZUEAXB7VNUT4HWSGDCXELAW22JSSDWRXGAAAAAAAAAAAAAHFXO` |

| step | transaction |
|---|---|
| upload contract wasm | [`758cd6a5…`](https://stellar.expert/explorer/testnet/tx/758cd6a56cd23195cfa2becac21237c02956a628ce7cb98b3803d39ba87b42fc) |
| deploy Myriad instance | [`2f2db8db…`](https://stellar.expert/explorer/testnet/tx/2f2db8db552a92d8b31074b66ff4266f3a745285ff65f0cd4106a749e885c8f7) |
| `init(admin, XLM)` | [`f4a83276…`](https://stellar.expert/explorer/testnet/tx/f4a83276a720fbc355c4a08142f985291f545f17ca8d0feef80c004c1177fd0f) |
| `register(id=1 → alice)` | [`b47908d5…`](https://stellar.expert/explorer/testnet/tx/b47908d5b7a83a8b2bf883a55eecf63a9be9d8a8c0ff1c4719fdf4bc938b9cdd) |
| path A: `deposit(from=bob, to=W(id=1), 10 XLM)` | [`5e5f9bd3…`](https://stellar.expert/explorer/testnet/tx/5e5f9bd3a770bddc0b0c9df7cc1d180ad68579e9f741b750aeb8d79609a6cd78) |
| path B: plain SAC transfer `bob → W(id=1)` 5 XLM (no Myriad call) | [`7401e450…`](https://stellar.expert/explorer/testnet/tx/7401e450eab693ca47b460345553493b8ec09e160a6b47217fd3311acd883b98) |
| `reconcile(id=1, 5 XLM)` by operator | [`1e15e9b8…`](https://stellar.expert/explorer/testnet/tx/1e15e9b8a7003965df2045b30574422a975ab0e1bbb7e2feb3a87c63c9f6f5a7) |
| `withdraw(id=1, 15 XLM)` by alice | [`be604e8d…`](https://stellar.expert/explorer/testnet/tx/be604e8d630a001e23fc28704086302b0aed4cd8d03c5c0a3aadad442211781a) |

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

const contractId = "CAS4ZKXKTCGCQVOORZUZUEAXB7VNUT4HWSGDCXELAW22JSSDWRXGAMLO";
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

Requires Rust (1.84+) with the `wasm32v1-none` target and Stellar CLI 30.x.

```sh
cd contracts
stellar contract build          # -> target/wasm32v1-none/release/myriad.wasm
cargo test -p myriad            # 7 host tests
cargo clippy -p myriad --all-targets
cargo fmt --all -- --check
```

`artifacts/myriad.wasm` is a copy of the release build the demo deploys.

## Repository layout

```
contracts/contracts/myriad/src/lib.rs   Soroban contract (#![no_std])
contracts/contracts/myriad/src/test.rs  7 host tests (deposit/rejections/withdraw/reconcile/invariant)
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
- Tested on Stellar testnet only.
