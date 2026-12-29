import { useApp } from "../state/store";
import { Icon, type IconName } from "./Icon";

/** An icon by its stored name: one of the user's pictures, or else the built-in `fallback`. */
export function TagGlyph({ name, fallback, size }: { name: string | undefined; fallback: IconName; size: number }) {
  const image = useApp((s) => (name && Object.hasOwn(s.settings.customIcons, name) ? s.settings.customIcons[name] : undefined));
  return image ? <img className="icon icon-img" src={image.data} width={size} height={size} alt="" draggable={false} /> : <Icon name={fallback} size={size} />;
}
