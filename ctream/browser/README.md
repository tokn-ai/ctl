# ctream in a browser

The display host runs `ctream-browser` alongside its local `ctream-agent`. A browser connects directly over WebRTC on the LAN or VPN. Each browser gets its own daemon participant and uses the same source-specific roster, turns, action receipts, and host emergency stop as native clients.

## Run the viewer

From the checkout, build the viewer and install the host binaries. The host needs a working ctream capture driver and `ffmpeg` with the `libx264` encoder on its path.

```sh
pnpm install --frozen-lockfile
bun build ctream/sdk/examples/browser-viewer.ts --target browser --format esm --outfile target/ctream-browser/viewer.js
cargo install --locked --path ctream/agent
cargo install --locked --path ctream/browser

# Keep the pairing token outside the checkout and give it to the viewer privately.
(set -C && umask 077 && openssl rand -hex 32 > "$TOKEN_FILE")

# Set LISTEN_ADDR to a reachable LAN or VPN interface and TCP port.
ctream-browser --listen "$LISTEN_ADDR" --token-file "$TOKEN_FILE" \
  --control ':0' --viewer-js target/ctream-browser/viewer.js
```

Set `TOKEN_FILE` to a new file path before running the commands. Open the host's HTTP address, enter `:0` and the token, then choose view or control. Enter an agent ID to label your actions, or leave it blank for an assigned ID. The viewer applies clicks and drags on pointer release. Scroll over the video, or focus it to send text and shortcuts. Participants' actions appear over the picture. **Save original PNG** captures the selected source at its native resolution.

Repeat `--view TARGET[/WINDOW_ID]` or `--control TARGET[/WINDOW_ID]` to configure exact shares. A window grant covers only that window. A display grant selects the whole display. Use an ID from the host's `ctream windows TARGET --json` output. Each token holder can request any share and permission enabled on that gateway. Use separate gateway instances/tokens for different groups of grants. The HTTP signaling listener defaults to loopback. To reach it from another machine, run `ssh -L 8787:127.0.0.1:8787 HOST` and open `http://127.0.0.1:8787` in the browser.

All sources and viewers on one gateway share one UDP media port. The OS assigns it at startup, and the gateway prints it alongside the HTTP address. Each signed answer advertises host ICE addresses with that port. The gateway advertises IPv4 by default. Use `--media-family ipv6` for an IPv6 LAN or VPN. The browser needs a direct route to one of the advertised addresses. With SSH forwarding, HTTP goes through the tunnel and WebRTC goes directly to the gateway’s UDP port. Restarting the gateway can assign a different port.

## Integrate the TypeScript SDK

The browser entry is part of `@tokn-ai/ctream-sdk` 0.1.8. Your application supplies a paired credential, the source selection, and a signaling callback. It can use the reference HTTP endpoint, an existing WebSocket, or another message service. The Rust entry point for custom signaling is `ctream_browser::Gateway::answer`.

```ts
import {connectBrowser, preSharedToken} from "@tokn-ai/ctream-sdk/browser";

const session = await connectBrowser({
  target,
  window_id,                         // optional
  agent_id: "reviewer",              // optional, defaults to word#hhhh
  access: "control",                 // defaults to "view"
  authenticator: preSharedToken(token),
  async signal(offer, signal) {
    const res = await fetch("/offer", {
      method: "POST",
      headers: {"Content-Type": "application/json"},
      body: JSON.stringify(offer),
      signal,
    });
    if (!res.ok) throw new Error(await res.text());
    return res.json();
  },
});

video.srcObject = session.media_stream; // a muted, autoplaying <video>
try {
  await session.withTurn(async turn => {
    const frame = await turn.screenshot(); // latest decoded video frame
    await turn.click({x: 20, y: 20}, {size: [frame.width, frame.height]});
  });
  const {blob, width, height} = await session.screenshot({source: "original"});
  // blob is a lossless image/png at the source dimensions.
} finally {
  await session.close();
}
```

Use `for await (const event of session.events)` for a current roster, joins, departures, actions and turns. `participant_id` identifies this connection and `agent_id` is its display/audit label. The shared token authenticates membership in the pairing group. Members choose their own labels. The app supplies the target and optional window ID from its share configuration. Browser sessions support pointer, keyboard, scoped buttons, and the native session's accessibility operations on supported sources.

## Transport and trust

The app trusts the code serving the viewer and the display host. That assumption allows HTTP hosting on a trusted LAN or VPN. Plain HTTP signaling exposes SDP metadata (including candidate addresses), source selection, and the agent label. Anyone on that path can also interrupt signaling. The token stays with the app and host. HMAC-SHA256 covers both complete SDP descriptions and binds the requested source, access, and DTLS fingerprints. WebRTC then encrypts the video with DTLS-SRTP and the SCTP data channels with DTLS. A browser receives original PNG bytes on the peer connection.

The gateway offers direct ICE with host candidates, one receive-only browser video transceiver, and H.264 Constrained Baseline (packetization mode 1, level 3.1 or higher). The host encodes up to 15 fps and fits landscape or portrait video within 1280 × 720 or 720 × 1280. Each connected viewer currently has its own H.264 encoder and capture subscription. A daemon upgrade uses the existing relay beneath the peer connection. Restarting the WebRTC gateway itself requires a new browser connection. There is no STUN/TURN service in this version.

## Wire contract

`ctream_browser` starts at **1.0.1, build 1**. The initiator fully gathers ICE before sending an offer. The answerer returns a fully gathered answer. The HTTP adapter uses `POST /offer` with JSON. Token holders should keep their clocks synchronized. The SDK creates a random session UUID and a 60-second offer. The gateway accepts at most 120 seconds of remaining lifetime and rejects reused IDs until expiry.

Each proof is lowercase hexadecimal HMAC-SHA256 with the 32-byte pairing key. Each field below is a string encoded in UTF-8, preceded by its unsigned 32-bit big-endian byte length. Preserve SDP line endings exactly.

| Message | Authenticated fields, in order |
| --- | --- |
| Offer | `ctream_browser`, `1.0.1`, `offer`, session UUID, decimal Unix expiry in milliseconds, target, window ID or empty string, agent ID, `view` or `control`, offer SDP |
| Answer | `ctream_browser`, `1.0.1`, `answer`, session UUID, offer proof, answer SDP |

See the [shared signaling test vector](tests/signaling-vector.json) for the JSON envelopes and expected proofs. The browser verifies the answer before applying it. The host attaches to the selected source only after the authenticated WebRTC connection and its channels open.

| WebRTC stream | Contents |
| --- | --- |
| Video track | Live H.264 media |
| `ctream.control` | Ordered JSON requests and replies. Requests carry an increasing positive u32 `request_id` and a native SDK `request` object. Replies echo the ID and native `ok`, result/error and receipt fields. |
| `ctream.events` | Ordered daemon roster, action, and turn JSON records in the SDK 1.0.10 vocabulary |
| `ctream.bulk` | An original screenshot's JSON header (`request_id`, `width`, `height`, `byte_length`), followed by exactly that many binary PNG bytes in messages of up to 16 KiB |

The browser creates all three channels as reliable, ordered, in-band data channels. Only control accepts browser application messages. The one-shot capture returns a control acknowledgement and a bulk download, which can arrive in either order. Clients correlate by request ID and wait for both. Control, events, and bulk share network bandwidth, with independent application queues and bounded bulk buffering. A partially received original fails on disconnect. The SDK releases the peer and reports outstanding input as failed, so the caller can inspect the desktop before deciding whether to issue another action.
