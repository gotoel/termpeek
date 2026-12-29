import { clockHms, DEMO_MODE } from "../demoMode";
import type { EnvTag as Env } from "../ipc/types";

const ENV_LABEL: Record<NonNullable<Env>, [string, string]> = {
  production: ["production", "prod"],
  staging: ["staging", "stg"],
  dev: ["dev", "dev"],
};

export function EnvTag({ env, short }: { env: Env; short?: boolean }) {
  if (!env) return null;
  const [long, s] = ENV_LABEL[env];
  return <span className={`env-tag env-${env}`}>{short ? s : long}</span>;
}

export function formatBytes(n: number | null | undefined): string {
  if (n === null || n === undefined) return "";
  if (n < 1024) return `${n} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${units[i]}`;
}

export function formatTime(unix: number | null): string {
  if (!unix) return "";
  // Absolute, never relative to today, so the same listing always reads the same.
  const d = new Date(unix * 1000);
  return `${d.toLocaleDateString("en-US", { month: "short", day: "numeric", timeZone: DEMO_MODE ? "UTC" : undefined })} ${clockHms(unix * 1000).slice(0, 5)}`;
}

export function formatMode(mode: number | null): string {
  if (mode === null) return "";
  const t = (mode & 0o170000) === 0o040000 ? "d" : (mode & 0o170000) === 0o120000 ? "l" : "-";
  const bits = "rwxrwxrwx";
  let s = t;
  for (let i = 0; i < 9; i++) s += mode & (1 << (8 - i)) ? bits[i] : "-";
  return s;
}

export function formatDuration(ms: number): string {
  const m = Math.floor(ms / 60000);
  if (m < 1) return "just now";
  if (m < 60) return `${m} min`;
  const h = Math.floor(m / 60);
  return `${h} h ${m % 60} min`;
}
