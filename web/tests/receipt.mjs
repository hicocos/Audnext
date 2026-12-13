import { createHash } from "node:crypto";

// Model the server's acknowledgement independently of the browser queue.
export function appliedReceipt(batch, revision) {
  const canonical = JSON.stringify(batch, (_key, value) =>
    typeof value === "object" && value !== null && !Array.isArray(value)
      ? Object.fromEntries(
          Object.keys(value)
            .sort()
            .map((key) => [key, value[key]]),
        )
      : value,
  );
  return {
    batch_id: batch.batch_id,
    branch_id: batch.branch_id,
    base_revision: batch.base_revision,
    durable: true,
    request_sha256: createHash("sha256").update(canonical).digest("hex"),
    outcome: "applied",
    next_base_revision: revision,
    accepted_through_sequence: batch.events.at(-1).sequence,
    event_ids: batch.events.map((event) => event.event_id),
  };
}
