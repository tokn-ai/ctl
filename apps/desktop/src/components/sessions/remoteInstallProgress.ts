import { translate, type Locale } from "../../features/i18n/messages";
import { formatBytes, transferValues } from "../../features/i18n/transfer";
import type { RemoteAgentInstallProgress } from "../../lib/types";
import type { QuickInputMode } from "../commands/QuickInput";

export function remoteInstallProgressMode(
  state: RemoteAgentInstallProgress | null,
  locale: Locale = "en",
): Extract<QuickInputMode, { kind: "progress" }> {
  const phase = state?.phase ?? "detecting_platform";
  const transferring = phase === "transferring";
  const downloading = phase === "downloading_bundle";
  const cached_upload = phase === "upload_cached_updater" || phase === "upload_cached_runtime";
  const file_name = state?.file_name;
  const total = state?.total_bytes ?? 0;
  const received = Math.min(total, Math.max(0, state?.transferred_bytes ?? 0));
  const has_transfer = total > 0 && (downloading || cached_upload || ["transferring", "extracting", "checking", "activating", "complete"].includes(phase));
  const message = file_name && ["transferring", "extracting", "checking", "downloading_bundle"].includes(phase)
    ? translate(locale, `remote_install.file_${phase}`, { filename: file_name })
    : translate(locale, `remote_install.${phase}`);
  let detail: string | undefined;
  if (downloading && state?.transferred_bytes) detail = formatBytes(state.transferred_bytes, locale);
  if (["preparing_bundle", "building_bundle", "checking_bundle"].includes(phase)) detail = file_name ?? undefined;
  if (has_transfer) {
    const values = transferValues(received, total, locale);
    detail = transferring
      ? translate(locale, "remote_install.transfer_rate", { ...values, rate: formatBytes(state?.bytes_per_second ?? 0, locale) })
      : translate(locale, downloading || cached_upload ? "transfer.amount" : "remote_install.transfer_complete", values);
  }
  return {
    kind: "progress",
    message,
    progress: phase === "reused" ? undefined : {
      label: message,
      max: Math.max(1, total),
      value: has_transfer ? received : undefined,
    },
    detail,
  };
}
