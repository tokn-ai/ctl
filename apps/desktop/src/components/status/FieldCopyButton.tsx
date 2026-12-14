import { Icon } from "../ui/Icon";
import type { StatusField } from "./statusItems";

interface Props {
  field: StatusField;
  copied: boolean;
  on_copy(field: StatusField): void;
}

export function FieldCopyButton({ field, copied, on_copy }: Props) {
  if (!field.raw) return null;
  return <button type="button" title={field.copy_label} aria-label={field.copy_label}
    aria-description={field.raw}
    onClick={(event) => {
      event.currentTarget.focus({ preventScroll: true });
      on_copy(field);
    }}>
    <Icon name={copied ? "check" : "copy"} size={15} />
  </button>;
}
