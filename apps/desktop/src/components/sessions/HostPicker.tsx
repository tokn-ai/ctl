import { useState } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import type { ConnectionTarget, WorkspaceHost } from "../../lib/types";
import { SearchPicker } from "../commands/SearchPicker";
import { Icon } from "../ui/Icon";
import { SearchLabel } from "../ui/SearchLabel";
import { hostSelectorChoices } from "./hostChoices";
import "./hostPicker.css";

interface Props {
  title: string;
  description: string;
  error?: string | null;
  targets: readonly ConnectionTarget[];
  hosts?: readonly WorkspaceHost[];
  local_label?: string;
  onSelect(key: string): void;
  onCancel(): void;
}

export function HostPicker({ title, description, error, targets, hosts, local_label, onSelect, onCancel }: Props) {
  const { locale, t } = useLocale();
  const [query, setQuery] = useState("");
  const choices = hostSelectorChoices(targets, hosts, local_label, locale, query);
  return <SearchPicker
    class_name="host-picker"
    title={title}
    intro={<>
      <p className="quick-input-description">{description}</p>
      {error && <p className="quick-input-error" role="alert">{error}</p>}
    </>}
    search_label={t("host_picker.filter")}
    empty_label={t(query.trim() ? "host_picker.no_matches" : "host_picker.empty")}
    query={query}
    on_query={setQuery}
    items={choices}
    item_key={(choice) => choice.id}
    item_group={(choice) => choice.group}
    on_select={onSelect}
    on_dismiss={onCancel}
    render_option={({ id, label, detail, matched_terms }, props) => {
      const match = matched_terms && t("host_picker.matched", { terms: matched_terms });
      return <button key={id} {...props} aria-label={detail ? `${label} ${detail}` : label} aria-description={match}>
        <Icon name={id === "local" ? "monitor" : "server"} />
        <span className="host-picker-copy">
          <strong title={label}><SearchLabel text={label} query={query} /></strong>
          {detail && <small title={detail}><SearchLabel text={detail} query={query} /></small>}
          {match && <small className="host-picker-match">{match}</small>}
        </span>
        {props["aria-selected"] && <Icon name="chevron_right" />}
      </button>;
    }}
  />;
}
