// The Linux integration paints this managed window and holds a lossy viewer open.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { Ctream, type Screenshot } from "../src/index.ts";

const [agent, target, windowId, ...geometry] = process.argv.slice(2);
const [screenWidth, screenHeight, left, top, width, height] = geometry.map(Number);
const client = new Ctream({
  agent, executable: join(dirname(agent), "ctream"), timeout_ms: 15_000,
  host: "fixture-display", ssh_program: "sh", ssh_args: ["-c", process.env.CTREAM_TEST_SSH!, "fixture-ssh"],
});
const display = client.session(target);
const window = client.session(target, windowId);

function verify(image: Screenshot, size: number[], x: number, y: number, inverted: boolean) {
  assert.equal(image.mime_type, "image/png");
  assert.deepEqual([image.width, image.height], size);
  const png = Buffer.from(image.data, "base64");
  assert.deepEqual([png.readUInt32BE(16), png.readUInt32BE(20)], size);
  const rgb = execFileSync("ffmpeg", [
    "-hide_banner", "-loglevel", "error", "-i", "pipe:0", "-frames:v", "1",
    "-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1",
  ], {input: png, maxBuffer: image.width * image.height * 3 + 1024});
  assert.equal(rgb.length, image.width * image.height * 3);
  const colors = inverted ? [0, 0, 255, 255, 0, 0] : [255, 0, 0, 0, 0, 255];
  const expected = Buffer.alloc(width * 3).fill(Buffer.from(colors));
  for (let row = 0; row < height; row++) {
    const offset = ((y + row) * image.width + x) * 3;
    assert.deepEqual(rgb.subarray(offset, offset + expected.length), expected, `wrong RGB on fixture row ${row}`);
  }
}

try {
  const stream = await display.screenshot();
  assert.deepEqual([stream.width, stream.height], [960, 540]);
  assert.notDeepEqual([screenWidth, screenHeight], [stream.width, stream.height]);
  for (const inverted of [false, true]) {
    if (inverted) {
      const input = createInterface({input: process.stdin});
      try {
        const painted = input[Symbol.asyncIterator]().next();
        console.log("repaint");
        assert.equal((await painted).value, "painted");
      } finally {
        input.close();
      }
    }
    verify(await display.screenshot({source: "original"}), [screenWidth, screenHeight], left, top, inverted);
    verify(await window.screenshot({source: "original"}), [width, height], 0, 0, inverted);
  }
  const streamedAgain = await display.screenshot({source: "stream"});
  assert.deepEqual([streamedAgain.width, streamedAgain.height], [stream.width, stream.height]);
} finally {
  await Promise.all([display.close(), window.close()]);
}
