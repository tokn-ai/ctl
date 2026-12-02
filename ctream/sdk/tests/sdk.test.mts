import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { promisify } from "node:util";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test, {type TestContext} from "node:test";
import { fileURLToPath } from "node:url";
import { Ctream, CtreamTurnError, type CtreamMouseButton, type CtreamOptions, type CtreamTurn } from "@tokn-ai/ctream-sdk";

const fixture = fileURLToPath(new URL("./fixture.mts", import.meta.url));
function setup(t: TestContext, mode = "ok", options: CtreamOptions = {}) {
  const dir = mkdtempSync(join(tmpdir(), "ctream-sdk-"));
  const log = join(dir, "calls");
  t.after(() => rmSync(dir, {recursive: true, force: true}));
  const client = new Ctream({executable: [process.execPath, fixture, log, mode], ...options});
  const calls = () => readFileSync(log, "utf8").trimEnd().split("\n").map((line) => JSON.parse(line));
  const lifecycle = () => existsSync(log + ".lifecycle") ? readFileSync(log + ".lifecycle", "utf8").trim().split("\n") : [];
  return {client, calls, lifecycle, log};
}

test("control turns scope mutations to one callback, share frame dimensions and leave reads available", async (t) => {
  const {client, calls} = setup(t, "ok", {turns: true, agent_id: "writer"});
  const session = await client.resolveWindow(":3", {title: "Document"});
  let old: CtreamTurn;
  try {
    const busy = (e: unknown) => e instanceof CtreamTurnError && e.code === "busy" && e.owner_id === "session-owner";
    const stale = (e: unknown) => e instanceof CtreamTurnError && e.code === "stale_turn";
    const result = await session.withTurn(async (turn) => {
      old = turn;
      const [, receipt] = await Promise.all([turn.screenshot(), turn.click({x: 0, y: 0})]);
      assert.match(receipt?.action_id ?? "", /^[0-9a-f-]{36}$/);
      await session.capabilities();
      await assert.rejects(session.pressKeys("Tab"), (e: unknown) =>
        stale(e) && e instanceof CtreamTurnError && /^[0-9a-f-]{36}$/.test(e.action_id ?? ""));
      await assert.rejects(session.withTurn(() => assert.fail("unexpected nested grant")), busy);
      return (await turn.elements())[0].name;
    }, {ttl_ms: 30_000});
    assert.equal(result, "Save");
    await session.withTurn(async (turn) => {
      await assert.rejects(old.typeText("late"), stale);
      await assert.rejects(old.capabilities(), stale);
      await turn.move({x: 0, y: 0});
    });
    await session.setText("0", "unscoped");
    const sent = calls().filter(call => call.request);
    assert.ok(sent.every(({args}) => args[args.indexOf("--protocol") + 1] === "1.0.7"));
    assert.deepEqual(sent.map(call => call.request), [
      {operation: "acquire_turn", ttl_ms: 30_000}, {operation: "screenshot"},
      {operation: "click", point: {x: 0, y: 0}, button: "left", size: [1, 1], turn_id: "turn-1"},
      {operation: "capabilities"}, {operation: "press_keys", keys: ["Tab"]}, {operation: "acquire_turn"},
      {operation: "elements"}, {operation: "release_turn", turn_id: "turn-1"}, {operation: "acquire_turn"},
      {operation: "move", point: {x: 0, y: 0}, size: [1, 1], turn_id: "turn-2"},
      {operation: "release_turn", turn_id: "turn-2"}, {operation: "set_text", path: "0", text: "unscoped"},
    ]);
  } finally { await session.close(); }
});

test("turn expiration and callback exceptions release once, preserve the original error and allow further reads", async (t) => {
  const {client, calls} = setup(t, "expired_turn", {turns: true});
  const stale = (e: unknown) => e instanceof CtreamTurnError && e.code === "stale_turn" && e.owner_id === undefined;
  for (const mode of ["mutation", "release", "callback"]) {
    const session = client.session(":3");
    try {
      const failure = new Error("callback failed");
      const run = session.withTurn(async turn => {
        if (mode === "callback") throw failure;
        if (mode === "mutation") await turn.drag({x: 0, y: 0}, {x: 1, y: 1}, {size: [2, 2]});
      }, {ttl_ms: 1});
      await assert.rejects(run, mode === "callback" ? e => e === failure : stale);
      await session.capabilities();
    } finally { await session.close(); }
  }
  assert.equal(calls().filter(call => call.request.operation === "release_turn").length, 3);
});

test("a synchronous turn callback revokes its handle before a later microtask runs", async (t) => {
  const {client, calls} = setup(t, "ok", {turns: true});
  const session = client.session(":3");
  try {
    let late: Promise<void> | undefined;
    await session.withTurn(turn => {
      queueMicrotask(() => {
        late = assert.rejects(turn.pressKeys("Return"), e => e instanceof CtreamTurnError && e.code === "stale_turn");
      });
    });
    assert.ok(late);
    await late;
    assert.deepEqual(calls().map(call => call.request.operation), ["acquire_turn", "release_turn"]);
  } finally { await session.close(); }
});

test("mouse button scopes bind motion and release to one gesture while screenshots stay available", async (t) => {
  for (const mode of ["default", "turn-enabled", "inside-turn"]) {
    const {client, calls} = setup(t, "ok", {turns: mode !== "default"});
    const session = client.session(":3");
    try {
      const sequence = (input: CtreamTurn) => input.withMouseButton("middle", async held => {
        await assert.rejects(input.pressKeys("Tab"), /callback handle/);
        await assert.rejects(session.moveRelative(1, 2), /callback handle/);
        await assert.rejects(input.withMouseButton("left", () => {}), /already has/);
        if (mode !== "default") await assert.rejects(session.withTurn(() => {}), /already has/);
        const receipt = await held.moveRelative(-7, 11);
        assert.match(receipt?.action_id ?? "", /^[0-9a-f-]{36}$/);
        assert.equal((await held.screenshot({source: "original"})).width, 2);
        return (await session.screenshot()).width;
      });
      const result = mode === "inside-turn" ? await session.withTurn(sequence) : await sequence(session);
      assert.equal(result, 1);
      const requests = calls().map(row => row.request);
      const edges = mode === "inside-turn" ? requests.slice(1, -1) : requests;
      const id = edges[0].gesture_id;
      assert.match(id, /^[0-9a-f-]{36}$/);
      const scope = mode === "inside-turn" ? {turn_id: "turn-1"} : {};
      assert.deepEqual(edges, [
        {operation: "button_down", button: "middle", protocol: "1.0.10", gesture_id: id, ...scope},
        {operation: "button_move_relative", dx: -7, dy: 11, protocol: "1.0.10", gesture_id: id, ...scope},
        {operation: "original_screenshot", protocol: "1.0.8"}, {operation: "screenshot"},
        {operation: "button_up", button: "middle", protocol: "1.0.10", gesture_id: id, ...scope},
      ]);
    } finally { await session.close(); }
  }
});

test("button handles expire synchronously and queue admitted motion ahead of their release", async (t) => {
  const {client, calls, lifecycle} = setup(t);
  const session = client.session(":0");
  await assert.rejects(Reflect.apply(session.withMouseButton, session, ["bad", () => {}]), TypeError);
  await assert.rejects(Reflect.apply(session.withMouseButton, session, ["left", null]), TypeError);
  assert.deepEqual(lifecycle(), []);
  let old!: CtreamMouseButton;
  let late!: Promise<void>;
  let admitted!: Promise<unknown>;
  try {
    const holding = session.withMouseButton("right", held => {
      old = held;
      admitted = held.moveRelative(0, -1);
      queueMicrotask(() => { late = assert.rejects(held.moveRelative(1, 0), /scope has ended/); });
      return 42;
    });
    await assert.rejects(session.pressKeys("Tab"), /callback handle/);
    assert.equal(await holding, 42);
    await Promise.all([admitted, late]);
    await session.withMouseButton("left", async () => {
      await assert.rejects(old.screenshot({source: "original"}), /scope has ended/);
      await assert.rejects(old.moveRelative(1, 1), /scope has ended/);
    });
    const records = calls().map(call => call.request);
    assert.deepEqual(records.map(event => event.operation), ["button_down", "button_move_relative", "button_up", "button_down", "button_up"]);
    assert.notEqual(records[0].gesture_id, records[3].gesture_id);
  } finally { await session.close(); }
});

test("a failed press skips the callback and cleans up only its gesture without replaying input", async (t) => {
  for (const mode of ["old_gestures", "uncertain_down"]) {
    const {client, calls} = setup(t, mode);
    const session = client.session(":0");
    try {
      await assert.rejects(session.withMouseButton("right", () => assert.fail("unexpected callback")),
        mode === "old_gestures" ? /unknown operation/ : /down outcome unknown/);
      await session.pressKeys("Tab");
      const requests = calls().map(call => call.request);
      assert.deepEqual(requests.map(r => r.operation), ["button_down", "button_up", "press_keys"]);
      assert.equal(requests[0].gesture_id, requests[1].gesture_id);
    } finally { await session.close(); }
  }
});

test("a disconnected press cannot reopen the transport to release or replay input", async (t) => {
  const {client, calls, lifecycle} = setup(t, "exit");
  const session = client.session(":0");
  await assert.rejects(session.withMouseButton("left", () => assert.fail("unacknowledged press")), /window disappeared/);
  await assert.rejects(session.moveRelative(1, 1), /window disappeared/);
  await assert.rejects(session.close(), /window disappeared/);
  assert.deepEqual(calls().map(row => row.request.operation), ["button_down"]);
  assert.equal(lifecycle().filter(line => line.startsWith("start")).length, 1);
});

test("each acknowledged button operation requires a host action ID even without an explicit turn", async (t) => {
  const sequence = ["button_down", "button_move_relative", "button_up"];
  for (const [index, operation] of sequence.entries()) {
    const {client, calls} = setup(t, `missing_id_${operation}`);
    const session = client.session(":0");
    await assert.rejects(session.withMouseButton("left", async held => {
      const receipt = await held.moveRelative(1, -1);
      assert.match(receipt.action_id, /^[0-9a-f-]{36}$/);
    }), /action ID from the desktop daemon/);
    await assert.rejects(session.close(), /action ID from the desktop daemon/);
    assert.deepEqual(calls().map(row => row.request.operation), sequence.slice(0, index + 1));
  }
});

test("ending an enclosing turn while the press is pending revokes the callback and keeps its release bound", async (t) => {
  const {client, calls} = setup(t, "ok", {turns: true});
  const session = client.session(":0");
  let pending!: Promise<void>;
  try {
    await session.withTurn(turn => {
      pending = assert.rejects(turn.withMouseButton("right", () => assert.fail("turn already ended")),
        error => error instanceof CtreamTurnError && error.code === "stale_turn");
    });
    await pending;
    const requests = calls().map(row => row.request);
    assert.deepEqual(requests.map(r => r.operation), ["acquire_turn", "button_down", "release_turn", "button_up"]);
    assert.equal(requests[3].gesture_id, requests[1].gesture_id);
    assert.equal(requests[3].turn_id, requests[1].turn_id);
    await session.capabilities();
  } finally { await session.close(); }
});

test("callback exceptions release once, and an unconfirmed release closes its connection", async (t) => {
  for (const [mode, asyncFailure] of [["ok", false], ["uncertain_up", true]] as const) {
    const {client, calls, lifecycle} = setup(t, mode);
    const session = client.session(":0");
    const failure = new Error("callback failed");
    try {
      await assert.rejects(session.withMouseButton("left", () => {
        if (asyncFailure) return Promise.reject(failure);
        throw failure;
      }), error => error === failure);
      assert.deepEqual(calls().map(call => call.request.operation), ["button_down", "button_up"]);
      if (mode === "uncertain_up") {
        assert.equal(lifecycle().length, 2);
        await assert.rejects(session.capabilities(), /closed/);
      } else {
        await session.capabilities();
      }
    } finally { await session.close(); }
  }
  const session = setup(t, "uncertain_up").client.session(":0");
  await assert.rejects(session.withMouseButton("right", () => 1), /release outcome unknown/);
  await session.close();
});

test("a stale release after host takeover preserves the session and never moves the resumed pointer", async (t) => {
  const {client, calls} = setup(t, "revoked_button");
  const session = client.session(":0");
  let old!: CtreamMouseButton;
  try {
    await assert.rejects(session.withMouseButton("left", held => {
      old = held;
      return held.moveRelative(1, 2);
    }), e => e instanceof CtreamTurnError && e.code === "input_stopped");
    await session.withMouseButton("left", async held => {
      await assert.rejects(old.moveRelative(9, 9), /scope has ended/);
      await held.moveRelative(3, 4);
    });
    const requests = calls().map(call => call.request);
    assert.deepEqual(requests.map(r => r.operation), ["button_down", "button_move_relative", "button_up",
      "button_down", "button_move_relative", "button_up"]);
    assert.notEqual(requests[2].gesture_id, requests[3].gesture_id);
    assert.deepEqual(requests.map(r => r.gesture_id), [0, 0, 0, 3, 3, 3].map(index => requests[index].gesture_id));
  } finally { await session.close(); }
});

test("closing while a mouse button callback waits releases by EOF and a late callback cannot send input", async (t) => {
  const {client, calls, lifecycle} = setup(t);
  const session = client.session(":0");
  let start!: () => void;
  let finish!: () => void;
  const started = new Promise<void>(resolve => { start = resolve; });
  const pending = new Promise<void>(resolve => { finish = resolve; });
  const holding = session.withMouseButton("left", async held => {
    start();
    await pending;
    await held.moveRelative(1, 1);
  });
  await started;
  await session.close();
  assert.equal(lifecycle().length, 2);
  finish();
  await assert.rejects(holding, /closed/);
  assert.deepEqual(calls().map(call => call.request.operation), ["button_down"]);
});

test("closing sends EOF past a missing button-release acknowledgement and cancels queued work", async (t) => {
  const {client, calls, lifecycle} = setup(t, "withhold_up", {timeout_ms: 10_000});
  const session = client.session(":0");
  let pressed!: () => void;
  const started = new Promise<void>(resolve => { pressed = resolve; });
  const holding = assert.rejects(session.withMouseButton("right", pressed), /session is closed/);
  try {
    await started;
    const deadline = Date.now() + 2_000;
    while (calls().length < 2 && Date.now() < deadline) await new Promise(resolve => setTimeout(resolve, 10));
    assert.equal(calls()[1]?.request.operation, "button_up");
    const queued = assert.rejects(session.capabilities(), /session is closed/);
    await Promise.all([session.close(), holding, queued]);
    assert.equal(lifecycle().length, 2);
    assert.deepEqual(calls().map(row => row.request.operation), ["button_down", "button_up"]);
  } finally { await session.close(); }
});

test("control turns require explicit opt-in and validate TTL before contacting a host", async (t) => {
  const classic = setup(t);
  await assert.rejects(classic.client.session(":3").withTurn(() => {}), /turns: true/);
  assert.deepEqual(classic.lifecycle(), []);
  const {client, lifecycle} = setup(t, "ok", {turns: true});
  const session = client.session(":3");
  for (const ttl_ms of [0, -1, 1.5, 30_001, NaN, Infinity]) {
    await assert.rejects(session.withTurn(() => {}, {ttl_ms}), RangeError);
  }
  assert.deepEqual(lifecycle(), []);
  await session.close();
});

test("closing during acquisition never starts a callback with a disconnected grant", async (t) => {
  const {client, lifecycle} = setup(t, "ok", {turns: true});
  const session = client.session(":3");
  const run = session.withTurn(() => assert.fail("unexpected callback after close"));
  const closed = session.close();
  await assert.rejects(run, /closed while acquiring/);
  await closed;
  assert.equal(lifecycle().length, 2);
});

test("lists displays and windows and preserves launcher arguments", async (t) => {
  const {client, calls} = setup(t, "ok", {
    host: "test-host", agent: "/some path/agent", ssh_program: "ssh launcher", ssh_args: ["-o", "argument ; with spaces"],
  });
  const displays = await client.displays();
  assert.deepEqual(displays.map(({target}) => target), [":3", "wayland-2", null, "windows-1", "macos"]);
  assert.equal(displays[2].selectable, false);
  const windows_display = displays[3].display;
  assert.ok(typeof windows_display === "object" && "windows" in windows_display);
  assert.deepEqual(windows_display.windows.bounds, [-1280, 0, 0, 720]);
  assert.ok(displays[0].target);
  assert.equal((await client.windows(displays[0].target))[0].id, "x11-1a");
  const prefix = ["--host", "test-host", "--agent", "/some path/agent", "--ssh-program", "ssh launcher",
    "--ssh-arg", "-o", "--ssh-arg", "argument ; with spaces"];
  assert.deepEqual(calls(), [
    {args: [...prefix, "list", "--json"], request: null},
    {args: [...prefix, "windows", ":3", "--json"], request: null},
  ]);
});

test("two independent clients keep their own named identities on the same target", async (t) => {
  const {calls, lifecycle, log} = setup(t);
  const options: CtreamOptions = {
    executable: [process.execPath, fixture, log, "ok"],
    agent: "display-agent", agent_id: "probe.A-1",
  };
  const first = new Ctream(options);
  options.agent_id = "probe_B";
  const second = new Ctream(options);
  options.agent_id = "changed.after.construction";
  assert.equal(first.agent_id, "probe.A-1");
  assert.equal(second.agent_id, "probe_B");
  const a = first.session(":3", "x11-1a");
  const b = await second.resolveWindow(":3", {title: "Document"});
  try {
    await Promise.all([a.screenshot(), b.capabilities()]);
    await Promise.all([a.click({x: 0, y: 0}), b.pressKeys("Tab")]);
  } finally {
    await Promise.all([a.close(), b.close()]);
  }
  const recorded = calls();
  assert.deepEqual(recorded[0].args, ["--agent", "display-agent", "windows", ":3", "--json"]);
  assert.equal(recorded.length, 5);
  for (const {args, request} of recorded.slice(1)) {
    const id = ["screenshot", "click"].includes(request.operation) ? "probe.A-1" : "probe_B";
    assert.deepEqual(args, ["--agent", "display-agent", "session", ":3", "--protocol", "1.0.3", "--agent-id", id, "--window", "x11-1a"]);
  }
  assert.equal(new Set(lifecycle().filter((event) => event.startsWith("start"))).size, 2);
});

test("agent identity is validated at construction", () => {
  for (const agent_id of [
    "", " leading", "trailing\n", "-cli", "_a", "a/b", "a b", "é", "a".repeat(65),
    "Otter#7c2a", "otter#7C2A", "o2#7c2a", "otter#123", "otter#12345", "otter#123g",
    "#1234", "otter#1234\n", "a".repeat(60) + "#1234",
  ]) {
    assert.throws(() => new Ctream({agent_id}), /agent_id/);
  }
  assert.throws(() => Reflect.construct(Ctream, [{agent_id: null}]), /agent_id/);
  for (const agent_id of ["7", "a".repeat(64), "unknownword#bad0", "a".repeat(59) + "#0000"]) {
    assert.equal(new Ctream({agent_id}).agent_id, agent_id);
  }
});

test("generated identity is readable and remains stable across sessions and retries", async (t) => {
  const words: string[] = JSON.parse(readFileSync(new URL("../dist/agent-words.json", import.meta.url), "utf8"));
  for (const [agent_id, protocol] of [[undefined, "1.0.4"], ["otter#7c2a", "1.0.4"], ["tester", "1.0.3"]] as const) {
    const {client, calls} = setup(t, "identity_unsupported", {agent_id});
    const id = client.agent_id;
    if (agent_id === undefined) {
      assert.match(id, /^[a-z]+#[a-f0-9]{4}$/);
      assert.ok(words.includes(id.split("#")[0]));
    } else {
      assert.equal(id, agent_id);
    }
    assert.equal(Reflect.set(client, "agent_id", "replacement"), false);
    for (let attempt = 0; attempt < 2; attempt++) {
      const session = client.session(":3");
      await assert.rejects(session.pressKeys("Tab"), /named sessions are unsupported/);
      await assert.rejects(session.screenshot(), /named sessions are unsupported/);
      await assert.rejects(session.close(), /named sessions are unsupported/);
    }
    const expected = {args: ["session", ":3", "--protocol", protocol, "--agent-id", id], request: null};
    assert.deepEqual(calls(), [expected, expected]);
  }
});

test("uses only the selected window's image dimensions and preserves explicit sizes", async (t) => {
  const {client, calls} = setup(t);
  const session = client.session(":3", "x11-1a");
  const point = {x: 0, y: 0};
  assert.deepEqual(await session.capabilities(), {capture: true, input: true, semantics: false});
  const frame = await session.screenshot();
  assert.equal(frame.mime_type, "image/png");
  assert.equal(Buffer.from(frame.data, "base64").subarray(1, 4).toString(), "PNG");
  await session.move(point);
  const match = {...point, text: "Continue"};
  await session.click(match);
  await session.drag(point, {x: 2, y: 3}, {button: "right", size: [9, 8]});
  await session.scroll(point, "down");
  const other = client.session(":3", "x11-2b");
  await assert.rejects(other.click(point), /screenshot/);
  await other.click(point, {size: [4, 5]});

  await Promise.all([session.close(), other.close()]);
  const recorded = calls();
  const args = ["session", ":3", "--protocol", "1.0.4", "--agent-id", client.agent_id, "--window"];
  assert.deepEqual(recorded.slice(0, -1).map((entry) => entry.args),
    Array(6).fill([...args, "x11-1a"]));
  assert.deepEqual(recorded.at(-1).args, [...args, "x11-2b"]);
  assert.deepEqual(recorded.map((entry) => entry.request), [
    {operation: "capabilities"}, {operation: "screenshot"},
    {operation: "move", point, size: [1, 1]},
    {operation: "click", point, button: "left", size: [1, 1]},
    {operation: "drag", from: point, to: {x: 2, y: 3}, button: "right", size: [9, 8]},
    {operation: "scroll", point, direction: "down", steps: 1, size: [1, 1]},
    {operation: "click", point, button: "left", size: [4, 5]},
  ]);
});

test("sends keyboard and semantic actions in JSON and returns structured controls", async (t) => {
  const {client, calls} = setup(t);
  const session = client.session("wayland-2", "window_1");
  const [element] = await session.elements();
  assert.equal(element.bounds?.x, 0.1);
  await session.invoke(element.path, 0, element.actions[0]);
  const text = 'a line\nquoted "text"';
  await session.setText(element.path, text);
  await session.pressKeys(["Control_L", "a"]);
  await session.typeText(text);
  await session.close();
  const recorded = calls();
  assert.deepEqual(recorded.map((entry) => entry.request), [
    {operation: "elements"}, {operation: "invoke", path: "0/1", index: 0, name: "press"},
    {operation: "set_text", path: "0/1", text},
    {operation: "press_keys", keys: ["Control_L", "a"]}, {operation: "type_text", text},
  ]);
});

test("key holds and relative motion share the session input queue and turn receipts", async (t) => {
  for (const turns of [false, true]) {
    const {client, calls, lifecycle} = setup(t, "ok", {turns});
    const session = client.session(":3", "x11-1a");
    try {
      const act = (input: CtreamTurn) => Promise.all([
        input.holdKeys("ctrl++", 30_000),
        input.moveRelative(-2_147_483_648, 2_147_483_647),
      ]);
      const receipts = turns ? await session.withTurn(act) : await act(session);
      const scope = turns ? {turn_id: "turn-1"} : {};
      assert.deepEqual(calls().map(({request}) => request), [
        ...(turns ? [{operation: "acquire_turn"}] : []),
        {operation: "hold_keys", protocol: "1.0.9", keys: ["Control_L", "Shift_L", "equal"], duration_ms: 30_000, ...scope},
        {operation: "move_relative", protocol: "1.0.9", dx: -2_147_483_648, dy: 2_147_483_647, ...scope},
        ...(turns ? [{operation: "release_turn", ...scope}] : []),
      ]);
      if (turns) {
        for (const receipt of receipts) assert.match(receipt?.action_id ?? "", /^[0-9a-f-]{36}$/);
        assert.notEqual(receipts[0]?.action_id, receipts[1]?.action_id);
      } else {
        assert.deepEqual(receipts, [undefined, undefined]);
      }
      assert.equal(lifecycle().length, 1);
    } finally { await session.close(); }
  }
});

test("key hold durations and relative motion bounds are validated before opening a session", async (t) => {
  const {client, lifecycle} = setup(t);
  const session = client.session(":3");
  for (const duration of [0, -1, 30_001, 1.5, NaN, Infinity]) {
    await assert.rejects(session.holdKeys("Tab", duration), RangeError);
  }
  await assert.rejects(session.holdKeys([], 1), /nonempty/);
  for (const delta of [-2_147_483_649, 2_147_483_648, 0.5, NaN, Infinity]) {
    await assert.rejects(session.moveRelative(delta, 0), RangeError);
    await assert.rejects(session.moveRelative(0, delta), RangeError);
  }
  await session.close();
  assert.deepEqual(lifecycle(), []);
});

test("a host rejection leaves the session usable and sends no fallback key or pointer events", async (t) => {
  const {client, calls} = setup(t, "classic_input");
  const session = client.session(":3");
  try {
    await assert.rejects(session.holdKeys(["Tab"], 1), /unsupported input/);
    await assert.rejects(session.moveRelative(0, -1), /unsupported input/);
    assert.ok((await session.capabilities()).input);
    assert.deepEqual(calls().map(({request}) => request.operation), ["hold_keys", "move_relative", "capabilities"]);
  } finally { await session.close(); }
});

test("a host input stop rejects actions and turn acquisition while keeping observation available", async (t) => {
  const {client, calls} = setup(t, "input_stopped", {turns: true});
  const session = client.session(":3");
  try {
    const stopped = (receipt: boolean) => (error: unknown) =>
      error instanceof CtreamTurnError && error.code === "input_stopped" && error.owner_id === undefined &&
      (receipt ? /^[0-9a-f-]{36}$/.test(error.action_id ?? "") : error.action_id === undefined);
    await assert.rejects(session.holdKeys("w", 100), stopped(true));
    await assert.rejects(session.moveRelative(1, 1), stopped(true));
    await assert.rejects(session.withTurn(() => assert.fail("host granted a stopped turn")), stopped(false));
    assert.ok(await session.screenshot());
    assert.deepEqual(calls().map(({request}) => request.operation), ["hold_keys", "move_relative", "acquire_turn", "screenshot"]);
  } finally { await session.close(); }
});

test("resolves an exact window and translates shortcuts while keeping native keys", async (t) => {
  const {client, calls} = setup(t);
  await assert.rejects(client.resolveWindow(":3", {}), /nonempty/);
  await assert.rejects(client.resolveWindow(":3", {title: "Doc"}), /no window/);
  await assert.rejects(client.resolveWindow(":3", {app_id: "editor"}), /multiple windows/);
  const session = await client.resolveWindow(":3", {app_id: "editor", title: "New Document"});
  await session.pressKeys("cmd+a");
  await session.pressKeys(["Control_R", "enter"]);
  await session.pressKeys("cmd++");
  await session.pressKeys(["Shift_R", "plus"]);
  await assert.rejects(session.pressKeys("cmd+"), /nonempty/);
  await session.close();
  const chords = [["Super_L", "a"], ["Control_R", "Return"], ["Super_L", "Shift_L", "equal"], ["Shift_R", "equal"]];
  assert.deepEqual(calls().slice(-4), chords.map((keys) => ({
    args: ["session", ":3", "--protocol", "1.0.4", "--agent-id", client.agent_id, "--window", "x11-2b"],
    request: {operation: "press_keys", keys},
  })));
});

test("reports CLI failure, malformed output and excessive request size", async (t) => {
  const recoverable = setup(t, "failure").client.session(":0");
  await assert.rejects(recoverable.invoke("0", 0, "click"), /element is stale/);
  assert.equal((await recoverable.capabilities()).input, true);
  await recoverable.close();
  await assert.rejects(setup(t, "invalid_json").client.displays(), /invalid JSON/);
  const session = setup(t, "bad_shape").client.session(":0");
  await assert.rejects(session.typeText("水".repeat(22_000)), /64 KiB/);
  await assert.rejects(session.typeText("hello"), /expected null/);
  await assert.rejects(session.screenshot(), /expected null/);
  await assert.rejects(session.close(), /expected null/);
  await assert.rejects(new Ctream({executable: join(tmpdir(), "missing-ctream-executable")}).displays(), /ENOENT/);
});

test("accepts screenshots exceeding the default subprocess buffer", async (t) => {
  const session = setup(t, "large").client.session(":0");
  assert.ok((await session.screenshot()).data.length > 1024 * 1024);
  assert.ok((await session.screenshot({source: "original"})).data.length > 2 * 1024 * 1024);
  await session[Symbol.asyncDispose]();
});

test("original and streamed captures share a session and set the next input's dimensions", async (t) => {
  const {client, calls, lifecycle} = setup(t, "ok", {turns: true});
  const session = client.session(":3", "x11-1a");
  try {
    await session.withTurn(async turn => {
      const [native] = await Promise.all([turn.screenshot({source: "original"}), turn.click({x: 1, y: 0})]);
      assert.equal(native.width, 2);
      await turn.screenshot({source: "stream"});
      await turn.move({x: 0, y: 0});
    });
    assert.deepEqual(calls().map(call => call.request).slice(1, -1), [
      {operation: "original_screenshot", protocol: "1.0.8"},
      {operation: "click", point: {x: 1, y: 0}, size: [2, 1], button: "left", turn_id: "turn-1"},
      {operation: "screenshot"},
      {operation: "move", point: {x: 0, y: 0}, size: [1, 1], turn_id: "turn-1"},
    ]);
    assert.equal(lifecycle().length, 1);
  } finally { await session.close(); }
});

test("a failed original capture preserves the last screenshot size and the connection", async (t) => {
  const {client, calls} = setup(t, "stream_only");
  const session = client.session(":0");
  try {
    await session.screenshot();
    await assert.rejects(session.screenshot({source: "original"}), /unsupported screenshot/);
    await assert.rejects(Reflect.apply(session.screenshot, session, [{source: "bad"}]), TypeError);
    await session.click({x: 0, y: 0});
    assert.deepEqual(calls().map(call => call.request), [
      {operation: "screenshot"}, {operation: "original_screenshot", protocol: "1.0.8"},
      {operation: "click", point: {x: 0, y: 0}, button: "left", size: [1, 1]},
    ]);
  } finally { await session.close(); }
});

test("opens lazily, orders concurrent requests, and drains admitted work on close", async (t) => {
  const {client, calls, lifecycle} = setup(t);
  const unused = client.session(":0");
  await unused.close();
  await assert.rejects(unused.capabilities(), /closed/);
  assert.deepEqual(lifecycle(), []);

  const session = client.session(":0");
  const shot = session.screenshot();
  const click = session.click({x: 0, y: 0});
  const close = session.close();
  assert.equal(close, session.close());
  await assert.rejects(session.typeText("late"), /closed/);
  await Promise.all([shot, click, close]);
  assert.deepEqual(calls().map(({request}) => request.operation), ["screenshot", "click"]);
  const [start] = lifecycle();
  assert.match(start, /^start \d+$/);
  assert.deepEqual(lifecycle(), [start, start.replace("start", "eof")]);
});

test("close propagates CLI cleanup errors at EOF", async (t) => {
  const session = setup(t, "cleanup_error").client.session(":0");
  await session.capabilities();
  await assert.rejects(session.close(), /remote input cleanup failed/);
  await assert.rejects(session.close(), /remote input cleanup failed/);
});

test("closing preserves an admitted request's configured deadline", async (t) => {
  const entry = new URL("../dist/session-transport.js", import.meta.url);
  const {SessionTransport} = await import(entry.href) as typeof import("../src/session-transport.js");
  const {log} = setup(t);
  const transport = new SessionTransport(
    () => spawn(process.execPath, [fixture, log, "slow", "session", ":0"]),
    2000, 75,
  );
  const request = transport.request({operation: "capabilities"}, (reply) => reply);
  const close = transport.close();
  assert.deepEqual(await request, {capture: true, input: true, semantics: false});
  await close;
});

test("a peer exiting after one reply cannot respawn for an already queued request", async (t) => {
  const {client, calls, lifecycle} = setup(t, "exit_after_reply");
  const session = client.session(":0");
  const results = await Promise.allSettled([session.capabilities(), session.typeText("queued")]);
  assert.equal(results[0].status, "fulfilled");
  assert.equal(results[1].status, "rejected");
  await assert.rejects(session.close());
  assert.deepEqual(calls().map(({request}) => request.operation), ["capabilities"]);
  assert.equal(lifecycle().filter((event) => event.startsWith("start")).length, 1);
});

test("reads split UTF-8 and rejects oversized or malformed session records", async (t) => {
  const session = setup(t, "chunked").client.session(":0");
  assert.equal((await session.elements())[0].name, "保存");
  await session.close();
  for (const [mode, error] of [["overflow", /byte limit/], ["invalid_json", /invalid ctream session reply/]] as const) {
    const bad = setup(t, mode).client.session(":0");
    await assert.rejects(bad.capabilities(), error);
    await assert.rejects(bad.close(), error);
  }
});

test("a dead or stalled session rejects queued actions without replay", async (t) => {
  for (const mode of ["exit", "hang"]) {
    const {client, calls, lifecycle} = setup(t, mode, {timeout_ms: mode === "hang" ? 800 : 0});
    const session = client.session(":0");
    const hold = () => session.holdKeys("Tab", 10);
    const move = () => session.moveRelative(-4, 3);
    const results = await Promise.allSettled(mode === "exit" ? [hold(), move()] : [move(), hold()]);
    const diagnostic = mode === "hang" ? /timed out/ : /window disappeared/;
    for (const result of results) {
      assert.equal(result.status, "rejected");
      assert.match(result.reason.message, diagnostic);
    }
    await assert.rejects(session.typeText("three"), diagnostic);
    await assert.rejects(session.close(), diagnostic);
    assert.deepEqual(calls().map(({request}) => request.operation), [mode === "exit" ? "hold_keys" : "move_relative"]);
    assert.equal(lifecycle().filter((event) => event.startsWith("start")).length, 1);
  }
});

test("an idle session permits natural caller exit without an explicit close", async (t) => {
  const {log, lifecycle} = setup(t);
  const entry = new URL("../dist/index.js", import.meta.url).href;
  const program = `
    import {Ctream} from ${JSON.stringify(entry)};
    const client = new Ctream({executable: [process.execPath, ...process.argv.slice(1), "ok"]});
    const session = client.session(":0");
    await session.capabilities();
    await session.screenshot();
    console.log("finished");
  `;
  const {stdout} = await promisify(execFile)(process.execPath, ["--input-type=module", "-e", program, "--", fixture, log], {timeout: 5000});
  assert.match(stdout, /finished/);
  const deadline = Date.now() + 2000;
  while (lifecycle().length < 2 && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
  assert.match(lifecycle()[1], /^eof \d+$/);
});
