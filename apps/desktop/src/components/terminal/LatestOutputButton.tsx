import { useLocale } from "../../features/i18n/LocaleContext";
import { Icon } from "../ui/Icon";
import "./LatestOutputButton.css";

interface LatestOutputButtonProps {
  new_output: boolean;
  on_return(): void;
}

export function LatestOutputButton({ new_output, on_return }: LatestOutputButtonProps) {
  const { t } = useLocale();
  const text = t(new_output ? "terminal.new_output" : "terminal.latest_output");
  const action = t("terminal.return_to_latest_output");
  return (
    <>
      <button
        className="terminal-latest-output"
        type="button"
        aria-label={new_output ? t("terminal.return_to_new_output") : action}
        title={new_output ? action : undefined}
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
