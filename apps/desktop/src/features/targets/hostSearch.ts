import type { ConnectionTarget, SshConnectionTarget, WorkspaceConnectionMethod, WorkspaceHost } from "../../lib/types";
import type { Locale } from "../i18n/messages";
import { targetLabel } from "./targets";

export function sshSearchText(target: SshConnectionTarget) {
  return [target.destination, target.hostname, target.ssh_config_alias].join(" ");
}

export function methodSearchText(method: WorkspaceConnectionMethod) {
  return [method.name, method.ssh_config_alias, sshSearchText(method.target)].join(" ");
}

export function hostSearchText(target: ConnectionTarget, host: WorkspaceHost | undefined, locale: Locale) {
  return [
    targetLabel(target, locale), host?.name,
    target.kind === "ssh" ? sshSearchText(target) : "",
    ...(host?.connection_methods.map(methodSearchText) ?? []),
  ].join(" ");
}
