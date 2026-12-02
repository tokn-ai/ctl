/// <reference lib="esnext.disposable" preserve="true" />
import { CtreamActionError, CtreamTurnError, type Request } from "./reply.js";
import {
  expectShape, isButton, isCapabilities, isElement, isInt32, record,
  type Button, type Capabilities, type Direction, type Element, type Point, type Screenshot, type Size,
} from "./model.js";

type PointerOptions = {button?: Button; size?: Size};

// OCR matches and other structurally compatible points may carry additional data.
function coordinates({x, y}: Point): Point {
  return {x, y};
}

function deltas(dx: number, dy: number): {dx: number; dy: number} {
  if (!isInt32(dx) || !isInt32(dy)) throw new RangeError("dx and dy must be signed 32-bit integers");
  return {dx, dy};
}

const keyAliases = new Map(Object.entries({
  cmd: "Super_L", command: "Super_L", super: "Super_L", meta: "Super_L",
  ctrl: "Control_L", control: "Control_L", alt: "Alt_L", option: "Alt_L", shift: "Shift_L",
  enter: "Return", return: "Return", esc: "Escape", escape: "Escape", backspace: "BackSpace",
  tab: "Tab", space: "space", plus: "plus", "+": "plus",
}));

function chordKeys(keys: string | readonly string[]): string[] {
  let tokens: readonly string[] = typeof keys === "string" ? keys.split("+") : keys;
  if (typeof keys === "string" && keys === "+") tokens = ["plus"];
  if (typeof keys === "string" && keys.endsWith("++")) tokens = [...keys.slice(0, -2).split("+"), "plus"];
  const names = tokens.map((token) => {
    const name = token.trim();
    if (!name) throw new Error("expected a nonempty key name in chord");
    return keyAliases.get(name.toLowerCase()) ?? name;
  });
  if (!names.length) throw new Error("expected a nonempty chord");
  const plus = names.indexOf("plus");
  if (plus !== -1) {
    const shift = names.findIndex((key) => key === "Shift_L" || key === "Shift_R");
    // On the US physical layout a plus is the equal key with Shift already down.
    if (shift === -1) names.splice(plus, 0, "Shift_L");
    if (shift > plus) {
      const [modifier] = names.splice(shift, 1);
      names.splice(plus, 0, modifier);
    }
    return names.map((key) => key === "plus" ? "equal" : key);
  }
  return names;
}

export interface ActionReceipt { readonly action_id: string }
export interface ScreenshotOptions { source?: "stream" | "original" }

type ImageSize = {width: number; height: number};

export interface CtreamMouseButton<Image extends ImageSize = Screenshot> {
  moveRelative(dx: number, dy: number): Promise<ActionReceipt>;
  screenshot(options?: ScreenshotOptions): Promise<Image>;
}

export interface SessionRequests {
  readonly closing: boolean;
  request<T>(request: Request | (() => Request), decode: (value: unknown, action_id?: string) => T): Promise<T>;
  close(mode: "drain" | "interrupt"): Promise<void>;
}

interface SessionState<Image extends ImageSize> {
  transport: SessionRequests;
  turns: boolean;
  isScreenshot(value: unknown): value is Image;
  newGestureId(): string;
  last_size?: Size;
  gesture_id?: string;
}
type TurnScope = {turn_id?: string};

async function runScoped<T>(run: () => T | PromiseLike<T>, release: () => Promise<unknown>): Promise<T> {
  let completed = false;
  try {
    const value = run();
    // Revoke a synchronous callback's handle before queued microtasks can use it.
    const result = value != null && typeof (value as PromiseLike<T>).then === "function" ? await value : value;
    completed = true;
    return result;
  } finally {
    const cleanup = release();
    if (completed) await cleanup;
    else await cleanup.catch(() => {}); // Preserve the callback's error.
  }
}

/** Operations bound to one target and, inside withTurn, one control turn. */
class SessionOperations<Image extends ImageSize> {
  readonly #state: SessionState<Image>;
  readonly #scope?: TurnScope;

  constructor(state: SessionState<Image>, scope?: TurnScope) {
    this.#state = state;
    this.#scope = scope;
  }

  #request<T>(request: Request | (() => Request), decode: (value: unknown, action_id?: string) => T,
      mutates = false, gesture_id?: string, turn_id = this.#scope?.turn_id): Promise<T> {
    if (this.#scope && !turn_id) return Promise.reject(new CtreamTurnError("this control turn scope has ended", "stale_turn"));
    if (mutates && this.#state.gesture_id !== gesture_id) {
      return Promise.reject(new Error("use the withMouseButton callback handle while its button is held"));
    }
    if (mutates && turn_id) {
      return this.#state.transport.request(() => ({
        ...(typeof request === "function" ? request() : request), turn_id,
      }), decode);
    }
    return this.#state.transport.request(request, decode);
  }

  async capabilities(): Promise<Capabilities> {
    return this.#request({operation: "capabilities"}, (reply) => {
      expectShape(isCapabilities(reply), "session capabilities");
      return reply;
    });
  }

  /** Read a streamed frame by default, or capture fresh pixels at the target's native size. */
  async screenshot({source = "stream"}: ScreenshotOptions = {}): Promise<Image> {
    if (source !== "stream" && source !== "original") {
      throw new TypeError('screenshot source must be "stream" or "original"');
    }
    const request = source === "original"
      ? {operation: "original_screenshot", protocol: "1.0.8"}
      : {operation: "screenshot"};
    return this.#request(request, (reply) => {
      expectShape(this.#state.isScreenshot(reply), "PNG screenshot");
      this.#state.last_size = [reply.width, reply.height];
      return reply;
    });
  }

  #act(request: Request | (() => Request)): Promise<ActionReceipt | undefined>;
  #act(request: Request, gesture_id: string, turn_id?: string): Promise<ActionReceipt>;
  #act(request: Request | (() => Request), gesture_id?: string, turn_id?: string): Promise<ActionReceipt | undefined> {
    return this.#request(request, (reply, action_id) => {
      expectShape(reply === null, "null after applying the action");
      if (this.#state.turns || gesture_id) expectShape(action_id !== undefined, "action ID from the desktop daemon");
      return action_id ? {action_id} : undefined;
    }, true, gesture_id, turn_id);
  }

  #pointer(action: Request, size?: Size): Promise<ActionReceipt | undefined> {
    const explicit: Size | undefined = size && [size[0], size[1]];
    return this.#act(() => {
      const dimensions = explicit ?? this.#state.last_size;
      if (!dimensions) throw new Error("call screenshot() on this session first or supply its image size");
      return {...action, size: dimensions};
    });
  }

  async move(point: Point, size?: Size): Promise<ActionReceipt | undefined> {
    return this.#pointer({operation: "move", point: coordinates(point)}, size);
  }

  /** Move from the current pointer in host pointer units. Positive deltas move right and down. */
  async moveRelative(dx: number, dy: number): Promise<ActionReceipt | undefined> {
    return this.#act({operation: "move_relative", protocol: "1.0.9", ...deltas(dx, dy)});
  }

  /** Hold a button at the current pointer while the callback moves and observes the selected source. */
  async withMouseButton<T>(button: Button, callback: (held: CtreamMouseButton<Image>) => T | PromiseLike<T>): Promise<T> {
    if (!isButton(button)) throw new TypeError("invalid mouse button");
    if (typeof callback !== "function") throw new TypeError("withMouseButton requires a callback");
    if (this.#state.gesture_id) throw new Error("this session already has a withMouseButton scope");
    const turn_id = this.#scope?.turn_id;
    const gesture_id = this.#state.newGestureId();
    const edge = (operation: "button_down" | "button_up") =>
      this.#act({operation, protocol: "1.0.10", button, gesture_id}, gesture_id, turn_id);
    this.#state.gesture_id = gesture_id;
    try {
      try {
        await edge("button_down");
      } catch (error) {
        // A driver can fail after dispatch. Only this gesture can be released.
        if (error instanceof CtreamActionError && !(error instanceof CtreamTurnError)) {
          await edge("button_up").catch(() => {});
        }
        throw error;
      }
      let active = true;
      const check = () => {
        if (!active) throw new Error("this mouse button scope has ended");
        if (this.#scope && !this.#scope.turn_id) throw new CtreamTurnError("this control turn scope has ended", "stale_turn");
        if (this.#state.transport.closing) throw new Error("ctream session closed during mouse button scope");
      };
      return await runScoped(() => {
        check();
        return callback({
          moveRelative: async (dx, dy) => {
            check();
            return this.#act({operation: "button_move_relative", protocol: "1.0.10", gesture_id, ...deltas(dx, dy)}, gesture_id);
          },
          screenshot: async (options) => { check(); return this.screenshot(options); },
        });
      }, async () => {
        active = false;
        try {
          await edge("button_up");
        } catch (error) {
          // After an acknowledged press, loss of its release acknowledgement
          // makes EOF the remaining way to release this connection's input.
          if (!(error instanceof CtreamTurnError) || error.code === "busy") {
            await this.#state.transport.close("interrupt").catch(() => {});
          }
          throw error;
        }
      });
    } finally {
      this.#state.gesture_id = undefined;
    }
  }

  async click(point: Point, {button = "left", size}: PointerOptions = {}): Promise<ActionReceipt | undefined> {
    return this.#pointer({operation: "click", point: coordinates(point), button}, size);
  }

  async drag(from: Point, to: Point, {button = "left", size}: PointerOptions = {}): Promise<ActionReceipt | undefined> {
    return this.#pointer({operation: "drag", from: coordinates(from), to: coordinates(to), button}, size);
  }

  async scroll(point: Point, direction: Direction, {steps = 1, size}: {steps?: number; size?: Size} = {}): Promise<ActionReceipt | undefined> {
    return this.#pointer({operation: "scroll", point: coordinates(point), direction, steps}, size);
  }

  /** A simultaneous chord such as "cmd+a" or "cmd++" (US physical keys). */
  async pressKeys(keys: string | readonly string[]): Promise<ActionReceipt | undefined> {
    return this.#act({operation: "press_keys", keys: chordKeys(keys)});
  }

  /** Hold a physical key or chord on the display host for 1–30,000 milliseconds. */
  async holdKeys(keys: string | readonly string[], durationMs: number): Promise<ActionReceipt | undefined> {
    if (!Number.isInteger(durationMs) || durationMs < 1 || durationMs > 30_000) {
      throw new RangeError("durationMs must be an integer from 1 to 30000");
    }
    return this.#act({operation: "hold_keys", protocol: "1.0.9", keys: chordKeys(keys), duration_ms: durationMs});
  }

  async typeText(text: string): Promise<ActionReceipt | undefined> {
    return this.#act({operation: "type_text", text});
  }

  async elements(): Promise<Element[]> {
    return this.#request({operation: "elements"}, (reply) => {
      expectShape(Array.isArray(reply) && reply.every(isElement), "element list");
      return reply;
    });
  }

  async invoke(path: string, index: number, name: string): Promise<ActionReceipt | undefined> {
    return this.#act({operation: "invoke", path, index, name});
  }

  async setText(path: string, text: string): Promise<ActionReceipt | undefined> {
    return this.#act({operation: "set_text", path, text});
  }
}

export type CtreamTurn<Image extends ImageSize = Screenshot> = SessionOperations<Image>;

export class CtreamSession<Image extends ImageSize = Screenshot> extends SessionOperations<Image> {
  readonly #state: SessionState<Image>;

  constructor(state: SessionState<Image>) {
    super(state);
    this.#state = state;
  }

  /** Run reads and mutations while holding the display host's control turn. */
  async withTurn<T>(callback: (turn: CtreamTurn<Image>) => T | PromiseLike<T>, {ttl_ms}: {ttl_ms?: number} = {}): Promise<T> {
    if (!this.#state.turns) throw new Error("construct Ctream with {turns: true} to acquire a control turn");
    if (this.#state.gesture_id) throw new Error("this session already has a withMouseButton scope");
    if (typeof callback !== "function") throw new TypeError("withTurn requires a callback");
    if (ttl_ms !== undefined && (!Number.isSafeInteger(ttl_ms) || ttl_ms < 1 || ttl_ms > 30_000)) {
      throw new RangeError("ttl_ms must be an integer from 1 to 30000");
    }
    const transport = this.#state.transport;
    const turn_id = await transport.request({operation: "acquire_turn", ttl_ms}, (reply) => {
      expectShape(record(reply) && typeof reply.turn_id === "string" && reply.turn_id.length > 0, "control turn ID");
      return reply.turn_id;
    });
    // EOF releases even a grant that arrived after the caller requested close.
    if (transport.closing) throw new Error("ctream session closed while acquiring a control turn");
    const scope: TurnScope = {turn_id};
    return runScoped(() => callback(new SessionOperations(this.#state, scope)), () => {
      scope.turn_id = undefined;
      return transport.request({operation: "release_turn", turn_id}, (reply) => {
        expectShape(reply === null, "null after releasing the control turn");
      });
    });
  }

  /** End this connection and release any host input it owns. */
  close(): Promise<void> {
    return this.#state.transport.close(this.#state.gesture_id ? "interrupt" : "drain");
  }

  [Symbol.asyncDispose](): Promise<void> {
    return this.close();
  }
}
