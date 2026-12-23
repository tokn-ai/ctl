import { useCallback, useId, useState } from "react";
import { createPortal } from "react-dom";
import { ActionMenu } from "../../components/ui/ActionMenu";
import { Icon } from "../../components/ui/Icon";
import type { DownloadDestination, DownloadProgress } from "../../lib/types";
import { useLocale } from "../i18n/LocaleContext";
import { transferValues } from "../i18n/transfer";

interface ButtonProps {
  disabled: boolean;
  downloading: boolean;
  on_download(destination: DownloadDestination): void;
}

export function DownloadButton({ disabled, downloading, on_download }: ButtonProps) {
  const { t } = useLocale();
  const label = downloading ? t("files.downloading") : t("files.download");
  const options = t("files.download_options");
  const menu_id = useId();
  const [menu, setMenu] = useState<{ trigger: HTMLButtonElement; focus: "first" | "last" } | null>(null);
  const close = useCallback(() => setMenu(null), []);
  return <div className="file-download">
    <button type="button" disabled={disabled} aria-label={label} title={t("files.download_default")}
      onClick={() => on_download("downloads")}>
      <Icon name="download" /><span className="file-preview-action-label">{label}</span>
    </button>
    <button type="button" disabled={disabled} aria-label={options} title={options} aria-haspopup="menu"
      aria-expanded={!!menu} aria-controls={menu ? menu_id : undefined}
      onClick={(event) => setMenu(menu ? null : { trigger: event.currentTarget, focus: "first" })}
      onKeyDown={(event) => {
        if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
        event.preventDefault();
        setMenu({ trigger: event.currentTarget, focus: event.key === "ArrowUp" ? "last" : "first" });
      }} />
    {menu && createPortal(<ActionMenu id={menu_id} class_name="file-preview-menu" label={options}
      trigger={menu.trigger} align="end" initial_focus={menu.focus} on_close={close} actions={[
        { icon: "download", title: t("files.download_default"), run: () => on_download("downloads") },
        { icon: "folder", title: t("files.download_folder"), run: () => on_download("choose_folder") },
      ]} />, document.body)}
  </div>;
}

export function DownloadStatus({ progress, on_cancel }: { progress: DownloadProgress | null; on_cancel(): void }) {
  const { locale, t } = useLocale();
  const total = progress?.total_bytes ?? 0;
  const written = progress?.bytes_written ?? 0;
  const amount = total > 0 ? t("transfer.amount", transferValues(written, total, locale)) : null;
  return <div className="file-preview-actions">
    <div className="file-download-progress">
      <div><span role="status">{t("files.downloading")}</span>{amount && <span>{amount}</span>}</div>
      <progress aria-label={t("files.download_progress")} aria-valuetext={amount ?? undefined}
        max={total || 1} value={total ? written : undefined} />
    </div>
    <button type="button" onClick={on_cancel}>{t("dialog.cancel")}</button>
  </div>;
}
