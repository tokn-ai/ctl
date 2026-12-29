import { useLocale } from "../../features/i18n/LocaleContext";
import { endpoint, type PortRow } from "../../features/portForwarding/portRows";
import { portForwardProtocolLabel } from "../../features/portForwarding/protocol";
import { useStatusCopy } from "../status/useStatusCopy";
import { Icon } from "../ui/Icon";
import { PortLastUsed, RemoteListener } from "./PortActivity";

export function PortSummary({ row, now_ms, selected, onClick }: {
  row: PortRow;
  now_ms: number;
  selected?: boolean;
  onClick(): void;
}) {
  const { t } = useLocale();
  const { forward, state, remote: listener } = row;
  const remote = endpoint(forward.remote_host, forward.remote_port);
  const local = endpoint(forward.bind_address, forward.local_port);
  const samePort = forward.local_port === forward.remote_port && ["localhost", "127.0.0.1", "::1"].includes(forward.remote_host);
  const listenerWarning = state === "active" && (listener?.state === "not_listed" || listener?.state === "partial");
  return <button className="port-summary" type="button" onClick={onClick}
    aria-current={selected} title={t("ports.manage_forward", { name: forward.name })}>
    <span className="port-summary-line" data-listener-warning={listenerWarning || undefined}>
      <strong title={forward.name}>{forward.name}</strong>
      {listenerWarning ? <RemoteListener remote={listener} />
        : <span className={`port-state ${state}`}>{t(`ports.${state}`)}</span>}
    </span>
    <span className="port-summary-line port-route" title={`${local} → ${remote}`}>
      <code>{samePort && <span className="port-loopback">{local.slice(0, local.lastIndexOf(":") + 1)}</span>}{forward.local_port}</code>
      {!samePort && <><Icon name="arrow_right" size={12} /><code>{forward.remote_port}</code></>}
      <small>{portForwardProtocolLabel(forward.protocol)}</small>
      <PortLastUsed row={row} now_ms={now_ms} />
    </span>
  </button>;
}

export function LocalAddress({ row }: { row: PortRow }) {
  const { t } = useLocale();
  const copy = useStatusCopy();
  const { forward } = row;
  const raw = endpoint(forward.bind_address, forward.local_port);
  const field = { raw, name: forward.forward_id };
  const feedback = copy.resultFor(field);
  return <div className="port-address">
    <code>{raw}</code>
    <button className="icon-button" type="button" onClick={() => void copy.copy(field)}
      aria-label={t("ports.copy_address", { address: raw })} title={t("ports.copy_address", { address: raw })}>
      <Icon name={feedback === "status.copied" ? "check" : "copy"} size={15} />
    </button>
    {feedback && <small role="status">{t(feedback)}</small>}
  </div>;
}
