import { useCallback, useSyncExternalStore } from "react";
import { api } from "./api";
import type { ComponentSummary } from "./types";

// Each refresh creates new summary objects. A late measurement can only update
// subscribers to the original snapshot, even if the component ID is reused.
type Listener = () => void;
const sizes = new WeakMap<ComponentSummary, number | null>();
const pending = new Map<ComponentSummary, Set<Listener>>();
const running = new Set<ComponentSummary>();
const concurrency = 3;

export function knownSize(component: ComponentSummary) {
  return component.size_bytes ?? sizes.get(component);
}

function pump() {
  for (const [component, listeners] of pending) {
    if (running.size >= concurrency) return;
    if (running.has(component)) continue;
    running.add(component);
    void api.componentSize(component.id).catch(() => null).then(value => {
      sizes.set(component, value);
      running.delete(component);
      pending.delete(component);
      listeners.forEach(notify => notify());
      pump();
    });
  }
}

function subscribe(component: ComponentSummary, notify: Listener) {
  if (knownSize(component) !== undefined) return () => {};
  const listeners = pending.get(component) ?? new Set<Listener>();
  listeners.add(notify);
  pending.set(component, listeners);
  pump();
  return () => {
    listeners.delete(notify);
    if (!listeners.size && !running.has(component)) pending.delete(component);
  };
}

export function useComponentSize(component: ComponentSummary) {
  return useSyncExternalStore(
    useCallback((notify: Listener) => subscribe(component, notify), [component]),
    () => knownSize(component),
  );
}

// Only size sorting needs every matching directory. Keep the list stable until
// all measurements finish so cards don't move underneath the pointer repeatedly.
export function useSizeOrder(components: ComponentSummary[], enabled: boolean) {
  const watch = useCallback((notify: Listener) => {
    if (!enabled) return () => {};
    const missing = components.filter(item => knownSize(item) === undefined);
    let remaining = missing.length;
    const unsubscribe = missing.map(item => subscribe(item, () => {
      if (--remaining === 0) notify();
    }));
    return () => unsubscribe.forEach(stop => stop());
  }, [components, enabled]);
  return useSyncExternalStore(watch, () => !enabled || components.every(item => knownSize(item) !== undefined));
}
