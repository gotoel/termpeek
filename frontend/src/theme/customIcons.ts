import type { CustomIcon } from "../ipc/types";

// Pictures the user adds as icons. Every picture, SVG included, is redrawn as a
// 64 x 64 PNG before it is kept: no scripts, links or original file data survive,
// and the settings file stays small. The backend accepts nothing else.

export const ICON_ACCEPT = "image/png,image/jpeg,image/webp,image/gif,image/svg+xml,image/x-icon,.ico";
export const MAX_CUSTOM_ICONS = 64;
const SIZE = 64;
const MAX_FILE = 10 * 1024 * 1024;
const PNG = /^data:image\/png;base64,iVBORw0KGgo[A-Za-z0-9+/=]*$/;

export const isIconImage = (v: unknown): v is CustomIcon => {
  const i = v as Partial<CustomIcon> | null;
  return !!i && typeof i.name === "string" && typeof i.data === "string" && i.data.length <= 32 * 1024 && PNG.test(i.data);
};

export const newIconId = () => `img-${Date.now().toString(36)}${Math.floor(Math.random() * 1296).toString(36)}`;

/** The file name without its ending, as the label of the icon. */
export const iconLabel = (file: string) =>
  file
    .replace(/\.[^.]*$/, "")
    .replace(/\p{C}/gu, "")
    .trim()
    .slice(0, 20) || "Image";

/** Where a picture goes in the square: whole, centred, never stretched. */
export function fit(w: number, h: number, size = SIZE): { x: number; y: number; w: number; h: number } {
  const k = size / Math.max(w, h);
  return { x: (size - w * k) / 2, y: (size - h * k) / 2, w: w * k, h: h * k };
}

const readUrl = (f: File) =>
  new Promise<string>((ok, no) => {
    const r = new FileReader();
    r.onload = () => ok(String(r.result));
    r.onerror = () => no(new Error("The file could not be read."));
    r.readAsDataURL(f);
  });

export async function makeIcon(file: File): Promise<CustomIcon> {
  if (file.size > MAX_FILE) throw new Error("That picture is larger than 10 MB.");
  const img = new Image();
  img.src = await readUrl(file);
  try {
    await img.decode();
  } catch {
    throw new Error("That file is not a picture Termpeek can open.");
  }
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = SIZE;
  const g = canvas.getContext("2d");
  if (!g) throw new Error("The picture could not be drawn.");
  g.imageSmoothingQuality = "high";
  // An SVG without a size reports 0.
  const p = fit(img.naturalWidth || SIZE, img.naturalHeight || SIZE);
  g.drawImage(img, p.x, p.y, p.w, p.h);
  const icon = { name: iconLabel(file.name), data: canvas.toDataURL("image/png") };
  if (!isIconImage(icon)) throw new Error("The picture could not be turned into an icon.");
  return icon;
}
