import { record } from "./model.js";

export type Request = {operation: string} & Record<string, unknown>;

export type Success = {result: unknown; action_id?: string};

export class CtreamActionError extends Error {
  readonly action_id?: string;

  constructor(message: string, action_id?: string) {
    super(message);
    this.name = "CtreamActionError";
    this.action_id = action_id;
  }
}

/** The host refused control because input is stopped or a turn is busy or stale. */
export class CtreamTurnError extends CtreamActionError {
  readonly code: "busy" | "stale_turn" | "input_stopped";
  readonly owner_id?: string;

  constructor(message: string, code: CtreamTurnError["code"], owner_id?: string, action_id?: string) {
    super(message, action_id);
    this.name = "CtreamTurnError";
    this.code = code;
    this.owner_id = owner_id;
  }
}

export function decodeReply(envelope: unknown): Success | CtreamActionError {
  if (!record(envelope)) throw new Error("unexpected envelope");
  const action_id: unknown = envelope.action_id;
  if (action_id !== undefined && (typeof action_id !== "string" ||
      !/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/.test(action_id))) {
    throw new Error("invalid action ID");
  }
  if (envelope.ok === true && Object.hasOwn(envelope, "result")) {
    return {result: envelope.result, action_id};
  } else if (envelope.ok === false && typeof envelope.error === "string") {
    if (envelope.code === "busy" || envelope.code === "stale_turn" || envelope.code === "input_stopped") {
      if (envelope.owner_id != null && typeof envelope.owner_id !== "string") {
        throw new Error("invalid turn owner ID");
      }
      return new CtreamTurnError(envelope.error, envelope.code, envelope.owner_id ?? undefined, action_id);
    } else {
      return new CtreamActionError(envelope.error, action_id);
    }
  } else {
    throw new Error("unexpected envelope");
  }
}
