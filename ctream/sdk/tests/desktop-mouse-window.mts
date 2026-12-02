import assert from "node:assert/strict";
import { dirname, join } from "node:path";
import { Ctream } from "../src/index.ts";

const [agent, target, windowId] = process.argv.slice(2);
const session = new Ctream({
  agent, executable: join(dirname(agent), "ctream"), agent_id: "mouse-window",
  host: "fixture-display", ssh_program: "sh", ssh_args: ["-c", process.env.CTREAM_TEST_SSH!, "fixture-ssh"],
}).session(target, windowId);

try {
  await session.withMouseButton("left", async mouse => {
    assert.ok((await mouse.moveRelative(17, -9))?.action_id);
  });
} finally {
  await session.close();
}
