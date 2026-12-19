import { mkdir, readFile, writeFile } from "node:fs/promises";
import { Keypair, rpc } from "@stellar/stellar-sdk";
import { scanMuxedDeposits } from "./events.ts";
import {
  TESTNET,
  createMyriadClient,
  createTokenClient,
  muxedDepositAddress,
  nativeToken,
  submit,
  unwrap,
} from "./myriad.ts";
import { deployContract, transferToMuxed } from "./tx.ts";

/** 1 XLM in stroops (7 decimals). */
const XLM = 10_000_000n;

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function fund(account: string): Promise<void> {
  for (let attempt = 0; attempt < 10; attempt++) {
    const res = await fetch(
      `${TESTNET.friendbotUrl}?addr=${encodeURIComponent(account)}`,
    );
    if (res.ok) return;
    const body = await res.text();
    if (body.includes("createAccountAlreadyExist")) return;
    await sleep(1500);
  }
  throw new Error(`friendbot could not fund ${account}`);
}

async function waitForAccount(server: rpc.Server, account: string): Promise<void> {
  for (let attempt = 0; attempt < 30; attempt++) {
    try {
      await server.getAccount(account);
      return;
    } catch {
      await sleep(1000);
    }
  }
  throw new Error(`account ${account} never appeared on testnet`);
}

function formatXlm(stroops: bigint): string {
  const whole = stroops / XLM;
  const frac = (stroops % XLM).toString().padStart(7, "0").slice(0, 2);
  return `${whole}.${frac} XLM`;
}

function step(n: number, title: string): void {
  console.log(`\n[${n}/6] ${title}`);
}

function record(hashes: Record<string, string>, label: string, hash: string): void {
  hashes[label] = hash;
  console.log(`  tx ${label}: ${hash}`);
  console.log(`     https://stellar.expert/explorer/testnet/tx/${hash}`);
}

async function main(): Promise<void> {
  const server = new rpc.Server(TESTNET.rpcUrl);
  const wasm = await readFile(new URL("../../artifacts/myriad.wasm", import.meta.url));
  const operator = Keypair.random();
  const alice = Keypair.random();
  const bob = Keypair.random();
  const tokenId = nativeToken();
  const hashes: Record<string, string> = {};

  console.log("Myriad — one contract, a million deposit addresses");
  console.log("Network: Stellar testnet · Protocol 30 CAP-84 muxed contract addresses");

  step(1, "Fund three fresh testnet accounts (operator = admin, alice = user, bob = payer)");
  await Promise.all([operator, alice, bob].map((kp) => fund(kp.publicKey())));
  await Promise.all(
    [operator, alice, bob].map((kp) => waitForAccount(server, kp.publicKey())),
  );
  console.log(`  operator (admin): ${operator.publicKey()}`);
  console.log(`  alice    (user):  ${alice.publicKey()}`);
  console.log(`  bob      (payer): ${bob.publicKey()}`);

  step(2, "Deploy ONE Myriad contract, initialise it, and point deposit id 1 at alice");
  const { contractId, ledger, hashes: deployHashes } = await deployContract(
    server,
    operator,
    wasm,
    TESTNET.networkPassphrase,
  );
  console.log(`  Myriad contract: ${contractId}`);
  console.log(`  asset (XLM SAC): ${tokenId}`);
  record(hashes, "deploy_upload_wasm", deployHashes.upload);
  record(hashes, "deploy_create_contract", deployHashes.create);

  const admin = await createMyriadClient({ contractId, signer: operator });
  record(
    hashes,
    "init",
    (await submit(await admin.init({ admin: operator.publicKey(), token: tokenId }))).hash,
  );
  record(
    hashes,
    "register_id_1_alice",
    (await submit(await admin.register({ id: 1n, owner: alice.publicKey() }))).hash,
  );

  const reader = await createMyriadClient({ contractId });

  step(3, "Alice's deposit address — a W… address on the same contract");
  const aliceAddress = muxedDepositAddress(contractId, 1n);
  console.log(`  deposit address W(id=1): ${aliceAddress}`);
  console.log(`  owner_of(1): ${await (await reader.owner_of({ id: 1n })).result}`);

  step(4, "Path A — bob calls deposit(from=bob, to=W(alice), amount): credited in the same tx");
  const bobClient = await createMyriadClient({ contractId, signer: bob });
  const deposit = await submit(
    await bobClient.deposit({
      from: bob.publicKey(),
      to: aliceAddress,
      amount: 10n * XLM,
    }),
  );
  record(hashes, "deposit_path_a", deposit.hash);
  console.log(`  deposit returned id ${deposit.result}`);
  console.log(`  credit_of(1) = ${formatXlm(await (await reader.credit_of({ id: 1n })).result)}`);

  step(5, "Path B — bob makes a PLAIN transfer to the W address (no call to Myriad)");
  const plain = await transferToMuxed(server, {
    tokenId,
    from: bob,
    to: aliceAddress,
    amount: 5n * XLM,
  });
  record(hashes, "plain_transfer_to_W", plain.hash);

  const pooledAfterPlain = unwrap(await (await reader.pooled()).result);
  const creditedAfterPlain = await (await reader.credit_of({ id: 1n })).result;
  console.log(`  pooled()    = ${formatXlm(pooledAfterPlain)} (funds are already in the contract)`);
  console.log(`  credit_of(1)= ${formatXlm(creditedAfterPlain)} (no contract code ran, so id 1 is not credited yet)`);

  console.log("\n  Indexer reads the SAC events (to_muxed_id tells which deposit address was paid):");
  const observed = await scanMuxedDeposits(server, {
    tokenId,
    contractId,
    startLedger: ledger,
  });
  for (const d of observed) {
    console.log(
      `   ledger ${d.ledger}: id=${d.id} from=${d.from.slice(0, 8)}… amount=${formatXlm(d.amount)} tx=${d.txHash.slice(0, 10)}…`,
    );
  }

  const uncredited = 5n * XLM;
  record(
    hashes,
    "reconcile_id_1",
    (await submit(await admin.reconcile({ id: 1n, amount: uncredited }))).hash,
  );
  console.log(`  credit_of(1) = ${formatXlm(await (await reader.credit_of({ id: 1n })).result)} after reconcile`);

  step(6, "Alice withdraws her credited balance; only her signature can move it");
  const aliceClient = await createMyriadClient({ contractId, signer: alice });
  const aliceToken = await createTokenClient({ assetId: tokenId, signer: alice });
  const before = await (await aliceToken.balance({ id: alice.publicKey() })).result;
  const withdraw = await submit(
    await aliceClient.withdraw({ id: 1n, amount: 15n * XLM }),
  );
  record(hashes, "withdraw_id_1", withdraw.hash);
  const after = await (await aliceToken.balance({ id: alice.publicKey() })).result;

  const finalCredit = await (await reader.credit_of({ id: 1n })).result;
  const finalTotal = unwrap(await (await reader.total_credit()).result);
  const finalPooled = unwrap(await (await reader.pooled()).result);
  console.log(`  alice XLM balance: ${formatXlm(before)} -> ${formatXlm(after)} (received ${formatXlm(after - before)}, net of the network fee she paid)`);
  console.log(`  credit_of(1)=${formatXlm(finalCredit)} total_credit()=${formatXlm(finalTotal)} pooled()=${formatXlm(finalPooled)}`);

  console.log("\nDone. Summary");
  console.log(`  contract : ${contractId}`);
  console.log(`  W(id=1)  : ${aliceAddress}`);
  console.log(`  deposits : ${observed.length} muxed transfer event(s) indexed`);
  console.log(`  txs      : ${Object.keys(hashes).length} successful transactions`);
  for (const [label, hash] of Object.entries(hashes)) {
    console.log(`    ${label}: ${hash}`);
  }

  const outDir = new URL("../../demo-out/", import.meta.url);
  await mkdir(outDir, { recursive: true });
  await writeFile(
    new URL("last-run.json", outDir),
    JSON.stringify(
      {
        network: "testnet",
        contractId,
        tokenId,
        depositAddressId1: aliceAddress,
        accounts: {
          operator: operator.publicKey(),
          alice: alice.publicKey(),
          bob: bob.publicKey(),
        },
        observedDeposits: observed.map((d) => ({
          ...d,
          id: d.id.toString(),
          amount: d.amount.toString(),
        })),
        transactions: hashes,
      },
      null,
      2,
    ),
  );
  console.log("\nFull run recorded in demo-out/last-run.json");
}

main().catch((err) => {
  console.error("\nDemo failed:", err);
  process.exit(1);
});
