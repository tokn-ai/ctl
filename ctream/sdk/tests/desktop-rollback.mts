// Invoked by the real X11 integration in ctream/agent/tests/linux_session/rollback.rs.
import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { promisify } from "node:util";
import { Ctream, type CtreamTurn, type LiveEvent } from "../src/index.ts";

const [agent, target, windowId, xid, candidate] = process.argv.slice(2);
const runtime = process.env.CTREAM_TEST_DAEMON_RUNTIME!;
const run = promisify(execFile);
const options = {executable: join(dirname(agent), "ctream"), agent, turns: true, timeout_ms: 20_000};
const session = new Ctream({...options, agent_id: "sdk-writer"}).session(target, windowId);
const watch = new Ctream({...options, agent_id: "sdk-watcher"}).watch(target, windowId);
const events: LiveEvent[] = [];

async function nextEvent() {
  const item = await watch.next();
  assert.equal(item.done, false, "existing SDK watch closed");
  return item.value!;
}

async function waitFor(check: () => Promise<boolean>, message: string) {
  const deadline = Date.now() + 8_000;
  while (!await check()) {
    assert.ok(Date.now() < deadline, message);
    await sleep(20);
  }
}

try {
  assert.equal((await session.screenshot()).width, 220);
  const roster = await nextEvent();
  assert.ok(roster.type === "snapshot");
  const writer = roster.participants.find(p => p.agent_id === "sdk-writer");
  assert.ok(writer);
  const participantId = writer.participant_id;
  const free = {type: "turn", holder: null, expires_at_ms: null};
  assert.deepEqual(await nextEvent(), free);
  const ids: string[] = [];
  async function click(turn: CtreamTurn) {
    const [event, receipt] = await Promise.all([nextEvent(), turn.click({x: 30, y: 20})]);
    assert.ok(event.type === "action" && event.action.operation === "click" && receipt);
    assert.equal(event.participant_id, participantId);
    assert.equal(event.action_id, receipt.action_id);
    ids.push(receipt.action_id);
    events.push(event);
  }

  await session.withTurn(async turn => {
    const held = await nextEvent();
    assert.ok(held.type === "turn");
    assert.deepEqual(held.holder, writer);
    events.push(held);
    await click(turn);

    // The daemon checks this same cross-process gesture fence between bind and
    // activation. An echoed byte proves that flock acquired it before upgrade.
    const fence = spawn("flock", ["--shared", join(runtime, "gestures.lock"), "cat"], {stdio: "pipe"});
    fence.stdin.write("held\n");
    let ticket: string;
    try {
      await once(fence.stdout, "data");
      const upgrade = run(agent, ["daemon", "upgrade", candidate], {timeout: 20_000})
        .then(() => 0, (error: Error & {code: number}) => error.code);
      await waitFor(async () => {
        const state = JSON.parse(await readFile(join(runtime, "selected.json"), "utf8"));
        if (state.executable !== candidate || state.previous_executable !== agent) return false;
        ticket = state.ticket;
        return true;
      }, "candidate never reached the committed pre-activation boundary");

      const queued = click(turn);
      assert.equal(await Promise.race([queued.then(() => true), sleep(50, false)]), false,
        "the fenced candidate accepted a click before activation");
      fence.stdin.end();
      const [code] = await Promise.all([upgrade, queued]);
      assert.equal(code, 1, "CLI should report candidate startup failure to the operator");
    } finally {
      fence.stdin.end();
    }
    const fallback = JSON.parse(await readFile(join(runtime, "selected.json"), "utf8"));
    assert.equal(fallback.ticket, ticket!);
    assert.equal(fallback.executable, agent);
    assert.equal(fallback.retried, true);
    assert.equal(fallback.rolled_back, true);
    const status = JSON.parse((await run(agent, ["daemon", "status"])).stdout);
    assert.equal(status.state, "running");
    assert.equal(status.selected_executable, agent);
    assert.deepEqual(status.turn_holders, {[writer.participant_id]: held.expires_at_ms});

    await run("xdotool", ["windowsize", xid, "230", "100"]);
    await waitFor(async () => {
      const frame = await turn.screenshot();
      return frame.width === 230 && Buffer.from(frame.data, "base64").readUInt32BE(16) === 230;
    }, "original SDK capture did not deliver a fresh PNG after rollback");
  }, {ttl_ms: 30_000});
  const released = await nextEvent();
  assert.deepEqual(released, free);
  events.push(released);
  const rows = JSON.parse((await run(agent, ["activity", "--details"])).stdout);
  assert.deepEqual(rows.map((r: {action_id: string}) => r.action_id).reverse(), ids);
  assert.equal(new Set(ids).size, 2);
  assert.ok(typeof rows[0].turn_ref === "string" && rows[0].turn_ref === rows[1].turn_ref);
  for (const row of rows) {
    assert.equal(row.status, "succeeded");
    assert.equal(row.session_id, writer.participant_id);
  }
  process.stdout.write(JSON.stringify(events));
} finally {
  await Promise.allSettled([watch.close(), session.close()]);
}
