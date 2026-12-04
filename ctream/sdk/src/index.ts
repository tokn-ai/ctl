import { randomUUID } from "node:crypto";
import { CtreamSession } from "./session.js";
import { cli, type CtreamOptions } from "./command.js";
import type { CtreamWatch, WatchOptions } from "./watch.js";
import { displaySession, expectShape, isScreenshot, isWindow, type DisplaySession, type Window } from "./model.js";

export type { ActionReceipt, CtreamMouseButton, CtreamSession, CtreamTurn, ScreenshotOptions } from "./session.js";
export type { CtreamOptions } from "./command.js";
export { CtreamTurnError, CtreamActionError } from "./session-transport.js";
export type { CtreamWatch, WatchOptions } from "./watch.js";
export type { LiveAction, LiveEvent, LiveParticipant } from "./live-event.js";
export { findText, type TextMatch, type OcrOptions } from "./ocr.js";
export type {
  Button, Capabilities, Direction, Display, DisplaySession, Element, Point, Screenshot, Size, Window,
} from "./model.js";

export class Ctream {
  readonly #cli: ReturnType<typeof cli>;

  constructor(options: CtreamOptions = {}) {
    this.#cli = cli(options);
  }

  /** Stable identity used by every session opened by this client. */
  get agent_id(): string {
    return this.#cli.agent_id;
  }

  async displays(): Promise<DisplaySession[]> {
    const reply = await this.#cli.query(["list", "--json"]);
    expectShape(Array.isArray(reply), "display list");
    return reply.map(displaySession);
  }

  async windows(target: string): Promise<Window[]> {
    const reply = await this.#cli.query(["windows", target, "--json"]);
    expectShape(Array.isArray(reply) && reply.every(isWindow), "window list");
    return reply;
  }

  /** Select exactly one window by its discovered app_id, title, or both. */
  async resolveWindow(target: string, {app_id, title}: {app_id?: string; title?: string}): Promise<CtreamSession> {
    const fields = [app_id, title].filter((value) => value !== undefined);
    if (fields.length === 0 || fields.some((value) => !value.trim())) {
      throw new Error("provide a nonempty app_id or title to resolve a window");
    }
    const matches = (await this.windows(target)).filter((window) =>
      (app_id === undefined || app_id === window.app_id) && (title === undefined || title === window.title));
    if (!matches.length) throw new Error("no window matches the selector");
    if (matches.length > 1) throw new Error("multiple windows match the selector");
    return this.session(target, matches[0].id);
  }

  /** Bind observation and input to a single display or a discovered window ID. */
  session(target: string, window_id?: string): CtreamSession {
    return new CtreamSession({
      transport: this.#cli.session(target, window_id), turns: this.#cli.turns,
      isScreenshot, newGestureId: randomUUID,
    });
  }

  /** Follow live presence and actions. The first read joins as a separate participant. */
  watch(target: string, window_id?: string, options?: WatchOptions): CtreamWatch {
    return this.#cli.watch(target, window_id, options);
  }
}
