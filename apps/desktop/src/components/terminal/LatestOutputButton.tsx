import { useSyncExternalStore } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import type { XtermRenderer } from "../../features/terminal/XtermRenderer";
import { Icon } from "../ui/Icon";
import "./LatestOutputButton.css";

interface LatestOutputButtonProps {
  renderer: Pick<XtermRenderer, "getReviewDistance" | "subscribeReviewDistance">;
  new_output: boolean;
  on_return(): void;
}

export function LatestOutputButton({ renderer, new_output, on_return }: LatestOutputButtonProps) {
  const { t } = useLocale();
  // Scrolling updates only the button. Keep the action and live region stable.
  const rows = useSyncExternalStore(renderer.subscribeReviewDistance, renderer.getReviewDistance);
  const distance = !new_output && rows > 0 ? t("terminal.review_distance", { rows }) : undefined;
  const text = distance ?? t(new_output ? "terminal.new_output" : "terminal.latest_output");
  const action = t("terminal.return_to_latest_output");
  return (
    <>
      <button
        className="terminal-latest-output"
        type="button"
        aria-label={new_output ? t("terminal.return_to_new_output") : action}
        aria-description={distance}
        title={action}
        data-new-output={new_output || undefined}
        onClick={on_return}
      >
        <Icon name="chevron_down" size={14} />
        <span>{text}</span>
      </button>
      <span className="terminal-latest-output-announcement" role="status" aria-atomic="true">
        {new_output ? text : null}
      </span>
    </>
  );
}
