import type { SshConnectionTarget, WorkspaceConnectionMethod } from "../../lib/types";
import { translate, type Locale } from "../i18n/messages";

export function methodEndpoint(method: WorkspaceConnectionMethod): string {
  const target = method.target;
  const hostname = target.hostname ?? target.destination;
  const address = hostname.includes(":") ? `[${hostname}]` : hostname;
  return `${target.user ? `${target.user}@` : ""}${address}${target.port ? `:${target.port}` : ""}`;
}

export function methodRoute(target: SshConnectionTarget, locale: Locale): string {
  const gateways = target.gateways?.map(({ name }) => name).filter(Boolean);
  if (gateways?.length) return translate(locale, "host_connect.via", { route: gateways.join(" → ") });
  if (target.vpn_connection_id) return translate(locale, "host_connect.vpn");
  const steps = target.gateway_route?.length;
  return steps ? translate(locale, "host_settings.steps", { count: steps }) : translate(locale, "host_settings.direct");
}
