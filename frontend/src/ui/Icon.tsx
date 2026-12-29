// Line icons as React elements (no innerHTML). 24x24 viewBox, stroke-based.

const PATHS = {
  plus: ["M12 5v14M5 12h14"],
  x: ["M6 6l12 12M18 6 6 18"],
  folder: ["M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"],
  folderOpen: ["M3 18V7a2 2 0 0 1 2-2h4l2 2h7a2 2 0 0 1 2 2v1", "M3 18l2.6-6.2A1.5 1.5 0 0 1 7 11h13.4a1 1 0 0 1 .9 1.4L19 18a1.5 1.5 0 0 1-1.4 1H4a1 1 0 0 1-1-1z"],
  folderPlus: ["M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z", "M12 10v6M9 13h6"],
  file: ["M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z", "M14 3v5h5"],
  link: ["M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1", "M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1"],
  server: ["M4 4h16v6H4zM4 14h16v6H4z", "M8 7h.01M8 17h.01"],
  terminal: ["M3 5h18v14H3z", "M7 10l3 2.5L7 15M12.5 15H17"],
  chevDown: ["m6 9 6 6 6-6"],
  chevRight: ["m9 6 6 6-6 6"],
  chevUp: ["m6 15 6-6 6 6"],
  search: ["M11 4.5a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13z", "m20 20-4.2-4.2"],
  gear: ["M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z", "M12 2.5v3M12 18.5v3M2.5 12h3M18.5 12h3M5.3 5.3l2.1 2.1M16.6 16.6l2.1 2.1M5.3 18.7l2.1-2.1M16.6 7.4l2.1-2.1"],
  splitRight: ["M3 4h18v16H3z", "M12 4v16"],
  splitDown: ["M3 4h18v16H3z", "M3 12h18"],
  tunnel: ["M3 8h13M13 5l3 3-3 3", "M21 16H8M11 13l-3 3 3 3"],
  transfer: ["M7 4v14M3.5 14.5 7 18l3.5-3.5", "M17 20V6M13.5 9.5 17 6l3.5 3.5"],
  key: ["M8 11a4 4 0 1 0 0 8 4 4 0 0 0 0-8z", "m11 12 9-9M17 6l3 3M15 8l2 2"],
  shield: ["M12 3 5 6v5c0 4.5 3 8.3 7 10 4-1.7 7-5.5 7-10V6z", "m9 12 2 2 4-4"],
  shieldAlert: ["M12 3 5 6v5c0 4.5 3 8.3 7 10 4-1.7 7-5.5 7-10V6z", "M12 8v5M12 16h.01"],
  up: ["M12 19V5M6 11l6-6 6 6"],
  refresh: ["M20 11a8 8 0 0 0-14.9-3M4 13a8 8 0 0 0 14.9 3", "M4 4v4h4M20 20v-4h-4"],
  upload: ["M12 15V4M7.5 8.5 12 4l4.5 4.5", "M4 15v3a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-3"],
  download: ["M12 4v11M7.5 10.5 12 15l4.5-4.5", "M4 15v3a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-3"],
  trash: ["M4 7h16M10 11v6M14 11v6", "M6 7l1 13h10l1-13M9 7V4h6v3"],
  edit: ["M4 20h4L19 9l-4-4L4 16z", "M13.5 6.5l4 4"],
  copy: ["M9 9h11v11H9z", "M5 15H4V4h11v1"],
  play: ["M7 5l12 7-12 7z"],
  stop: ["M6 6h12v12H6z"],
  sidebar: ["M3 4h18v16H3z", "M9 4v16"],
  panelBottom: ["M3 4h18v16H3z", "M3 14h18"],
  panelRight: ["M3 4h18v16H3z", "M15 4v16"],
  import: ["M12 3v11M7.5 9.5 12 14l4.5-4.5", "M4 14v4a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-4"],
  bolt: ["M5 12h10M11 8l4 4-4 4M19 5v14"],
  hop: ["M5 10a2 2 0 1 0 0 4 2 2 0 0 0 0-4zM19 10a2 2 0 1 0 0 4 2 2 0 0 0 0-4z", "M7 12c2-5 8-5 10 0"],
  globe: ["M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z", "M3 12h18M12 3c2.5 2.5 3.5 5.5 3.5 9s-1 6.5-3.5 9c-2.5-2.5-3.5-5.5-3.5-9s1-6.5 3.5-9z"],
  user: ["M12 4a4 4 0 1 0 0 8 4 4 0 0 0 0-8z", "M4 21a8 8 0 0 1 16 0"],
  disk: ["M4 6a8 3 0 1 0 16 0a8 3 0 1 0-16 0", "M4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6", "M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3"],
  clock: ["M3 12a9 9 0 1 0 18 0a9 9 0 1 0-18 0", "M12 7v5l3 2"],
  share: ["M12 15V3", "m7.5 7.5 4.5-4.5 4.5 4.5", "M5 12v7a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-7"],
  agent: ["M5 8h14v11H5z", "M12 8V4M12 4h.01", "M9 13h.01M15 13h.01", "M2 13v2M22 13v2"],
  cpu: ["M6 6h12v12H6z", "M9 2v3M15 2v3M9 19v3M15 19v3M2 9h3M2 15h3M19 9h3M19 15h3"],
  check: ["m5 12 5 5 9-10"],
  more: ["M5 12h.01M12 12h.01M19 12h.01"],
  broadcast: ["M12 12h.01", "M8.5 8.5a5 5 0 0 0 0 7M15.5 8.5a5 5 0 0 1 0 7", "M5.6 5.6a9 9 0 0 0 0 12.8M18.4 5.6a9 9 0 0 1 0 12.8"],
  sessions: ["M3 4h18v6H3zM3 14h18v6H3z", "M7 7h.01M7 17h.01M11 7h6M11 17h6"],
  files: ["M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z", "M12 11v5M9.5 13.5 12 11l2.5 2.5"],
  log: ["M5 4h14v16H5z", "M8 8h8M8 12h8M8 16h5"],
  warning: ["M12 3 2 20h20z", "M12 9v5M12 17h.01"],
  lock: ["M5 11h14v9H5z", "M8 11V8a4 4 0 0 1 8 0v3"],
  power: ["M12 3v8", "M6.3 6.3a8 8 0 1 0 11.4 0"],
  info: ["M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z", "M12 11v6M12 8h.01"],
  palette: ["M4 6h16M4 12h16M4 18h10"],
  type: ["M5 7V5h14v2", "M12 5v14M9 19h6"],
  keyboard: ["M3 6h18v12H3z", "M7 10h.01M11 10h.01M15 10h.01M7 14h10"],
  brush: ["M4 20c3 0 5-2 5-5l9-9a2 2 0 0 0-3-3l-9 9c-3 0-5 2-5 5z"],
  home: ["M4 11 12 4l8 7v9H4z", "M10 20v-6h4v6"],
  crosshair: ["M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16z", "M12 2v5M12 17v5M2 12h5M17 12h5"],
  monitor: ["M3 5h18v12H3z", "M9 21h6M12 17v4"],
  star: ["M12 3.5l2.6 5.4 5.9.8-4.3 4.1 1.1 5.9L12 16.9l-5.3 2.8 1.1-5.9L3.5 9.7l5.9-.8z"],
  cube: ["M12 3l8 4.5v9L12 21l-8-4.5v-9z", "M4 7.5l8 4.5 8-4.5M12 12v9"],
  containers: ["M3 13h18l-2 5a3 3 0 0 1-2.8 2H8a4 4 0 0 1-3.7-2.4z", "M6 13V9h4v4M10 13V9h4v4M14 13V9h4v4M10 9V5h4v4"],
  drive: ["M5 5h14l2 9v5H3v-5z", "M3 14h18M17 16.5h.01M14 16.5h.01"],
  database: ["M12 4c4.4 0 7.5 1.3 7.5 3s-3.1 3-7.5 3-7.5-1.3-7.5-3S7.6 4 12 4z", "M4.5 7v10c0 1.7 3.1 3 7.5 3s7.5-1.3 7.5-3V7M4.5 12c0 1.7 3.1 3 7.5 3s7.5-1.3 7.5-3"],
  cloud: ["M7 18.5a4 4 0 0 1-.5-8 5.5 5.5 0 0 1 10.7-1A4.5 4.5 0 0 1 17 18.5z"],
  router: ["M3 14h18v5H3z", "M7 16.5h.01M10 16.5h.01M17 14V9", "M13.5 7.5a5 5 0 0 1 7 0"],
  gamepad: ["M7.5 7h9a5 5 0 0 1 4.9 4l.9 4.5a2.3 2.3 0 0 1-4 1.9L16 15H8l-2.3 2.4a2.3 2.3 0 0 1-4-1.9L2.6 11a5 5 0 0 1 4.9-4z", "M8 9.5v3M6.5 11h3M15 10h.01M17.5 12h.01"],
  leaf: ["M5 19c-2-8 3-14 15-14 0 11-6 16-13 14", "M4 21c2-6 5-9 10-11"],
  bird: ["M3 18c6 1 12-1 13-9a3 3 0 0 1 5-1l-2 1.5c.5 7-5 11-11 10.5", "M3 18c3-1 5-4 5-10 2 3 5 4 8 3.5"],
  car: ["M4 12l2-5.5h12l2 5.5v6H4z", "M4 12h16M7.5 15h.01M16.5 15h.01M6 18v2M18 18v2"],
  flask: ["M9 3h6M10 3v6l-5 9a2 2 0 0 0 1.8 3h10.4a2 2 0 0 0 1.8-3l-5-9V3", "M7.5 15h9"],
  camera: ["M3 8h4l2-3h6l2 3h4v11H3z", "M12 10a3.5 3.5 0 1 0 0 7 3.5 3.5 0 0 0 0-7z"],
} as const;

export type IconName = keyof typeof PATHS;

export function Icon({ name, size = 16, className }: { name: IconName; size?: number; className?: string }) {
  return (
    <svg
      className={className ? `icon ${className}` : "icon"}
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.6}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      {PATHS[name].map((d) => (
        <path key={d} d={d} />
      ))}
    </svg>
  );
}

/** Icon-only button: always carries an accessible label and a tooltip. */
export function IconButton({
  icon,
  label,
  onClick,
  disabled,
  pressed,
  className,
  size = 16,
}: {
  icon: IconName;
  label: string;
  onClick?: () => void;
  disabled?: boolean;
  pressed?: boolean;
  className?: string;
  size?: number;
}) {
  return (
    <button
      type="button"
      className={className ? `icon-btn ${className}` : "icon-btn"}
      aria-label={label}
      title={label}
      onClick={onClick}
      disabled={disabled}
      aria-pressed={pressed}
    >
      <Icon name={icon} size={size} />
    </button>
  );
}
