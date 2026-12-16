import type { AttentionReason } from "../api";

export type CodexProgramStatus = AttentionReason | "working" | "idle" | "done" | "error" | "clear";
export interface CodexDialogStatus {
  id: string;
  status: AttentionReason | "clear";
}

const startup_dialogs = new Map<string, AttentionReason>([
  ["startup/trust", "approval"],
  ["startup/hooks", "approval"],
  ["startup/update", "question"],
]);

/** The OSC 7501 payload supplied by xterm, without its framing bytes.
 * Startup dialogs have their own IDs. Clearing one must not clear the turn. */
export function codexProgramStatus(data: string): CodexProgramStatus | CodexDialogStatus | null {
  if (data.length > 512) return null;
  const fields = new Map<string, string>();
  for (const field of data.split(":")) {
    const index = field.indexOf("=");
    if (index <= 0) return null;
    const key = field.slice(0, index);
    if (fields.has(key)) return null;
    fields.set(key, field.slice(index + 1));
  }
  const state = fields.get("state");
  const app = fields.get("app");
  if (app !== "codex" && !(state === "clear" && app === undefined)) return null;
  const id = fields.get("id");
  if (id !== undefined) {
    const reason = startup_dialogs.get(id);
    if (!reason || (state !== "blocked" && state !== "clear")) return null;
    return { id, status: state === "clear" ? "clear" : reason };
  }
  switch (state) {
    case "blocked": {
      const kind = fields.get("kind");
      if (kind === "permission") return "approval";
      if (kind === "question") return "question";
      return "other";
    }
    case "working": case "idle": case "done": case "error": case "clear":
      return state;
    default:
      return null;
  }
}

interface CodexActivityInput {
  title: string | null;
  lines: readonly string[];
  notification: boolean;
  program_status?: "working" | "other";
}

const spinner = /^(?:● )?[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏](?:\s|$)/u;
const action_required = /^(?:● )?(?:\[ [!.] \] )?Action Required(?:$| [|·] )/;
const running_row = /\((?:\d+h )?(?:\d+m )?\d+s [•·] [^()]{1,24} to interrupt\)/i;
const timed_working_row = /^(?:[•●] )?Working \((?:\d+h )?(?:\d+m )?\d+s\)$/i;
const ready = /^(?:Idle|Ready)(?:$| [|·] )/i;
const selected_option = /^›\s*\d+\.\s/;
const approval_option = /^(?:›\s*)?\d+\.\s+(?:Yes, proceed(?: \(y\))?$|Yes, and don['’]t ask again\b|No, and tell Codex what to do differently\b)/i;
const approval_prompt = /^Would you like to (?:run the following command|make the following edits|grant these permissions|send input to (?:the existing terminal|terminal \d+))\?$/i;
const question_prompt = /^Question \d+(?:\/| of )\d+\b/i;
const answer_hint = /(?:^|[·•] )(?:enter to submit (?:answer|all)|(?:shift\+(?:tab|←)|⇧←|alt\+↑|⌥↑) to answer)(?:$| [·•])/i;
const queue_heading = /^(?:•\s+)?Queued follow-up inputs$/i;
const question_count = /^(?:\?\s*)?[1-9]\d* questions?(?:\s*·\s*\d+s)?(?:\s+\S{1,32} to answer)?$/i;
const queue_shortcut = /^\S{1,32} to answer$/i;
const confirm_hint = /(?:^|[·•] )(?:press )?enter to confirm(?:$| [·•]| or esc to cancel$)/i;
const model_status = /^gpt-\d+(?:\.(?:\d+|x))?(?:-[a-z\d]+)*(?: (?:minimal|low|medium|high|xhigh|persistent))?(?:$| +[·|])/i;
const context_status = /(?:^|[·|] +)(?:100|\d{1,2})% context left(?:$| +[·|])/i;

// The collapsed queue ends immediately above the composer. A shortcut can
// wrap, be customized, or disappear. Drafts share the heading with questions.
function queuedQuestion(rows: string[], end: number) {
  if (end < 1) return false;
  const last = rows[end - 1];
  const index = end - (queue_shortcut.test(last) ? 2 : 1);
  const count = rows[index] ?? "";
  if (!question_count.test(count)) return false;
  if (/ to answer$/i.test(last)) return true;
  let start = index - 1;
  while (start >= 0 && rows[start].startsWith("↳")) start--;
  return queue_heading.test(rows[start] ?? "");
}

/** A running turn can still have questions waiting above the composer. */
export function codexActivity({ title, lines, notification, program_status }: CodexActivityInput): AttentionReason | "working" | "idle" | "unknown" {
  const heading = title?.slice(0, 256).trim() ?? "";
  const rows = lines.slice(-12).map((line) => line.slice(0, 512).trim()).filter(Boolean);
  // A numbered selection uses the same chevron as the composer. Ignore
  // answered prompts in the transcript above the current composer.
  let composer = -1;
  rows.forEach((row, index) => {
    if (/^›(?: |$)/.test(row) && !selected_option.test(row)) composer = index;
  });
  const panel = rows.slice(composer + 1);
  const bottom = panel[panel.length - 1] ?? "";
  if (queuedQuestion(rows, composer) || queuedQuestion(rows, rows.length)) return "question";
  const action = action_required.test(heading);
  const confirm = confirm_hint.test(bottom);
  const menu = action || confirm || panel.some((row) => selected_option.test(row));
  if (answer_hint.test(bottom) || (menu && panel.some((row) => question_prompt.test(row)))) return "question";
  if (program_status) return program_status;
  if (spinner.test(heading) || /^Working(?:$| [|·] )/i.test(heading)) return "working";
  const status_row = rows[(composer < 0 ? rows.length : composer) - 1] ?? "";
  if (!action && (rows.some((row) => running_row.test(row)) || timed_working_row.test(status_row))) return "working";
  // A long command can push the approval heading out of view.
  if (menu && panel.some((row) => approval_option.test(row) || approval_prompt.test(row))) return "approval";
  if (action || confirm) return "other";

  // Only pair a composer with the next nonempty row. A model name
  // elsewhere in the transcript is not a sign the turn has finished.
  const footer = panel[0] ?? "";
  const status = /^\? for shortcuts\b/i.test(footer) || model_status.test(footer) || context_status.test(footer);
  if (composer >= 0 && (heading || status)) return "idle";
  if (notification || ready.test(heading)) return "idle";
  return rows.some((row) => ready.test(row) || /^(?:[•■] )?Conversation interrupted\b/i.test(row)) ? "idle" : "unknown";
}
