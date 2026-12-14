import { useEffect, useState } from "react";
import { cancelTaskLogs, watchTaskLogs } from "../../lib/tauri";
import { errorMessage } from "../../lib/errors";
import type { ManagedTask } from "../../lib/types";

export interface LogLine { stream: "stdout" | "stderr"; text: string }
const MAX_CHARACTERS = 512 * 1024;

function appendOutput(lines: LogLine[], stream: LogLine["stream"], text: string): LogLine[] {
  const next = [...lines];
  const last = next[next.length - 1];
  if (last?.stream === stream) next[next.length - 1] = { stream, text: last.text + text };
  else next.push({ stream, text });

  let excess = next.reduce((total, line) => total + line.text.length, 0) - MAX_CHARACTERS;
  let start = 0;
  while (excess > 0 && excess >= next[start].text.length) {
    excess -= next[start].text.length;
    start++;
  }
  if (excess > 0) next[start] = { ...next[start], text: next[start].text.slice(excess) };
  return start ? next.slice(start) : next;
}

export function useTaskLogs(task: ManagedTask) {
  const [lines, setLines] = useState<LogLine[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [finished, setFinished] = useState(false);
  const [cleared, setCleared] = useState(false);
  const run = task.active_run ?? task.last_run;
  const run_id = run?.run_id;
  const mode = (run?.definition ?? task.definition).execution_mode;

  useEffect(() => {
    if (!run_id || mode !== "background") return;
    const decoders = { stdout: new TextDecoder(), stderr: new TextDecoder() };
    const abort = new AbortController();
    let subscription: string | null = null;

    const append = (stream: LogLine["stream"], text: string) => {
      if (text) setLines((previous) => appendOutput(previous, stream, text));
    };
    void watchTaskLogs(task.task_id, null, (event) => {
      if (abort.signal.aborted) return;
      switch (event.event_type) {
        case "log":
          if (event.run_id === run_id) {
            append(event.stream, decoders[event.stream].decode(new Uint8Array(event.data), { stream: true }));
          }
          break;
        case "error":
          setError(event.message);
          break;
        case "finished":
          append("stdout", decoders.stdout.decode());
          append("stderr", decoders.stderr.decode());
          setFinished(true);
          break;
      }
    }, abort.signal).then((id) => {
      if (abort.signal.aborted) void cancelTaskLogs(id).catch(() => undefined);
      else subscription = id;
    }).catch((failure: unknown) => {
      if (!abort.signal.aborted) setError(errorMessage(failure));
    });

    return () => {
      abort.abort();
      if (subscription) void cancelTaskLogs(subscription).catch(() => undefined);
    };
  }, [task.task_id, run_id, mode]);

  function clear() {
    setLines([]);
    setCleared(true);
  }

  // A definition can switch modes after an interactive run. Its output stayed
  // in the terminal, so there will be no stream completion event here.
  return { lines, error, finished: finished || (!!run && mode === "interactive"), cleared, clear };
}
