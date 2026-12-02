export function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return {promise, resolve, reject};
}

/** Abort even when the application’s signaling or credential provider is waiting. */
export function abortable<T>(promise: Promise<T>, signal: AbortSignal): Promise<T> {
  return new Promise((resolve, reject) => {
    const aborted = () => reject(signal.reason);
    if (signal.aborted) aborted();
    else signal.addEventListener("abort", aborted, {once: true});
    promise.then(resolve, reject).finally(() => signal.removeEventListener("abort", aborted));
  });
}

export function waitUntil(target: EventTarget, event: string, ready: () => boolean, signal: AbortSignal): Promise<void> {
  if (signal.aborted) return Promise.reject(signal.reason);
  if (ready()) return Promise.resolve();
  return new Promise((resolve, reject) => {
    const remove = () => {
      target.removeEventListener(event, changed);
      signal.removeEventListener("abort", aborted);
    };
    const aborted = () => { remove(); reject(signal.reason); };
    const changed = () => {
      if (ready()) { remove(); resolve(); }
    };
    target.addEventListener(event, changed);
    signal.addEventListener("abort", aborted, {once: true});
  });
}
