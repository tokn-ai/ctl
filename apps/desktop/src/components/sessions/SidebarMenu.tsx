import { useId } from "react";
import { createPortal } from "react-dom";
import { ActionMenu, type MenuAction } from "../ui/ActionMenu";
import type { useActionMenu } from "../ui/useActionMenu";
import { Icon } from "../ui/Icon";
import { preventMiddleAutoscroll } from "../tabs/closeOnMiddleClick";

interface Props {
  menu: ReturnType<typeof useActionMenu>;
  label: string;
  actions(): MenuAction[];
}

export function SidebarMenu({ menu, label, actions }: Props) {
  const id = useId();
  const { trigger, disabled, context_actions, dismiss, toggle } = menu;
  return <>
    <button
      {...context_actions}
      className="session-action session-menu-trigger"
      type="button"
      aria-label={label}
      title={label}
      aria-haspopup="menu"
      aria-controls={trigger ? id : undefined}
      aria-expanded={!!trigger}
      onMouseDown={preventMiddleAutoscroll}
      onClick={toggle}
      disabled={disabled}
    >
      <Icon name="more" />
    </button>
    {/* The list clips its children and has sticky headings above the rows. */}
    {trigger && createPortal(
      <ActionMenu id={id} label={label} class_name="session-menu" trigger={trigger}
        anchor={trigger.closest<HTMLElement>(".host-group-header, .session-row")} align="end"
        actions={actions()} on_close={dismiss} />,
      document.body,
    )}
  </>;
}
