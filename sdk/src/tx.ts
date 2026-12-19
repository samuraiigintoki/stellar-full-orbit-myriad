import {
  Address,
  BASE_FEE,
  Keypair,
  Networks,
  Operation,
  TransactionBuilder,
  hash,
  nativeToScVal,
  rpc,
} from "@stellar/stellar-sdk";
import type { Transaction } from "@stellar/stellar-sdk";

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

async function confirmTransaction(
  server: rpc.Server,
  txHash: string,
  timeoutMs = 60_000,
): Promise<rpc.Api.GetSuccessfulTransactionResponse> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const res = await server.getTransaction(txHash);
    if (res.status === "SUCCESS") return res;
    if (res.status === "FAILED") throw new Error(`transaction ${txHash} failed`);
    await sleep(1000);
  }
  throw new Error(`timed out waiting for transaction ${txHash}`);
}

/** Simulate, assemble, sign and submit a single-operation transaction. */
async function submitTransaction(
  server: rpc.Server,
  tx: Transaction,
  signer: Keypair,
): Promise<{ hash: string; ledger: number; returnValue?: rpc.Api.GetSuccessfulTransactionResponse["returnValue"] }> {
  const prepared = await server.prepareTransaction(tx);
  prepared.sign(signer);
  for (let attempt = 0; attempt < 4; attempt++) {
    const res = await server.sendTransaction(prepared);
    if (res.status === "PENDING" || res.status === "DUPLICATE") {
      const done = await confirmTransaction(server, res.hash);
      return { hash: res.hash, ledger: done.ledger, returnValue: done.returnValue };
    }
    if (res.status !== "TRY_AGAIN_LATER") {
      throw new Error(`submission failed (${res.status}) for ${res.hash}`);
    }
    await sleep(2000);
  }
  throw new Error("network kept answering TRY_AGAIN_LATER");
}

function buildTx(
  account: Awaited<ReturnType<rpc.Server["getAccount"]>>,
  networkPassphrase: string,
  op: ReturnType<typeof Operation.uploadContractWasm>,
): Transaction {
  return new TransactionBuilder(account, { fee: BASE_FEE, networkPassphrase })
    .addOperation(op)
    .setTimeout(60)
    .build();
}

/**
 * A plain token transfer to a `W…` muxed contract address — exactly what any
 * wallet's "send" does. It calls the Stellar Asset Contract directly, so no
 * Myriad code runs; the id travels in the transfer event.
 *
 * The SDK's embedded SAC spec types `transfer.to` as a plain Address, so this
 * builds the operation by hand instead of going through the generated client.
 */
export async function transferToMuxed(
  server: rpc.Server,
  opts: {
    tokenId: string;
    from: Keypair;
    to: string;
    amount: bigint;
    networkPassphrase?: string;
  },
): Promise<{ hash: string; ledger: number }> {
  const tx = new TransactionBuilder(
    await server.getAccount(opts.from.publicKey()),
    {
      fee: BASE_FEE,
      networkPassphrase: opts.networkPassphrase ?? Networks.TESTNET,
    },
  )
    .addOperation(
      Operation.invokeContractFunction({
        contract: opts.tokenId,
        function: "transfer",
        args: [
          new Address(opts.from.publicKey()).toScVal(),
          new Address(opts.to).toScVal(),
          nativeToScVal(opts.amount, { type: "i128" }),
        ],
      }),
    )
    .setTimeout(60)
    .build();
  const res = await submitTransaction(server, tx, opts.from);
  return { hash: res.hash, ledger: res.ledger };
}

/**
 * Upload a contract wasm binary and deploy an instance of it from `deployer`,
 * using fresh random salt. Returns the new contract id and both tx hashes.
 */
export async function deployContract(
  server: rpc.Server,
  deployer: Keypair,
  wasm: Uint8Array,
  networkPassphrase: string = Networks.TESTNET,
): Promise<{
  contractId: string;
  ledger: number;
  hashes: { upload: string; create: string };
}> {
  const wasmHash = hash(wasm);
  const upload = await submitTransaction(
    server,
    buildTx(
      await server.getAccount(deployer.publicKey()),
      networkPassphrase,
      Operation.uploadContractWasm({ wasm: Buffer.from(wasm) }),
    ),
    deployer,
  );

  const salt = new Uint8Array(32);
  crypto.getRandomValues(salt);
  const create = await submitTransaction(
    server,
    buildTx(
      await server.getAccount(deployer.publicKey()),
      networkPassphrase,
      Operation.createCustomContract({
        address: new Address(deployer.publicKey()),
        wasmHash: wasmHash as unknown as Uint8Array,
        salt,
      }),
    ),
    deployer,
  );

  const rv = create.returnValue;
  if (!rv) throw new Error("deploy transaction returned no value");
  return {
    contractId: Address.fromScVal(rv).toString(),
    ledger: create.ledger,
    hashes: { upload: upload.hash, create: create.hash },
  };
}
