export type CodexProgramStatus = "working" | "idle" | "blocked" | "done" | "error" | "clear";

/** The OSC 7501 payload supplied by xterm, without its framing bytes.
 * Startup dialogs have their own IDs. Clearing one must not clear the turn. */
export function codexProgramStatus(data: string): CodexProgramStatus | null {
  if (data === "state=clear") return "clear";
  if (data.length > 512) return null;
  let state: string | undefined;
  let app: string | undefined;
  for (const field of data.split(":")) {
    if (field.startsWith("id=")) return null;
    if (field.startsWith("app=")) {
      if (app !== undefined) return null;
      app = field.slice(4);
    }
    if (field.startsWith("state=")) {
      if (state !== undefined) return null;
      state = field.slice(6);
    }
  }
  if (app !== "codex") return null;
  switch (state) {
    case "working": case "idle": case "blocked": case "done": case "error": case "clear":
      return state;
    default:
      return null;
  }
}

interface CodexActivityInput {
  title: string | null;
  lines: readonly string[];
  notification: boolean;
}

const spinner = /^(?:● )?[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏](?:\s|$)/u;
const action_required = /^(?:● )?\[ [!.] \] Action Required\b/;
const running_row = /\((?:\d+h )?(?:\d+m )?\d+s [•·] [^()]{1,24} to interrupt\)/i;
const ready = /^(?:Idle|Ready)(?:$| [|·] )/i;
const input_required = /\b(?:enter to submit (?:answer|all)|enter to confirm|shift\+tab to answer)\b/i;
const model_status = /^gpt-\d+(?:\.(?:\d+|x))?(?:-[a-z\d]+)*(?: (?:minimal|low|medium|high|xhigh))?(?:$| +[·|])/i;
const context_status = /(?:^|[·|] +)(?:100|\d{1,2})% context left(?:$| +[·|])/i;

/** Fallback for Codex TUIs without an explicit program status. A composer
 * and queued questions can remain visible throughout an active turn. */
export function codexActivity({ title, lines, notification }: CodexActivityInput): "working" | "blocked" | "idle" | "unknown" {
  const heading = title?.slice(0, 256).trim() ?? "";
  if (action_required.test(heading)) return "blocked";
  if (spinner.test(heading) || /^Working(?:$| [|·] )/i.test(heading)) return "working";

  let blocked = false;
  let footer_below = false;
  let idle = notification || ready.test(heading);
  for (let i = lines.length - 1; i >= Math.max(0, lines.length - 12); i--) {
    const row = lines[i].slice(0, 512).trim();
    if (!row) continue;
    if (running_row.test(row)) return "working";
    if (input_required.test(row)) blocked = true;
    if (ready.test(row) || /^(?:[•■] )?Conversation interrupted\b/i.test(row)) idle = true;
    // Only pair a composer with the next nonempty row. A model name
    // elsewhere in the transcript is not a sign the turn has finished.
    if (/^›(?: |$)/u.test(row) && (footer_below || heading)) idle = true;
    footer_below = /^\? for shortcuts\b/i.test(row) || model_status.test(row) || context_status.test(row);
  }
  if (blocked) return "blocked";
  return idle ? "idle" : "unknown";
}
