import { closeDialog, updateSettings, visibleText } from "../../state/actions";
import { useApp } from "../../state/store";
import { Dialog } from "../../ui/Dialog";
import { StylePicker, type TagStyle } from "../../ui/StylePicker";

/** Icon and colour of a session folder. Applies as you click, so the list shows the result. */
export function FolderStyleDialog({ path }: { path: string }) {
  const styles = useApp((s) => s.settings.folderStyles);
  const set = (v: TagStyle) => {
    const { [path]: _old, ...rest } = styles;
    const next = { ...(v.icon ? { icon: v.icon } : {}), ...(v.color ? { color: v.color } : {}) };
    void updateSettings({ folderStyles: Object.keys(next).length ? { ...rest, [path]: next } : rest });
  };
  return (
    <Dialog
      title={`Icon and color for ${visibleText(path)}`}
      onClose={closeDialog}
      width={460}
      footer={
        <button type="button" className="btn btn-primary" onClick={closeDialog}>
          Done
        </button>
      }
    >
      <StylePicker value={styles[path] ?? {}} onChange={set} inherit={path.includes("/") ? "Same as parent" : "Default"} />
    </Dialog>
  );
}
