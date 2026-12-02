import { hmac } from "@noble/hashes/hmac.js";
import { sha256 } from "@noble/hashes/sha2.js";
import { bytesToHex, hexToBytes } from "@noble/hashes/utils.js";
import { record, validAgentId } from "./model.js";

const PROTOCOL = "1.0.1";
const encoder = new TextEncoder();
const SDP_LIMIT = 128 * 1024;

/** Supplied by the app after pairing. The signaling callback only sees signed descriptions. */
export interface BrowserAuthenticator {
  sign(transcript: Uint8Array): Uint8Array | Promise<Uint8Array>;
  verify(transcript: Uint8Array, proof: Uint8Array): boolean | Promise<boolean>;
}

export function preSharedToken(token: string): BrowserAuthenticator {
  if (!/^[0-9a-fA-F]{64}$/.test(token)) throw new Error("expected a 32-byte hexadecimal pairing token");
  const key = hexToBytes(token);
  const sign = (message: Uint8Array) => hmac(sha256, key, message);
  return {
    sign,
    verify(message, proof) {
      const expected = sign(message);
      if (proof.length !== expected.length) return false;
      let difference = 0;
      for (let i = 0; i < expected.length; i++) difference |= expected[i] ^ proof[i];
      return difference === 0;
    },
  };
}

type Description = {
  target: string;
  window_id: string | null;
  agent_id: string;
  access: "view" | "control";
  sdp: string;
};

export type BrowserOffer = Readonly<Description & {
  type: "offer"; protocol: "1.0.1"; session_id: string; expires_at_ms: number; proof: string;
}>;
export type BrowserAnswer = Readonly<{
  type: "answer"; protocol: "1.0.1"; session_id: string; sdp: string; proof: string;
}>;

// Each field is length-prefixed in UTF-8. Both complete SDP strings (including all
// certificate fingerprints) are authenticated, independent of JSON serialization.
function transcript(role: string, ...fields: string[]): Uint8Array {
  const parts = ["ctream_browser", PROTOCOL, role, ...fields].map(s => encoder.encode(s));
  const bytes = new Uint8Array(parts.reduce((size, part) => size + 4 + part.length, 0));
  const view = new DataView(bytes.buffer);
  let offset = 0;
  for (const part of parts) {
    view.setUint32(offset, part.length);
    bytes.set(part, offset + 4);
    offset += 4 + part.length;
  }
  return bytes;
}

function validSdp(value: unknown): value is string {
  return typeof value === "string" && value.length > 0 && value.length <= SDP_LIMIT && encoder.encode(value).length <= SDP_LIMIT;
}

export function randomUuid(): string {
  // getRandomValues is available on plain HTTP pages as well as secure origins.
  const id = crypto.getRandomValues(new Uint8Array(16));
  id[6] = (id[6] & 0x0f) | 0x40;
  id[8] = (id[8] & 0x3f) | 0x80;
  const hex = bytesToHex(id);
  return [hex.slice(0,8), hex.slice(8,12), hex.slice(12,16), hex.slice(16,20), hex.slice(20)].join("-");
}

export async function createBrowserOffer(auth: BrowserAuthenticator, description: Description): Promise<BrowserOffer> {
  const {target, window_id, agent_id, access, sdp} = description;
  if (!target || target.length > 64 || !validAgentId(agent_id) || window_id === "" ||
      (access !== "control" && access !== "view") || !validSdp(sdp)) throw new Error("invalid browser offer");
  const session_id = randomUuid();
  const expires_at_ms = Date.now() + 60_000;
  const proof = await auth.sign(transcript("offer", session_id, String(expires_at_ms), target, window_id ?? "", agent_id, access, sdp));
  if (proof.length !== 32) throw new Error("invalid browser offer proof");
  return Object.freeze({type: "offer", protocol: PROTOCOL, target, window_id, agent_id, access, sdp,
    session_id, expires_at_ms, proof: bytesToHex(proof)});
}

export async function verifyBrowserAnswer(auth: BrowserAuthenticator, offer: BrowserOffer, value: unknown): Promise<string> {
  if (!record(value) || value.type !== "answer" || value.protocol !== PROTOCOL || value.session_id !== offer.session_id ||
      !validSdp(value.sdp) || typeof value.proof !== "string" || !/^[0-9a-f]{64}$/.test(value.proof)) {
    throw new Error("invalid browser answer");
  }
  const {sdp, proof} = value;
  if (Date.now() >= offer.expires_at_ms ||
      !await auth.verify(transcript("answer", offer.session_id, offer.proof, sdp), hexToBytes(proof))) {
    throw new Error("browser answer authentication failed");
  }
  return sdp;
}
