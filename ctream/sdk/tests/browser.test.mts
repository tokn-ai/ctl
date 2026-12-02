import assert from "node:assert/strict";
import test, {type TestContext} from "node:test";
import { connectBrowser, CtreamTurnError, preSharedToken, type BrowserConnectOptions, type BrowserOffer } from "@tokn-ai/ctream-sdk/browser";

type Command = {request_id: number; request: {operation: string} & Record<string, unknown>};
const samplePng = new Uint8Array(Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAIAAAB7QOjdAAAADUlEQVR4nGP4zwAE/wEHAAH/4iOeWQAAAABJRU5ErkJggg==", "base64"));
const actionId = "12345678-1234-4567-89ab-123456789abc";

class Channel extends EventTarget {
  readonly label: string;
  readonly sent: Command[] = [];
  readyState = "connecting";
  bufferedAmount = 0;
  binaryType = "blob";
  constructor(label: string) { super(); this.label = label; }

  send(wire: string): void {
    assert.equal(this.readyState, "open");
    this.sent.push(JSON.parse(wire));
    this.dispatchEvent(new Event("sent"));
  }
  async command(index: number): Promise<Command> {
    while (!this.sent[index]) await new Promise(resolve => this.addEventListener("sent", resolve, {once: true}));
    return this.sent[index];
  }
  input(data: ArrayBuffer | object): void {
    this.dispatchEvent(new MessageEvent("message", {data: data instanceof ArrayBuffer ? data : JSON.stringify(data)}));
  }
  reply(request: Command, result: unknown = null): void {
    this.input({request_id: request.request_id, ok: true, result, action_id: actionId});
  }
  close(): void { this.readyState = "closed"; }
}

function setup(t: TestContext) {
  let peer!: Peer;
  let offer!: BrowserOffer;
  let publishRoster = true;
  let publishTracks = true;
  class Stream {
    tracks: MediaStreamTrack[] = [];
    addTrack(track: MediaStreamTrack) { this.tracks.push(track); }
    getTracks() { return this.tracks; }
  }
  class Track extends EventTarget {
    kind = "video";
    stopped = false;
    stop() { this.stopped = true; }
  }
  class Peer extends EventTarget {
    readonly channels = new Map<string, Channel>();
    readonly track = new Track();
    localDescription?: {type: string; sdp: string};
    remoteDescription?: {type: string; sdp: string};
    iceGatheringState = "new";
    iceConnectionState = "new";
    connectionState = "new";
    closed = false;
    constructor(config: RTCConfiguration) {
      super();
      assert.deepEqual(config.iceServers, []);
      peer = this;
    }
    addTransceiver(kind: string, options: RTCRtpTransceiverInit) {
      assert.equal(kind, "video");
      assert.equal(options.direction, "recvonly");
    }
    createDataChannel(label: string, init: RTCDataChannelInit) {
      assert.deepEqual(init, {ordered: true});
      const channel = new Channel(label);
      this.channels.set(label, channel);
      return channel;
    }
    async createOffer() { return {type: "offer", sdp: "before ICE"}; }
    async setLocalDescription(description: {type: string; sdp: string}) {
      this.localDescription = description;
      queueMicrotask(() => {
        this.localDescription = {...description, sdp: "offer including gathered candidates"};
        this.iceGatheringState = "complete";
        this.dispatchEvent(new Event("icegatheringstatechange"));
      });
    }
    async setRemoteDescription(description: {type: string; sdp: string}) {
      this.remoteDescription = description;
      for (const ch of this.channels.values()) {
        ch.readyState = "open";
        ch.dispatchEvent(new Event("open"));
      }
      if (publishTracks) this.dispatchEvent(Object.assign(new Event("track"), {track: this.track}));
      if (publishRoster) this.events.input({type: "snapshot", self_id: "connection", participants: [
        {participant_id: "connection", agent_id: offer.agent_id},
      ]});
    }
    close() { this.closed = true; }
    get control() { return this.channels.get("ctream.control")!; }
    get events() { return this.channels.get("ctream.events")!; }
    get bulk() { return this.channels.get("ctream.bulk")!; }
  }

  function replaceGlobal(key: string, value: unknown) {
    const previous = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, {configurable: true, value});
    t.after(() => {
      if (previous) Object.defineProperty(globalThis, key, previous);
      else Reflect.deleteProperty(globalThis, key);
    });
  }
  replaceGlobal("RTCPeerConnection", Peer);
  replaceGlobal("MediaStream", Stream);
  const connect = (options: Partial<BrowserConnectOptions> = {}) => connectBrowser({
    target: "macos", authenticator: {sign: () => new Uint8Array(32), verify: () => true},
    async signal(description) {
      offer = description;
      assert.equal(offer.sdp, "offer including gathered candidates");
      return {type: "answer", protocol: "1.0.1", session_id: offer.session_id, sdp: "authenticated answer", proof: "01".repeat(32)};
    },
    ...options,
  });
  return {connect, replaceGlobal, get peer() { return peer; }, get offer() { return offer; },
    skipRoster() { publishRoster = false; publishTracks = true; }, skipTracks() { publishTracks = false; }};
}

test("browser joins a room, streams shared presence, and closes idle event readers", async t => {
  const f = setup(t);
  const session = await f.connect();
  const peer = f.peer;
  assert.equal(f.offer.access, "view");
  assert.match(session.agent_id, /^[a-z]+#[0-9a-f]{4}$/);
  assert.equal(session.participant_id, "connection");
  assert.equal(session.media_stream.getTracks().length, 1);
  assert.deepEqual([...peer.channels.keys()], ["ctream.control", "ctream.events", "ctream.bulk"]);
  assert.equal(peer.bulk.binaryType, "arraybuffer");
  const first = session.events[Symbol.asyncIterator]();
  assert.equal((await first.next()).value?.type, "snapshot");
  const member = {participant_id: "second", agent_id: "another"};
  peer.events.input({type: "joined", participant: member});
  assert.deepEqual((await first.next()).value, {type: "joined", participant: member});
  const second = session.events[Symbol.asyncIterator]();
  assert.deepEqual((await second.next()).value?.participants, [
    {participant_id: session.participant_id, agent_id: session.agent_id}, member,
  ]);
  const waiting = first.next();
  await session.close();
  assert.equal((await waiting).done, true);
  assert.ok(peer.closed && peer.track.stopped);
});

test("authentication failure prevents handing an SDP answer to the browser", async t => {
  const f = setup(t);
  await assert.rejects(f.connect({authenticator: preSharedToken("ac".repeat(32))}), /authentication failed/);
  assert.equal(f.peer.remoteDescription, undefined);
  assert.equal(f.peer.closed, true);
});

test("setup deadline covers stalled application signaling, a missing track and an absent first roster", async t => {
  const f = setup(t);
  let signalAborted = false;
  await assert.rejects(f.connect({timeout_ms: 50, signal: async (_, signal) => {
    signal.addEventListener("abort", () => { signalAborted = true; });
    return new Promise(() => {});
  }}), /connection timed out/);
  assert.equal(signalAborted, true);
  f.skipTracks();
  await assert.rejects(f.connect({timeout_ms: 50}), /connection timed out/);
  f.skipRoster();
  await assert.rejects(f.connect({timeout_ms: 50}), /connection timed out/);
  assert.ok(f.peer.closed);
});

test("original bulk can precede the acknowledgement and a concurrent click completes during transfer", async t => {
  const f = setup(t);
  const session = await f.connect({access: "control", agent_id: "reader"});
  t.after(() => session.close());
  const {control, bulk} = f.peer;
  const first = session.screenshot({source: "original"});
  const second = session.screenshot({source: "original"});
  const original = await control.command(0);
  assert.deepEqual(original.request, {operation: "original_screenshot", protocol: "1.0.8"});
  const header = {request_id: original.request_id, width: 2, height: 1, byte_length: samplePng.byteLength};
  bulk.input(header);
  bulk.input(samplePng.slice(0, 4).buffer);
  const click = session.click({x: 1, y: 0}, {size: [2, 1]});
  const input = await control.command(1);
  assert.equal(input.request.operation, "click");
  control.reply(input);
  assert.deepEqual(await click, {action_id: actionId});
  bulk.input(samplePng.slice(4).buffer);
  await Promise.resolve();
  assert.equal(control.sent.length, 2);
  control.reply(original);
  const image = await first;
  assert.deepEqual([image.width, image.height, image.blob.type], [2, 1, "image/png"]);
  assert.deepEqual(new Uint8Array(await image.blob.arrayBuffer()), samplePng);
  const next = await control.command(2);
  control.reply(next);
  bulk.input({...header, request_id: next.request_id});
  bulk.input(samplePng.slice().buffer);
  assert.equal((await second).blob.size, samplePng.length);
});

test("a reply lost during a held button releases the session without replaying the input", async t => {
  const f = setup(t);
  const session = await f.connect({access: "control"});
  const {control} = f.peer;
  const work = session.withTurn(turn => turn.withMouseButton("left", held => held.moveRelative(5, -2)));
  const grant = await control.command(0);
  assert.equal(grant.request.operation, "acquire_turn");
  control.reply(grant, {turn_id: "grant"});
  const down = await control.command(1);
  assert.equal(down.request.turn_id, "grant");
  assert.match(String(down.request.gesture_id), /^[a-f0-9-]{36}$/);
  control.reply(down);
  const move = await control.command(2);
  assert.equal(move.request.operation, "button_move_relative");
  assert.equal(move.request.gesture_id, down.request.gesture_id);
  f.peer.iceConnectionState = "disconnected";
  f.peer.dispatchEvent(new Event("iceconnectionstatechange"));
  await assert.rejects(work, /peer disconnected/);
  assert.ok(f.peer.closed);
  assert.equal(control.sent.length, 3);
  await assert.rejects(session.moveRelative(1, 1), /peer disconnected/);
});

test("host refusals keep the peer available, invalid bulk records close it and abort pending requests", async t => {
  const f = setup(t);
  const session = await f.connect({access: "control"});
  const {control, bulk} = f.peer;
  const keys = session.holdKeys("ctrl", 200);
  const hold = await control.command(0);
  assert.deepEqual(hold.request, {operation: "hold_keys", protocol: "1.0.9", keys: ["Control_L"], duration_ms: 200});
  control.input({request_id: hold.request_id, ok: false, code: "busy", owner_id: "other", error: "turn busy"});
  await assert.rejects(keys, err => err instanceof CtreamTurnError && err.owner_id === "other");
  const original = session.screenshot({source: "original"});
  const request = await control.command(1);
  const pending = session.capabilities();
  await control.command(2);
  bulk.input({request_id: request.request_id, byte_length: 2**30, width: 2, height: 1});
  await Promise.all([assert.rejects(original, /invalid original PNG header/), assert.rejects(pending, /invalid original PNG header/)]);
  assert.ok(f.peer.closed);
});

test("stream screenshot captures locally and supplies pointer coordinate space", async t => {
  const f = setup(t);
  const session = await f.connect({access: "control"});
  t.after(() => session.close());
  const video = Object.assign(new EventTarget(), {
    videoWidth: 320, videoHeight: 180, readyState: 2, play: async () => {}, pause: () => {},
  });
  let draws = 0;
  f.replaceGlobal("document", {createElement(tag: string) {
    if (tag === "video") return video;
    assert.equal(tag, "canvas");
    return {
      getContext: () => ({drawImage(frame: unknown) { assert.equal(frame, video); draws++; }}),
      toBlob: (send: (blob: Blob) => void) => send(new Blob([samplePng], {type: "image/png"})),
    };
  }});
  const image = await session.screenshot();
  assert.deepEqual([image.width, image.height, draws], [320, 180, 1]);
  const move = session.move({x: 20, y: 30});
  const req = await f.peer.control.command(0);
  assert.deepEqual(req.request, {operation: "move", point: {x: 20, y: 30}, size: [320, 180]});
  f.peer.control.reply(req);
  await move;
});

test("a capture refusal permits another request, a stalled accepted download closes the peer", async t => {
  const f = setup(t);
  const session = await f.connect({timeout_ms: 150});
  const {control} = f.peer;
  const denied = session.screenshot({source: "original"});
  const first = await control.command(0);
  control.input({request_id: first.request_id, ok: false, error: "capture unavailable"});
  await assert.rejects(denied, /capture unavailable/);
  const stalled = session.screenshot({source: "original"});
  const queued = session.screenshot({source: "original"});
  const accepted = await control.command(1);
  control.reply(accepted);
  await Promise.all([assert.rejects(stalled, /original screenshot timed out/), assert.rejects(queued, /original screenshot timed out/)]);
  assert.equal(control.sent.length, 2);
  assert.ok(f.peer.closed);
});
