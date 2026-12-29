// Status-bar text for an OpenSSH certificate's validity (docs/design.md, "Authentication").

export type CertLevel = "ok" | "warn" | "error";
export type CertStatus = { text: string; level: CertLevel; title: string };

const HOUR = 3600;
const DAY = 24 * HOUR;

const pad = (n: number) => String(n).padStart(2, "0");

/** `utc` makes the text independent of the machine's time zone (demo recordings). */
export function certStatus(validUntil: number, nowMs: number, utc = false): CertStatus {
  const d = new Date(validUntil * 1000);
  const hh = utc ? d.getUTCHours() : d.getHours();
  const mm = utc ? d.getUTCMinutes() : d.getMinutes();
  const time = `${pad(hh)}:${pad(mm)}`;
  const date = d.toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric", timeZone: utc ? "UTC" : undefined });
  const left = validUntil - Math.floor(nowMs / 1000);
  if (left <= 0) {
    return { text: left > -DAY ? `Cert expired ${time}` : `Cert expired ${date}`, level: "error", title: `The certificate expired on ${date} at ${time}. New logins with it will be refused.` };
  }
  const text = left > DAY ? `Cert valid until ${date}` : `Cert valid until ${time}`;
  return { text, level: left < HOUR ? "warn" : "ok", title: `The login certificate is valid until ${date} at ${time}.` };
}
