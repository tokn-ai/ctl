import {connectBrowser, preSharedToken, type BrowserSession, type Button, type Point, type Size} from "../src/browser.js";

const form = document.querySelector<HTMLFormElement>("#connection")!;
const video = document.querySelector<HTMLVideoElement>("#screen")!;
const save = document.querySelector<HTMLButtonElement>("#save")!;
const status = document.querySelector<HTMLElement>("#status")!;
const message = document.querySelector<HTMLElement>("#message")!;
const activity = document.querySelector<HTMLElement>("#activity")!;
const markers = document.querySelector<HTMLElement>("#markers")!;
const roster = document.querySelector<HTMLElement>("#roster")!;
const token = document.querySelector<HTMLInputElement>("#token")!;
const access = document.querySelector<HTMLSelectElement>("#access")!;
let session: BrowserSession | undefined;
let connection: AbortController | undefined;
let pressed: {id: number; point: Point; size: Size; button: Button} | undefined;

function report(error: unknown) {
  message.textContent = error instanceof Error ? error.message : String(error);
}

function render(phase: "Disconnected" | "Connecting" | "Connected") {
  status.textContent = phase;
  form.hidden = phase !== "Disconnected";
  document.querySelector<HTMLElement>("#tools")!.hidden = phase === "Disconnected";
  document.querySelector<HTMLElement>("#room")!.hidden = phase !== "Connected";
  document.querySelector<HTMLElement>("#placeholder")!.hidden = phase === "Connected";
  save.disabled = phase !== "Connected";
}

function geometry() {
  const box = video.getBoundingClientRect();
  const scale = Math.min(box.width / video.videoWidth, box.height / video.videoHeight);
  const width = video.videoWidth * scale;
  const height = video.videoHeight * scale;
  return {box, width, height, left: (box.width - width) / 2, top: (box.height - height) / 2};
}

function position(event: MouseEvent | WheelEvent): Point | undefined {
  if (!video.videoWidth || !video.videoHeight) return;
  const {box, width, height, left, top} = geometry();
  const x = (event.clientX - box.left - left) / width;
  const y = (event.clientY - box.top - top) / height;
  if (x < 0 || y < 0 || x >= 1 || y >= 1) return;
  return {x: Math.floor(x * video.videoWidth), y: Math.floor(y * video.videoHeight)};
}

async function watch(active: BrowserSession) {
  const members = new Map<string, string>();
  const positions = new Map<string, HTMLElement>();
  for await (const event of active.events) {
    if (session !== active) break;
    if (event.type === "action") {
      const name = members.get(event.participant_id) ?? event.participant_id;
      activity.textContent = name + " · " + event.action.operation.replaceAll("_", " ");
      const point = "point" in event.action ? event.action.point : event.action.operation === "drag" ? event.action.to : undefined;
      if (point && video.videoWidth) {
        const marker = positions.get(event.participant_id) ?? document.createElement("span");
        positions.set(event.participant_id, marker);
        markers.append(marker);
        marker.textContent = name;
        marker.style.left = (point[0] * 100) + "%";
        marker.style.top = (point[1] * 100) + "%";
        marker.getAnimations().forEach(animation => animation.cancel());
        marker.animate([{opacity: 1}, {opacity: 1, offset: 0.75}, {opacity: 0}], {duration: 2200, fill: "forwards"});
      }
    } else if (event.type === "turn") {
      activity.textContent = event.holder ? event.holder.agent_id + " holds the turn" : "Turn released";
    } else {
      if (event.type === "snapshot") {
        members.clear();
        for (const member of event.participants) members.set(member.participant_id, member.agent_id);
      }
      if (event.type === "joined") members.set(event.participant.participant_id, event.participant.agent_id);
      if (event.type === "left") {
        members.delete(event.participant_id);
        positions.get(event.participant_id)?.remove();
        positions.delete(event.participant_id);
      }
      roster.replaceChildren(...Array.from(members, ([id, name]) => {
        const li = document.createElement("li");
        li.textContent = name + (id === active.participant_id ? " (you)" : "");
        return li;
      }));
    }
  }
}

function layoutMarkers() {
  if (!video.videoWidth || !video.videoHeight) return;
  const {width, height, top, left} = geometry();
  Object.assign(markers.style, {width: width + "px", height: height + "px", left: (video.offsetLeft + left) + "px", top: (video.offsetTop + top) + "px"});
}
new ResizeObserver(layoutMarkers).observe(video);
video.addEventListener("resize", layoutMarkers);

form.addEventListener("submit", async event => {
  event.preventDefault();
  if (connection) return;
  const controller = new AbortController();
  connection = controller;
  message.textContent = "";
  render("Connecting");
  try {
    const authenticator = preSharedToken(token.value.trim());
    token.value = "";
    session = await connectBrowser({
      target: document.querySelector<HTMLInputElement>("#target")!.value.trim(),
      window_id: document.querySelector<HTMLInputElement>("#window")!.value.trim() || undefined,
      agent_id: document.querySelector<HTMLInputElement>("#agent")!.value.trim() || undefined,
      access: access.value === "control" ? "control" : "view",
      authenticator,
      abort_signal: controller.signal,
      async signal(offer, signal) {
        const response = await fetch("/offer", {method: "POST", headers: {"Content-Type": "application/json"}, body: JSON.stringify(offer), signal});
        if (!response.ok) throw new Error(await response.text() || response.statusText);
        return response.json();
      },
    });
    video.srcObject = session.media_stream;
    render("Connected");
    await watch(session);
  } catch (error) {
    if (!controller.signal.aborted) report(error);
  } finally {
    controller.abort();
    await session?.close().catch(() => {});
    session = undefined;
    connection = undefined;
    pressed = undefined;
    video.srcObject = null;
    roster.replaceChildren();
    markers.replaceChildren();
    activity.textContent = "";
    render("Disconnected");
  }
});

document.querySelector("#disconnect")!.addEventListener("click", () => connection?.abort());
window.addEventListener("pagehide", () => connection?.abort());
save.addEventListener("click", async () => {
  const active = session;
  if (!active) return;
  save.disabled = true;
  try {
    const {blob} = await active.screenshot({source: "original"});
    if (session !== active) return;
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = "ctream-original.png";
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  } catch (error) {
    if (session === active) report(error);
  } finally {
    if (session === active) save.disabled = false;
  }
});

const buttons: Button[] = ["left", "middle", "right"];
video.addEventListener("pointerdown", event => {
  const point = position(event);
  if (!session || access.value !== "control" || pressed || !point || !buttons[event.button]) return;
  video.focus();
  video.setPointerCapture(event.pointerId);
  pressed = {id: event.pointerId, point, size: [video.videoWidth, video.videoHeight], button: buttons[event.button]};
  event.preventDefault();
});
video.addEventListener("pointerup", event => {
  if (!pressed || pressed.id !== event.pointerId) return;
  const {point: from, size, button} = pressed;
  pressed = undefined;
  const to = position(event);
  if (!session || !to || size[0] !== video.videoWidth || size[1] !== video.videoHeight) return;
  const action = from.x === to.x && from.y === to.y ? session.click(to, {button, size}) : session.drag(from, to, {button, size});
  action.catch(report);
});
video.addEventListener("lostpointercapture", () => { pressed = undefined; });
window.addEventListener("blur", () => { pressed = undefined; });
video.addEventListener("contextmenu", event => { if (session && access.value === "control") event.preventDefault(); });
video.addEventListener("wheel", event => {
  const point = position(event);
  if (!session || access.value !== "control" || !point || (!event.deltaY && !event.deltaX)) return;
  event.preventDefault();
  const horizontal = Math.abs(event.deltaX) > Math.abs(event.deltaY);
  const direction = horizontal ? (event.deltaX > 0 ? "right" : "left") : (event.deltaY > 0 ? "down" : "up");
  session.scroll(point, direction, {size: [video.videoWidth, video.videoHeight]}).catch(report);
}, {passive: false});

const named = new Map(Object.entries({Enter: "Return", Escape: "Escape", Backspace: "BackSpace", Tab: "Tab", Delete: "Delete",
  ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right", Home: "Home", End: "End", PageUp: "Page_Up", PageDown: "Page_Down"}));
video.addEventListener("keydown", event => {
  if (!session || access.value !== "control" || event.isComposing) return;
  const modifiers = [event.ctrlKey && "ctrl", event.altKey && "alt", event.metaKey && "meta"].filter((key): key is string => !!key);
  if (!modifiers.length && Array.from(event.key).length === 1) {
    event.preventDefault();
    session.typeText(event.key).catch(report);
    return;
  }
  const key = named.get(event.key) ?? (/^[a-z0-9]$/i.test(event.key) ? event.key.toLowerCase() : undefined);
  if (!key) return;
  event.preventDefault();
  session.pressKeys([...modifiers, ...(event.shiftKey ? ["shift"] : []), key]).catch(report);
});
