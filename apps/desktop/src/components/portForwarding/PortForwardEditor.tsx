import { useCallback, useEffect, useId, useRef, useState } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";
import { message, type DisplayText } from "../../features/i18n/messages";
import { endpoint } from "../../features/portForwarding/portRows";
import { portForwardProtocolLabel } from "../../features/portForwarding/protocol";
import { errorCode, localizedErrorText } from "../../lib/errors";
import { checkLocalPort, listRemoteListeners } from "../../lib/tauri";
import type { PortForwardProtocol, PortForwardTarget, TcpListener, WorkspacePortForward } from "../../lib/types";
import { InlineFeedback } from "../feedback/InlineFeedback";
import { Icon } from "../ui/Icon";
import "./portEditor.css";

export interface PortDraft {
  forward_id: string;
  local_port: string;
  remote_port: string;
  remote_host: string;
  name: string;
  protocol: PortForwardProtocol;
}

interface Props {
  draft?: PortDraft;
  target: PortForwardTarget;
  forward?: WorkspacePortForward;
  paused?: boolean;
  onSave(forward: WorkspacePortForward, start: boolean): Promise<void>;
  onCancel?(): void;
  onUpdateAgent(draft: PortDraft): void;
  onDiscover(): Promise<PortForwardTarget>;
}

type Discovery =
  | { state: "scanning" }
  | { state: "update" }
  | { state: "error"; detail: DisplayText }
  | { state: "ready"; listeners: TcpListener[]; warnings: string[] };

function listenerScope(address: string) {
  if (address === "127.0.0.1" || address === "::1") return "ports.scope_loopback";
  if (address === "0.0.0.0" || address === "::") return "ports.scope_all";
  return "ports.scope_specific";
}

function ListenerPicker({ onDiscover, onUpdateAgent, onChoose }: Pick<Props, "onDiscover"> & {
  onUpdateAgent(): void;
  onChoose(listener: TcpListener): void;
}) {
  const { t, formatText } = useLocale();
  const id = useId();
  const [scan, setScan] = useState<Discovery | null>(null);
  const generation = useRef(0);
  const trigger = useRef<HTMLButtonElement>(null);
  useEffect(() => () => { generation.current++; }, []);

  function close() {
    generation.current++;
    setScan(null);
    trigger.current?.focus();
  }

  async function discover() {
    const current = ++generation.current;
    setScan({ state: "scanning" });
    try {
      const verified = await onDiscover();
      if (generation.current !== current || verified.kind !== "ssh") return;
      const { listeners, warnings } = await listRemoteListeners(verified);
      if (generation.current !== current) return;
      const sorted = [...listeners].sort((a, b) => a.port - b.port || a.bind_address.localeCompare(b.bind_address)
        || (a.protocol ?? "tcp").localeCompare(b.protocol ?? "tcp"));
      setScan({ state: "ready", listeners: sorted, warnings });
    } catch (failure) {
      if (generation.current !== current) return;
      setScan(errorCode(failure) === "ctl_agent_update_required"
        ? { state: "update" } : { state: "error", detail: localizedErrorText(failure) });
    }
  }

  return <div className="port-editor-picker" onKeyDown={(event) => {
    if (event.key === "Escape" && scan && !event.nativeEvent.isComposing) {
      event.preventDefault();
      event.stopPropagation();
      close();
    }
  }}>
    <button type="button" className="port-editor-discover" ref={trigger}
      aria-expanded={!!scan} aria-controls={scan ? id : undefined}
      onClick={scan ? close : () => void discover()}>
      {t(scan ? "ports.hide_listeners" : "ports.pick_listener")}
      <Icon name={scan ? "chevron_up" : "chevron_down"} size={13} />
    </button>
    {scan && <section className="port-editor-listeners" id={id} aria-label={t("ports.remote_listeners")}>
      {scan.state === "scanning" && <span role="status">{t("ports.scanning")}</span>}
      {scan.state === "error" && <InlineFeedback action={{ label: t("ports.retry_listeners"), on_click: discover }}>
        {formatText(scan.detail)}
      </InlineFeedback>}
      {scan.state === "update" && <InlineFeedback severity="warning"
        action={{ label: t("ports.update_remote"), on_click: onUpdateAgent }}>
        {t("ports.remote_update_hint")}
      </InlineFeedback>}
      {scan.state === "ready" && <>
        <header>
          <span>{t(scan.listeners.length ? "ports.remote_listeners" : "ports.no_listeners")}</span>
          <button type="button" onClick={() => void discover()}>{t("ports.refresh")}</button>
        </header>
        {scan.listeners.map((listener) => {
          const { bind_address, port, protocol } = listener;
          const address = endpoint(bind_address, port);
          return <button key={`${protocol ?? "tcp"}:${address}`} type="button"
            onClick={() => { close(); onChoose(listener); }}>
            <code>{address}</code>
            <span>{portForwardProtocolLabel(protocol)}</span>
            <small>{t(listenerScope(bind_address))}</small>
          </button>;
        })}
        {scan.warnings.map((warning) => <InlineFeedback key={warning} severity="warning">{warning}</InlineFeedback>)}
      </>}
    </section>}
  </div>;
}

function portNumber(raw: string) {
  const port = Number(raw);
  return /^\d+$/u.test(raw) && port > 0 && port <= 65535 ? port : null;
}

function useBinding(port: number | null, protocol: PortForwardProtocol) {
  const [state, setState] = useState<"available" | "in_use" | "failed" | null>(null);
  const generation = useRef(0);
  const check = useCallback(async () => {
    if (!port) return false;
    const current = ++generation.current;
    setState(null);
    try {
      const result = await checkLocalPort(port, protocol);
      if (generation.current !== current) return false;
      setState(result.available ? "available" : "in_use");
      return result.available;
    } catch {
      if (generation.current === current) setState("failed");
      return false;
    }
  }, [port, protocol]);
  useEffect(() => {
    setState(null);
    if (!port) return;
    const current = generation.current;
    const timer = window.setTimeout(() => {
      if (generation.current === current) void check();
    }, 200);
    return () => {
      generation.current++;
      window.clearTimeout(timer);
    };
  }, [port, check]);
  return { binding: state, check };
}

export function PortForwardEditor({ target, forward, draft, paused, onSave, onCancel, onUpdateAgent, onDiscover }: Props) {
  const { t, formatText } = useLocale();
  const tcpOnly = target.kind === "ssh" && target.remote_platform === "windows";
  const offline = (target.kind === "ssh" && !!target.unavailable) || paused;
  const canDiscover = target.kind === "ssh" && !offline && !tcpOnly && !/^Win/i.test(navigator.platform);
  const [forward_id] = useState(() => draft?.forward_id ?? forward?.forward_id ?? crypto.randomUUID());
  const [remote_port, setRemotePort] = useState(draft?.remote_port ?? (forward ? String(forward.remote_port) : ""));
  const [remote_host, setRemoteHost] = useState(draft?.remote_host ?? forward?.remote_host ?? "127.0.0.1");
  const [protocol, setProtocol] = useState<PortForwardProtocol>(tcpOnly ? "tcp" : draft?.protocol ?? forward?.protocol ?? "tcp");
  const [local_port, setLocalPort] = useState(draft?.local_port ?? (forward ? String(forward.local_port) : ""));
  const [name, setName] = useState(draft?.name ?? forward?.name ?? "");
  const [error, setError] = useState<{ field?: string; detail: DisplayText } | null>(null);
  const [action, setAction] = useState<"start" | "save" | null>(null);
  const saving = action !== null;
  const submitting = useRef(false);
  const mounted = useRef(true);
  const form = useRef<HTMLFormElement>(null);
  const error_id = useId();
  const remote = portNumber(remote_port.trim());
  const local = local_port.trim() ? portNumber(local_port.trim()) : remote;
  const suggested_name = remote ? t("ports.port_name", { port: String(remote) }) : "";
  const { binding, check } = useBinding(local, protocol);

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  function choose({ bind_address, port, protocol }: TcpListener) {
    setRemoteHost(bind_address === "0.0.0.0" ? "127.0.0.1" : bind_address === "::" ? "::1" : bind_address);
    setRemotePort(String(port));
    setProtocol(protocol ?? "tcp");
    setError(null);
    form.current?.querySelector<HTMLInputElement>('[name="local_port"]')?.focus();
  }

  function fieldProps(field: string) {
    const invalid = error?.field === field;
    return { name: field, "aria-invalid": invalid, "aria-describedby": invalid ? error_id : undefined };
  }

  function invalid(field: string, key: string) {
    setError({ field, detail: message(key) });
    form.current?.querySelector<HTMLInputElement>(`[name="${field}"]`)?.focus();
  }

  async function save(start: boolean) {
    if (submitting.current || (start && (offline || binding === "in_use"))) return;
    const host = remote_host.trim();
    const title = name.trim() || suggested_name;
    const encoder = new TextEncoder();
    if (!remote) return invalid("remote_port", "ports.enter_port");
    if (!host || /[\p{Cc}\s]/u.test(host) || encoder.encode(host).length > 255) return invalid("remote_host", "ports.invalid_host");
    if (!local) return invalid("local_port", "ports.enter_port");
    if (/\p{Cc}/u.test(title) || encoder.encode(title).length > 128) return invalid("name", "ports.invalid_name");
    if (!target.host_id) return setError({ detail: message("ports.host_missing") });

    submitting.current = true;
    setAction(start ? "start" : "save");
    setError(null);
    try {
      if (start && binding !== "available" && !(await check())) return;
      await onSave({
        forward_id, host_id: target.host_id, name: title, protocol,
        bind_address: "127.0.0.1", local_port: local, remote_host: host, remote_port: remote, enabled: false,
      }, start);
    } catch (failure) {
      if (mounted.current) setError({ detail: localizedErrorText(failure) });
    } finally {
      submitting.current = false;
      if (mounted.current) setAction(null);
    }
  }

  return <form className="port-editor" ref={form} noValidate autoComplete="off"
    onChange={() => setError(null)} onSubmit={(event) => { event.preventDefault(); void save(true); }}>
    <fieldset disabled={saving}>
      <div className="port-editor-section">
        <strong>{t("ports.remote_service")}</strong>
        {canDiscover && <ListenerPicker onDiscover={onDiscover} onChoose={choose}
          onUpdateAgent={() => onUpdateAgent({ forward_id, remote_port, remote_host, protocol, local_port, name })} />}
      </div>
      <div className="port-editor-fields">
        <label>{t("ports.remote_port")}
          <input {...fieldProps("remote_port")} inputMode="numeric" required autoFocus placeholder="5432"
            value={remote_port} onChange={(event) => setRemotePort(event.target.value)} />
        </label>
        <label>{t("ports.remote_host")}
          <input {...fieldProps("remote_host")} spellCheck={false} required
            value={remote_host} onChange={(event) => setRemoteHost(event.target.value)} />
        </label>
        <label>{t("ports.protocol")}
          <select disabled={tcpOnly} value={protocol} onChange={(event) => setProtocol(event.target.value as PortForwardProtocol)}>
            <option value="tcp">TCP</option>
            {!tcpOnly && <>
              <option value="udp">UDP</option>
              <option value="any">{t("ports.any_protocol")}</option>
            </>}
          </select>
        </label>
      </div>
      {target.kind === "local_wsl" && protocol !== "tcp" && (
        <InlineFeedback severity="info">{t("ports.wsl_udp_agent")}</InlineFeedback>
      )}
      <div className="port-editor-section">
        <strong>{t("ports.this_computer")}</strong>
        <span role="status" className="port-editor-binding" data-state={binding}>
          {local && binding !== "failed" && binding !== "in_use" && t(`ports.${binding ?? "checking"}`)}
        </span>
      </div>
      <div className="port-editor-fields">
        <label>{t("ports.local_port")}
          <input {...fieldProps("local_port")} inputMode="numeric"
            placeholder={remote ? String(remote) : t("ports.same_as_remote")}
            value={local_port} onChange={(event) => setLocalPort(event.target.value)} />
        </label>
        <div className="port-editor-address">
          <span>{t("ports.local_address")}</span>
          <code>{local ? endpoint("127.0.0.1", local) : "127.0.0.1"}</code>
        </div>
      </div>
      {binding === "in_use" && <InlineFeedback severity="warning"
        action={{ label: t("ports.refresh"), on_click: () => void check() }}>
        {t("ports.local_port_in_use", { port: String(local) })}
      </InlineFeedback>}
      {binding === "failed" && <InlineFeedback severity="warning">{t("ports.check_failed")}</InlineFeedback>}
      <label className="port-editor-name">
        <span>{t("ports.name")} <small>{t("ports.optional")}</small></span>
        <input {...fieldProps("name")} aria-label={t("ports.name")} value={name}
          placeholder={suggested_name || t("ports.example_name")} onChange={(event) => setName(event.target.value)} />
      </label>
    </fieldset>
    {error && <div id={error_id}><InlineFeedback>{formatText(error.detail)}</InlineFeedback></div>}
    {paused && <InlineFeedback severity="warning">{t("ports.connect_first")}</InlineFeedback>}
    <footer className="port-actions">
      {onCancel && <button type="button" disabled={saving} onClick={onCancel}>{t("ports.cancel")}</button>}
      <button type="button" disabled={saving} onClick={() => void save(false)}>
        {t(action === "save" ? "ports.saving" : "ports.save_stopped")}
      </button>
      <button type="submit" className="port-primary" disabled={saving || offline || binding === "in_use"}>
        {t(action === "start" ? "ports.saving" : "ports.save_start")}
      </button>
    </footer>
  </form>;
}
