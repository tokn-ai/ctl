import words from "./agent-words.json" with {type: "json"};
import { createBrowserOffer, verifyBrowserAnswer, randomUuid, type BrowserOffer, type BrowserAuthenticator } from "./browser-auth.js";
import { abortable, waitUntil } from "./browser/lifecycle.js";
import { BrowserTransport } from "./browser/transport.js";
import { isBrowserScreenshot, type BrowserScreenshot } from "./browser/video.js";
import type { LiveEvent } from "./live-event.js";
import { CtreamSession, type CtreamMouseButton as MouseButton, type CtreamTurn as Turn } from "./session.js";

export { preSharedToken, type BrowserAuthenticator, type BrowserOffer, type BrowserAnswer } from "./browser-auth.js";
export type { BrowserScreenshot } from "./browser/video.js";
export type { LiveAction, LiveEvent, LiveParticipant } from "./live-event.js";
export type { Button, Capabilities, Direction, Element, Point, Size } from "./model.js";
export { CtreamActionError, CtreamTurnError } from "./reply.js";
export type { ActionReceipt, ScreenshotOptions } from "./session.js";
export type CtreamTurn = Turn<BrowserScreenshot>;
export type CtreamMouseButton = MouseButton<BrowserScreenshot>;

export interface BrowserConnectOptions {
  target: string;
  window_id?: string;
  agent_id?: string;
  access?: "view" | "control";
  authenticator: BrowserAuthenticator;
  /** Exchange one authenticated, fully gathered offer for its authenticated answer. */
  signal(offer: BrowserOffer, signal: AbortSignal): Promise<unknown>;
  /** Cancels both connection setup and the established session. */
  abort_signal?: AbortSignal;
  /** Deadline for setup and for each outstanding request, in milliseconds. Defaults to 45 seconds. */
  timeout_ms?: number;
}

export interface BrowserSession extends CtreamSession<BrowserScreenshot> {
  readonly agent_id: string;
  readonly participant_id: string;
  readonly media_stream: MediaStream;
  readonly events: AsyncIterable<LiveEvent>;
}

function newAgentId(): string {
  const random = crypto.getRandomValues(new Uint16Array(2));
  return `${words[random[0] % words.length]}#${random[1].toString(16).padStart(4, "0")}`;
}

export async function connectBrowser(options: BrowserConnectOptions): Promise<BrowserSession> {
  const {target, window_id = null, agent_id = newAgentId(), access = "view", abort_signal, timeout_ms = 45000} = options;
  if (!Number.isInteger(timeout_ms) || timeout_ms < 1 || timeout_ms > 0x7fffffff) throw new RangeError("invalid timeout_ms");
  if (abort_signal?.aborted) throw abort_signal.reason;
  const peer = new RTCPeerConnection({iceServers: [], bundlePolicy: "max-bundle"});
  try {
    peer.addTransceiver("video", {direction: "recvonly"});
    const transport = new BrowserTransport(peer, agent_id, timeout_ms);
    const cancel = () => transport.fail(abort_signal?.reason);
    abort_signal?.addEventListener("abort", cancel, {once: true});
    transport.signal.addEventListener("abort", () => abort_signal?.removeEventListener("abort", cancel), {once: true});
    const deadline = setTimeout(() => transport.fail(new Error("ctream connection timed out")), timeout_ms);
    try {
      const wait = <T>(operation: Promise<T>) => abortable(operation, transport.signal);
      await wait(peer.setLocalDescription(await wait(peer.createOffer())));
      await waitUntil(peer, "icegatheringstatechange", () => peer.iceGatheringState === "complete", transport.signal);
      if (!peer.localDescription?.sdp) throw new Error("missing local WebRTC description");
      const offer = await wait(createBrowserOffer(options.authenticator, {target, window_id, agent_id, access, sdp: peer.localDescription.sdp}));
      const answer = await wait(options.signal(offer, transport.signal));
      const sdp = await wait(verifyBrowserAnswer(options.authenticator, offer, answer));
      await wait(peer.setRemoteDescription({type: "answer", sdp}));
      const participant_id = await transport.ready();
      const session = new CtreamSession({transport, turns: true, isScreenshot: isBrowserScreenshot, newGestureId: randomUuid});
      return Object.assign(session, {agent_id, participant_id, media_stream: transport.video.stream, events: transport.events});
    } catch (error) {
      transport.fail(error);
      throw error;
    } finally {
      clearTimeout(deadline);
    }
  } catch (error) {
    // Construction itself may fail after one data channel has already opened.
    peer.close();
    throw error;
  }
}
