import { record } from "../model.js";
import { CtreamActionError, decodeReply, type Request, type Success } from "../reply.js";
import type { SessionRequests } from "../session.js";
import { RoomEvents } from "./events.js";
import { abortable, deferred, waitUntil } from "./lifecycle.js";
import { BrowserVideo, type BrowserScreenshot } from "./video.js";

const MAX_RECORD = 65535;
const MAX_PNG = 96 * 1024 * 1024;
const encoder = new TextEncoder();

function boundedText(value: unknown): value is string {
  return typeof value === "string" && value.length <= MAX_RECORD && encoder.encode(value).byteLength <= MAX_RECORD;
}

function positive(value: unknown, max: number): value is number {
  return typeof value === "number" && Number.isInteger(value) && value > 0 && value <= max;
}

class Download {
  readonly done = deferred<BrowserScreenshot>();
  readonly id: number;
  #width = 0;
  #height = 0;
  #bytes?: Uint8Array<ArrayBuffer>;
  #offset = 0;

  constructor(id: number) { this.id = id; }

  get started(): boolean { return this.#bytes !== undefined; }

  receive(message: unknown): void {
    if (this.#bytes === undefined) {
      if (!boundedText(message)) throw new Error("expected original PNG header");
      const value: unknown = JSON.parse(message);
      if (!record(value) || value.request_id !== this.id || !positive(value.width, 16384) ||
          !positive(value.height, 16384) || value.width * value.height > 33554432 ||
          !positive(value.byte_length, MAX_PNG) || value.byte_length < 33) throw new Error("invalid original PNG header");
      this.#width = value.width;
      this.#height = value.height;
      this.#bytes = new Uint8Array(value.byte_length);
      return;
    }
    if (!(message instanceof ArrayBuffer) || !positive(message.byteLength, 16384) ||
        message.byteLength > this.#bytes.length - this.#offset) throw new Error("invalid original PNG chunk");
    this.#bytes.set(new Uint8Array(message), this.#offset);
    this.#offset += message.byteLength;
    if (this.#offset !== this.#bytes.length) return;
    const header = new DataView(this.#bytes.buffer);
    if (header.getUint32(0) !== 0x89504e47 || header.getUint32(4) !== 0x0d0a1a0a ||
        header.getUint32(8) !== 13 || header.getUint32(12) !== 0x49484452 ||
        header.getUint32(16) !== this.#width || header.getUint32(20) !== this.#height) {
      throw new Error("original PNG dimensions or signature do not match its header");
    }
    const blob = new Blob([this.#bytes], {type: "image/png"});
    this.done.resolve({width: this.#width, height: this.#height, mime_type: "image/png", blob});
  }
}

export class BrowserTransport implements SessionRequests {
  readonly peer: RTCPeerConnection;
  readonly video = new BrowserVideo();
  readonly events = new RoomEvents();
  readonly #lifetime = new AbortController();
  readonly signal = this.#lifetime.signal;
  readonly #timeout: number;
  readonly #control: RTCDataChannel;
  readonly #channels: RTCDataChannel[];
  readonly #pending = new Map<number, ReturnType<typeof deferred<Success>>>();
  #next = 0;
  #originals?: Promise<void>;
  #input: Promise<unknown> = Promise.resolve();
  #download?: Download;

  get closing(): boolean { return this.signal.aborted; }

  constructor(peer: RTCPeerConnection, agentId: string, timeout: number) {
    this.peer = peer;
    this.#timeout = timeout;
    this.#control = peer.createDataChannel("ctream.control", {ordered: true});
    const events = peer.createDataChannel("ctream.events", {ordered: true});
    const bulk = peer.createDataChannel("ctream.bulk", {ordered: true});
    this.#channels = [this.#control, events, bulk];
    bulk.binaryType = "arraybuffer";
    const listen = (channel: RTCDataChannel, receive: (message: unknown) => void) => {
      channel.addEventListener("message", e => {
        if (this.closing) return;
        try { receive(e.data); } catch (error) { this.fail(error); }
      });
      for (const event of ["error", "close"]) {
        channel.addEventListener(event, () => this.fail(new Error(`${channel.label} ${event}`)));
      }
    };
    listen(this.#control, message => this.#reply(message));
    listen(events, message => {
      if (!boundedText(message)) throw new Error("invalid ctream event record");
      this.events.receive(message, agentId);
    });
    listen(bulk, message => {
      if (!this.#download) throw new Error("unexpected ctream bulk message");
      this.#download.receive(message);
    });
    const connectionChanged = () => {
      if ([peer.connectionState, peer.iceConnectionState].some(s => ["disconnected", "failed", "closed"].includes(s))) {
        this.fail(new Error("ctream peer disconnected"));
      }
    };
    peer.addEventListener("iceconnectionstatechange", connectionChanged);
    peer.addEventListener("connectionstatechange", connectionChanged);
    peer.addEventListener("datachannel", () => this.fail(new Error("unexpected ctream peer data channel")));
    peer.addEventListener("track", ({track}) => {
      if (track.kind !== "video" || this.video.stream.getTracks().length) {
        this.fail(new Error("unexpected ctream media track"));
      } else {
        this.video.stream.addTrack(track);
        track.addEventListener("ended", () => this.fail(new Error("ctream video track ended")), {once: true});
      }
    });
  }

  async ready(): Promise<string> {
    await Promise.all([
      ...this.#channels.map(ch => waitUntil(ch, "open", () => ch.readyState === "open", this.signal)),
      waitUntil(this.peer, "track", () => this.video.stream.getTracks().length === 1, this.signal),
    ]);
    return abortable(this.events.ready, this.signal);
  }

  async request<T>(makeRequest: Request | (() => Request), decode: (value: unknown, action_id?: string) => T): Promise<T> {
    if (this.closing) throw this.signal.reason;
    const request = typeof makeRequest === "function" ? makeRequest() : makeRequest;
    if (request.operation === "screenshot") {
      await this.#input;
      const deadline = new AbortController();
      const aborted = () => deadline.abort(this.signal.reason);
      if (this.closing) aborted();
      else this.signal.addEventListener("abort", aborted, {once: true});
      const timer = setTimeout(() => deadline.abort(new Error("ctream frame timed out")), this.#timeout);
      try { return decode(await this.video.capture(deadline.signal)); }
      finally { clearTimeout(timer); this.signal.removeEventListener("abort", aborted); }
    }
    if (request.operation === "original_screenshot") {
      const image = this.#originals ? this.#originals.then(() => this.#original(request)) : this.#original(request);
      const tail = image.then(() => {}, () => {});
      this.#originals = tail;
      tail.then(() => { if (this.#originals === tail) this.#originals = undefined; });
      return decode(await image);
    }
    const reply = this.#exchange(request, this.#id());
    if (!["capabilities", "elements", "acquire_turn", "release_turn"].includes(request.operation)) {
      this.#input = reply.then(() => this.video.mutated(), () => {});
    }
    const {result, action_id} = await reply;
    try { return decode(result, action_id); }
    catch (error) { this.fail(error); throw error; }
  }

  #id(): number {
    // The host enforces increasing IDs for this peer. Reconnect before the counter wraps.
    if (this.#next === 0xffffffff) {
      const error = new Error("ctream request IDs exhausted");
      this.fail(error);
      throw error;
    }
    return ++this.#next;
  }

  async #original(request: Request): Promise<BrowserScreenshot> {
    if (this.closing) throw this.signal.reason;
    const download = new Download(this.#id());
    this.#download = download;
    const timer = setTimeout(() => this.fail(new Error("ctream original screenshot timed out")), this.#timeout);
    try {
      const accepted = this.#exchange(request, download.id).then(ack => {
        if (ack.result !== null) {
          const error = new Error("invalid original screenshot acknowledgement");
          this.fail(error);
          throw error;
        }
      });
      const [, image] = await Promise.all([accepted, download.done.promise]);
      return image;
    } catch (error) {
      if (download.started) this.fail(error);
      throw error;
    } finally {
      clearTimeout(timer);
      this.#download = undefined;
    }
  }

  async #exchange(request: Request, id: number): Promise<Success> {
    if (this.closing) throw this.signal.reason;
    const wire = JSON.stringify({request_id: id, request});
    if (!boundedText(wire)) throw new RangeError("ctream request exceeds 65535 bytes");
    if (this.#pending.size >= 64 || this.#control.bufferedAmount > 1024 * 1024) throw new Error("too many pending ctream requests");
    const pending = deferred<Success>();
    const timer = setTimeout(() => this.fail(new Error("ctream control request timed out")), this.#timeout);
    this.#pending.set(id, pending);
    try {
      try { this.#control.send(wire); } catch (error) { this.fail(error); }
      return await pending.promise;
    } finally {
      clearTimeout(timer);
      this.#pending.delete(id);
    }
  }

  #reply(message: unknown): void {
    if (!boundedText(message)) throw new Error("invalid ctream control record");
    const value: unknown = JSON.parse(message);
    if (!record(value) || !positive(value.request_id, 0xffffffff)) throw new Error("invalid ctream request ID");
    const pending = this.#pending.get(value.request_id);
    if (!pending) throw new Error("unexpected ctream control reply");
    const reply = decodeReply(value);
    this.#pending.delete(value.request_id);
    if (reply instanceof CtreamActionError) pending.reject(reply);
    else pending.resolve(reply);
  }

  fail(reason: unknown): void {
    this.#shutdown(reason instanceof Error ? reason : new Error(String(reason)));
  }

  async close(): Promise<void> { this.#shutdown(); }

  #shutdown(error?: Error): void {
    if (this.closing) return;
    const reason = error ?? new Error("ctream session closed");
    this.#lifetime.abort(reason);
    this.events.close(error);
    for (const pending of this.#pending.values()) pending.reject(reason);
    this.#pending.clear();
    this.#download?.done.reject(reason);
    for (const ch of this.#channels) ch.close();
    this.peer.close();
    this.video.close();
  }
}
