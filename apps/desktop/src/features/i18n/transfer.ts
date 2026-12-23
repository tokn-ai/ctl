import { formatter, type Locale } from "./messages";

export function formatBytes(bytes: number, locale: Locale): string {
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  let value = Math.max(0, bytes);
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${formatter(locale).formatNumber(value, { maximumFractionDigits: unit === 0 ? 0 : 1 })} ${units[unit]}`;
}

export function transferValues(received: number, total: number, locale: Locale) {
  return {
    received: formatBytes(received, locale),
    total: formatBytes(total, locale),
    percent: formatter(locale).formatNumber(Math.floor(received / total * 100) / 100, { style: "percent" }),
  };
}
