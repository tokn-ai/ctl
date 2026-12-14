import { useMemo, useState } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { methodSearchText } from "../../features/targets/hostSearch";
import { methodEndpoint, methodRoute } from "../../features/targets/methodDetails";
import { connectionUnavailableLabel } from "../../features/targets/targets";
import { hostTarget } from "../../features/workspace/workspaceModel";
import { searchWithContext } from "../../lib/searchTerms";
import type { WorkspaceHost, WorkspaceSshGateway } from "../../lib/types";
import { SearchPicker } from "../commands/SearchPicker";
import { Icon } from "../ui/Icon";
import { SearchLabel } from "../ui/SearchLabel";
import "./hostPicker.css";

export interface MethodSelection {
  method_id: string;
  query: string;
  label: string;
}

interface Props {
  host: WorkspaceHost;
  hosts?: readonly WorkspaceHost[];
  gateways: readonly WorkspaceSshGateway[];
  previous?: MethodSelection;
  initial_query?: string;
  onSelect(choice: MethodSelection): void;
  onCancel(): void;
}

export function ConnectionMethodPicker({ host, hosts, gateways, previous, initial_query, onSelect, onCancel }: Props) {
  const { locale, t } = useLocale();
  const [query, setQuery] = useState(previous?.query ?? initial_query ?? "");
  const choices = useMemo(() => {
    const preferred = host.connection_methods.find((method) => method.method_id === host.preferred_method_id);
    const ordered = preferred
      ? [preferred, ...host.connection_methods.filter((method) => method !== preferred)]
      : host.connection_methods;
    return ordered.map((method) => {
      const target = hostTarget(host, gateways, method.method_id, hosts);
      const unavailable = target.kind === "ssh" && target.unavailable;
      const route = methodRoute(target.kind === "ssh" ? target : method.target, locale);
      const detail = [methodEndpoint(method), route].join(" · ");
      return {
        method, detail, preferred: method === preferred,
        unavailable: unavailable ? connectionUnavailableLabel(method, locale) : undefined,
      };
    });
  }, [host, gateways, hosts, locale]);

  const match = searchWithContext(query, ["alias"], locale);
  const results = choices.flatMap((choice) => {
    const { method, detail, preferred, unavailable } = choice;
    const badge = preferred ? t("host_connect.preferred") : undefined;
    const hits = match?.([method.name, detail, badge, unavailable], {
      alias: methodSearchText(method),
    });
    if (hits === null) return [];
    return [{ method, detail, badge, unavailable, terms: hits?.[0]?.terms }];
  });

  return <SearchPicker
    class_name="host-picker method-picker"
    title={t("host_connect.connect_to", { host: host.name })}
    search_label={t("host_connect.filter")}
    empty_label={t("host_connect.no_matches")}
    query={query}
    on_query={setQuery}
    items={results}
    item_key={({ method }) => method.method_id}
    item_disabled={({ unavailable }) => !!unavailable}
    initial_highlight_key={previous?.method_id}
    on_select={(method_id) => {
      const row = results.find(({ method }) => method.method_id === method_id);
      if (row && !row.unavailable) onSelect({ method_id, query, label: [row.method.name, row.detail].join(" · ") });
    }}
    on_dismiss={onCancel}
    render_option={({ method, detail, badge, unavailable, terms }, props) => {
      const label = [method.name, detail, badge, unavailable].filter(Boolean).join(" · ");
      const match = terms && t("host_picker.matched", { terms });
      return <button key={method.method_id} {...props} aria-label={label} title={label} aria-description={match}>
        <Icon name={unavailable ? "unplug" : "plug"} />
        <span className="host-picker-copy">
          <strong><SearchLabel text={method.name} query={query} /></strong>
          <small><SearchLabel text={detail} query={query} /></small>
          {match && <small className="host-picker-match">{match}</small>}
        </span>
        {badge && <span className="method-preferred"><SearchLabel text={badge} query={query} /></span>}
        {unavailable && <span className="method-unavailable">{unavailable}</span>}
        {props["aria-selected"] && <Icon name="return_left" />}
      </button>;
    }}
  />;
}
