import type { Forward, Session, Settings } from "../types";
import type { FsSpec } from "./fakeFs";
import { DEMO_MODE } from "../../demoMode";
import { DEFAULT_SETTINGS } from "../../state/settings";

// Canned data for the in-browser mock backend. Ids are fixed strings so the
// tests can refer to them; the real backend mints UUIDs.

const fwd = (id: string, f: Omit<Forward, "id">): Forward => ({ id, ...f });

const base = {
  port: 22,
  user: "deploy",
  auth: { kind: "agent" } as const,
  jump: [] as string[],
  forwards: [] as Forward[],
  followCwd: true,
  x11: false,
  agentForward: false,
  legacyAlgos: false,
};

export const MOCK_SESSIONS: Session[] = [
  {
    ...base,
    id: "s-bastion-eu",
    name: "bastion-eu",
    folder: "Production",
    host: "bastion.eu.corp.example",
    env: "production",
    forwards: [fwd("f-socks", { kind: "dynamic", bindHost: "127.0.0.1", bindPort: 1080, autoStart: false })],
  },
  {
    ...base,
    id: "s-app-prod-01",
    name: "app-prod-01",
    folder: "Production",
    host: "10.20.1.11",
    env: "production",
    jump: ["s-bastion-eu"],
    auth: { kind: "key", keyPath: "~/.ssh/id_ed25519" },
    forwards: [
      fwd("f-pg", { kind: "local", bindHost: "127.0.0.1", bindPort: 5432, targetHost: "app-db-01", targetPort: 5432, autoStart: true }),
      fwd("f-graf", { kind: "local", bindHost: "127.0.0.1", bindPort: 3000, targetHost: "grafana.internal", targetPort: 3000, autoStart: false }),
      fwd("f-web", { kind: "local", bindHost: "127.0.0.1", bindPort: 80, targetHost: "localhost", targetPort: 8080, autoStart: false }),
    ],
  },
  { ...base, id: "s-app-prod-02", name: "app-prod-02", folder: "Production", host: "10.20.1.12", env: "production", jump: ["s-bastion-eu"] },
  { ...base, id: "s-db-prod-01", name: "db-prod-01", folder: "Production", host: "10.20.2.21", env: "production", auth: { kind: "password" } },
  {
    ...base,
    id: "s-db-staging-02",
    name: "db-staging-02",
    folder: "Staging",
    host: "10.30.2.22",
    env: "staging",
    auth: { kind: "interactive" },
    forwards: [fwd("f-redis", { kind: "local", bindHost: "127.0.0.1", bindPort: 6379, targetHost: "redis.staging", targetPort: 6379, autoStart: false })],
  },
  { ...base, id: "s-app-staging-01", name: "app-staging-01", folder: "Staging", host: "10.30.1.11", env: "staging" },
  {
    ...base,
    id: "s-queue-staging-01",
    name: "queue-staging-01",
    folder: "Staging",
    host: "10.30.3.14",
    env: "staging",
    auth: { kind: "key", keyPath: "~/.ssh/staging_rsa" },
  },
  { ...base, id: "s-dev-box", name: "dev-box-lena", folder: "Dev", host: "10.40.1.11", user: "lena", env: "dev", auth: { kind: "password" } },
  // followCwd switched off: its panes do not track the terminal folder.
  { ...base, id: "s-ci-03", name: "ci-runner-03", folder: "Dev", host: "10.40.2.3", user: "ci", env: "dev", followCwd: false },
  // Authenticates with an OpenSSH certificate that expires soon (the mock reports 40 minutes left).
  {
    ...base,
    id: "s-cert-gw",
    name: "cert-gateway",
    folder: "Dev",
    host: "10.40.9.9",
    user: "ops",
    env: "dev",
    auth: { kind: "key", keyPath: "~/.ssh/id_ed25519", certPath: "~/.ssh/id_ed25519-cert.pub" },
  },
  { ...base, id: "s-old-nas", name: "old-nas", folder: "Dev", host: "192.168.1.20", user: "admin", env: "dev", legacyAlgos: true },
];

/** Seconds of validity the mock certificate has left when the connection is made. */
export const MOCK_CERT_SECONDS_LEFT = 40 * 60;

/** First-connect prompt flow per session (the mock remembers it was answered). */
export const MOCK_FIRST_CONNECT: Record<string, "hostKeyUnknown" | "password" | "passphrase" | "interactive" | "hostKeyChanged"> = {
  "s-bastion-eu": "hostKeyUnknown",
  "s-db-prod-01": "password",
  "s-dev-box": "password",
  "s-db-staging-02": "interactive",
  "s-queue-staging-01": "passphrase",
  "s-old-nas": "hostKeyChanged",
};

export const MOCK_SETTINGS: Settings = {
  ...DEFAULT_SETTINGS,
  folderStyles: { Production: { icon: "star", color: "orange" }, Staging: { icon: "containers", color: "blue" }, Dev: { icon: "flask", color: "green" } },
};

export function remoteFsSpec(user: string): FsSpec {
  return {
    home: {
      [user]: {
        ".bashrc": "# ~/.bashrc\nexport PS1='\\u@\\h:\\w\\$ '\n",
        ".profile": 807,
        "notes.md": "Deploy notes\n- rotate logs on Fridays\n- see https://wiki.example.com/runbooks/app for runbooks\n",
        scripts: { "warm-cache.sh": "#!/bin/sh\necho warming\n", "rotate.sh": 412 },
        ...(DEMO_MODE ? {} : { "<b>not-bold</b>.txt": "This file name contains markup and must render as plain text.\n" }),
      },
    },
    srv: {
      app: {
        releases: {
          "2026-12-16-1530": { "app.jar": 88604311, "REVISION": "4f2c9a1\n" },
          "2026-12-18-0912": {
            bin: { "start.sh": 820, "stop.sh": 512 },
            config: { "production.yml": 3120, "logging.yml": 940 },
            public: { "index.html": 2210, "favicon.ico": 4286 },
            "app.jar": 88710023,
            ".env.production": 412,
            "REVISION": "9f3c2e1 release/2026.12.18 (tag v4.18.2)\n",
            "docker-compose.yml": 1843,
            "healthcheck.sh": "#!/bin/sh\ncurl -fsS http://localhost:8080/healthz\n",
            "release.json": '{ "version": "4.18.2" }\n',
          },
          current: { link: "/srv/app/releases/2026-12-18-0912" },
        },
        shared: { log: { "app.log": 18234112, "app.log.1": 52428800 } },
      },
    },
    var: {
      log: {
        app: { "production.log": 9123441, "production.log.1.gz": 2210331, "web.log": 422113 },
        "syslog": 1203344,
        "auth.log": 88123,
      },
    },
    etc: { "hostname": "app\n", "os-release": 'NAME="Ubuntu"\nVERSION="24.04.1 LTS (Noble Numbat)"\n', nginx: { "nginx.conf": 2443 } },
    tmp: {},
  };
}

export const LOCAL_FS_SPEC: FsSpec = {
  home: { you: { Downloads: { "report.pdf": 482113, "notes.txt": "local notes\n" }, projects: { termpeek: {} } } },
  tmp: {},
};

export const MOCK_LOCAL_SHELLS = [
  { id: "ls-bash", name: "bash", path: "/bin/bash" },
  { id: "ls-zsh", name: "zsh", path: "/usr/bin/zsh" },
  { id: "ls-fish", name: "fish", path: "/usr/bin/fish" },
];

export const UPLOAD_CANDIDATES = ["/home/you/Downloads/report.pdf", "/home/you/Downloads/notes.md"];

/** Fixed time for demo mode (?demo=1): 2026-12-18 09:12:00 UTC, matching the fake file tree. */
export const DEMO_EPOCH = Math.floor(Date.UTC(2026, 11, 18, 9, 12, 0) / 1000);

/** What fonts_list might return on a typical desktop (bundled faces are listed by the frontend itself). */
export const MOCK_FONTS = [
  { family: "DejaVu Sans", monospace: false, bundled: false },
  { family: "DejaVu Sans Mono", monospace: true, bundled: false },
  { family: "Fira Code", monospace: true, bundled: false },
  { family: "Liberation Mono", monospace: true, bundled: false },
  { family: "Noto Sans", monospace: false, bundled: false },
  { family: "Source Code Pro", monospace: true, bundled: false },
  { family: "Ubuntu", monospace: false, bundled: false },
  { family: "Ubuntu Mono", monospace: true, bundled: false },
];
