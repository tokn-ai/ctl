import { liveEvent, type LiveEvent, type LiveParticipant } from "../live-event.js";
import { deferred } from "./lifecycle.js";

type Roster = Extract<LiveEvent, {type: "snapshot"}>;
type Turn = Extract<LiveEvent, {type: "turn"}>;

/** Each reader starts with a current roster, even when it joins a running session. */
export class RoomEvents implements AsyncIterable<LiveEvent> {
  readonly #members = new Map<string, LiveParticipant>();
  readonly #readers = new Set<Reader>();
  readonly #ready = deferred<string>();
  readonly ready = this.#ready.promise;
  #self?: string;
  #turn?: Turn;
  #closed = false;
  #failure?: Error;

  constructor() {
    // The authenticated signaling exchange can fail before anyone awaits the roster.
    this.ready.catch(() => {});
  }

  receive(message: unknown, expectedAgent: string): void {
    if (typeof message !== "string") throw new Error("invalid ctream event record");
    const event = liveEvent(JSON.parse(message), "1.0.10");
    if (event.type === "snapshot") {
      if (this.#self || !event.participants.some(p => p.participant_id === event.self_id && p.agent_id === expectedAgent)) {
        throw new Error("invalid ctream participant identity");
      }
      this.#self = event.self_id;
      for (const p of event.participants) this.#members.set(p.participant_id, p);
      this.#ready.resolve(event.self_id);
    } else {
      if (!this.#self) throw new Error("ctream event arrived before initial roster");
      if (event.type === "joined") this.#members.set(event.participant.participant_id, event.participant);
      if (event.type === "left") this.#members.delete(event.participant_id);
      if (event.type === "turn") this.#turn = event;
    }
    for (const reader of this.#readers) reader.push(event);
  }

  [Symbol.asyncIterator](): AsyncIterator<LiveEvent> {
    const reader = new Reader(() => this.#readers.delete(reader));
    if (this.#closed) reader.end(this.#failure);
    else {
      this.#readers.add(reader);
      if (this.#self) {
        const snapshot: Roster = {type: "snapshot", self_id: this.#self, participants: [...this.#members.values()]};
        reader.push(snapshot);
        if (this.#turn) reader.push(this.#turn);
      }
    }
    return reader;
  }

  close(error?: Error): void {
    this.#closed = true;
    this.#failure = error;
    this.#ready.reject(error ?? new Error("ctream session closed before roster"));
    for (const reader of this.#readers) reader.end(error);
  }
}

class Reader implements AsyncIterator<LiveEvent> {
  readonly #queue: LiveEvent[] = [];
  readonly #remove: () => void;
  #waiter?: ReturnType<typeof deferred<IteratorResult<LiveEvent>>>;
  #ended = false;
  #error?: Error;
  constructor(remove: () => void) { this.#remove = remove; }

  push(event: LiveEvent): void {
    if (this.#waiter) {
      this.#waiter.resolve({done: false, value: event});
      this.#waiter = undefined;
    } else if (this.#queue.length < 256) this.#queue.push(event);
    else this.end(new Error("ctream event reader fell behind; start a new iterator for the current roster"));
  }

  async next(): Promise<IteratorResult<LiveEvent>> {
    if (this.#error) throw this.#error;
    if (this.#queue.length) return {done: false, value: this.#queue.shift()!};
    if (this.#ended) return {done: true, value: undefined};
    if (this.#waiter) throw new Error("another ctream event read is pending");
    this.#waiter = deferred();
    return this.#waiter.promise;
  }

  async return(): Promise<IteratorResult<LiveEvent>> {
    this.end();
    return {done: true, value: undefined};
  }

  end(error?: Error): void {
    this.#ended = true;
    this.#error = error;
    this.#queue.length = 0;
    if (error) this.#waiter?.reject(error);
    else this.#waiter?.resolve({done: true, value: undefined});
    this.#waiter = undefined;
    this.#remove();
  }
}
