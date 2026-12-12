import { memo, useEffect, useState } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { message, type DisplayText } from "../../features/i18n/messages";
import { localizedErrorText } from "../../lib/errors";
import { sessionArchive } from "../../lib/tauri";
import type { ArchivedTerminalInfo, ArchiveLineStyles, SessionArchive } from "../../lib/types";
import { InlineFeedback } from "../feedback/InlineFeedback";
import { ArchiveOutput } from "./ArchiveOutput";

// Each pane owns its pages. Changing the selection unmounts the old reader.
export const ArchivePane = memo(function ArchivePane({ archive, pane, deleting }: {
  archive: SessionArchive;
  pane?: ArchivedTerminalInfo;
  deleting: boolean;
}) {
  const { t, formatText } = useLocale();
  const [{ lines, styles, gap, next }, setOutput] = useState<{
    lines: string[];
    styles: ArchiveLineStyles[];
    gap: boolean;
    next: string | null;
  }>({
    lines: pane?.lines ?? [],
    styles: [],
    gap: pane?.history_gap ?? false,
    next: pane && !pane.lines.length ? "0" : null,
  });
  const [offset, setOffset] = useState(next);
  const [error, setError] = useState<DisplayText | null>(null);

  useEffect(() => {
    if (!pane || offset === null) return;
    let cancelled = false;
    const { host_key, session_id } = archive;
    void sessionArchive({ kind: "read", host_key, session_id, terminal_id: pane.terminal_id, offset })
      .then((response) => {
        if (cancelled) return;
        if (response.kind !== "output") {
          setError(message("archive.unexpected_output"));
          return;
        }
        setOutput((previous) => ({
          lines: [...previous.lines, ...response.lines],
          styles: [...previous.styles, ...(response.styles ?? []).map(({ line, spans }) => ({
            line: previous.lines.length + line, spans,
          }))],
          gap: previous.gap || response.history_gap,
          next: response.next_offset,
        }));
      })
      .catch((failure) => { if (!cancelled) setError(localizedErrorText(failure)); })
      .finally(() => { if (!cancelled) setOffset(null); });
    return () => { cancelled = true; };
  }, [archive, pane, offset]);

  const reading = offset !== null;
  const has_output = styles.length > 0 || lines.some((line) => line.trim().length > 0);
  return <>
    {gap && <InlineFeedback severity="warning">{t("archive.partial")}</InlineFeedback>}
    {error && <InlineFeedback>{formatText(error)}</InlineFeedback>}
    <pre className="archive-terminal" tabIndex={0} aria-label={t("archive.terminal_output")}>
      {has_output ? <ArchiveOutput lines={lines} styles={styles} />
        : reading ? t("archive.loading_output") : next ? t("archive.empty_output") : t("archive.no_output")}
    </pre>
    {next && (next !== "0" || error) && <button type="button" className="archive-action"
      disabled={reading || deleting} onClick={() => { setError(null); setOffset(next); }}>
      {reading ? t("archive.loading_more") : error ? t("archive.retry") : t("archive.more")}
    </button>}
  </>;
});
