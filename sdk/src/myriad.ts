import {
  Asset,
  Keypair,
  Networks,
  encodeMuxedContractAddress,
} from "@stellar/stellar-sdk";
import { contract } from "@stellar/stellar-sdk";

export const TESTNET = {
  rpcUrl: "https://soroban-testnet.stellar.org",
  networkPassphrase: Networks.TESTNET,
  friendbotUrl: "https://friendbot.stellar.org",
} as const;

export type Id = bigint | number | string;

/** The `W…` deposit address for `id` on `contractId` (CAP-84 muxed contract address). */
export function muxedDepositAddress(contractId: string, id: Id): string {
  return encodeMuxedContractAddress(contractId, BigInt(id).toString());
}

/** Contract id of the native XLM Stellar Asset Contract on a network. */
export function nativeToken(
  networkPassphrase: string = TESTNET.networkPassphrase,
): string {
  return Asset.native().contractId(networkPassphrase);
}

export type MyriadConfig = { admin: string; token: string };

/** Contract functions returning Rust `Result<T, Error>` decode to Ok/Err. */
export type MyriadResult<T> = contract.Result<T, contract.ErrorMessage>;

export type MyriadContract = {
  init(args: {
    admin: string;
    token: string;
  }): Promise<contract.AssembledTransaction<MyriadResult<null>>>;
  register(args: {
    id: Id;
    owner: string;
  }): Promise<contract.AssembledTransaction<MyriadResult<null>>>;
  deposit(args: {
    from: string;
    to: string;
    amount: bigint;
  }): Promise<contract.AssembledTransaction<MyriadResult<bigint>>>;
  withdraw(args: {
    id: Id;
    amount: bigint;
  }): Promise<contract.AssembledTransaction<MyriadResult<null>>>;
  reconcile(args: {
    id: Id;
    amount: bigint;
  }): Promise<contract.AssembledTransaction<MyriadResult<null>>>;
  owner_of(args: {
    id: Id;
  }): Promise<contract.AssembledTransaction<string | null>>;
  credit_of(args: {
    id: Id;
  }): Promise<contract.AssembledTransaction<bigint>>;
  pooled(): Promise<contract.AssembledTransaction<MyriadResult<bigint>>>;
  total_credit(): Promise<contract.AssembledTransaction<MyriadResult<bigint>>>;
  config(): Promise<contract.AssembledTransaction<MyriadResult<MyriadConfig>>>;
  token(): Promise<contract.AssembledTransaction<MyriadResult<string>>>;
};

export type TokenContract = {
  transfer(args: {
    from: string;
    to: string;
    amount: bigint;
  }): Promise<contract.AssembledTransaction<null>>;
  balance(args: {
    id: string;
  }): Promise<contract.AssembledTransaction<bigint>>;
};

type ClientOptions = {
  contractId: string;
  rpcUrl?: string;
  networkPassphrase?: string;
  signer?: Keypair;
};

async function buildClient(opts: ClientOptions): Promise<contract.Client> {
  const networkPassphrase = opts.networkPassphrase ?? TESTNET.networkPassphrase;
  return contract.Client.from({
    contractId: opts.contractId,
    rpcUrl: opts.rpcUrl ?? TESTNET.rpcUrl,
    networkPassphrase,
    publicKey: opts.signer?.publicKey(),
    signTransaction: opts.signer
      ? new contract.KeypairSigner(opts.signer, networkPassphrase)
      : undefined,
  });
}

/**
 * A Myriad client. Reads need no signer. Every write call uses the signer as
 * the transaction source, so the address that authorizes the call (payer,
 * owner or admin) must be the signer.
 */
export async function createMyriadClient(
  opts: ClientOptions,
): Promise<MyriadContract> {
  return (await buildClient(opts)) as unknown as MyriadContract;
}

/** A client for the Stellar Asset Contract of an asset (e.g. native XLM). */
export async function createTokenClient(opts: {
  assetId: string;
  rpcUrl?: string;
  networkPassphrase?: string;
  signer?: Keypair;
}): Promise<TokenContract> {
  return (await buildClient({
    contractId: opts.assetId,
    rpcUrl: opts.rpcUrl,
    networkPassphrase: opts.networkPassphrase,
    signer: opts.signer,
  })) as unknown as TokenContract;
}

/** Simulate-then-sign-and-send one assembled call; returns its tx hash and unwrapped result. */
export async function submit<T>(
  tx: contract.AssembledTransaction<MyriadResult<T>>,
): Promise<{ hash: string; result: T }> {
  const sent = await tx.signAndSend();
  const hash =
    sent.getTransactionResponse?.txHash ?? sent.sendTransactionResponse?.hash;
  if (!hash) throw new Error("transaction was sent but no hash is available");
  return { hash, result: sent.result.unwrap() };
}

/** Unwrap a simulated read that returns a Rust `Result`. */
export function unwrap<T>(result: MyriadResult<T>): T {
  return result.unwrap();
}
