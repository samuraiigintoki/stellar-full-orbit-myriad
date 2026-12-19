import { Address, scValToNative, xdr, rpc } from "@stellar/stellar-sdk";

export type MuxedDeposit = {
  id: bigint;
  from: string;
  to: string;
  amount: bigint;
  ledger: number;
  txHash: string;
};

/**
 * Scan the token's `transfer` events addressed to `contractId` and return the
 * ones that carried a muxed id.
 *
 * A plain send to a `W…` address runs no contract code, so the SAC event is
 * the only on-chain record of it. The event topics are
 * `[transfer, from, to, asset]` with the underlying (non-muxed) contract
 * address in `to`; the value map carries `to_muxed_id` only when a muxed
 * address was used. RPC topic filters match the full topic count, so all four
 * segments must be listed.
 */
export async function scanMuxedDeposits(
  server: rpc.Server,
  opts: {
    tokenId: string;
    contractId: string;
    startLedger: number;
    limit?: number;
  },
): Promise<MuxedDeposit[]> {
  const transferTopic = xdr.ScVal.scvSymbol("transfer").toXDR("base64");
  const toTopic = new Address(opts.contractId).toScVal().toXDR("base64");
  const page = await server.getEvents({
    startLedger: opts.startLedger,
    filters: [
      {
        type: "contract",
        contractIds: [opts.tokenId],
        topics: [[transferTopic, "*", toTopic, "*"]],
      },
    ],
    limit: opts.limit ?? 200,
  });

  const deposits: MuxedDeposit[] = [];
  for (const ev of page.events) {
    const [kind, from, to] = ev.topic.map((t) => scValToNative(t));
    const value = scValToNative(ev.value);
    if (kind !== "transfer" || value === null || typeof value !== "object") {
      continue;
    }
    const muxedId = (value as Record<string, unknown>).to_muxed_id;
    if (muxedId === undefined || muxedId === null) continue;
    deposits.push({
      id: BigInt(muxedId as bigint),
      from: String(from),
      to: String(to),
      amount: BigInt((value as Record<string, unknown>).amount as bigint),
      ledger: ev.ledger,
      txHash: ev.txHash,
    });
  }
  return deposits;
}
