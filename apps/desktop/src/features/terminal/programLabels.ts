import type { ProgramStatus } from "../../lib/types";
import { translate, type Locale } from "../i18n/messages";
import { extensions } from "./extensions";
import { nativeActivity, primaryStatus, programDetail, programName, type ProgramActivity } from "./programStatus";

export function activeProgramLabel(activity: ProgramActivity, locale: Locale) {
  const name = activity.name || translate(locale, "tabs.activity_program");
  if (activity.kind === "attention") {
    return translate(locale, `tabs.activity_attention_${activity.reason}`, { name });
  }
  if (activity.kind === "progress" && activity.percent !== null) {
    return translate(locale, "tabs.activity_progress", { name, percent: activity.percent });
  }
  return translate(locale, "tabs.activity_running", { name });
}

/** The focused pane can show a retained result even after its unread dot is gone. */
export function paneProgramLabel(status: ProgramStatus | undefined, locale: Locale) {
  const record = primaryStatus(status);
  if (!record) return;
  const activity = nativeActivity(record, extensions);
  if (activity) return [activeProgramLabel(activity, locale), activity.detail].filter(Boolean).join(" · ");
  const name = programName(record, extensions) || translate(locale, "tabs.activity_program");
  return [translate(locale, `tabs.activity_${record.state}`, { name }), programDetail(record)].filter(Boolean).join(" · ");
}
