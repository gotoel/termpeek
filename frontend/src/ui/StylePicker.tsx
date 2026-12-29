import { useRef } from "react";
import { confirm, toast, updateSettings } from "../state/actions";
import { useApp } from "../state/store";
import { ICON_ACCEPT, makeIcon, MAX_CUSTOM_ICONS, newIconId } from "../theme/customIcons";
import { TAG_COLORS, TAG_COLOR_NAMES, TAG_ICONS, TAG_ICON_NAMES, tagColor, tagIcon, tagVar } from "../theme/tags";
import { Icon } from "./Icon";

export type TagStyle = { icon?: string; color?: string };

/** Chooses an icon and a colour by name. `inherit` names what applies when nothing is picked. */
export function StylePicker({ value, onChange, inherit }: { value: TagStyle; onChange: (v: TagStyle) => void; inherit: string }) {
  const images = useApp((s) => s.settings.customIcons);
  const file = useRef<HTMLInputElement>(null);
  const color = tagColor(value.color);
  const image = value.icon && Object.hasOwn(images, value.icon) ? value.icon : undefined;
  const icon = image ? undefined : tagIcon(value.icon);

  const add = async (f: File) => {
    try {
      const made = await makeIcon(f);
      const id = newIconId();
      await updateSettings({ customIcons: { ...useApp.getState().settings.customIcons, [id]: made } });
      onChange({ ...value, icon: id });
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), "error");
    }
  };

  const remove = async (id: string) => {
    if (!(await confirm("Remove image", `Remove the image "${images[id]?.name}"? Folders and sessions that use it go back to their default icon.`, "Remove", true))) return;
    const { [id]: _gone, ...rest } = useApp.getState().settings.customIcons;
    onChange({ ...value, icon: undefined });
    // After onChange: it may save the folder's own style, and each save sends all settings.
    await updateSettings({ customIcons: rest });
  };

  return (
    <div className="style-picker">
      <div className="swatches" role="radiogroup" aria-label="Color">
        <button type="button" role="radio" aria-checked={!color} className={`swatch-none${color ? "" : " on"}`} onClick={() => onChange({ ...value, color: undefined })}>
          {inherit}
        </button>
        {TAG_COLOR_NAMES.map((c) => (
          <button
            key={c}
            type="button"
            role="radio"
            aria-checked={color === c}
            aria-label={TAG_COLORS[c].label}
            title={TAG_COLORS[c].label}
            className={`swatch${color === c ? " on" : ""}`}
            style={{ color: tagVar(c) }}
            onClick={() => onChange({ ...value, color: c })}
          />
        ))}
      </div>
      <div className="icon-choices" role="radiogroup" aria-label="Icon" style={{ color: tagVar(color) }}>
        <button type="button" role="radio" aria-checked={!icon && !image} className={`swatch-none${icon || image ? "" : " on"}`} onClick={() => onChange({ ...value, icon: undefined })}>
          Default
        </button>
        {TAG_ICON_NAMES.map((n) => (
          <button key={n} type="button" role="radio" aria-checked={icon === n} aria-label={TAG_ICONS[n]} title={TAG_ICONS[n]} className={icon === n ? "on" : ""} onClick={() => onChange({ ...value, icon: n })}>
            <Icon name={n} size={18} />
          </button>
        ))}
        {Object.entries(images).map(([id, i]) => (
          <button key={id} type="button" role="radio" aria-checked={image === id} aria-label={i.name} title={i.name} className={image === id ? "on" : ""} onClick={() => onChange({ ...value, icon: id })}>
            <img className="icon icon-img" src={i.data} width={20} height={20} alt="" />
          </button>
        ))}
      </div>
      <div className="icon-image-acts">
        <button type="button" className="btn btn-small" disabled={Object.keys(images).length >= MAX_CUSTOM_ICONS} onClick={() => file.current?.click()}>
          <Icon name="plus" size={13} />
          Use an image…
        </button>
        {image && (
          <button type="button" className="btn btn-small" onClick={() => void remove(image)}>
            Remove image
          </button>
        )}
        <input
          ref={file}
          type="file"
          accept={ICON_ACCEPT}
          hidden
          aria-label="Icon image"
          onChange={(e) => {
            const f = e.target.files?.[0];
            e.target.value = "";
            if (f) void add(f);
          }}
        />
      </div>
    </div>
  );
}
