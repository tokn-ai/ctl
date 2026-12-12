import { createPortal } from "react-dom";
import { useLocale } from "../../features/i18n/LocaleContext";
import { ActionMenu } from "../ui/ActionMenu";
import { Icon, type IconName } from "../ui/Icon";
import "./SessionMenu.css";

interface Props {
  id: string;
  label: string;
  trigger: HTMLButtonElement;
  tab_open: boolean;
  on_close(): void;
  on_tab(): void;
  on_remove(): void;
  on_terminate(): void;
}

export function SessionMenu({ id, label, trigger, tab_open, on_close, on_tab, on_remove, on_terminate }: Props) {
  const { t } = useLocale();

  function item(icon: IconName, title: string, detail: string, action: () => void) {
    return (
      <button type="button" role="menuitem" tabIndex={-1} aria-label={title} aria-description={detail}
        onClick={() => {
          on_close();
          trigger.focus({ preventScroll: true });
          action();
        }}
      >
        <Icon name={icon} size={15} />
        <span>{title}<small>{detail}</small></span>
      </button>
    );
  }

  // The list clips its children and has sticky headings above the rows.
  return createPortal(
    <ActionMenu id={id} label={label} class_name="session-menu" trigger={trigger} align="end" on_close={on_close}>
      {tab_open
        ? item("close", t("sidebar.close_tab"), t("sidebar.close_tab_hint"), on_tab)
        : item("terminal", t("sidebar.open_tab"), t("sidebar.open_tab_hint"), on_tab)}
      {item("minus", t("sidebar.remove_session"), t("sidebar.remove_session_hint"), on_remove)}
      <div role="separator" />
      {item("stop", t("sidebar.terminate_session"), t("sidebar.terminate_session_hint"), on_terminate)}
    </ActionMenu>,
    document.body,
  );
}
