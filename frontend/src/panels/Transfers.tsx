import { cancelTransfer, clearFinishedTransfers, resolveTransfer, visibleText } from "../state/actions";
import { useApp } from "../state/store";
import { useRemoteEdits } from "../state/remoteEdit";
import { ActiveEdits } from "./RemoteFiles";
import { IconButton } from "../ui/Icon";
import { formatBytes } from "./common";

export function useRunningTransferCount(): number {
  return useApp((s) => Object.values(s.transfers).filter((t) => t.state === "running" || t.state === "queued" || t.state === "conflict").length);
}

/** Transfer queue with progress, cancel and conflict resolution. */
export function Transfers() {
  const transfers = useApp((s) => s.transfers);
  const connections = useApp((s) => s.connections);
  const editing = useRemoteEdits((s) => Object.keys(s.edits).length);
  const list = Object.values(transfers).reverse();
  if (list.length === 0 && editing === 0) return <p className="empty-note">No transfers yet. Upload or download from the file browser.</p>;
  return (
    <div className="transfers">
      <ActiveEdits />
      <div className="transfers-head">
        <button type="button" className="btn btn-small" onClick={clearFinishedTransfers}>
          Clear finished
        </button>
      </div>
      <ul>
        {list.map((t) => {
          const pctDone = t.bytesTotal ? Math.round((t.bytesDone / t.bytesTotal) * 100) : null;
          const host = connections[t.connKey]?.label ?? "";
          return (
            <li key={t.transferId} className={`xfer ${t.state}`}>
              <span className="xfer-name mono" title={t.name}>
                {visibleText(t.name)} {t.direction === "upload" ? `-> ${host}` : `<- ${host}`}
              </span>
              <div
                className="bar"
                role="progressbar"
                aria-label={`${t.name} progress`}
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={pctDone ?? undefined}
              >
                <i style={{ width: `${pctDone ?? 0}%` }} />
              </div>
              <span className="xfer-size muted">
                {formatBytes(t.bytesDone)}
                {t.bytesTotal ? ` / ${formatBytes(t.bytesTotal)}` : ""}
              </span>
              <span className={`xfer-state ${t.state}`}>
                {t.state === "conflict" ? "Exists" : t.state === "done" ? "Done" : t.state === "running" ? `${pctDone ?? 0}%` : t.state[0]!.toUpperCase() + t.state.slice(1)}
              </span>
              <span className="xfer-acts">
                {t.state === "conflict" && (
                  <>
                    <button type="button" className="btn btn-small" onClick={() => void resolveTransfer(t.transferId, "overwrite")}>
                      Overwrite
                    </button>
                    <button type="button" className="btn btn-small" onClick={() => void resolveTransfer(t.transferId, "rename")}>
                      Keep both
                    </button>
                    <button type="button" className="btn btn-small" onClick={() => void resolveTransfer(t.transferId, "skip")}>
                      Skip
                    </button>
                  </>
                )}
                {(t.state === "running" || t.state === "queued") && <IconButton icon="x" label={`Cancel ${t.name}`} size={14} onClick={() => void cancelTransfer(t.transferId)} />}
              </span>
              {t.error && <span className="xfer-error">{t.error}</span>}
            </li>
          );
        })}
      </ul>
    </div>
  );
}
