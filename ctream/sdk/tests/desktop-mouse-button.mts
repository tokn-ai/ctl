// The Rust fixture samples the actual X11 pointer and button mask at each phase.
import assert from "node:assert/strict";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { Ctream, CtreamActionError, CtreamTurnError } from "../src/index.ts";

const [agent, target, width, height] = process.argv.slice(2);
const options = {
  agent, executable: join(dirname(agent), "ctream"), host: "fixture-display",
  ssh_program: "sh", ssh_args: ["-c", process.env.CTREAM_TEST_SSH!, "fixture-ssh"],
};
const owner = new Ctream({...options, agent_id: "mouse-owner"}).session(target);
const turnOwner = new Ctream({...options, turns: true, agent_id: "mouse-turn-owner"}).session(target);
const peer = new Ctream({...options, turns: true, agent_id: "mouse-peer"}).session(target);
const instructions = createInterface({input: process.stdin});
const replies = instructions[Symbol.asyncIterator]();

async function phase(name: string) {
  console.log(name);
  assert.equal((await replies.next()).value, "continue");
}

function allowRevokedCleanup(error: unknown) {
  if (!(error instanceof CtreamActionError)) throw error;
}

try {
  await Promise.all([owner.capabilities(), turnOwner.capabilities(), peer.capabilities()]);
  const value = await owner.withMouseButton("left", async mouse => {
    await phase("down");
    assert.ok((await mouse.moveRelative(19, -11))?.action_id);
    await phase("first move");
    const shot = await mouse.screenshot({source: "original"});
    assert.deepEqual([shot.width, shot.height], [Number(width), Number(height)]);
    assert.equal(Buffer.from(shot.data, "base64").subarray(1, 4).toString(), "PNG");
    await phase("screenshot");

    const busy = (error: unknown) => error instanceof CtreamTurnError && error.code === "busy";
    await assert.rejects(peer.moveRelative(40, 50), busy);
    await assert.rejects(peer.withMouseButton("right", () => assert.fail("rival acquired the button")), busy);
    await phase("contended move");
    assert.ok((await mouse.moveRelative(-6, 15))?.action_id);
    await phase("second move");
    return 42;
  });
  assert.equal(value, 42);
  await phase("up");

  const failure = new Error("fixture callback failed");
  await turnOwner.withTurn(async turn => {
    await assert.rejects(turn.withMouseButton("right", async () => {
      await phase("throw");
      throw failure;
    }), error => error === failure);
    await phase("caught");
  });
  await turnOwner.withTurn(async turn => {
    await turn.withMouseButton("left", async mouse => {
      await phase("turn expiry");
      await assert.rejects(mouse.moveRelative(40, 50), CtreamActionError);
    });
  }, {ttl_ms: 2000}).catch(allowRevokedCleanup);
  await peer.moveRelative(2, 1);
  await phase("after expiry");

  await owner.withMouseButton("middle", async mouse => {
    await phase("stop");
    await assert.rejects(mouse.moveRelative(40, 50), CtreamActionError);
  }).catch(allowRevokedCleanup);
  await phase("resume");
  await peer.moveRelative(-3, 2);
  await phase("after resume");

  let closeCompleted = false;
  await assert.rejects(turnOwner.withMouseButton("left", async () => {
    await phase("close session");
    await turnOwner.close();
    closeCompleted = true;
  }));
  assert.ok(closeCompleted, "close() resolves inside an active mouse scope");
  await phase("closed");
  await peer.close();

  await owner.withMouseButton("right", async () => {
    await phase("disconnect");
    // Simulate an application exiting without running its callback's finally.
    process.exit(0);
  });
  assert.fail("SDK process was expected to exit inside the mouse scope");
} finally {
  instructions.close();
  await Promise.allSettled([owner.close(), turnOwner.close(), peer.close()]);
}
