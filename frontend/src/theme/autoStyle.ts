import { tagColor, tagIcon, type TagColor, type TagIcon } from "./tags";

// Folders nobody styled still get a colour, and an icon when the name says what
// is inside. Used by layouts that show folders in colour (Rail). Whatever the
// user picked always wins, and nothing here is saved.

type Styles = Record<string, { icon?: string; color?: string }>;
export type AutoStyle = { icon?: TagIcon; color?: TagColor };

const HINTS: [RegExp, TagIcon, TagColor][] = [
  [/docker|podman|container|kube|k8s/, "containers", "blue"],
  [/ptero/, "bird", "teal"],
  [/game|minecraft|steam/, "gamepad", "purple"],
  [/proxmox|esxi|hypervisor|\bvms?\b|virtual/, "cube", "orange"],
  [/nas\b|storage|backup|drive/, "drive", "cyan"],
  [/\bdb\b|database|postgres|mysql|sql/, "database", "teal"],
  [/vps|cloud|aws|azure|hetzner/, "cloud", "purple"],
  [/pi\b|raspberry/, "leaf", "green"],
  [/tesla|\bcars?\b/, "car", "red"],
  [/cam(era)?s?\b/, "camera", "pink"],
  [/firewall|security|vpn/, "shield", "red"],
  [/router|network|switch/, "router", "cyan"],
  [/web|www|site/, "globe", "blue"],
  [/\bhome\b/, "home", "green"],
  [/\bmain\b|prod|favou?rite/, "star", "yellow"],
  [/\bdev\b|lab\b|test|staging/, "flask", "green"],
  [/machine|desktop|laptop|workstation|\bpcs?\b/, "monitor", "grey"],
  [/local|shell/, "terminal", "blue"],
];

const PALETTE: TagColor[] = ["blue", "orange", "green", "purple", "teal", "red", "yellow", "cyan", "pink"];

const hash = (s: string) => [...s].reduce((h, c) => (h * 31 + c.charCodeAt(0)) >>> 0, 7);

/**
 * A look for every folder: neighbours differ from each other and from their
 * parent while colours last. A folder below one with a picked colour keeps that colour.
 */
export function autoStyles(folders: string[], styles: Styles): Map<string, AutoStyle> {
  const children = new Map<string, Set<string>>();
  for (const f of folders) {
    let parent = "";
    for (const part of f.split("/").filter(Boolean)) {
      const path = parent ? `${parent}/${part}` : part;
      children.set(parent, (children.get(parent) ?? new Set()).add(path));
      parent = path;
    }
  }
  const out = new Map<string, AutoStyle>();
  const walk = (parent: string, above: TagColor | undefined, picked: boolean) => {
    const kids = [...(children.get(parent) ?? [])].sort();
    const own = (p: string) => tagColor(styles[p]?.color);
    const used = new Set<TagColor>(kids.flatMap((p) => own(p) ?? []));
    if (above) used.add(above);
    for (const path of kids) {
      const name = path.slice(path.lastIndexOf("/") + 1).toLowerCase();
      const hint = HINTS.find(([re]) => re.test(name));
      let color = own(path) ?? (picked ? above : undefined);
      if (!color) {
        const start = hint ? Math.max(0, PALETTE.indexOf(hint[2])) : hash(name) % PALETTE.length;
        const order = [...PALETTE.slice(start), ...PALETTE.slice(0, start)];
        color = hint && !used.has(hint[2]) ? hint[2] : (order.find((c) => !used.has(c)) ?? order[0]!);
        used.add(color);
      }
      out.set(path, { icon: tagIcon(styles[path]?.icon) ?? hint?.[1], color });
      walk(path, color, picked || !!own(path));
    }
  };
  walk("", undefined, false);
  return out;
}
