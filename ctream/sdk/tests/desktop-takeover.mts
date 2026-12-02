// The X11 integration observes physical keys and runs stop/resume from a separate local process.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as sleep } from "node:timers/promises";
import { Ctream, CtreamActionError, CtreamTurnError, type ActionReceipt, type LiveAction } from "../src/index.ts";

const [agent, target] = process.argv.slice(2);
const options = {
  agent, executable: join(dirname(agent), "ctream"), host: "fixture-display", turns: true,
  ssh_program: "sh", ssh_args: ["-c", process.env.CTREAM_TEST_SSH!, "fixture-ssh"],
};
const writer = new Ctream({...options, agent_id: "test-writer"}).session(target);
const peer = new Ctream({...options, agent_id: "test-peer"}).session(target);
const watch = new Ctream({...options, agent_id: "test-viewer"}).watch(target, undefined, {protocol: "1.0.9"});
const host = createInterface({input: process.stdin});
const replies = host[Symbol.asyncIterator]();
const confirmed = new Map<string, {participant: string; operation: string}>();

async function observed(receipt: ActionReceipt | undefined, actor: string, expected: LiveAction) {
  assert.ok(receipt);
  for (;;) {
    const {done, value} = await watch.next();
    assert.ok(!done && value);
    if (value.type === "turn") continue;
    assert.ok(value.type === "action", "observer lost a connected participant");
    assert.equal(value.action_id, receipt.action_id);
    assert.equal(value.participant_id, actor);
    assert.deepEqual(value.action, expected);
    assert.ok(!confirmed.has(receipt.action_id));
    confirmed.set(receipt.action_id, {participant: actor, operation: expected.operation === "press_keys" ? "hold_keys" : expected.operation});
    return;
  }
}

// A black patch at the top left switches to white while host input is stopped.
async function patchBrightness() {
  const shot = await peer.screenshot();
  const rgb = execFileSync("ffmpeg", [
    "-hide_banner", "-loglevel", "error", "-i", "pipe:0", "-vf", "format=rgb24,crop=1:1:10:10",
    "-frames:v", "1", "-f", "rawvideo", "pipe:1",
  ], {input: Buffer.from(shot.data, "base64")});
  assert.equal(rgb.length, 3);
  return rgb[0];
}

try {
  await Promise.all([writer.capabilities(), peer.capabilities()]);
  const roster = (await watch.next()).value;
  assert.ok(roster?.type === "snapshot");
  const writerId = roster.participants.find(participant => participant.agent_id === "test-writer")?.participant_id;
  const peerId = roster.participants.find(participant => participant.agent_id === "test-peer")?.participant_id;
  assert.ok(writerId && peerId && writerId !== peerId);
  assert.deepEqual((await watch.next()).value, {type: "turn", holder: null, expires_at_ms: null});

  await observed(await writer.moveRelative(21, -13), writerId, {operation: "move_relative", dx: 21, dy: -13});
  const started = performance.now();
  await observed(await writer.holdKeys("Shift_L", 90), writerId, {operation: "press_keys"});
  assert.ok(performance.now() - started >= 85, "short hold completed before its requested duration");
  assert.ok(await patchBrightness() < 32);

  await assert.rejects(writer.withTurn(async turn => {
    const hold = turn.holdKeys(["Shift_L", "Control_L"], 25_000);
    console.log("holding");
    await hold;
  }, {ttl_ms: 30_000}), (error: unknown) => error instanceof CtreamActionError && !!error.action_id);
  assert.equal((await replies.next()).value, "stopped");
  const stopped = (error: unknown) => error instanceof CtreamTurnError && error.code === "input_stopped";
  await assert.rejects(peer.moveRelative(50, 50), stopped);
  await assert.rejects(peer.withTurn(() => assert.fail("host granted control while stopped")), stopped);
  const deadline = performance.now() + 4_000;
  while (await patchBrightness() < 224) {
    assert.ok(performance.now() < deadline, "existing SDK stream did not see the host repaint");
    await sleep(20);
  }
  console.log("resume");
  assert.equal((await replies.next()).value, "resumed");
  await peer.withTurn(async turn => {
    await observed(await turn.moveRelative(-5, 7), peerId, {operation: "move_relative", dx: -5, dy: 7});
  });
  await observed(await writer.holdKeys("Shift_L", 5), writerId, {operation: "press_keys"});
  const history: {action_id: string; session_id: string; operation: string; status: string; refusal_code?: string}[] =
    JSON.parse(execFileSync(agent, ["activity", "--details"], {encoding: "utf8"}));
  for (const [id, {participant, operation}] of confirmed) {
    const row = history.find(row => row.action_id === id);
    assert.ok(row);
    assert.deepEqual([row.session_id, row.operation, row.status], [participant, operation, "succeeded"]);
  }
  assert.ok(history.some(row => row.session_id === peerId && row.operation === "move_relative" &&
    row.status === "failed" && row.refusal_code === "input_stopped"));
} finally {
  host.close();
  await Promise.allSettled([writer.close(), peer.close(), watch.close()]);
}
