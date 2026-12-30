import { useCallback, useState, type ReactNode } from "react";

const observers = new Map<Element, (entry: IntersectionObserverEntry) => void>();
let observer: IntersectionObserver | undefined;

// Keep lightweight grid cells so the scrollbar and responsive column layout
// work normally. Mount the controls and request sizes near the viewport only.
export function ComponentSlot({ initial, children }: { initial: boolean; children: ReactNode }) {
  const [near, setNear] = useState(false);
  const visible = initial || near || typeof IntersectionObserver === "undefined";
  const ref = useCallback((element: HTMLElement | null) => {
    if (!element || initial || typeof IntersectionObserver === "undefined") return;
    observer ??= new IntersectionObserver(entries => {
      for (const entry of entries) observers.get(entry.target)?.(entry);
    }, { rootMargin: "420px 0px" });
    observers.set(element, ({ isIntersecting, boundingClientRect }) => {
      if (!isIntersecting && element.matches(":focus-within")) return;
      if (!isIntersecting && element.hasChildNodes()) element.style.height = boundingClientRect.height + "px";
      if (isIntersecting) element.style.height = "";
      setNear(isIntersecting);
    });
    observer.observe(element);
    return () => {
      observer?.unobserve(element);
      observers.delete(element);
      element.style.height = "";
    };
  }, [initial]);
  return <article className={visible ? "component-card" : "component-placeholder"} ref={ref} aria-hidden={!visible}>
    {visible && children}
  </article>;
}
