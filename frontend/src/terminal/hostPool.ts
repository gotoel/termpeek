// Persistent host elements, one per key, re-parented between slots.
// When no slot holds an element it waits in an off-screen parking area that
// keeps a real size, so the terminal inside stays measurable and alive.

export class HostPool<V = unknown> {
  private hosts = new Map<string, { el: HTMLElement; value?: V }>();
  private parking: HTMLElement | null = null;
  createdCount = 0;

  constructor(private make: () => HTMLElement) {}

  private park(): HTMLElement {
    if (!this.parking || !this.parking.isConnected) {
      const p = document.createElement("div");
      p.className = "term-parking";
      p.setAttribute("aria-hidden", "true");
      Object.assign(p.style, { position: "fixed", left: "-10000px", top: "0", width: "800px", height: "480px", overflow: "hidden", visibility: "hidden" });
      document.body.appendChild(p);
      this.parking = p;
    }
    return this.parking;
  }

  acquire(key: string): HTMLElement {
    const existing = this.hosts.get(key);
    if (existing) return existing.el;
    const el = this.make();
    el.dataset.hostKey = key;
    this.park().appendChild(el);
    this.hosts.set(key, { el });
    this.createdCount += 1;
    return el;
  }

  setValue(key: string, value: V): void {
    const h = this.hosts.get(key);
    if (h) h.value = value;
  }

  get(key: string): V | undefined {
    return this.hosts.get(key)?.value;
  }

  element(key: string): HTMLElement | undefined {
    return this.hosts.get(key)?.el;
  }

  attach(key: string, slot: HTMLElement): void {
    const h = this.hosts.get(key);
    if (h && h.el.parentElement !== slot) slot.appendChild(h.el);
  }

  isIn(key: string, slot: HTMLElement): boolean {
    return this.hosts.get(key)?.el.parentElement === slot;
  }

  /** Moves the element back to parking, but only if `slot` still owns it (a newer slot may have taken it already). */
  detach(key: string, slot: HTMLElement): void {
    const h = this.hosts.get(key);
    if (h && h.el.parentElement === slot) this.park().appendChild(h.el);
  }

  release(key: string): void {
    const h = this.hosts.get(key);
    if (!h) return;
    h.el.remove();
    this.hosts.delete(key);
  }
}
