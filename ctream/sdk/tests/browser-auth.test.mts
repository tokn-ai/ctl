import assert from "node:assert/strict";
import {createHmac} from "node:crypto";
import {readFileSync} from "node:fs";
import test from "node:test";
import {preSharedToken, type BrowserOffer} from "@tokn-ai/ctream-sdk/browser";

const entry = new URL("../dist/browser-auth.js", import.meta.url);
const {createBrowserOffer, verifyBrowserAnswer}: typeof import("../src/browser-auth.js") = await import(entry.href);

const fixture = JSON.parse(readFileSync(new URL("../../browser/tests/signaling-vector.json", import.meta.url), "utf8"));
const fixed: BrowserOffer = fixture.offer;
const auth = preSharedToken(fixture.token_hex);

test("browser accepts the Rust answer vector and rejects a substituted fingerprint or offer", async () => {
  const now = Date.now;
  try {
    Date.now = () => fixed.expires_at_ms - 1;
    assert.equal(await verifyBrowserAnswer(auth, fixed, fixture.answer), fixture.answer.sdp);
    await assert.rejects(verifyBrowserAnswer(auth, fixed, {...fixture.answer, sdp: fixture.answer.sdp.replace("22", "33")}));
    await assert.rejects(verifyBrowserAnswer(auth, {...fixed, proof: "ff".repeat(32)}, fixture.answer));
    Date.now = () => fixed.expires_at_ms;
    await assert.rejects(verifyBrowserAnswer(auth, fixed, fixture.answer));
  } finally {
    Date.now = now;
  }
});

test("browser signs the interoperable offer transcript including UTF-8 byte lengths", async () => {
  const offer = await createBrowserOffer(auth, fixed);
  const mac = createHmac("sha256", Buffer.from(fixture.token_hex, "hex"));
  for (const value of ["ctream_browser", offer.protocol, offer.type, offer.session_id, String(offer.expires_at_ms),
    offer.target, offer.window_id ?? "", offer.agent_id, offer.access, offer.sdp]) {
    const data = Buffer.from(value);
    const size = Buffer.alloc(4);
    size.writeUInt32BE(data.byteLength);
    mac.update(size).update(data);
  }
  assert.equal(offer.proof, mac.digest("hex"));
});
